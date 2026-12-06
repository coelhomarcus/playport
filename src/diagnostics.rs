use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

static STATE: RwLock<State> = RwLock::new(State {
    requested: false,
    log: None,
    last_path: None,
    issue: None,
});
static ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Deserialize, Serialize)]
struct Preference {
    enabled: bool,
}

struct State {
    requested: bool,
    log: Option<Log>,
    last_path: Option<PathBuf>,
    issue: Option<String>,
}

impl State {
    fn start_log(&mut self) {
        match Log::start() {
            Ok((path, log)) => {
                self.last_path = Some(path);
                self.log = Some(log);
                ACTIVE.store(true, Relaxed);
            }
            Err(error) => {
                self.issue = Some(format!("Could not create the diagnostics log · {error:#}"))
            }
        }
    }
}

pub struct Session;

impl Session {
    pub fn start() -> Self {
        let mut state = STATE.write().unwrap();
        match load_preference() {
            Ok(enabled) => {
                state.requested = enabled;
                if enabled {
                    state.start_log();
                }
            }
            Err(error) => {
                state.issue = Some(format!(
                    "Could not read the diagnostics preference · {error:#}"
                ))
            }
        }
        if let Some(issue) = &state.issue {
            eprintln!("{issue}");
        }
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            event("panic", format_args!("{info}"));
            previous(info);
        }));
        Self
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        ACTIVE.store(false, Relaxed);
        let log = STATE.write().unwrap().log.take();
        if let Some(log) = log {
            log.finish();
        }
    }
}

fn preference_path() -> Result<PathBuf> {
    Ok(crate::setup::Profile::path()?.with_file_name("diagnostics.json"))
}

fn load_preference() -> Result<bool> {
    match fs::read(preference_path()?) {
        Ok(bytes) => Ok(serde_json::from_slice::<Preference>(&bytes)?.enabled),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// The diagnostics settings on the home screen's Startup page.
pub fn home(ui: &mut egui::Ui, lang: crate::i18n::Language, on_off: [&str; 2]) {
    let (mut requested, path, issue) = {
        let state = STATE.read().unwrap();
        (
            state.requested,
            state.last_path.clone(),
            state.issue.clone(),
        )
    };
    if let Some(issue) = issue {
        for line in issue.lines() {
            crate::home::notice(ui, &lang.status(line), true);
        }
    }
    let copy = crate::home::card(
        ui,
        lang.text("Diagnostics", "Diagnóstico"),
        Some((lang.text("Copy log path", "Copiar caminho"), path.is_some())),
        |ui| {
            if crate::home::switch(
                ui,
                "diagnostics",
                lang.text("Record diagnostics log", "Gravar registro de diagnóstico"),
                Some(lang.text(
                    "Writes a log beside the executable to attach to a bug report.",
                    "Grava um registro ao lado do executável para anexar a um relato de problema.",
                )),
                &mut requested,
                on_off,
                true,
            ) {
                set_requested(requested);
            }
            let name = path
                .as_deref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned());
            crate::home::value(
                ui,
                lang.text("Current log", "Registro atual"),
                None,
                name.as_deref().unwrap_or(lang.text("None", "Nenhum")),
                name.is_none(),
            );
        },
    );
    if copy && let Some(path) = path {
        ui.ctx().copy_text(path.to_string_lossy().into_owned());
    }
}

fn set_requested(requested: bool) {
    let closing = {
        let mut state = STATE.write().unwrap();
        state.requested = requested;
        state.issue = None;
        if requested {
            state.start_log();
            None
        } else {
            ACTIVE.store(false, Relaxed);
            state.log.take()
        }
    };
    if let Some(log) = closing {
        log.finish();
    }
    if let Err(error) = preference_path()
        .and_then(|path| crate::setup::save_json(&path, &Preference { enabled: requested }))
    {
        let mut state = STATE.write().unwrap();
        let issue = state.issue.get_or_insert_with(String::new);
        if !issue.is_empty() {
            issue.push('\n');
        }
        issue.push_str(&format!(
            "Could not save the diagnostics preference · {error:#}"
        ));
    }
}

struct Log {
    started: Instant,
    sender: SyncSender<String>,
    worker: JoinHandle<()>,
    dropped: Arc<AtomicU64>,
}

impl Log {
    fn start() -> Result<(PathBuf, Self)> {
        let clock = SystemTime::now().duration_since(UNIX_EPOCH)?;
        let pid = std::process::id();
        let filename = format!("playport-{}-{pid}.log", clock.as_nanos());
        let (path, mut file, fallback) = open(&filename)?;
        writeln!(
            file,
            "PlayPort {} diagnostics | os={} arch={} pid={pid} started_unix_ms={unix_ms}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            unix_ms = clock.as_millis(),
        )?;
        if let Some(reason) = fallback {
            writeln!(
                file,
                "Using the user data directory for diagnostics: {reason:#}"
            )?;
        }
        let (sender, receiver) = mpsc::sync_channel::<String>(256);
        let dropped = Arc::new(AtomicU64::new(0));
        let dropped_at_exit = Arc::clone(&dropped);
        let worker = thread::Builder::new()
            .name("diagnostics writer".into())
            .spawn(move || {
                while let Ok(entry) = receiver.recv() {
                    if let Err(error) = file.write_all(entry.as_bytes()) {
                        eprintln!("Could not write PlayPort diagnostics: {error}");
                        return;
                    }
                }
                let _ = writeln!(
                    file,
                    "Diagnostics closed | dropped_entries={}",
                    dropped_at_exit.load(Relaxed)
                );
            })?;
        Ok((
            path,
            Self {
                started: Instant::now(),
                sender,
                worker,
                dropped,
            },
        ))
    }

    fn finish(self) {
        drop(self.sender);
        let _ = self.worker.join();
    }
}

fn open(filename: &str) -> Result<(PathBuf, File, Option<anyhow::Error>)> {
    let beside_executable = || {
        let executable = std::env::current_exe()?;
        let directory = executable
            .parent()
            .context("executable has no parent directory")?;
        create(directory, filename)
    };
    match beside_executable() {
        Ok((path, file)) => Ok((path, file, None)),
        Err(error) => {
            let (path, file) = (|| {
                let profile = crate::setup::Profile::path()?;
                let directory = profile.parent().context("profile has no parent directory")?;
                fs::create_dir_all(directory)?;
                create(directory, filename)
            })().with_context(|| format!("could not create the log beside the executable ({error:#}) or in the user data directory"))?;
            Ok((path, file, Some(error)))
        }
    }
}

fn create(directory: &Path, filename: &str) -> Result<(PathBuf, File)> {
    let path = directory.join(filename);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("open log {}", path.display()))?;
    Ok((path, file))
}

pub fn enabled() -> bool {
    ACTIVE.load(Relaxed)
}

pub fn event(scope: &str, args: fmt::Arguments<'_>) {
    if !enabled() {
        return;
    }
    let Ok(state) = STATE.try_read() else { return };
    let Some(log) = &state.log else { return };
    let entry = format!(
        "{:>10.3}s [{scope}] {args}\n",
        log.started.elapsed().as_secs_f64()
    );
    if matches!(log.sender.try_send(entry), Err(TrySendError::Full(_))) {
        log.dropped.fetch_add(1, Relaxed);
    }
}
