use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use crate::i18n::Language;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    audio,
    capture::{self, DeviceModes, profile_mode_key},
    video::{Mode, Packing, Rate},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub video_device: String,
    pub video_mode: String,
    pub audio_input: Option<String>,
    pub audio_output: Option<String>,
    #[serde(default)]
    pub mix: audio::Mix,
    /// Extra audio delay to line sound up with a slower picture.
    #[serde(default)]
    pub audio_delay_ms: u32,
    #[serde(default)]
    pub filters: crate::filter::Filters,
    /// The CRT settings of profiles from before filters, read once.
    #[serde(default, rename = "crt", skip_serializing)]
    legacy_crt: Option<LegacyCrt>,
    #[serde(default)]
    pub picture: crate::picture::Picture,
    pub auto_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct LegacyCrt {
    #[serde(flatten)]
    crt: crate::crt::Crt,
    #[serde(default)]
    plain_screenshots: bool,
}

impl Profile {
    pub fn same_video(&self, other: &Self) -> bool {
        self.video_device == other.video_device && self.video_mode == other.video_mode
    }

    pub fn same_audio(&self, other: &Self) -> bool {
        self.audio_input == other.audio_input
            && self.audio_output == other.audio_output
            && self.audio_delay_ms == other.audio_delay_ms
    }

    pub fn path() -> Result<PathBuf> {
        let directory =
            PathBuf::from(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is unavailable")?);
        Ok(directory.join("PlayPort/profile.json"))
    }

    pub fn load(path: &Path) -> Result<Option<Self>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut profile: Self = serde_json::from_slice(&bytes)?;
        profile.mix.volume = profile.mix.volume.min(100);
        if let Some(legacy) = profile.legacy_crt.take()
            && profile.filters == crate::filter::Filters::default()
        {
            profile.filters =
                crate::filter::Filters::from_crt(legacy.crt, legacy.plain_screenshots);
        }
        Ok(Some(profile))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)
    }

    pub fn audio_options(&self) -> Result<Option<audio::Options>> {
        if self.audio_input.is_none() && self.audio_output.is_none() {
            return Ok(None);
        }
        Ok(Some(audio::Options {
            input: audio::Endpoint::parse(self.audio_input.as_deref().unwrap_or("default"))?,
            output: audio::Endpoint::parse(self.audio_output.as_deref().unwrap_or("default"))?,
            alternate: None,
            mix: self.mix,
            exercise: false,
            bypass: false,
            delay_ms: self.audio_delay_ms.min(audio::MAX_DELAY_MS),
        }))
    }
}

pub fn save_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    writeln!(file)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[derive(Debug)]
pub struct Catalog {
    pub video: Vec<DeviceModes>,
    pub audio: Option<AudioCatalog>,
    messages: Vec<String>,
}

#[derive(Debug)]
pub struct AudioCatalog {
    inputs: Vec<(String, String)>,
    outputs: Vec<(String, String)>,
    messages: Vec<String>,
}

impl Catalog {
    pub fn load_video(active: Option<&DeviceModes>) -> Self {
        let mut messages = Vec::new();
        let video = capture::catalog(active).unwrap_or_else(|error| {
            crate::diagnostics::event(
                "setup",
                format_args!("Video inputs are unavailable: {error:#}"),
            );
            messages.push(format!("Video inputs are unavailable · {error:#}"));
            Vec::new()
        });
        Self {
            video,
            audio: None,
            messages,
        }
    }
}

impl AudioCatalog {
    pub fn load() -> Self {
        let mut messages = Vec::new();
        let mut endpoints = |input| {
            let mut available = vec![("default".into(), "System default".into())];
            match audio::catalog(input) {
                Ok(devices) => available.extend(devices),
                Err(error) => {
                    let direction = if input { "input" } else { "output" };
                    crate::diagnostics::event(
                        "audio",
                        format_args!("Could not enumerate {direction} devices: {error:#}"),
                    );
                    messages.push(format!("Audio devices are unavailable · {error:#}"));
                }
            }
            available
        };
        let inputs = endpoints(true);
        let outputs = endpoints(false);
        Self {
            inputs,
            outputs,
            messages,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupPage {
    Video,
    Audio,
    Startup,
    Shortcuts,
    Signal,
    Settings,
}

impl SetupPage {
    /// The page's icon and its short name in the sidebar.
    fn entry(self, lang: Language) -> (crate::ui::Icon, &'static str) {
        use crate::ui::Icon;
        match self {
            Self::Video => (Icon::Video, lang.text("Video", "Vídeo")),
            Self::Audio => (Icon::Audio, lang.text("Audio", "Áudio")),
            Self::Startup => (Icon::Power, lang.text("Startup", "Iniciar")),
            Self::Shortcuts => (Icon::Keyboard, lang.text("Shortcuts", "Atalhos")),
            Self::Signal => (Icon::Signal, lang.text("Signal", "Sinal")),
            Self::Settings => (Icon::Gear, lang.text("Settings", "Ajustes")),
        }
    }

    /// The page's full name, in the header.
    fn title(self, lang: Language) -> &'static str {
        match self {
            Self::Startup => lang.text("Startup", "Inicialização"),
            Self::Settings => lang.text("Settings", "Configurações"),
            _ => self.entry(lang).1,
        }
    }
}

pub struct SessionInfo<'a> {
    pub source: Option<&'a str>,
    pub signal: crate::signal::State,
    pub recovering: bool,
    pub invalid_reason: Option<&'a str>,
    pub ten_bit_output: bool,
    pub audio_status: &'a str,
    pub profile_status: Option<&'a str>,
    pub alternate_audio: bool,
}

pub struct Setup {
    page: SetupPage,
    pub catalog: Option<Catalog>,
    pub start: Option<(Profile, bool)>,
    pub refresh: bool,
    pub cancel: bool,
    pub allow_cancel: bool,
    pub message: Option<String>,
    video_id: String,
    mode_key: String,
    input_id: String,
    output_id: String,
    use_audio: bool,
    mix: audio::Mix,
    audio_delay_ms: u32,
    filters: crate::filter::Filters,
    picture: crate::picture::Picture,
    auto_open: bool,
}

impl Setup {
    pub fn new(profile: Option<&Profile>, message: Option<String>) -> Self {
        Self {
            page: SetupPage::Video,
            catalog: None,
            start: None,
            refresh: false,
            cancel: false,
            allow_cancel: false,
            message,
            video_id: profile.map(|p| p.video_device.clone()).unwrap_or_default(),
            mode_key: profile.map(|p| p.video_mode.clone()).unwrap_or_default(),
            input_id: profile
                .and_then(|p| p.audio_input.clone())
                .unwrap_or_else(|| "default".into()),
            output_id: profile
                .and_then(|p| p.audio_output.clone())
                .unwrap_or_else(|| "default".into()),
            use_audio: profile.is_some_and(|p| p.audio_input.is_some() || p.audio_output.is_some()),
            mix: profile.map(|p| p.mix).unwrap_or_default(),
            audio_delay_ms: profile.map_or(0, |p| p.audio_delay_ms),
            filters: profile.map(|p| p.filters).unwrap_or_default(),
            picture: profile.map(|p| p.picture).unwrap_or_default(),
            auto_open: profile.is_none_or(|p| p.auto_open),
        }
    }

    pub fn restore(&mut self, catalog: Catalog, auto: bool) {
        if !auto
            && self.video_id.is_empty()
            && let [device] = catalog.video.as_slice()
        {
            self.video_id = device.id.clone();
            self.mode_key = device
                .modes
                .iter()
                .find(|m| m.color.hdr_transfer().is_none())
                .map(profile_mode_key)
                .unwrap_or_default();
        }
        self.catalog = Some(catalog);
        if auto {
            if let Some(selection) = self.selection() {
                self.start = Some(selection);
            } else {
                self.message =
                    Some("The saved input or mode is unavailable. Choose a configuration.".into());
            }
        }
    }

    fn selection(&self) -> Option<(Profile, bool)> {
        let device = self
            .catalog
            .as_ref()?
            .video
            .iter()
            .find(|device| device.id == self.video_id)?;
        let mode = device.modes.iter().find(|mode| {
            mode.color.hdr_transfer().is_none() && profile_mode_key(mode) == self.mode_key
        })?;
        Some((
            Profile {
                video_device: self.video_id.clone(),
                video_mode: self.mode_key.clone(),
                audio_input: self.use_audio.then(|| self.input_id.clone()),
                audio_output: self.use_audio.then(|| self.output_id.clone()),
                mix: self.mix,
                audio_delay_ms: self.audio_delay_ms,
                filters: self.filters,
                legacy_crt: None,
                picture: self.picture,
                auto_open: self.auto_open,
            },
            mode.packing == Packing::P010,
        ))
    }

    fn pages(&self) -> Vec<SetupPage> {
        let mut pages = vec![
            SetupPage::Video,
            SetupPage::Audio,
            SetupPage::Startup,
            SetupPage::Shortcuts,
        ];
        if self.allow_cancel {
            pages.push(SetupPage::Signal);
        }
        pages.push(SetupPage::Settings);
        pages
    }

    /// Whether the selection can open, and what the header says about it.
    fn status(&self, lang: Language) -> (&'static str, bool) {
        if self.selection().is_some() {
            let status = if self.allow_cancel {
                lang.text("Ready to apply", "Pronto para aplicar")
            } else {
                lang.text("Ready to open", "Pronto para abrir")
            };
            (status, true)
        } else if self.catalog.is_none() {
            (
                lang.text("Looking for devices…", "Buscando dispositivos…"),
                false,
            )
        } else {
            (
                lang.text(
                    "Choose an input and a mode",
                    "Escolha uma entrada e um modo",
                ),
                false,
            )
        }
    }

    /// Draws the home screen and returns whether the language should switch:
    /// the pages in a sidebar, the page title and the actions in a header,
    /// and the page's settings as rows of cards.
    pub fn draw(
        &mut self,
        root: &mut egui::Ui,
        session: &SessionInfo<'_>,
        mode: Option<&Mode>,
        lang: Language,
    ) -> bool {
        use crate::home;
        // Checked before the lists draw: Esc closes an open list without
        // leaving the home screen.
        let popup_open = egui::Popup::is_any_open(root.ctx());
        let screen = root.ctx().content_rect();
        let layout = home::layout(root, screen);

        let pages = self.pages();
        let entries: Vec<_> = pages
            .iter()
            .map(|page| {
                let (icon, label) = page.entry(lang);
                home::Page {
                    icon,
                    label,
                    active: *page == self.page,
                }
            })
            .collect();
        if let Some(index) = home::sidebar(
            root,
            layout.sidebar,
            &entries,
            concat!("v", env!("CARGO_PKG_VERSION")),
        ) {
            self.page = pages[index];
        }

        let (status, ready) = self.status(lang);
        let selection = self.selection();
        let header = home::header(
            root,
            layout.header,
            &home::Header {
                title: self.page.title(lang),
                status,
                ready,
                back: self
                    .allow_cancel
                    .then(|| lang.text("Back to preview", "Voltar à prévia")),
                primary: if self.allow_cancel {
                    lang.text("Apply changes", "Aplicar alterações")
                } else {
                    lang.text("Open preview", "Abrir prévia")
                },
                can_start: selection.is_some(),
            },
        );
        if header.back {
            self.cancel = true;
        }
        if header.start {
            self.start = selection;
        }

        let mut switch_language = false;
        home::body(root, layout.body, |ui| {
            if let Some(message) = &self.message {
                home::notice(ui, &lang.status(message), true);
            }
            match self.page {
                SetupPage::Video => self.draw_video(ui, lang),
                SetupPage::Audio => self.draw_audio(ui, lang),
                SetupPage::Startup => self.draw_startup(ui, lang),
                SetupPage::Shortcuts => home_shortcuts(ui, session.alternate_audio, lang),
                SetupPage::Signal => home_signal(ui, session, mode, lang),
                SetupPage::Settings => switch_language = home_settings(ui, lang),
            }
        });

        if self.allow_cancel
            && !popup_open
            && !root.ctx().text_edit_focused()
            && root.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.cancel = true;
        }
        switch_language
    }

    fn draw_video(&mut self, ui: &mut egui::Ui, lang: Language) {
        use crate::home;
        if let Some(catalog) = &self.catalog {
            for message in &catalog.messages {
                home::notice(ui, &lang.status(message), true);
            }
        }
        let device_label = lang.text("Capture device", "Dispositivo de captura");
        let refresh = home::card(
            ui,
            lang.text("Video input", "Entrada de vídeo"),
            Some((lang.text("Refresh", "Atualizar"), self.catalog.is_some())),
            |ui| {
                let Some(catalog) = &self.catalog else {
                    home::value(
                        ui,
                        device_label,
                        None,
                        lang.text("Looking for devices…", "Buscando dispositivos…"),
                        true,
                    );
                    return;
                };
                if catalog.video.is_empty() {
                    home::value(
                        ui,
                        device_label,
                        Some(lang.text(
                            "Connect a capture device. It shows up here as soon as Windows finds it.",
                            "Conecte um dispositivo de captura. Ele aparece aqui assim que o Windows o encontrar.",
                        )),
                        lang.text("No device found", "Nenhum dispositivo encontrado"),
                        true,
                    );
                    return;
                }
                let names: Vec<&str> = catalog
                    .video
                    .iter()
                    .map(|device| device.name.as_str())
                    .collect();
                let selected = catalog
                    .video
                    .iter()
                    .position(|device| device.id == self.video_id);
                let previous = self.video_id.clone();
                if let Some(index) = home::dropdown(
                    ui,
                    "device",
                    device_label,
                    None,
                    &names,
                    selected,
                    lang.text("Choose…", "Selecionar…"),
                    true,
                    lang.text("Filter options…", "Filtrar opções…"),
                    lang.text("No matching options", "Nenhuma opção encontrada"),
                ) {
                    self.video_id = catalog.video[index].id.clone();
                }
                let new_device = self.video_id != previous;
                if new_device {
                    self.mode_key.clear();
                }
                match catalog
                    .video
                    .iter()
                    .find(|device| device.id == self.video_id)
                {
                    Some(device) => {
                        choose_mode(ui, device, &mut self.mode_key, new_device, lang);
                    }
                    None => {
                        for label in [
                            lang.text("Resolution", "Resolução"),
                            lang.text("Frame rate", "Taxa de quadros"),
                            lang.text("Format", "Formato"),
                        ] {
                            home::value(ui, label, None, "—", true);
                        }
                    }
                }
            },
        );
        if refresh {
            self.refresh = true;
        }
    }

    fn draw_audio(&mut self, ui: &mut egui::Ui, lang: Language) {
        use crate::home;
        let on_off = [lang.text("Off", "Desligado"), lang.text("On", "Ligado")];
        let audio = self
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.audio.as_ref());
        if self.use_audio
            && let Some(audio) = audio
        {
            for message in &audio.messages {
                home::notice(ui, &lang.status(message), true);
            }
        }
        home::card(
            ui,
            lang.text("Audio monitoring", "Monitoramento de áudio"),
            None,
            |ui| {
                home::switch(
                    ui,
                    "monitor",
                    lang.text("Monitor audio", "Monitorar áudio"),
                    Some(lang.text(
                        "Plays the capture audio through an output.",
                        "Reproduz o áudio da captura em uma saída.",
                    )),
                    &mut self.use_audio,
                    on_off,
                    true,
                );
                let enabled = self.use_audio;
                for (salt, label, list, id) in [
                    (
                        "input",
                        lang.text("Audio input", "Entrada de áudio"),
                        audio.map(|audio| &audio.inputs),
                        &mut self.input_id,
                    ),
                    (
                        "output",
                        lang.text("Audio output", "Saída de áudio"),
                        audio.map(|audio| &audio.outputs),
                        &mut self.output_id,
                    ),
                ] {
                    let Some(list) = list else {
                        let waiting = if enabled {
                            lang.text("Looking for devices…", "Buscando dispositivos…")
                        } else {
                            on_off[0]
                        };
                        home::value(ui, label, None, waiting, true);
                        continue;
                    };
                    let labels: Vec<&str> = list
                        .iter()
                        .map(|(entry, name)| {
                            if entry == "default" {
                                lang.text("System default", "Padrão do sistema")
                            } else {
                                name.as_str()
                            }
                        })
                        .collect();
                    let selected = list.iter().position(|(entry, _)| entry == id);
                    if let Some(index) = home::dropdown(
                        ui,
                        salt,
                        label,
                        None,
                        &labels,
                        selected,
                        lang.text("Selection unavailable", "Seleção indisponível"),
                        enabled,
                        lang.text("Filter options…", "Filtrar opções…"),
                        lang.text("No matching options", "Nenhuma opção encontrada"),
                    ) {
                        *id = list[index].0.clone();
                    }
                }
            },
        );
        home::card(ui, lang.text("Level", "Nível"), None, |ui| {
            home::slider(
                ui,
                "volume",
                lang.text("Volume", "Volume"),
                &mut self.mix.volume,
                100,
                self.use_audio,
            );
            home::switch(
                ui,
                "mute",
                lang.text("Mute", "Mudo"),
                Some(lang.text(
                    "Keeps the audio session open · M",
                    "Mantém a sessão de áudio aberta · M",
                )),
                &mut self.mix.muted,
                on_off,
                self.use_audio,
            );
        });
    }

    fn draw_startup(&mut self, ui: &mut egui::Ui, lang: Language) {
        let on_off = [lang.text("Off", "Desligado"), lang.text("On", "Ligado")];
        crate::home::card(ui, lang.text("Startup", "Inicialização"), None, |ui| {
            crate::home::switch(
                ui,
                "auto open",
                lang.text(
                    "Reopen this preview at startup",
                    "Reabrir esta prévia ao iniciar",
                ),
                Some(lang.text(
                    "Uses the saved profile. Start with --setup to skip it.",
                    "Usa o perfil salvo. Inicie com --setup para pular.",
                )),
                &mut self.auto_open,
                on_off,
                true,
            );
        });
        crate::diagnostics::home(ui, lang, on_off);
    }
}

/// The Signal page of the home screen.
fn home_signal(ui: &mut egui::Ui, session: &SessionInfo<'_>, mode: Option<&Mode>, lang: Language) {
    use crate::home;
    let report = signal_report(session, mode, lang);
    if let Some(reason) = report.reason {
        home::notice(ui, reason, true);
    }
    if let Some(message) = &report.profile {
        home::notice(ui, message, true);
    }
    let status = lang.text("Status", "Estado");
    home::card(ui, lang.text("Input", "Entrada"), None, |ui| {
        home::value(ui, status, None, &report.status, false);
        for (label, value) in &report.rows {
            home::value(ui, label, None, value, false);
        }
    });
    if let Some(audio) = &report.audio {
        home::card(ui, lang.text("Audio", "Áudio"), None, |ui| {
            home::value(ui, status, None, audio, false);
        });
    }
}

/// The app's own settings: the theme and the interface language. Returns
/// whether the language should switch; the theme applies at once.
fn home_settings(ui: &mut egui::Ui, lang: Language) -> bool {
    use crate::{home, theme};
    let mut switch = false;
    home::card(ui, lang.text("Interface", "Interface"), None, |ui| {
        let themes = theme::Theme::ALL;
        let names = [
            lang.text("Vice (default)", "Vice (padrão)"),
            lang.text("Classic", "Clássico"),
        ];
        let current = themes.iter().position(|t| *t == theme::current());
        if let Some(index) = home::dropdown(
            ui,
            "theme",
            lang.text("Theme", "Tema"),
            Some(lang.text(
                "Colors and logo of the whole app. Classic is PlayPort's original green.",
                "Cores e logo de todo o app. Clássico é o verde original do PlayPort.",
            )),
            &names,
            current,
            "",
            true,
            "",
            "",
        ) {
            theme::set(themes[index]);
        }
        let current = usize::from(lang == Language::English);
        if let Some(index) = home::dropdown(
            ui,
            "language",
            lang.text("Language", "Idioma"),
            None,
            &["Português (Brasil)", "English"],
            Some(current),
            "",
            true,
            "",
            "",
        ) {
            switch = index != current;
        }
    });
    switch
}

/// The Shortcuts page of the home screen: one card per context.
fn home_shortcuts(ui: &mut egui::Ui, alternate_audio: bool, lang: Language) {
    for (group, keys) in shortcut_groups(alternate_audio, lang) {
        crate::home::card(ui, group, None, |ui| {
            for (key, label) in keys {
                crate::home::key(ui, label, key);
            }
        });
    }
}

/// What the Signal views show, shared by the home screen and the overlay.
pub(crate) struct SignalReport<'a> {
    pub status: std::borrow::Cow<'a, str>,
    pub healthy: bool,
    pub reason: Option<&'a str>,
    pub rows: Vec<(&'static str, String)>,
    pub audio: Option<std::borrow::Cow<'a, str>>,
    pub profile: Option<std::borrow::Cow<'a, str>>,
}

pub(crate) fn signal_report<'a>(
    session: &SessionInfo<'a>,
    mode: Option<&Mode>,
    lang: Language,
) -> SignalReport<'a> {
    let (status, healthy) = if session.recovering {
        (lang.text("Reconnecting…", "Reconectando…"), false)
    } else if session.signal == crate::signal::State::Live {
        (lang.text("Receiving video", "Recebendo vídeo"), true)
    } else {
        (session.signal.label(), false)
    };
    let mut rows = Vec::new();
    if let Some(source) = session.source {
        rows.push((lang.text("Source", "Fonte"), source.to_owned()));
    }
    if let Some(mode) = mode {
        rows.push((
            lang.text("Resolution", "Resolução"),
            format!("{} × {}", mode.width, mode.height),
        ));
        rows.push((
            lang.text("Frame rate", "Taxa de quadros"),
            rate_label(mode.rate, lang),
        ));
        rows.push((lang.text("Format", "Formato"), format_label(mode, lang)));
        if mode.packing == crate::video::Packing::P010 {
            rows.push((
                lang.text("Output", "Saída"),
                if session.ten_bit_output {
                    lang.text("10-bit sRGB", "sRGB de 10 bits")
                } else {
                    lang.text("8-bit SDR", "SDR de 8 bits")
                }
                .to_owned(),
            ));
        }
    }
    SignalReport {
        status: lang.status(status),
        healthy,
        reason: (session.signal == crate::signal::State::NoValidFrame)
            .then_some(session.invalid_reason)
            .flatten(),
        rows,
        audio: (!session.audio_status.is_empty()).then(|| lang.status(session.audio_status)),
        profile: session.profile_status.map(|message| lang.status(message)),
    }
}

/// The Signal view, shared by the home screen and the pause menu.
pub(crate) fn signal_details(
    ui: &mut egui::Ui,
    session: &SessionInfo<'_>,
    mode: Option<&Mode>,
    lang: Language,
) {
    use crate::overlay::{gap, note, row, section};
    let report = signal_report(session, mode, lang);
    section(ui, lang.text("Input", "Entrada"));
    row(ui, lang.text("Status", "Estado"), &report.status);
    if let Some(reason) = report.reason {
        note(ui, reason, crate::ui::WARN);
    }
    for (label, value) in &report.rows {
        row(ui, label, value);
    }
    if let Some(audio) = &report.audio {
        gap(ui);
        section(ui, lang.text("Audio", "Áudio"));
        row(ui, lang.text("Status", "Estado"), audio);
    }
    if let Some(message) = &report.profile {
        note(ui, message, crate::ui::WARN);
    }
}

/// Key and mouse bindings grouped by context, shared by both Shortcuts views.
pub(crate) fn shortcut_groups(
    alternate_audio: bool,
    lang: Language,
) -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    let menu = lang.text("Open or close the menu", "Abrir ou fechar o menu");
    let mut audio = vec![(
        "M",
        lang.text("Mute or unmute", "Ativar ou desativar o mudo"),
    )];
    if alternate_audio {
        audio.push((
            "O",
            lang.text("Switch audio output", "Trocar saída de áudio"),
        ));
    }
    vec![
        (
            lang.text("Preview", "Prévia"),
            vec![
                ("Esc", menu),
                (lang.text("Right click", "Clique direito"), menu),
                (
                    lang.text("Double click", "Clique duplo"),
                    lang.text("Toggle fullscreen", "Alternar tela cheia"),
                ),
                (
                    "F12",
                    lang.text("Save a screenshot", "Salvar um print da tela"),
                ),
            ],
        ),
        (
            lang.text(
                "Audio · with monitoring on",
                "Áudio · com monitoramento ligado",
            ),
            audio,
        ),
    ]
}

/// The Shortcuts view, shared by the home screen and the pause menu.
pub(crate) fn shortcuts(ui: &mut egui::Ui, alternate_audio: bool, lang: Language) {
    use crate::overlay::{gap, key_row, section};
    for (index, (group, keys)) in shortcut_groups(alternate_audio, lang)
        .into_iter()
        .enumerate()
    {
        if index > 0 {
            gap(ui);
        }
        section(ui, group);
        for (key, label) in keys {
            key_row(ui, key, label);
        }
    }
}

/// The resolution, frame rate and format rows for `device`. Each choice
/// keeps as much of the previous mode as the new one allows.
fn choose_mode(
    ui: &mut egui::Ui,
    device: &DeviceModes,
    key: &mut String,
    new_device: bool,
    lang: Language,
) {
    use crate::home;
    let resolution = lang.text("Resolution", "Resolução");
    let rate_name = lang.text("Frame rate", "Taxa de quadros");
    let format_name = lang.text("Format", "Formato");
    let format_info = Some(lang.text(
        "Pixel format and color details. Most inputs offer one per mode.",
        "Formato de pixel e detalhes de cor. A maioria das entradas oferece um por modo.",
    ));
    let choose = lang.text("Choose…", "Selecionar…");
    let filter = lang.text("Filter options…", "Filtrar opções…");
    let no_match = lang.text("No matching options", "Nenhuma opção encontrada");
    let modes: Vec<_> = device
        .modes
        .iter()
        .filter(|mode| mode.color.hdr_transfer().is_none())
        .collect();
    if modes.is_empty() {
        home::value(
            ui,
            resolution,
            None,
            lang.text("No SDR mode available", "Nenhum modo SDR disponível"),
            true,
        );
        return;
    }
    let mut current = modes
        .iter()
        .copied()
        .find(|mode| profile_mode_key(mode) == *key);
    if new_device {
        current = Some(modes[0]);
    }

    let mut sizes: Vec<_> = modes.iter().map(|m| (m.width, m.height)).collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    sizes.dedup();
    let labels: Vec<_> = sizes
        .iter()
        .map(|size| format!("{} × {}", size.0, size.1))
        .collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let index = current.and_then(|mode| sizes.iter().position(|s| *s == (mode.width, mode.height)));
    if let Some(index) = home::dropdown(
        ui,
        "resolution",
        resolution,
        None,
        &labels,
        index,
        choose,
        true,
        filter,
        no_match,
    ) {
        let size = sizes[index];
        current = preferred_variant(
            modes
                .iter()
                .copied()
                .filter(|m| (m.width, m.height) == size),
            current,
        );
    }
    let Some(mode) = current else {
        home::value(ui, rate_name, None, "—", true);
        home::value(ui, format_name, format_info, "—", true);
        return;
    };

    let matching = modes
        .iter()
        .copied()
        .filter(|m| (m.width, m.height) == (mode.width, mode.height));
    let mut rates: Vec<_> = matching.clone().map(|m| m.rate).collect();
    rates.sort_by(|a, b| {
        (u64::from(b.numerator) * u64::from(a.denominator))
            .cmp(&(u64::from(a.numerator) * u64::from(b.denominator)))
    });
    rates.dedup();
    let labels: Vec<_> = rates.iter().map(|rate| rate_label(*rate, lang)).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let index = rates.iter().position(|rate| *rate == mode.rate);
    if let Some(index) = home::dropdown(
        ui, "rate", rate_name, None, &labels, index, choose, true, filter, no_match,
    ) {
        current = preferred_variant(matching.filter(|m| m.rate == rates[index]), current);
    }
    let Some(mode) = current else { return };

    let variants: Vec<_> = modes
        .iter()
        .copied()
        .filter(|m| (m.width, m.height, m.rate) == (mode.width, mode.height, mode.rate))
        .collect();
    let labels: Vec<_> = variants.iter().map(|m| format_label(m, lang)).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let index = variants.iter().position(|m| std::ptr::eq(*m, mode));
    if let Some(index) = home::dropdown(
        ui,
        "variant",
        format_name,
        format_info,
        &labels,
        index,
        choose,
        true,
        filter,
        no_match,
    ) {
        current = Some(variants[index]);
    }
    *key = profile_mode_key(current.unwrap());
}

fn preferred_variant<'a>(
    modes: impl Iterator<Item = &'a Mode>,
    previous: Option<&Mode>,
) -> Option<&'a Mode> {
    modes
        .enumerate()
        .max_by_key(|(i, m)| {
            (
                previous.is_some_and(|p| p.rate == m.rate),
                previous.is_some_and(|p| p.packing == m.packing),
                previous.is_some_and(|p| p.color == m.color && p.pixel_aspect == m.pixel_aspect),
                std::cmp::Reverse(*i),
            )
        })
        .map(|(_, m)| m)
}

pub fn rate_label(rate: Rate, lang: Language) -> String {
    if rate.denominator == 1 {
        format!("{} fps", rate.numerator)
    } else {
        let decimal = format!(
            "{:.3}",
            f64::from(rate.numerator) / f64::from(rate.denominator)
        );
        let decimal = match lang {
            Language::English => decimal,
            Language::Portuguese => decimal.replace('.', ","),
        };
        format!("{decimal} fps ({}/{})", rate.numerator, rate.denominator)
    }
}

/// A compact rate for summaries, such as "59.94 fps".
pub fn short_rate(rate: Rate, lang: Language) -> String {
    let fps = f64::from(rate.numerator) / f64::from(rate.denominator.max(1));
    let mut value = format!("{fps:.2}");
    while value.ends_with('0') {
        value.pop();
    }
    if value.ends_with('.') {
        value.pop();
    }
    if lang == Language::Portuguese {
        value = value.replace('.', ",");
    }
    format!("{value} fps")
}

pub fn format_label(mode: &Mode, lang: Language) -> String {
    let mut parts = vec![
        format!(
            "{} · {}{}",
            mode.packing,
            if mode.packing == Packing::P010 { 10 } else { 8 },
            lang.text("-bit", " bits")
        ),
        match (lang, mode.color.range) {
            (Language::English, range) => format!("{range:?} range"),
            (_, crate::video::Range::Full) => "Faixa completa".into(),
            (_, crate::video::Range::Limited) => "Faixa limitada".into(),
            (_, crate::video::Range::Unknown) => "Faixa desconhecida".into(),
        },
        match (lang, mode.color.matrix) {
            (Language::English, matrix) => format!("{matrix:?} matrix"),
            (_, crate::video::Matrix::Unknown) => "Matriz desconhecida".into(),
            (_, crate::video::Matrix::Other) => "Outra matriz".into(),
            (_, matrix) => format!("Matriz {matrix:?}"),
        },
    ];
    parts.extend(
        [
            &mode.color.primaries,
            &mode.color.transfer,
            &mode.color.chroma_location,
        ]
        .into_iter()
        .filter_map(|v| v.clone()),
    );
    if let Some((w, h)) = mode.pixel_aspect {
        parts.push(format!("{w}:{h} pixels"));
    }
    if mode.color.unsupported_transfer {
        parts.push(
            lang.text("Unknown transfer", "Transferência desconhecida")
                .into(),
        );
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::{Color, Mode, Rate};

    #[test]
    fn can_replace_the_selected_capture_device() -> Result<()> {
        let mode = Mode {
            width: 1280,
            height: 720,
            packing: Packing::Nv12,
            rate: Rate::new(60, 1)?,
            color: Color::default(),
            pixel_aspect: None,
        };
        let camera = |name: &str| DeviceModes {
            id: name.into(),
            name: name.into(),
            modes: vec![mode.clone()],
        };
        let catalog = |video| Catalog {
            video,
            audio: None,
            messages: vec![],
        };
        let mut setup = Setup::new(None, None);
        setup.restore(catalog(vec![camera("Camera A")]), false);
        let profile = setup.selection().unwrap().0;
        let mut setup = Setup::new(Some(&profile), None);
        setup.allow_cancel = true;
        setup.restore(catalog(vec![camera("Camera A")]), false);

        let session = SessionInfo {
            source: Some("Camera A"),
            signal: Default::default(),
            recovering: false,
            invalid_reason: None,
            ten_bit_output: false,
            audio_status: "",
            profile_status: None,
            alternate_audio: false,
        };
        let ctx = egui::Context::default();
        crate::ui::configure(&ctx);
        let lang = Language::Portuguese;
        let frame = |setup: &mut Setup, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 690.),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |root| {
                setup.draw(root, &session, Some(&mode), lang);
            });
            out.textures_delta.clear();
            out.shapes
        };
        let click_at = |setup: &mut Setup, label: &str, offset: f32| {
            frame(setup, vec![]);
            let shapes = frame(setup, vec![]);
            let pos = shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"))
                + egui::vec2(offset, 0.0);
            frame(setup, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(
                    setup,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    }],
                );
            }
        };

        let click = |setup: &mut Setup, label: &str| click_at(setup, label, 0.0);
        let mut second = camera("Camera B");
        second.modes[0].rate = Rate::new(30, 1)?;
        let second_mode = profile_mode_key(&second.modes[0]);
        setup.restore(catalog(vec![camera("Camera A"), second]), false);
        // A click in the value cell, beyond the device name, opens the list.
        click_at(&mut setup, "Camera A", 140.0);
        click(&mut setup, "Camera B");
        click(&mut setup, "Aplicar alterações");
        assert_eq!(
            setup.start.unwrap().0,
            Profile {
                audio_delay_ms: 0,
                video_device: "Camera B".into(),
                video_mode: second_mode,
                ..profile
            }
        );
        Ok(())
    }

    #[test]
    fn a_resolution_is_picked_from_its_list() -> Result<()> {
        let mode = |width, height| Mode {
            width,
            height,
            packing: Packing::Nv12,
            rate: Rate::new(60, 1).unwrap(),
            color: Color::default(),
            pixel_aspect: None,
        };
        let catalog = Catalog {
            video: vec![DeviceModes {
                id: "capture".into(),
                name: "Capture".into(),
                modes: vec![mode(1920, 1080), mode(1280, 720)],
            }],
            audio: None,
            messages: vec![],
        };
        let mut setup = Setup::new(None, None);
        setup.restore(catalog, false);
        let session = SessionInfo {
            source: None,
            signal: Default::default(),
            recovering: false,
            invalid_reason: None,
            ten_bit_output: false,
            audio_status: "",
            profile_status: None,
            alternate_audio: false,
        };
        let ctx = egui::Context::default();
        crate::ui::configure(&ctx);
        let frame = |setup: &mut Setup, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 690.),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |root| {
                setup.draw(root, &session, None, Language::English);
            });
            out.textures_delta.clear();
            out.shapes
        };
        let click = |setup: &mut Setup, label: &str, last: bool| {
            frame(setup, vec![]);
            let shapes = frame(setup, vec![]);
            let pos = shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .reduce(|first, other| if last { other } else { first })
                .unwrap_or_else(|| panic!("missing {label}"));
            frame(setup, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(
                    setup,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    }],
                );
            }
        };
        let key = |setup: &Setup| setup.selection().map(|(profile, _)| profile.video_mode);
        assert_eq!(key(&setup), Some(profile_mode_key(&mode(1920, 1080))));
        // The field shows the current size; the list repeats it, then the other.
        click(&mut setup, "1920 × 1080", false);
        click(&mut setup, "1280 × 720", true);
        assert_eq!(key(&setup), Some(profile_mode_key(&mode(1280, 720))));
        assert!(!egui::Popup::is_any_open(&ctx));
        Ok(())
    }

    #[test]
    fn profile_round_trips_and_can_be_replaced() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("settings/profile.json");
        assert_eq!(Profile::load(&path)?, None);
        let mut profile = Profile {
            audio_delay_ms: 0,
            video_device: "device α".into(),
            video_mode: "mode 1280 × 720".into(),
            audio_input: None,
            audio_output: Some("default".into()),
            mix: audio::Mix {
                volume: 42,
                muted: true,
            },
            filters: crate::filter::Filters {
                kind: crate::filter::Kind::Crt,
                crt: crate::crt::Crt {
                    preset: crate::crt::Preset::Tube,
                    lines: crate::crt::Lines::L240,
                    signal: crate::crt::Signal::Composite,
                    scan: true,
                    ..crate::crt::Crt::default()
                },
                ..crate::filter::Filters::default()
            },
            legacy_crt: None,
            picture: crate::picture::Picture {
                aspect: crate::picture::Aspect::R8x7,
                ..crate::picture::Picture::default()
            },
            auto_open: true,
        };
        profile.save(&path)?;
        assert_eq!(Profile::load(&path)?, Some(profile.clone()));
        profile.auto_open = false;
        profile.save(&path)?;
        assert_eq!(Profile::load(&path)?, Some(profile));
        Ok(())
    }

    #[test]
    fn crt_settings_from_before_filters_become_the_crt_filter() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("profile.json");
        fs::write(
            &path,
            r#"{"video_device":"camera","video_mode":"mode","audio_input":null,"audio_output":null,"crt":{"preset":"tube","lines":"240","signal":"rgb","scan":false,"plain_screenshots":true},"auto_open":true}"#,
        )?;
        let profile = Profile::load(&path)?.context("missing test profile")?;
        assert_eq!(profile.filters.kind, crate::filter::Kind::Crt);
        assert_eq!(profile.filters.crt.preset, crate::crt::Preset::Tube);
        assert_eq!(profile.filters.crt.lines, crate::crt::Lines::L240);
        assert!(profile.filters.plain_screenshots);
        // Saved again, only the filters remain.
        profile.save(&path)?;
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert!(saved.get("crt").is_none() && saved.get("filters").is_some());
        assert_eq!(Profile::load(&path)?, Some(profile));
        Ok(())
    }

    #[test]
    fn legacy_profiles_open_with_default_mix() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("profile.json");
        fs::write(
            &path,
            r#"{"video_device":"camera","video_mode":"mode","audio_input":"default","audio_output":"default","auto_open":true}"#,
        )?;
        let profile = Profile::load(&path)?.context("missing test profile")?;
        assert_eq!(profile.mix, audio::Mix::default());
        assert_eq!(
            profile
                .audio_options()?
                .context("missing audio options")?
                .mix,
            audio::Mix::default()
        );
        Ok(())
    }

    #[test]
    fn profile_changes_identify_independent_media_routes() {
        let original = Profile {
            audio_delay_ms: 0,
            video_device: "camera".into(),
            video_mode: "720p30".into(),
            audio_input: Some("input".into()),
            audio_output: Some("output".into()),
            mix: audio::Mix::default(),
            filters: crate::filter::Filters::default(),
            legacy_crt: None,
            picture: crate::picture::Picture::default(),
            auto_open: true,
        };
        let mut next = original.clone();
        next.mix.muted = true;
        assert!(original.same_video(&next) && original.same_audio(&next));
        next.video_mode = "480p30".into();
        assert!(!original.same_video(&next) && original.same_audio(&next));
        next.video_mode = original.video_mode.clone();
        next.audio_output = Some("another output".into());
        assert!(original.same_video(&next) && !original.same_audio(&next));
        next.audio_input = None;
        next.audio_output = None;
        assert!(!original.same_audio(&next));
    }

    #[test]
    fn changing_resolution_preserves_exact_rate_and_format_when_available() -> Result<()> {
        let base = Mode {
            width: 1280,
            height: 720,
            packing: Packing::Nv12,
            rate: Rate::new(60000, 1001)?,
            color: Color::default(),
            pixel_aspect: None,
        };
        let exact = Mode {
            width: 1920,
            height: 1080,
            ..base.clone()
        };
        let rounded = Mode {
            rate: Rate::new(60, 1)?,
            ..exact.clone()
        };
        let other_format = Mode {
            packing: Packing::Yuy2,
            ..exact.clone()
        };
        let picked =
            preferred_variant([&rounded, &other_format, &exact].into_iter(), Some(&base)).unwrap();
        assert_eq!(profile_mode_key(picked), profile_mode_key(&exact));
        Ok(())
    }

    #[test]
    fn restoration_uses_device_id_and_exact_mode() -> Result<()> {
        let mode = Mode {
            width: 1280,
            height: 720,
            packing: Packing::Nv12,
            rate: Rate::new(60, 1)?,
            color: Color::default(),
            pixel_aspect: None,
        };
        let profile = Profile {
            audio_delay_ms: 0,
            video_device: "original".into(),
            video_mode: profile_mode_key(&mode),
            audio_input: None,
            audio_output: None,
            mix: audio::Mix::default(),
            filters: crate::filter::Filters::default(),
            legacy_crt: None,
            picture: crate::picture::Picture::default(),
            auto_open: true,
        };
        let catalog = || Catalog {
            video: vec![
                DeviceModes {
                    id: "other".into(),
                    name: "Camera".into(),
                    modes: vec![mode.clone()],
                },
                DeviceModes {
                    id: "original".into(),
                    name: "Camera".into(),
                    modes: vec![mode.clone()],
                },
            ],
            audio: None,
            messages: vec![],
        };
        let mut restored = Setup::new(Some(&profile), None);
        restored.restore(catalog(), true);
        assert_eq!(restored.start, Some((profile.clone(), false)));

        let mut unavailable = catalog();
        unavailable.video[1].modes[0].rate = Rate::new(60_000, 1001)?;
        let mut restored = Setup::new(Some(&profile), None);
        restored.restore(unavailable, true);
        assert!(restored.start.is_none());
        assert!(restored.message.is_some());
        Ok(())
    }
}
