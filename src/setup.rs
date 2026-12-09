use std::{
    env, fs,
    io::Write,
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

/// One console's configuration. Profiles from before the library have none
/// of the fields with defaults and still load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Tells the profiles of a library apart; the library assigns it.
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub icon: crate::profiles::ProfileIcon,
    #[serde(default)]
    pub favorite: bool,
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
    pub(crate) legacy_crt: Option<LegacyCrt>,
    #[serde(default)]
    pub picture: crate::picture::Picture,
    /// How the picture fills the window.
    #[serde(default)]
    pub scaling: crate::present::Scaling,
    /// Opens the preview in fullscreen.
    #[serde(default)]
    pub fullscreen: bool,
    /// The display the preview opens on; the current one when unset or
    /// not connected.
    #[serde(default)]
    pub monitor: Option<crate::profiles::MonitorRef>,
    pub auto_open: bool,
    /// Opens from the home screen as soon as its capture device connects.
    #[serde(default)]
    pub open_on_connect: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            icon: Default::default(),
            favorite: false,
            video_device: String::new(),
            video_mode: String::new(),
            audio_input: None,
            audio_output: None,
            mix: Default::default(),
            audio_delay_ms: 0,
            filters: Default::default(),
            legacy_crt: None,
            picture: Default::default(),
            scaling: Default::default(),
            fullscreen: false,
            monitor: None,
            auto_open: true,
            open_on_connect: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct LegacyCrt {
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

    /// Brings settings read from a file into range and into today's form.
    pub fn normalize(&mut self) {
        self.mix.volume = self.mix.volume.min(100);
        if let Some(legacy) = self.legacy_crt.take()
            && self.filters == crate::filter::Filters::default()
        {
            self.filters = crate::filter::Filters::from_crt(legacy.crt, legacy.plain_screenshots);
        }
    }

    /// The name to show: the profile's own, or a placeholder.
    pub fn display_name(&self, lang: Language) -> &str {
        if self.name.trim().is_empty() {
            lang.text("Unnamed profile", "Perfil sem nome")
        } else {
            &self.name
        }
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
            fallback_output: true,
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

impl Catalog {
    pub fn device(&self, id: &str) -> Option<&DeviceModes> {
        self.video.iter().find(|device| device.id == id)
    }
}

impl AudioCatalog {
    /// The name of output `id`, if it is connected.
    pub fn output_name(&self, id: &str) -> Option<&str> {
        self.outputs
            .iter()
            .find(|(entry, _)| entry == id)
            .map(|(_, name)| name.as_str())
    }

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
    Profiles,
    Video,
    Audio,
    Startup,
    Recording,
    Gallery,
    Shortcuts,
    Signal,
    Settings,
}

impl SetupPage {
    /// The page's icon and its short name in the sidebar.
    fn entry(self, lang: Language) -> (crate::ui::Icon, &'static str) {
        use crate::ui::Icon;
        match self {
            Self::Profiles => (Icon::Gamepad, lang.text("Profiles", "Perfis")),
            Self::Video => (Icon::Video, lang.text("Video", "Vídeo")),
            Self::Audio => (Icon::Audio, lang.text("Audio", "Áudio")),
            Self::Startup => (Icon::Power, lang.text("Startup", "Iniciar")),
            Self::Recording => (Icon::Record, lang.text("Recording", "Gravação")),
            Self::Gallery => (Icon::Images, lang.text("Gallery", "Galeria")),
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

    /// Whether the page edits the selected profile, so its title names it.
    fn edits_profile(self) -> bool {
        matches!(self, Self::Video | Self::Audio | Self::Startup)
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
    /// The capture devices of the last scan, to tell one that connects.
    known_devices: Option<Vec<String>>,
    pub start: Option<(Profile, bool)>,
    pub refresh: bool,
    pub cancel: bool,
    pub allow_cancel: bool,
    pub message: Option<String>,
    /// The profile library while the home screen shows; edits save at once.
    pub store: crate::profiles::Store,
    /// The profile the pages edit.
    editing: u64,
    /// The running preview's profile.
    pub running: Option<u64>,
    /// The connected displays, for a profile's preferred monitor.
    pub monitors: Vec<crate::profiles::Monitor>,
    /// An import or export waiting for its file.
    pub file_request: Option<crate::profiles::FileRequest>,
    pub profiles: crate::profiles::PageState,
    /// The audio devices kept while monitoring is off, so turning it on
    /// again restores them.
    kept_audio: (String, String),
    /// The Recording page, filled in by the app before each frame.
    pub recording: crate::record::page::Page,
    pub gallery: crate::gallery::Gallery,
    /// Whether the window is fullscreen, set by the app before each frame.
    pub window_fullscreen: bool,
    /// Set when a page asks the window to enter or leave fullscreen.
    pub toggle_fullscreen: bool,
}

impl Setup {
    pub fn new(mut store: crate::profiles::Store, message: Option<String>) -> Self {
        let first = store.ensure_one();
        let editing = store.startup().map_or(first, |profile| profile.id);
        let page = if store.profiles.len() > 1 {
            SetupPage::Profiles
        } else {
            SetupPage::Video
        };
        let mut setup = Self {
            page,
            catalog: None,
            known_devices: None,
            start: None,
            refresh: false,
            cancel: false,
            allow_cancel: false,
            message,
            store,
            editing,
            running: None,
            monitors: Vec::new(),
            file_request: None,
            profiles: Default::default(),
            kept_audio: Default::default(),
            recording: Default::default(),
            gallery: Default::default(),
            window_fullscreen: false,
            toggle_fullscreen: false,
        };
        setup.focus(editing);
        setup
    }

    /// Makes profile `id` the one the pages edit.
    pub fn focus(&mut self, id: u64) {
        let Some(profile) = self.store.get(id) else {
            return;
        };
        self.editing = id;
        self.kept_audio = (
            profile
                .audio_input
                .clone()
                .unwrap_or_else(|| "default".into()),
            profile
                .audio_output
                .clone()
                .unwrap_or_else(|| "default".into()),
        );
    }

    /// The profile the pages edit.
    pub fn profile(&self) -> &Profile {
        self.store
            .get(self.editing)
            .or_else(|| self.store.profiles.first())
            .expect("the home screen keeps a profile")
    }

    fn profile_mut(&mut self) -> &mut Profile {
        editing(&mut self.store, self.editing)
    }

    pub fn restore(&mut self, catalog: Catalog, auto: bool) {
        let profile = self.profile_mut();
        if !auto
            && profile.video_device.is_empty()
            && let [device] = catalog.video.as_slice()
        {
            profile.video_device = device.id.clone();
            profile.video_mode = device
                .modes
                .iter()
                .find(|m| m.color.hdr_transfer().is_none())
                .map(profile_mode_key)
                .unwrap_or_default();
        }
        let present: Vec<String> = catalog
            .video
            .iter()
            .map(|device| device.id.clone())
            .collect();
        let connected: Vec<String> = match &self.known_devices {
            Some(known) => present
                .iter()
                .filter(|id| !known.contains(id))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        self.known_devices = Some(present);
        self.catalog = Some(catalog);
        // A device that connected while the home screen shows opens its
        // profile, when one asks for it.
        if !auto
            && self.start.is_none()
            && let Some(id) = profile_for_connected(&self.store.profiles, &connected)
        {
            self.launch(id);
            return;
        }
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
        playable(self.catalog.as_ref()?, self.profile()).map(|p010| (self.profile().clone(), p010))
    }

    /// Opens the preview of profile `id`, or shows what it lacks.
    fn launch(&mut self, id: u64) {
        self.focus(id);
        match self.selection() {
            Some(selection) => self.start = Some(selection),
            None => {
                self.message =
                    Some("The saved input or mode is unavailable. Choose a configuration.".into());
                self.page = SetupPage::Video;
            }
        }
    }

    fn pages(&self) -> Vec<SetupPage> {
        let mut pages = vec![
            SetupPage::Profiles,
            SetupPage::Video,
            SetupPage::Audio,
            SetupPage::Startup,
            SetupPage::Recording,
            SetupPage::Gallery,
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
        if self.page == SetupPage::Gallery && self.gallery.fills_window() {
            // The gallery's viewer covers the whole window.
            let mut cx = self.gallery_context(lang);
            self.gallery.draw_viewer(root, screen, &mut cx);
            self.toggle_fullscreen |= cx.toggle_window;
            return false;
        }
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
            if self.page == SetupPage::Gallery {
                let mut cx = self.gallery_context(lang);
                self.gallery.leave(&mut cx);
                self.toggle_fullscreen |= cx.toggle_window;
            }
            self.page = pages[index];
        }

        let (status, ready) = self.status(lang);
        let selection = self.selection();
        let title = if self.page.edits_profile() {
            format!(
                "{} · {}",
                self.page.title(lang),
                self.profile().display_name(lang)
            )
        } else {
            self.page.title(lang).to_owned()
        };
        let header = home::header(
            root,
            layout.header,
            &home::Header {
                title: &title,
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

        crate::update::poll(root.ctx());
        let mut switch_language = false;
        if self.page == SetupPage::Gallery && self.gallery.viewing() {
            let mut cx = self.gallery_context(lang);
            self.gallery.draw_viewer(root, layout.body, &mut cx);
            self.toggle_fullscreen |= cx.toggle_window;
            return false;
        }
        let mut gallery_cx = (self.page == SetupPage::Gallery).then(|| self.gallery_context(lang));
        home::body(root, layout.body, |ui| {
            if let Some(message) = &self.message {
                home::notice(ui, &lang.status(message), true);
            }
            if self.page != SetupPage::Settings
                && let Some(ready) = crate::update::ready_notice(lang)
            {
                home::notice(ui, &ready, false);
            }
            match self.page {
                SetupPage::Profiles => self.draw_profiles(ui, lang),
                SetupPage::Video => self.draw_video(ui, lang),
                SetupPage::Audio => self.draw_audio(ui, lang),
                SetupPage::Startup => self.draw_startup(ui, lang),
                SetupPage::Recording => {
                    let inputs = self
                        .catalog
                        .as_ref()
                        .and_then(|catalog| catalog.audio.as_ref())
                        .map(|audio| audio.inputs.as_slice());
                    crate::record::page::draw(ui, &mut self.recording, inputs, lang);
                }
                SetupPage::Gallery => {
                    if let Some(cx) = &mut gallery_cx {
                        self.gallery.draw_grid(ui, cx);
                        self.toggle_fullscreen |= cx.toggle_window;
                    }
                }
                SetupPage::Shortcuts => home_shortcuts(ui, lang),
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

    /// What the gallery needs: the Recording page's folders, the selected
    /// profile's audio output and the window's fullscreen state.
    fn gallery_context(&self, lang: Language) -> crate::gallery::Context {
        let output = self
            .profile()
            .audio_output
            .as_deref()
            .and_then(|output| crate::audio::Endpoint::parse(output).ok())
            .unwrap_or_default();
        let settings = &self.recording.settings;
        crate::gallery::Context {
            folders: crate::record::Folder::ALL.map(|kind| settings.chosen(kind).clone()),
            output,
            lang,
            window_fullscreen: self.window_fullscreen,
            toggle_window: false,
        }
    }

    fn draw_video(&mut self, ui: &mut egui::Ui, lang: Language) {
        use crate::home;
        if let Some(catalog) = &self.catalog {
            for message in &catalog.messages {
                home::notice(ui, &lang.status(message), true);
            }
        }
        let device_label = lang.text("Capture device", "Dispositivo de captura");
        let catalog = self.catalog.as_ref();
        let profile = editing(&mut self.store, self.editing);
        let refresh = home::card(
            ui,
            lang.text("Video input", "Entrada de vídeo"),
            Some((lang.text("Refresh", "Atualizar"), catalog.is_some())),
            |ui| {
                let Some(catalog) = catalog else {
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
                    .position(|device| device.id == profile.video_device);
                let previous = profile.video_device.clone();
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
                    profile.video_device = catalog.video[index].id.clone();
                }
                let new_device = profile.video_device != previous;
                if new_device {
                    profile.video_mode.clear();
                }
                match catalog.device(&profile.video_device) {
                    Some(device) => {
                        choose_mode(ui, device, &mut profile.video_mode, new_device, lang);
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
        let kept = &mut self.kept_audio;
        let profile = editing(&mut self.store, self.editing);
        let mut use_audio = profile.audio_input.is_some() || profile.audio_output.is_some();
        if use_audio && let Some(audio) = audio {
            for message in &audio.messages {
                home::notice(ui, &lang.status(message), true);
            }
        }
        home::card(
            ui,
            lang.text("Audio monitoring", "Monitoramento de áudio"),
            None,
            |ui| {
                if home::switch(
                    ui,
                    "monitor",
                    lang.text("Monitor audio", "Monitorar áudio"),
                    Some(lang.text(
                        "Plays the capture audio through an output.",
                        "Reproduz o áudio da captura em uma saída.",
                    )),
                    &mut use_audio,
                    on_off,
                    true,
                ) {
                    if use_audio {
                        profile.audio_input = Some(kept.0.clone());
                        profile.audio_output = Some(kept.1.clone());
                    } else {
                        if let Some(input) = profile.audio_input.take() {
                            kept.0 = input;
                        }
                        if let Some(output) = profile.audio_output.take() {
                            kept.1 = output;
                        }
                    }
                }
                let enabled = use_audio;
                for (salt, label, list, slot, keep) in [
                    (
                        "input",
                        lang.text("Audio input", "Entrada de áudio"),
                        audio.map(|audio| &audio.inputs),
                        &mut profile.audio_input,
                        &kept.0,
                    ),
                    (
                        "output",
                        lang.text("Audio output", "Saída de áudio"),
                        audio.map(|audio| &audio.outputs),
                        &mut profile.audio_output,
                        &kept.1,
                    ),
                ] {
                    let id = slot.clone().unwrap_or_else(|| keep.clone());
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
                    let selected = list.iter().position(|(entry, _)| *entry == id);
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
                        *slot = Some(list[index].0.clone());
                    }
                }
            },
        );
        home::card(ui, lang.text("Level", "Nível"), None, |ui| {
            home::slider(
                ui,
                "volume",
                lang.text("Volume", "Volume"),
                &mut profile.mix.volume,
                100,
                use_audio,
            );
            home::switch(
                ui,
                "mute",
                lang.text("Mute", "Mudo"),
                Some(&match crate::keys::shortcut(crate::keys::Action::Mute) {
                    Some(key) => format!(
                        "{} · {key}",
                        lang.text(
                            "Keeps the audio session open",
                            "Mantém a sessão de áudio aberta"
                        )
                    ),
                    None => lang
                        .text(
                            "Keeps the audio session open",
                            "Mantém a sessão de áudio aberta",
                        )
                        .to_owned(),
                }),
                &mut profile.mix.muted,
                on_off,
                use_audio,
            );
        });
    }

    fn draw_startup(&mut self, ui: &mut egui::Ui, lang: Language) {
        let on_off = [lang.text("Off", "Desligado"), lang.text("On", "Ligado")];
        let profile = self.profile_mut();
        crate::home::card(ui, lang.text("Startup", "Inicialização"), None, |ui| {
            crate::home::switch(
                ui,
                "auto open",
                lang.text(
                    "Reopen this profile at startup",
                    "Reabrir este perfil ao iniciar",
                ),
                Some(lang.text(
                    "When it was the last profile played. Start with --setup to skip it.",
                    "Quando foi o último perfil usado. Inicie com --setup para pular.",
                )),
                &mut profile.auto_open,
                on_off,
                true,
            );
            crate::home::switch(
                ui,
                "open on connect",
                lang.text(
                    "Open when its input connects",
                    "Abrir quando a entrada conectar",
                ),
                Some(lang.text(
                    "While the home screen shows, plugging in or turning on this capture device opens this profile.",
                    "Com a tela inicial aberta, conectar ou ligar este dispositivo de captura abre este perfil.",
                )),
                &mut profile.open_on_connect,
                on_off,
                true,
            );
        });
        crate::diagnostics::home(ui, lang, on_off);
    }

    fn draw_profiles(&mut self, ui: &mut egui::Ui, lang: Language) {
        use crate::profiles::{Action, Goto, Page};
        let mut editing = self.editing;
        let action = crate::profiles::page(
            ui,
            Page {
                store: &mut self.store,
                editing: &mut editing,
                state: &mut self.profiles,
                catalog: self.catalog.as_ref(),
                monitors: &self.monitors,
                running: self.allow_cancel.then_some(self.running).flatten(),
            },
            lang,
        );
        if editing != self.editing {
            self.focus(editing);
        }
        match action {
            Some(Action::Launch(id)) => self.launch(id),
            Some(Action::Goto(Goto::Video)) => self.page = SetupPage::Video,
            Some(Action::Goto(Goto::Audio)) => self.page = SetupPage::Audio,
            Some(Action::Import) => self.file_request = Some(crate::profiles::FileRequest::Import),
            Some(Action::Export(id)) => {
                self.file_request = Some(crate::profiles::FileRequest::Export(id))
            }
            None => {}
        }
    }
}

/// Profile `id` of `store`, or its first, for the pages to edit.
fn editing(store: &mut crate::profiles::Store, id: u64) -> &mut Profile {
    let index = store
        .profiles
        .iter()
        .position(|profile| profile.id == id)
        .unwrap_or(0);
    &mut store.profiles[index]
}

/// Whether `profile`'s device and mode are connected, and if so whether
/// the mode is 10-bit.
/// The profile that opens when one of `connected` connects: a favorite
/// first, then the first in the library.
fn profile_for_connected(profiles: &[Profile], connected: &[String]) -> Option<u64> {
    let wanted =
        |profile: &&Profile| profile.open_on_connect && connected.contains(&profile.video_device);
    profiles
        .iter()
        .filter(wanted)
        .find(|profile| profile.favorite)
        .or_else(|| profiles.iter().find(wanted))
        .map(|profile| profile.id)
}

pub(crate) fn playable(catalog: &Catalog, profile: &Profile) -> Option<bool> {
    let device = catalog.device(&profile.video_device)?;
    let mode = device
        .modes
        .iter()
        .find(|mode| profile_mode_key(mode) == profile.video_mode)?;
    Some(mode.packing == Packing::P010)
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
    crate::update::home(ui, lang);
    switch
}

/// The Shortcuts page of the home screen: one card per context. Clicking a
/// key listens for a new one.
fn home_shortcuts(ui: &mut egui::Ui, lang: Language) {
    crate::keys::capture_input(ui.ctx());
    crate::home::notice(ui, shortcuts_hint(lang), false);
    let map = crate::keys::current();
    let capturing = crate::keys::capturing();
    for (index, (group, rows)) in shortcut_groups(true, lang).into_iter().enumerate() {
        let reset = (index == 0).then(|| {
            (
                lang.text("Restore defaults", "Restaurar padrões"),
                !map.is_default(),
            )
        });
        let restore = crate::home::card(ui, group, reset, |ui| {
            for row in rows {
                match row {
                    ShortcutRow::Fixed(key, label) => crate::home::key(ui, label, key),
                    ShortcutRow::Action(action) => {
                        let listening = capturing == Some(action);
                        let key = binding_label(&map, action, listening, lang);
                        if crate::home::key_button(ui, action.label(lang), &key, listening) {
                            toggle_capture(action);
                        }
                    }
                }
            }
        });
        if restore {
            crate::keys::set(crate::keys::Keymap::default());
            crate::keys::set_capturing(None);
        }
    }
}

fn shortcuts_hint(lang: Language) -> &'static str {
    lang.text(
        "Click a shortcut and press the new key or a side or middle mouse button, with Ctrl, Shift or Alt if you like, or tap Ctrl, Shift or Alt alone. Esc cancels; Backspace leaves it without a key.",
        "Clique em um atalho e pressione a nova tecla ou um botão lateral ou do meio do mouse, com Ctrl, Shift ou Alt se quiser, ou toque só Ctrl, Shift ou Alt. Esc cancela; Backspace deixa sem tecla.",
    )
}

fn binding_label(
    map: &crate::keys::Keymap,
    action: crate::keys::Action,
    listening: bool,
    lang: Language,
) -> String {
    if listening {
        lang.text("Press a key…", "Pressione uma tecla…").to_owned()
    } else {
        map.get(action).map_or_else(
            || lang.text("None", "Nenhuma").to_owned(),
            crate::keys::Binding::text,
        )
    }
}

fn toggle_capture(action: crate::keys::Action) {
    let next = (crate::keys::capturing() != Some(action)).then_some(action);
    crate::keys::set_capturing(next);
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

/// One row of a Shortcuts view: a fixed key or gesture, or an action whose
/// key the user can change.
pub(crate) enum ShortcutRow {
    Fixed(&'static str, &'static str),
    Action(crate::keys::Action),
}

/// Key and mouse bindings grouped by context, shared by both Shortcuts views.
pub(crate) fn shortcut_groups(
    alternate_audio: bool,
    lang: Language,
) -> Vec<(&'static str, Vec<ShortcutRow>)> {
    use crate::keys::Action;
    let menu = lang.text("Open or close the menu", "Abrir ou fechar o menu");
    let mut audio = vec![ShortcutRow::Action(Action::Mute)];
    if alternate_audio {
        audio.push(ShortcutRow::Action(Action::SwitchOutput));
    }
    vec![
        (
            lang.text("Preview", "Prévia"),
            vec![
                ShortcutRow::Fixed("Esc", menu),
                ShortcutRow::Fixed(lang.text("Right click", "Clique direito"), menu),
                ShortcutRow::Fixed(
                    lang.text("Double click", "Clique duplo"),
                    lang.text("Toggle fullscreen", "Alternar tela cheia"),
                ),
                ShortcutRow::Action(Action::Screenshot),
                ShortcutRow::Action(Action::ShowOriginal),
            ],
        ),
        (
            lang.text(
                "Audio · with monitoring on",
                "Áudio · com monitoramento ligado",
            ),
            audio,
        ),
        (
            lang.text("Replay and recording", "Replay e gravação"),
            vec![
                ShortcutRow::Action(Action::SaveReplay),
                ShortcutRow::Action(Action::ToggleRecording),
            ],
        ),
    ]
}

/// The Shortcuts view of the pause menu. Clicking a key listens for a new one.
pub(crate) fn shortcuts(ui: &mut egui::Ui, alternate_audio: bool, lang: Language) {
    use crate::overlay::{gap, key_row, key_row_button, note, section, section_action};
    crate::keys::capture_input(ui.ctx());
    let map = crate::keys::current();
    let capturing = crate::keys::capturing();
    note(ui, shortcuts_hint(lang), crate::ui::MUTED);
    for (index, (group, rows)) in shortcut_groups(alternate_audio, lang)
        .into_iter()
        .enumerate()
    {
        if index > 0 {
            gap(ui);
            section(ui, group);
        } else if section_action(
            ui,
            group,
            lang.text("Restore defaults", "Restaurar padrões"),
            !map.is_default(),
        ) {
            crate::keys::set(crate::keys::Keymap::default());
            crate::keys::set_capturing(None);
        }
        for row in rows {
            match row {
                ShortcutRow::Fixed(key, label) => key_row(ui, key, label),
                ShortcutRow::Action(action) => {
                    let listening = capturing == Some(action);
                    let key = binding_label(&map, action, listening, lang);
                    if key_row_button(ui, &key, action.label(lang), listening) {
                        toggle_capture(action);
                    }
                }
            }
        }
    }
    gap(ui);
    section(ui, lang.text("Other windows", "Outras janelas"));
    let mut global = map.global;
    crate::overlay::toggle_row(
        ui,
        &mut global,
        lang.text("Work in the background", "Funcionar em segundo plano"),
        None,
    );
    if global != map.global {
        let mut map = map.clone();
        map.global = global;
        crate::keys::set(map);
    }
    note(
        ui,
        lang.text(
            "The shortcuts also work while another window has the focus, except the one that is held. Only keys do, not mouse buttons or Ctrl, Shift and Alt alone, and other apps no longer receive those keys.",
            "Os atalhos também funcionam enquanto outra janela está em foco, menos o que é segurado. Vale só para teclas, não para botões do mouse nem Ctrl, Shift e Alt sozinhos, e os outros apps deixam de receber essas teclas.",
        ),
        crate::ui::MUTED,
    );
    let refused = crate::keys::refused();
    if map.global && !refused.is_empty() {
        let keys: Vec<_> = refused
            .into_iter()
            .filter_map(crate::keys::shortcut)
            .collect();
        note(
            ui,
            &format!(
                "{} {}",
                lang.text(
                    "Windows keeps F12 for itself, and a key another app took first is not available either. Not working in the background:",
                    "O Windows reserva a tecla F12, e uma tecla que outro app pegou antes também não fica disponível. Sem funcionar em segundo plano:"
                ),
                keys.join(", ")
            ),
            crate::ui::WARN,
        );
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
    // HDR modes are listed too: the preview tone maps them.
    let modes: Vec<_> = device.modes.iter().collect();
    if modes.is_empty() {
        home::value(
            ui,
            resolution,
            None,
            lang.text("No mode available", "Nenhum modo disponível"),
            true,
        );
        return;
    }
    let mut current = modes
        .iter()
        .copied()
        .find(|mode| profile_mode_key(mode) == *key);
    if new_device {
        current = modes
            .iter()
            .copied()
            .find(|mode| mode.color.hdr_transfer().is_none())
            .or(Some(modes[0]));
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
                // An SDR variant before an HDR one, which is tone mapped.
                m.color.hdr_transfer().is_none(),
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

    #[test]
    fn a_connected_input_opens_its_profile_favorites_first() {
        let profile = |id, device: &str, open_on_connect, favorite| Profile {
            id,
            video_device: device.into(),
            open_on_connect,
            favorite,
            ..Profile::default()
        };
        let profiles = [
            profile(1, "a", false, true),
            profile(2, "b", true, false),
            profile(3, "b", true, true),
            profile(4, "c", true, false),
        ];
        let connected = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        assert_eq!(profile_for_connected(&profiles, &connected(&["a"])), None);
        assert_eq!(
            profile_for_connected(&profiles, &connected(&["b"])),
            Some(3)
        );
        assert_eq!(
            profile_for_connected(&profiles, &connected(&["c", "a"])),
            Some(4)
        );
        assert_eq!(profile_for_connected(&profiles, &[]), None);
    }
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
        let mut setup = Setup::new(Default::default(), None);
        setup.restore(catalog(vec![camera("Camera A")]), false);
        let profile = setup.selection().unwrap().0;
        let mut setup = Setup::new(setup.store.clone(), None);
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
    fn the_profiles_page_creates_selects_and_plays_profiles() -> Result<()> {
        let mode = Mode {
            width: 1920,
            height: 1080,
            packing: Packing::Nv12,
            rate: Rate::new(60, 1)?,
            color: Color::default(),
            pixel_aspect: None,
        };
        let mut store = crate::profiles::Store::default();
        let ps5 = store.add(Profile {
            name: "PS5".into(),
            video_device: "capture".into(),
            video_mode: profile_mode_key(&mode),
            ..Profile::default()
        });
        let snes = store.add(Profile {
            name: "SNES".into(),
            video_device: "unplugged".into(),
            ..Profile::default()
        });
        let mut setup = Setup::new(store, None);
        assert!(
            setup.page == SetupPage::Profiles,
            "a library opens on its list"
        );
        setup.restore(
            Catalog {
                video: vec![DeviceModes {
                    id: "capture".into(),
                    name: "Capture".into(),
                    modes: vec![mode.clone()],
                }],
                audio: None,
                messages: vec![],
            },
            false,
        );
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
                    egui::vec2(1100., 900.),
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
        // Clicks the `nth` text that reads `label`.
        let click = |setup: &mut Setup, label: &str, nth: usize| {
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
                .nth(nth)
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

        // A new profile keeps the selected one's capture device.
        click(&mut setup, "CREATE", 0);
        assert_eq!(setup.store.profiles.len(), 3);
        let created = setup.profile().clone();
        assert_eq!(created.name, "New profile");
        assert_eq!(created.video_device, "capture");

        // Clicking a profile's name selects it for the other pages.
        click(&mut setup, "SNES", 0);
        assert_eq!(setup.profile().id, snes);
        // Its device is not connected, so only the others can play.
        click(&mut setup, "Play", 0);
        assert_eq!(setup.start.take().map(|(p, _)| p.id), Some(ps5));
        assert_eq!(setup.profile().id, ps5);
        assert!(setup.message.is_none());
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
        let mut setup = Setup::new(Default::default(), None);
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
        // The open list meets its field: nothing behind shows through the
        // space between them.
        let centers: Vec<_> = frame(&mut setup, vec![])
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(text) if text.galley.text() == "1920 × 1080" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .collect();
        let (field, first) = (centers[0], centers[centers.len() - 1]);
        let field_bottom = field.y + crate::home::ROW / 2.0;
        let mut y = field_bottom;
        while y < first.y {
            let layer = ctx.layer_id_at(egui::pos2(first.x, y));
            assert_eq!(
                layer.map(|layer| layer.order),
                Some(egui::Order::Foreground),
                "the list leaves a gap at y = {y}"
            );
            y += 0.5;
        }
        click(&mut setup, "1280 × 720", true);
        assert_eq!(key(&setup), Some(profile_mode_key(&mode(1280, 720))));
        assert!(!egui::Popup::is_any_open(&ctx));
        Ok(())
    }

    #[test]
    fn profile_round_trips_and_can_be_replaced() -> Result<()> {
        use crate::profiles::Store;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("settings/profiles.json");
        assert_eq!(Store::load(&path)?, None);
        let mut store = Store::default();
        let id = store.add(Profile {
            name: "SNES".into(),
            icon: crate::profiles::ProfileIcon::Cartridge,
            favorite: true,
            scaling: crate::present::Scaling::Integer,
            fullscreen: true,
            monitor: Some(crate::profiles::MonitorRef {
                device: r"\\.\DISPLAY1".into(),
                name: "TV".into(),
            }),
            video_device: "device α".into(),
            video_mode: "mode 1280 × 720".into(),
            audio_input: None,
            audio_output: Some("default".into()),
            mix: audio::Mix {
                volume: 42,
                muted: true,
                ..audio::Mix::default()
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
            picture: crate::picture::Picture {
                aspect: crate::picture::Aspect::R8x7,
                ..crate::picture::Picture::default()
            },
            ..Profile::default()
        });
        store.last = Some(id);
        store.save(&path)?;
        assert_eq!(Store::load(&path)?, Some(store.clone()));
        store.get_mut(id).context("profile")?.auto_open = false;
        store.save(&path)?;
        assert_eq!(Store::load(&path)?, Some(store));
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
        let store = crate::profiles::Store::load(&path)?.context("missing test profile")?;
        let profile = &store.profiles[0];
        assert_eq!(profile.filters.kind, crate::filter::Kind::Crt);
        assert_eq!(profile.filters.crt.preset, crate::crt::Preset::Tube);
        assert_eq!(profile.filters.crt.lines, crate::crt::Lines::L240);
        assert!(profile.filters.plain_screenshots);
        // Saved again, only the filters remain.
        store.save(&path)?;
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        let saved = &saved["profiles"][0];
        assert!(saved.get("crt").is_none() && saved.get("filters").is_some());
        assert_eq!(crate::profiles::Store::load(&path)?, Some(store));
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
        let store = crate::profiles::Store::load(&path)?.context("missing test profile")?;
        let profile = &store.profiles[0];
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
            video_device: "camera".into(),
            video_mode: "720p30".into(),
            audio_input: Some("input".into()),
            audio_output: Some("output".into()),
            ..Profile::default()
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
            video_device: "original".into(),
            video_mode: profile_mode_key(&mode),
            ..Profile::default()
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
        let mut store = crate::profiles::Store::default();
        let id = store.add(profile.clone());
        store.last = Some(id);
        let profile = Profile { id, ..profile };
        let mut restored = Setup::new(store.clone(), None);
        restored.restore(catalog(), true);
        assert_eq!(restored.start, Some((profile.clone(), false)));

        let mut unavailable = catalog();
        unavailable.video[1].modes[0].rate = Rate::new(60_000, 1001)?;
        let mut restored = Setup::new(store, None);
        restored.restore(unavailable, true);
        assert!(restored.start.is_none());
        assert!(restored.message.is_some());
        Ok(())
    }
}
