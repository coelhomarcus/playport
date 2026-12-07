//! Automatic updates for the installed PlayPort, through Velopack and the
//! project's GitHub Releases.
//!
//! The installer puts PlayPort in its own folder under `%LOCALAPPDATA%`,
//! apart from the settings in `%LOCALAPPDATA%\PlayPort`, so updating or
//! uninstalling never touches profiles. The check starts when the home
//! screen first shows, runs on its own thread and downloads the new version
//! in the background. It is installed when PlayPort closes, or right away
//! with **Restart now**, so an update never interrupts a game. A copy run
//! straight from a build has nothing to update and never goes online.

use std::{
    fs,
    io::ErrorKind,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    thread,
};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use velopack::{UpdateCheck, UpdateManager, VelopackApp, VelopackAsset, sources::GithubSource};
use winit::event_loop::EventLoopProxy;

use crate::i18n::Language;

const REPOSITORY: &str = "https://github.com/coelhomarcus/playport";
const RELEASES: &str = "https://github.com/coelhomarcus/playport/releases/latest";

/// Runs Velopack's install, update and uninstall hooks, which end the
/// process, and installs an update left downloaded by a run that could not
/// install it on exit. Must run before anything else in `main`.
pub fn startup() {
    VelopackApp::build().run();
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    /// Not checked in this run yet.
    Idle,
    Checking,
    Downloading(u8),
    UpToDate,
    /// Downloaded and installed when PlayPort closes.
    Ready(String),
    Failed(String),
}

struct State {
    /// Whether this copy was installed by the installer: `None` until the
    /// home screen first asks.
    installed: Option<bool>,
    automatic: bool,
    preference_loaded: bool,
    phase: Phase,
    asset: Option<VelopackAsset>,
    restart: bool,
    proxy: Option<EventLoopProxy<crate::Event>>,
    issue: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    installed: None,
    automatic: true,
    preference_loaded: false,
    phase: Phase::Idle,
    asset: None,
    restart: false,
    proxy: None,
    issue: None,
});

fn state() -> MutexGuard<'static, State> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Deserialize, Serialize)]
struct Preference {
    automatic: bool,
}

fn preference_path() -> Result<PathBuf> {
    Ok(crate::setup::Profile::path()?.with_file_name("updates.json"))
}

fn load_preference() -> Result<bool> {
    match fs::read(preference_path()?) {
        Ok(bytes) => Ok(serde_json::from_slice::<Preference>(&bytes)?.automatic),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error.into()),
    }
}

fn manager() -> Result<UpdateManager, velopack::Error> {
    UpdateManager::new(GithubSource::new(REPOSITORY, None, false), None, None)
}

/// Lets **Restart now** close PlayPort the way the title bar does.
pub fn connect(proxy: EventLoopProxy<crate::Event>) {
    state().proxy = Some(proxy);
}

/// Called each time the home screen draws: the first time, finds whether
/// PlayPort is installed and, if automatic updates are on, starts a check.
pub fn poll(ctx: &egui::Context) {
    let start = {
        let mut state = state();
        if state.installed.is_none() {
            let manager = manager();
            state.installed = Some(manager.is_ok());
            match manager {
                Ok(manager) => {
                    crate::diagnostics::event(
                        "update",
                        format_args!(
                            "Installed version={} portable={}",
                            manager.get_current_version_as_string(),
                            manager.get_is_portable()
                        ),
                    );
                    // A version downloaded by an earlier run.
                    if let Some(asset) = manager.get_update_pending_restart() {
                        state.phase = Phase::Ready(asset.Version.clone());
                        state.asset = Some(asset);
                    }
                }
                Err(error) => {
                    crate::diagnostics::event("update", format_args!("Updates are off: {error}"))
                }
            }
        }
        if !state.preference_loaded {
            state.preference_loaded = true;
            match load_preference() {
                Ok(automatic) => state.automatic = automatic,
                Err(error) => {
                    state.issue = Some(format!("Could not read the update preference · {error:#}"))
                }
            }
        }
        state.installed == Some(true) && state.automatic && state.phase == Phase::Idle
    };
    if start {
        check(ctx.clone());
    }
}

/// Checks for a newer version and downloads it, on a thread of its own.
fn check(ctx: egui::Context) {
    state().phase = Phase::Checking;
    let set = move |phase: Phase, asset: Option<VelopackAsset>| {
        let mut state = state();
        state.phase = phase;
        if asset.is_some() {
            state.asset = asset;
        }
        drop(state);
        ctx.request_repaint();
    };
    let spawned =
        thread::Builder::new()
            .name("update check".into())
            .spawn(move || match run_check(&set) {
                Ok(()) => {}
                Err(error) => {
                    crate::diagnostics::event("update", format_args!("Update failed: {error:#}"));
                    set(Phase::Failed(format!("{error:#}")), None);
                }
            });
    if let Err(error) = spawned {
        state().phase = Phase::Failed(error.to_string());
    }
}

fn run_check(set: &(impl Fn(Phase, Option<VelopackAsset>) + Sync)) -> Result<()> {
    let manager = manager()?;
    let info = match manager.check_for_updates()? {
        UpdateCheck::UpdateAvailable(info) => info,
        UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty => {
            crate::diagnostics::event("update", format_args!("PlayPort is up to date"));
            set(Phase::UpToDate, None);
            return Ok(());
        }
    };
    let version = info.TargetFullRelease.Version.clone();
    crate::diagnostics::event("update", format_args!("Downloading version={version}"));
    set(Phase::Downloading(0), None);
    let (sender, receiver) = std::sync::mpsc::channel::<i16>();
    let progress = thread::scope(|scope| {
        scope.spawn(|| {
            for percent in receiver {
                set(Phase::Downloading(percent.clamp(0, 100) as u8), None);
            }
        });
        manager.download_updates(&info, Some(sender))
    });
    progress?;
    crate::diagnostics::event("update", format_args!("Downloaded version={version}"));
    set(Phase::Ready(version), Some(info.TargetFullRelease));
    Ok(())
}

/// Called after the window closes: installs a downloaded version once
/// PlayPort has exited, and opens the new version if the user asked to
/// restart.
pub fn finish() {
    let (asset, restart) = {
        let state = state();
        match (&state.phase, &state.asset) {
            (Phase::Ready(_), Some(asset)) => (asset.clone(), state.restart),
            _ => return,
        }
    };
    let applied = manager().and_then(|manager| {
        manager.wait_exit_then_apply_updates(&asset, true, restart, Vec::<String>::new())
    });
    match applied {
        Ok(()) => crate::diagnostics::event(
            "update",
            format_args!("Installing version={} restart={restart}", asset.Version),
        ),
        Err(error) => crate::diagnostics::event(
            "update",
            format_args!("Could not start the update: {error}"),
        ),
    }
}

/// A line for the top of every home page once an update is downloaded.
pub fn ready_notice(lang: Language) -> Option<String> {
    match &state().phase {
        Phase::Ready(version) => Some(match lang {
            Language::English => format!(
                "PlayPort {version} is downloaded and installs when you close PlayPort. Restart now from the Settings page."
            ),
            Language::Portuguese => format!(
                "O PlayPort {version} foi baixado e é instalado quando você fechar o PlayPort. Reinicie agora pela página Configurações."
            ),
        }),
        _ => None,
    }
}

/// The Updates card on the home screen's Settings page.
pub fn home(ui: &mut egui::Ui, lang: Language) {
    let on_off = [lang.text("Off", "Desligado"), lang.text("On", "Ligado")];
    let (installed, mut automatic, phase, issue) = {
        let state = state();
        (
            state.installed == Some(true),
            state.automatic,
            state.phase.clone(),
            state.issue.clone(),
        )
    };
    if let Some(issue) = issue {
        crate::home::notice(ui, &lang.status(&issue), true);
    }
    let ready = matches!(phase, Phase::Ready(_));
    let busy = matches!(phase, Phase::Checking | Phase::Downloading(_));
    let action = if ready {
        lang.text("Restart now", "Reiniciar agora")
    } else {
        lang.text("Check now", "Verificar agora")
    };
    let clicked = crate::home::card(
        ui,
        lang.text("Updates", "Atualizações"),
        installed.then_some((action, !busy)),
        |ui| {
            if !installed {
                if crate::home::link(
                    ui,
                    "update download",
                    lang.text("Automatic updates", "Atualizações automáticas"),
                    Some(lang.text(
                        "Only in the installed PlayPort. Click to download the installer.",
                        "Só no PlayPort instalado. Clique para baixar o instalador.",
                    )),
                    lang.text("Not installed", "Não instalado"),
                    false,
                ) {
                    open_releases();
                }
                return;
            }
            if crate::home::switch(
                ui,
                "update automatic",
                lang.text("Check for updates", "Procurar atualizações"),
                Some(lang.text(
                    "At startup, asks GitHub for a new version and downloads it in the background.",
                    "Ao iniciar, consulta o GitHub por uma nova versão e a baixa em segundo plano.",
                )),
                &mut automatic,
                on_off,
                true,
            ) {
                set_automatic(automatic);
            }
            let status = match &phase {
                Phase::Idle => lang
                    .text("Not checked yet", "Ainda não verificado")
                    .to_owned(),
                Phase::Checking => lang.text("Checking…", "Verificando…").to_owned(),
                Phase::Downloading(percent) => match lang {
                    Language::English => format!("Downloading · {percent}%"),
                    Language::Portuguese => format!("Baixando · {percent}%"),
                },
                Phase::UpToDate => lang.text("Up to date", "Atualizado").to_owned(),
                Phase::Ready(version) => match lang {
                    Language::English => format!("{version} installs when PlayPort closes"),
                    Language::Portuguese => format!("{version} instala ao fechar o PlayPort"),
                },
                Phase::Failed(_) => lang.text("Check failed", "Falha ao verificar").to_owned(),
            };
            let info = match &phase {
                Phase::Failed(error) => Some(error.as_str()),
                _ => None,
            };
            crate::home::value(
                ui,
                &format!(
                    "{} · v{}",
                    lang.text("Status", "Situação"),
                    env!("CARGO_PKG_VERSION")
                ),
                info,
                &status,
                matches!(phase, Phase::Idle | Phase::Failed(_)),
            );
        },
    );
    if clicked {
        if ready {
            restart();
        } else if !busy {
            check(ui.ctx().clone());
        }
    }
}

fn set_automatic(automatic: bool) {
    let mut state = state();
    state.automatic = automatic;
    state.issue = None;
    if let Err(error) =
        preference_path().and_then(|path| crate::setup::save_json(&path, &Preference { automatic }))
    {
        state.issue = Some(format!("Could not save the update preference · {error:#}"));
    }
}

/// Closes PlayPort, installs the update and opens the new version.
fn restart() {
    let proxy = {
        let mut state = state();
        state.restart = true;
        state.proxy.clone()
    };
    if let Some(proxy) = proxy {
        let _ = proxy.send_event(crate::Event::Close);
    }
}

/// Opens the latest release in the default browser.
fn open_releases() {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{HSTRING, w},
    };
    // SAFETY: every string is a valid, null-terminated UTF-16 string for the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(RELEASES),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}
