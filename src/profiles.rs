//! The profile library: one profile per console, each with its capture
//! device and mode, its audio, its picture and filters, and the monitor its
//! preview opens on. Also the monitor list and the file dialogs that import
//! and export profiles.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use winit::monitor::MonitorHandle;

use crate::{i18n::Language, setup::Profile, ui::Icon};

/// The picture on a profile's card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileIcon {
    #[default]
    Gamepad,
    Handheld,
    Disc,
    Cartridge,
    Arcade,
    Tv,
}

/// An icon this version does not know, from a newer one, reads as the
/// default.
impl<'de> Deserialize<'de> for ProfileIcon {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Ok(Self::ALL
            .into_iter()
            .find(|icon| serde_json::to_value(icon).is_ok_and(|value| value == name.as_str()))
            .unwrap_or_default())
    }
}

impl ProfileIcon {
    pub const ALL: [Self; 6] = [
        Self::Gamepad,
        Self::Handheld,
        Self::Disc,
        Self::Cartridge,
        Self::Arcade,
        Self::Tv,
    ];

    pub fn icon(self) -> Icon {
        match self {
            Self::Gamepad => Icon::Gamepad,
            Self::Handheld => Icon::Handheld,
            Self::Disc => Icon::Disc,
            Self::Cartridge => Icon::Cartridge,
            Self::Arcade => Icon::Arcade,
            Self::Tv => Icon::Tv,
        }
    }

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Gamepad => lang.text("Controller", "Controle"),
            Self::Handheld => lang.text("Handheld", "Portátil"),
            Self::Disc => lang.text("Disc", "Disco"),
            Self::Cartridge => lang.text("Cartridge", "Cartucho"),
            Self::Arcade => lang.text("Arcade stick", "Fliperama"),
            Self::Tv => "TV",
        }
    }
}

/// Every profile, and which one opened last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub profiles: Vec<Profile>,
    /// The profile opened last, which startup reopens when it asks to.
    #[serde(default)]
    pub last: Option<u64>,
}

impl Store {
    /// `profiles.json` beside the settings.
    pub fn default_path() -> Result<PathBuf> {
        Ok(Profile::path()?.with_file_name("profiles.json"))
    }

    /// A library, or the single profile older versions saved, which becomes
    /// its only profile and the one to reopen.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_slice(bytes)?;
        let single = value.get("profiles").is_none();
        let mut store = if single {
            Self {
                profiles: vec![serde_json::from_value(value)?],
                last: None,
            }
        } else {
            serde_json::from_value(value)?
        };
        store.normalize();
        if single {
            store.last = store.first_id();
        }
        Ok(store)
    }

    /// Gives every profile its own id and drops a `last` that names none.
    fn normalize(&mut self) {
        let mut next = self.profiles.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let mut seen = HashSet::new();
        for profile in &mut self.profiles {
            profile.normalize();
            if profile.id == 0 || !seen.insert(profile.id) {
                profile.id = next;
                seen.insert(next);
                next += 1;
            }
        }
        if self.last.is_some_and(|id| self.get(id).is_none()) {
            self.last = None;
        }
    }

    pub fn load(path: &Path) -> Result<Option<Self>> {
        match fs::read(path) {
            Ok(bytes) => Self::parse(&bytes)
                .with_context(|| format!("read {}", path.display()))
                .map(Some),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::setup::save_json(path, self)
    }

    /// The library at `custom`, or the default one, which starts from the
    /// profile of older versions and leaves that file as it was. Returns
    /// where to save it and why it could not be read.
    pub fn open(custom: Option<PathBuf>) -> (Option<PathBuf>, Self, Option<String>) {
        let default = custom.is_none();
        let path = match custom.map_or_else(Self::default_path, Ok) {
            Ok(path) => path,
            Err(error) => {
                return (
                    None,
                    Self::default(),
                    Some(format!("Profile is unavailable · {error:#}")),
                );
            }
        };
        let loaded = match Self::load(&path) {
            Ok(None) if default => Profile::path().and_then(|legacy| Self::load(&legacy)),
            other => other,
        };
        match loaded {
            Ok(store) => (Some(path), store.unwrap_or_default(), None),
            Err(error) => {
                // The next save replaces the file, so keep a copy of it.
                let kept = path.with_extension("unreadable.json");
                let mut message = format!("Profile is unavailable · {error:#}");
                if path.exists() && fs::copy(&path, &kept).is_ok() {
                    message.push_str(&format!(" · {}", kept.display()));
                }
                (Some(path), Self::default(), Some(message))
            }
        }
    }

    pub fn get(&self, id: u64) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|profile| profile.id == id)
    }

    pub fn first_id(&self) -> Option<u64> {
        self.profiles.first().map(|profile| profile.id)
    }

    /// The profile to reopen at startup: the last one opened.
    pub fn startup(&self) -> Option<&Profile> {
        self.last.and_then(|id| self.get(id))
    }

    /// Adds `profile` under a new id and returns it.
    pub fn add(&mut self, mut profile: Profile) -> u64 {
        profile.id = self.profiles.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let id = profile.id;
        self.profiles.push(profile);
        id
    }

    /// Makes sure there is a profile to edit and returns the first.
    pub fn ensure_one(&mut self) -> u64 {
        match self.first_id() {
            Some(id) => id,
            None => self.add(Profile::default()),
        }
    }

    /// A copy of profile `id` right after it, named with `suffix`, not a
    /// favorite. Returns the copy's id.
    pub fn duplicate(&mut self, id: u64, suffix: &str) -> Option<u64> {
        let index = self.profiles.iter().position(|profile| profile.id == id)?;
        let mut copy = self.profiles[index].clone();
        copy.name = format!("{} {suffix}", copy.name).trim().to_owned();
        copy.favorite = false;
        let new = self.add(copy);
        let copy = self.profiles.pop()?;
        self.profiles.insert(index + 1, copy);
        Some(new)
    }

    /// Removes profile `id`, unless it is the only one.
    pub fn remove(&mut self, id: u64) -> bool {
        if self.profiles.len() <= 1 || self.get(id).is_none() {
            return false;
        }
        self.profiles.retain(|profile| profile.id != id);
        if self.last == Some(id) {
            self.last = None;
        }
        true
    }

    /// Adds the profiles of an exported profile, a library or an older
    /// version's profile, and returns their new ids.
    pub fn import(&mut self, bytes: &[u8]) -> Result<Vec<u64>> {
        let incoming = Self::parse(bytes)?;
        ensure!(!incoming.profiles.is_empty(), "the file has no profiles");
        Ok(incoming
            .profiles
            .into_iter()
            .map(|profile| self.add(profile))
            .collect())
    }

    /// Writes profile `id` alone, in the format `--profile` and older
    /// versions also read.
    pub fn export(&self, id: u64, path: &Path) -> Result<()> {
        let profile = self.get(id).context("the profile no longer exists")?;
        crate::setup::save_json(path, profile)
    }

    /// The profiles in the order the page lists them: favorites first.
    pub fn ordered(&self) -> Vec<&Profile> {
        let mut profiles: Vec<_> = self.profiles.iter().collect();
        profiles.sort_by_key(|profile| !profile.favorite);
        profiles
    }
}

/// A starting point for a new profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Template {
    #[default]
    Blank,
    /// PlayStation 5, Xbox Series, Switch: the picture as captured.
    HdConsole,
    /// PlayStation 2, GameCube, Wii: 480i on a tube TV.
    Interlaced,
    /// SNES, Mega Drive: integer scale and a sharp CRT.
    Retro,
}

impl Template {
    pub const ALL: [Self; 4] = [Self::Blank, Self::HdConsole, Self::Interlaced, Self::Retro];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Blank => lang.text("Blank", "Em branco"),
            Self::HdConsole => lang.text(
                "HD console · PS5, Xbox, Switch",
                "Console HD · PS5, Xbox, Switch",
            ),
            Self::Interlaced => lang.text(
                "480i console · PS2, GameCube, Wii",
                "Console 480i · PS2, GameCube, Wii",
            ),
            Self::Retro => lang.text(
                "16-bit console · SNES, Mega Drive",
                "Console 16 bits · SNES, Mega Drive",
            ),
        }
    }

    fn name(self, lang: Language) -> &'static str {
        match self {
            Self::Blank => lang.text("New profile", "Novo perfil"),
            Self::HdConsole => lang.text("HD console", "Console HD"),
            Self::Interlaced => lang.text("480i console", "Console 480i"),
            Self::Retro => lang.text("16-bit console", "Console 16 bits"),
        }
    }

    /// A new profile with the capture device and audio of `base`, so a
    /// second console on the same capture card needs no new device.
    pub fn profile(self, base: Option<&Profile>, lang: Language) -> Profile {
        use crate::{
            crt::{Lines, Preset},
            filter::Kind,
            picture::{Aspect, Deinterlace},
            present::Scaling,
        };
        let mut profile = Profile {
            name: self.name(lang).to_owned(),
            ..Profile::default()
        };
        if let Some(base) = base {
            profile.video_device = base.video_device.clone();
            profile.video_mode = base.video_mode.clone();
            profile.audio_input = base.audio_input.clone();
            profile.audio_output = base.audio_output.clone();
            profile.mix = base.mix;
            profile.audio_delay_ms = base.audio_delay_ms;
        }
        match self {
            Self::Blank => {}
            Self::HdConsole => profile.fullscreen = true,
            Self::Interlaced => {
                profile.icon = ProfileIcon::Disc;
                profile.picture.aspect = Aspect::R4x3;
                profile.picture.deinterlace = Deinterlace::Adaptive;
                profile.filters.kind = Kind::Crt;
                profile.filters.crt.preset = Preset::Tube;
                profile.filters.crt.lines = Lines::L480;
            }
            Self::Retro => {
                profile.icon = ProfileIcon::Cartridge;
                profile.scaling = Scaling::Integer;
                profile.picture.aspect = Aspect::R8x7;
                profile.filters.kind = Kind::Crt;
                profile.filters.crt.preset = Preset::Arcade;
                profile.filters.crt.lines = Lines::L240;
            }
        }
        profile
    }
}

/// A display as a profile remembers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorRef {
    /// The Windows display name, such as `\\.\DISPLAY2`.
    pub device: String,
    /// The monitor's own name, such as "DELL U2720Q", when Windows knows it.
    #[serde(default)]
    pub name: String,
}

impl MonitorRef {
    pub fn label(&self, lang: Language) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        match self
            .device
            .trim_start_matches(r"\\.\DISPLAY")
            .parse::<u32>()
        {
            Ok(number) => format!("{} {number}", lang.text("Display", "Tela")),
            Err(_) => self.device.clone(),
        }
    }
}

/// A connected display, for the monitor list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub reference: MonitorRef,
    pub size: [u32; 2],
    pub primary: bool,
}

impl Monitor {
    pub fn label(&self, lang: Language) -> String {
        let mut label = format!(
            "{} · {} × {}",
            self.reference.label(lang),
            self.size[0],
            self.size[1]
        );
        if self.primary {
            label.push_str(lang.text(" · main", " · principal"));
        }
        label
    }
}

/// The connected displays, the main one first.
pub fn monitors(window: &winit::window::Window) -> Vec<Monitor> {
    let names = friendly_names();
    let primary = window.primary_monitor().and_then(|monitor| monitor.name());
    let mut list: Vec<_> = window
        .available_monitors()
        .filter_map(|monitor| {
            let device = monitor.name()?;
            let size = monitor.size();
            Some(Monitor {
                primary: primary.as_ref() == Some(&device),
                reference: MonitorRef {
                    name: names.get(&device).cloned().unwrap_or_default(),
                    device,
                },
                size: [size.width, size.height],
            })
        })
        .collect();
    list.sort_by_key(|monitor| !monitor.primary);
    list
}

/// Which of `connected` is the display `wanted` names: the same monitor on
/// the same output, then the same monitor elsewhere, then the same output
/// when either monitor's name is unknown.
pub fn best_match(connected: &[MonitorRef], wanted: &MonitorRef) -> Option<usize> {
    connected
        .iter()
        .position(|monitor| monitor == wanted)
        .or_else(|| {
            if wanted.name.is_empty() {
                return None;
            }
            connected
                .iter()
                .position(|monitor| monitor.name == wanted.name)
        })
        .or_else(|| {
            connected.iter().position(|monitor| {
                monitor.device == wanted.device
                    && (monitor.name.is_empty() || wanted.name.is_empty())
            })
        })
}

/// The connected display `wanted` names, if it is connected.
pub fn find_monitor(
    available: impl Iterator<Item = MonitorHandle>,
    wanted: &MonitorRef,
) -> Option<MonitorHandle> {
    let names = friendly_names();
    let handles: Vec<_> = available.collect();
    let connected: Vec<_> = handles
        .iter()
        .map(|handle| {
            let device = handle.name().unwrap_or_default();
            MonitorRef {
                name: names.get(&device).cloned().unwrap_or_default(),
                device,
            }
        })
        .collect();
    best_match(&connected, wanted).map(|index| handles[index].clone())
}

/// Where a window of `size` sits centered on `monitor`.
pub fn centered(
    monitor: &MonitorHandle,
    size: winit::dpi::PhysicalSize<u32>,
) -> winit::dpi::PhysicalPosition<i32> {
    let origin = monitor.position();
    let area = monitor.size();
    let offset = |area: u32, size: u32| (i64::from(area) - i64::from(size)).max(0) as i32 / 2;
    winit::dpi::PhysicalPosition::new(
        origin.x + offset(area.width, size.width),
        origin.y + offset(area.height, size.height),
    )
}

/// Moves a window that is not fullscreen to the middle of `monitor`.
pub fn move_to(window: &winit::window::Window, monitor: &MonitorHandle) {
    if window.current_monitor().as_ref() == Some(monitor) {
        return;
    }
    let maximized = window.is_maximized();
    if maximized {
        window.set_maximized(false);
    }
    window.set_outer_position(centered(monitor, window.outer_size()));
    if maximized {
        window.set_maximized(true);
    }
}

/// Each display's monitor name, such as "DELL U2720Q", by its Windows
/// display name. Empty when Windows does not say.
fn friendly_names() -> HashMap<String, String> {
    use windows::Win32::{
        Devices::Display::{
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
            DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
            DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
            QueryDisplayConfig,
        },
        Foundation::ERROR_SUCCESS,
    };
    fn wide(text: &[u16]) -> String {
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end])
    }
    let mut names = HashMap::new();
    let (mut path_count, mut mode_count) = (0, 0);
    // SAFETY: the counts and arrays are this function's own, sized as the
    // system asks, and each request packet is a full, zeroed structure whose
    // header gives its size.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            != ERROR_SUCCESS
        {
            return names;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return names;
        }
        paths.truncate(path_count as usize);
        for path in &paths {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0
                || DisplayConfigGetDeviceInfo(&mut target.header) != 0
            {
                continue;
            }
            let name = wide(&target.monitorFriendlyDeviceName);
            if !name.is_empty() {
                names.entry(wide(&source.viewGdiDeviceName)).or_insert(name);
            }
        }
    }
    names
}

/// An import or export waiting for the user to pick its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRequest {
    Import,
    Export(u64),
}

/// The kind of file a dialog lists: its name, its pattern and the
/// extension a saved file gets.
#[derive(Clone, Copy, Debug)]
pub struct FileKind {
    pub name: &'static str,
    pub pattern: &'static str,
    pub extension: &'static str,
}

impl FileKind {
    pub const PROFILE: Self = Self {
        name: "PlayPort (*.json)",
        pattern: "*.json",
        extension: "json",
    };
    pub const CUBE: Self = Self {
        name: "3D LUT (*.cube)",
        pattern: "*.cube",
        extension: "cube",
    };
}

/// Shows the system's open or save dialog over `owner` and returns the file
/// picked, or `None` when the dialog was cancelled. Blocks until it closes,
/// so it runs on its own thread while the preview keeps drawing.
pub fn choose_file(
    owner: isize,
    save: bool,
    title: &str,
    file_name: &str,
    kind: FileKind,
) -> Result<Option<PathBuf>> {
    use windows::{
        Win32::{
            Foundation::{ERROR_CANCELLED, HWND},
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            },
            UI::Shell::{
                Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
                FOS_OVERWRITEPROMPT, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog,
                IFileSaveDialog, SIGDN_FILESYSPATH,
            },
        },
        core::{HRESULT, HSTRING, Interface, PCWSTR},
    };
    // SAFETY: COM is started and stopped on this thread around the dialog,
    // every string outlives the calls that read it, and the path the dialog
    // returns is freed once copied.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let result = (|| -> Result<Option<PathBuf>> {
            let dialog: IFileDialog = if save {
                CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?
                    .cast()?
            } else {
                CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?
                    .cast()?
            };
            let name = HSTRING::from(kind.name);
            let pattern = HSTRING::from(kind.pattern);
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(pattern.as_ptr()),
            }])?;
            dialog.SetDefaultExtension(&HSTRING::from(kind.extension))?;
            dialog.SetTitle(&HSTRING::from(title))?;
            if save {
                dialog.SetFileName(&HSTRING::from(file_name))?;
            }
            let extra = if save {
                FOS_OVERWRITEPROMPT
            } else {
                FOS_FILEMUSTEXIST
            };
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | extra)?;
            if let Err(error) = dialog.Show(Some(HWND(owner as *mut _))) {
                if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                    return Ok(None);
                }
                return Err(error.into());
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let text = path.to_string();
            CoTaskMemFree(Some(path.0 as *const _));
            Ok(Some(PathBuf::from(text?)))
        })();
        CoUninitialize();
        result
    }
}

/// A file name for an exported profile: its name without the characters
/// Windows does not allow.
pub fn export_name(profile: &Profile, lang: Language) -> String {
    let name: String = profile
        .name
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .collect();
    let name = name.trim().trim_end_matches('.');
    if name.is_empty() {
        format!("{}.json", lang.text("profile", "perfil"))
    } else {
        format!("{name}.json")
    }
}

/// What the Profiles page remembers between frames.
#[derive(Default)]
pub struct PageState {
    /// The starting point the next new profile uses.
    pub template: Template,
    /// The profile whose delete waits for an answer.
    pub confirm_delete: Option<u64>,
    /// How the last import or export went.
    pub notice: Option<Notice>,
}

/// How an import or export went, shown over the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Imported(usize),
    ImportFailed(String),
    Exported(String),
    ExportFailed(String),
}

impl Notice {
    /// The message and whether it is a warning.
    fn text(&self, lang: Language) -> (String, bool) {
        match self {
            Self::Imported(1) => (
                lang.text("Imported 1 profile", "1 perfil importado").into(),
                false,
            ),
            Self::Imported(count) => (
                match lang {
                    Language::English => format!("Imported {count} profiles"),
                    Language::Portuguese => format!("{count} perfis importados"),
                },
                false,
            ),
            Self::ImportFailed(error) => (
                format!(
                    "{} · {error}",
                    lang.text(
                        "Could not import the profile",
                        "Não foi possível importar o perfil"
                    )
                ),
                true,
            ),
            Self::Exported(path) => (
                format!(
                    "{} · {path}",
                    lang.text("Profile exported", "Perfil exportado")
                ),
                false,
            ),
            Self::ExportFailed(error) => (
                format!(
                    "{} · {error}",
                    lang.text(
                        "Could not export the profile",
                        "Não foi possível exportar o perfil"
                    )
                ),
                true,
            ),
        }
    }
}

/// The page that changes the rest of a profile.
pub enum Goto {
    Video,
    Audio,
}

/// What the Profiles page asks of the home screen.
pub enum Action {
    Launch(u64),
    Goto(Goto),
    Import,
    Export(u64),
}

pub struct Page<'a> {
    pub store: &'a mut Store,
    /// The profile the pages edit.
    pub editing: &'a mut u64,
    pub state: &'a mut PageState,
    pub catalog: Option<&'a crate::setup::Catalog>,
    pub monitors: &'a [Monitor],
    /// The profile of the preview running behind the home screen.
    pub running: Option<u64>,
}

/// The Profiles page: the list of profiles, a card that creates one from a
/// template, and the selected profile's name, icon, devices, monitor and
/// picture.
pub fn page(ui: &mut egui::Ui, page: Page<'_>, lang: Language) -> Option<Action> {
    use crate::home::{self, ProfileAction};
    let Page {
        store,
        editing,
        state,
        catalog,
        monitors,
        running,
    } = page;
    let mut action = None;
    if let Some(notice) = &state.notice {
        let (text, warning) = notice.text(lang);
        home::notice(ui, &text, warning);
    }

    let labels = home::ProfileLabels {
        play: lang.text("Play", "Jogar"),
        play_unavailable: lang.text(
            "Connect its capture device and choose a mode on the Video page",
            "Conecte o dispositivo de captura e escolha um modo na página Vídeo",
        ),
        favorite: lang.text("Add to favorites", "Adicionar aos favoritos"),
        unfavorite: lang.text("Remove from favorites", "Remover dos favoritos"),
        duplicate: lang.text("Duplicate", "Duplicar"),
        export: lang.text("Export…", "Exportar…"),
        delete: lang.text("Delete", "Excluir"),
    };
    let can_delete = store.profiles.len() > 1;
    let mut chosen = None;
    let import = home::card(
        ui,
        lang.text("Your profiles", "Seus perfis"),
        Some((lang.text("Import", "Importar"), true)),
        |ui| {
            for profile in store.ordered() {
                let detail = summary(profile, catalog, lang);
                let row = home::ProfileRow {
                    icon: profile.icon.icon(),
                    name: profile.display_name(lang),
                    detail: &detail,
                    favorite: profile.favorite,
                    selected: profile.id == *editing,
                    badge: (running == Some(profile.id)).then(|| lang.text("Playing", "Em uso")),
                    can_play: catalog
                        .is_some_and(|catalog| crate::setup::playable(catalog, profile).is_some()),
                    can_delete,
                    confirm: (state.confirm_delete == Some(profile.id)).then(|| {
                        [
                            lang.text("Delete this profile?", "Excluir este perfil?"),
                            lang.text("Delete", "Excluir"),
                            lang.text("Cancel", "Cancelar"),
                        ]
                    }),
                    labels: &labels,
                };
                if let Some(picked) = home::profile_row(ui, profile.id, &row) {
                    chosen = Some((profile.id, picked));
                }
            }
        },
    );
    if import {
        action = Some(Action::Import);
    }
    if let Some((id, picked)) = chosen {
        if picked != ProfileAction::Delete {
            state.confirm_delete = None;
        }
        match picked {
            ProfileAction::Select => *editing = id,
            ProfileAction::Play => action = Some(Action::Launch(id)),
            ProfileAction::Favorite => {
                if let Some(profile) = store.get_mut(id) {
                    profile.favorite = !profile.favorite;
                }
            }
            ProfileAction::Duplicate => {
                if let Some(copy) = store.duplicate(id, lang.text("(copy)", "(cópia)")) {
                    *editing = copy;
                }
            }
            ProfileAction::Export => action = Some(Action::Export(id)),
            ProfileAction::Delete => state.confirm_delete = Some(id),
            ProfileAction::ConfirmDelete => {
                store.remove(id);
                if store.get(*editing).is_none() {
                    *editing = store.ensure_one();
                }
            }
            ProfileAction::CancelDelete => {}
        }
    }

    let create = home::card(
        ui,
        lang.text("New profile", "Novo perfil"),
        Some((lang.text("Create", "Criar"), true)),
        |ui| {
            let names: Vec<&str> = Template::ALL.iter().map(|t| t.label(lang)).collect();
            let current = Template::ALL.iter().position(|t| *t == state.template);
            if let Some(index) = home::dropdown(
                ui,
                "template",
                lang.text("Start from", "Começar de"),
                Some(lang.text(
                    "Templates set the picture and filters. The new profile keeps the capture device and audio of the selected one.",
                    "Os modelos definem imagem e filtros. O novo perfil mantém o dispositivo de captura e o áudio do selecionado.",
                )),
                &names,
                current,
                "",
                true,
                "",
                "",
            ) {
                state.template = Template::ALL[index];
            }
        },
    );
    if create {
        let base = store.get(*editing).cloned();
        *editing = store.add(state.template.profile(base.as_ref(), lang));
    }

    let Some(index) = store.profiles.iter().position(|p| p.id == *editing) else {
        return action;
    };
    let profile = &mut store.profiles[index];
    let title = profile.display_name(lang).to_owned();
    home::card(ui, &title, None, |ui| {
        home::text_field(
            ui,
            "profile name",
            lang.text("Name", "Nome"),
            &mut profile.name,
            "PS5, Switch, SNES…",
            40,
        );
        let icons: Vec<_> = ProfileIcon::ALL
            .iter()
            .map(|icon| (icon.icon(), icon.label(lang)))
            .collect();
        let current = ProfileIcon::ALL
            .iter()
            .position(|icon| *icon == profile.icon)
            .unwrap_or(0);
        if let Some(index) = home::icon_choice(
            ui,
            "profile icon",
            lang.text("Icon", "Ícone"),
            &icons,
            current,
        ) {
            profile.icon = ProfileIcon::ALL[index];
        }
        let video = video_text(profile, catalog, lang);
        if home::link(
            ui,
            "profile device",
            lang.text("Capture device", "Dispositivo de captura"),
            None,
            &video.device,
            video.missing,
        ) || home::link(
            ui,
            "profile mode",
            lang.text("Video mode", "Modo de vídeo"),
            None,
            &video.mode,
            video.missing,
        ) {
            action = Some(Action::Goto(Goto::Video));
        }
        let (audio, missing) = audio_text(profile, catalog, lang);
        if home::link(
            ui,
            "profile audio",
            lang.text("Audio output", "Saída de áudio"),
            Some(lang.text(
                "When it is not connected, the preview plays on the system default and returns to it once it is back.",
                "Se ela não estiver conectada, a prévia toca no padrão do sistema e volta para ela quando reconectar.",
            )),
            &audio,
            missing,
        ) {
            action = Some(Action::Goto(Goto::Audio));
        }
        monitor_choice(ui, &mut profile.monitor, monitors, lang);
        home::switch(
            ui,
            "profile fullscreen",
            lang.text("Open in fullscreen", "Abrir em tela cheia"),
            Some(lang.text(
                "Double-click the preview to leave fullscreen.",
                "Clique duas vezes na prévia para sair da tela cheia.",
            )),
            &mut profile.fullscreen,
            [lang.text("Off", "Desligado"), lang.text("On", "Ligado")],
            true,
        );
    });
    home::card(ui, lang.text("Picture", "Imagem"), None, |ui| {
        picture_choices(ui, profile, lang);
    });
    action
}

/// The preferred monitor's list: where the window is, each connected
/// display, and the saved one when it is not connected.
fn monitor_choice(
    ui: &mut egui::Ui,
    monitor: &mut Option<MonitorRef>,
    monitors: &[Monitor],
    lang: Language,
) {
    let connected: Vec<_> = monitors.iter().map(|m| m.reference.clone()).collect();
    let mut labels = vec![
        lang.text("Where the window is", "Onde a janela estiver")
            .to_owned(),
    ];
    labels.extend(monitors.iter().map(|m| m.label(lang)));
    let found = monitor
        .as_ref()
        .and_then(|wanted| best_match(&connected, wanted));
    if let Some(saved) = monitor.as_ref().filter(|_| found.is_none()) {
        labels.push(format!(
            "{} · {}",
            saved.label(lang),
            lang.text("not connected", "desconectado")
        ));
    }
    let selected = match (monitor.is_some(), found) {
        (false, _) => 0,
        (true, Some(index)) => index + 1,
        (true, None) => labels.len() - 1,
    };
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    if let Some(index) = crate::home::dropdown(
        ui,
        "profile monitor",
        lang.text("Preferred monitor", "Monitor preferido"),
        Some(lang.text(
            "The preview opens on this monitor. When it is not connected, it opens where the window is.",
            "A prévia abre neste monitor. Se ele não estiver conectado, abre onde a janela estiver.",
        )),
        &labels,
        Some(selected),
        "",
        true,
        lang.text("Filter options…", "Filtrar opções…"),
        lang.text("No matching options", "Nenhuma opção encontrada"),
    ) {
        if index == 0 {
            *monitor = None;
        } else if let Some(choice) = monitors.get(index - 1) {
            *monitor = Some(choice.reference.clone());
        }
    }
}

/// The scale, shape, resampling and filter of a profile, and its crop and
/// colors, which the preview's own windows adjust.
fn picture_choices(ui: &mut egui::Ui, profile: &mut Profile, lang: Language) {
    use crate::{
        filter::Choice,
        home,
        picture::{Adjust, Aspect, Crop, Deinterlace},
        present::Scaling,
        resample::Method,
    };
    let pick = |ui: &mut egui::Ui, salt: &str, label: &str, choices: &[String], selected: usize| {
        let choices: Vec<&str> = choices.iter().map(String::as_str).collect();
        home::dropdown(
            ui,
            salt,
            label,
            None,
            &choices,
            Some(selected),
            "",
            true,
            "",
            "",
        )
    };
    let scales = [
        (Scaling::Fit, lang.text("Fit", "Ajustar")),
        (Scaling::Stretch, lang.text("Stretch", "Esticar")),
        (Scaling::Native, lang.text("1:1 pixels", "Pixels 1:1")),
        (
            Scaling::Integer,
            lang.text("Integer scale", "Escala inteira"),
        ),
    ];
    let names: Vec<String> = scales.iter().map(|(_, name)| (*name).to_owned()).collect();
    let current = scales
        .iter()
        .position(|(scale, _)| *scale == profile.scaling)
        .unwrap_or(0);
    if let Some(index) = pick(
        ui,
        "profile scale",
        lang.text("Scale", "Escala"),
        &names,
        current,
    ) {
        profile.scaling = scales[index].0;
    }

    let names: Vec<String> = Aspect::ALL
        .iter()
        .map(|a| format!("{} · {}", a.label(lang), a.detail(lang)))
        .collect();
    let current = Aspect::ALL
        .iter()
        .position(|a| *a == profile.picture.aspect)
        .unwrap_or(0);
    if let Some(index) = pick(
        ui,
        "profile aspect",
        lang.text("Aspect ratio", "Proporção"),
        &names,
        current,
    ) {
        profile.picture.aspect = Aspect::ALL[index];
    }

    let names: Vec<String> = Deinterlace::ALL
        .iter()
        .map(|d| format!("{} · {}", d.label(lang), d.detail(lang)))
        .collect();
    let current = Deinterlace::ALL
        .iter()
        .position(|d| *d == profile.picture.deinterlace)
        .unwrap_or(0);
    if let Some(index) = pick(
        ui,
        "profile deinterlace",
        lang.text("Deinterlacing", "Desentrelaçamento"),
        &names,
        current,
    ) {
        profile.picture.deinterlace = Deinterlace::ALL[index];
    }

    let names: Vec<String> = Method::ALL
        .iter()
        .map(|m| format!("{} · {}", m.label(lang), m.detail(lang)))
        .collect();
    let current = Method::ALL
        .iter()
        .position(|m| *m == profile.picture.resample.method)
        .unwrap_or(0);
    if let Some(index) = pick(
        ui,
        "profile resample",
        lang.text("Resampling", "Reamostragem"),
        &names,
        current,
    ) {
        profile.picture.resample.method = Method::ALL[index];
    }

    let choices = Choice::all();
    let names: Vec<String> = choices.iter().map(|choice| choice.label(lang)).collect();
    let current = Choice::current(&profile.filters);
    if let Some(index) = pick(
        ui,
        "profile filter",
        lang.text("Filter", "Filtro"),
        &names,
        choices.iter().position(|c| *c == current).unwrap_or(0),
    ) {
        choices[index].apply(&mut profile.filters);
    }

    // The color LUT goes with any filter, so it is picked apart.
    let looks: Vec<Option<crate::grade::Preset>> = std::iter::once(None)
        .chain(crate::grade::Preset::ALL.map(Some))
        .collect();
    let names: Vec<String> = looks
        .iter()
        .map(|look| match look {
            None => lang.text("Off", "Desligada").to_owned(),
            Some(preset) => format!("{} · {}", preset.label(lang), preset.detail(lang)),
        })
        .collect();
    let current = profile.filters.lut_preset();
    if let Some(index) = pick(
        ui,
        "profile lut",
        lang.text("Color LUT", "LUT de cor"),
        &names,
        looks.iter().position(|look| *look == current).unwrap_or(0),
    ) {
        profile.filters.set_lut_preset(looks[index]);
    }

    let crop = profile.picture.crop;
    home::value(
        ui,
        lang.text("Overscan crop", "Corte de overscan"),
        Some(lang.text(
            "Left, top, right and bottom. Adjust it in the preview's Display window, which shows what is removed.",
            "Esquerda, topo, direita e base. Ajuste na janela Exibição da prévia, que mostra o que é removido.",
        )),
        &if crop == Crop::default() {
            lang.text("None", "Nenhum").to_owned()
        } else {
            format!(
                "{} · {} · {} · {} px",
                crop.left, crop.top, crop.right, crop.bottom
            )
        },
        false,
    );
    let adjust = profile.picture.adjust;
    home::value(
        ui,
        lang.text("Color", "Cor"),
        Some(lang.text(
            "Adjust brightness, contrast, saturation and gamma in the preview's Picture window.",
            "Ajuste brilho, contraste, saturação e gama na janela Imagem da prévia.",
        )),
        &if adjust == Adjust::default() {
            lang.text("Neutral", "Neutra").to_owned()
        } else {
            format!(
                "{} {} · {} {}% · {} {}% · {} {}%",
                lang.text("Brightness", "Brilho"),
                adjust.brightness,
                lang.text("Contrast", "Contraste"),
                adjust.contrast,
                lang.text("Saturation", "Saturação"),
                adjust.saturation,
                lang.text("Gamma", "Gama"),
                adjust.gamma
            )
        },
        false,
    );
}

/// What a profile's capture device and mode read as, and whether either is
/// missing.
struct VideoText {
    device: String,
    mode: String,
    missing: bool,
}

fn video_text(
    profile: &Profile,
    catalog: Option<&crate::setup::Catalog>,
    lang: Language,
) -> VideoText {
    // The saved mode's size, from a key such as "1920×1080 · 60 fps · …".
    let saved = profile
        .video_mode
        .split(" · ")
        .next()
        .filter(|size| !size.is_empty())
        .map_or_else(|| "—".to_owned(), |size| size.replace('×', " × "));
    if profile.video_device.is_empty() {
        return VideoText {
            device: lang
                .text(
                    "Choose a capture device",
                    "Escolha um dispositivo de captura",
                )
                .into(),
            mode: "—".into(),
            missing: true,
        };
    }
    let Some(catalog) = catalog else {
        return VideoText {
            device: lang
                .text("Looking for devices…", "Buscando dispositivos…")
                .into(),
            mode: saved,
            missing: false,
        };
    };
    let Some(device) = catalog.device(&profile.video_device) else {
        return VideoText {
            device: lang.text("Not connected", "Desconectado").into(),
            mode: saved,
            missing: true,
        };
    };
    match device
        .modes
        .iter()
        .find(|mode| crate::capture::profile_mode_key(mode) == profile.video_mode)
    {
        Some(mode) => VideoText {
            device: device.name.clone(),
            mode: format!(
                "{} × {} · {}",
                mode.width,
                mode.height,
                crate::setup::short_rate(mode.rate, lang)
            ),
            missing: false,
        },
        None => VideoText {
            device: device.name.clone(),
            mode: lang.text("Choose a mode", "Escolha um modo").into(),
            missing: true,
        },
    }
}

/// What a profile's audio output reads as, and whether it is missing.
fn audio_text(
    profile: &Profile,
    catalog: Option<&crate::setup::Catalog>,
    lang: Language,
) -> (String, bool) {
    let Some(output) = &profile.audio_output else {
        return (
            lang.text("Not monitored", "Sem monitoramento").into(),
            false,
        );
    };
    if output == "default" {
        return (
            lang.text("System default", "Padrão do sistema").into(),
            false,
        );
    }
    match catalog.and_then(|catalog| catalog.audio.as_ref()) {
        Some(audio) => match audio.output_name(output) {
            Some(name) => (name.into(), false),
            None => (
                lang.text(
                    "Not connected · plays on the system default",
                    "Desconectada · toca no padrão do sistema",
                )
                .into(),
                true,
            ),
        },
        None => (lang.text("Saved output", "Saída salva").into(), false),
    }
}

/// A profile's line under its name in the list.
fn summary(profile: &Profile, catalog: Option<&crate::setup::Catalog>, lang: Language) -> String {
    use crate::filter::Choice;
    let video = video_text(profile, catalog, lang);
    let mut parts = vec![
        video.device,
        video.mode,
        audio_text(profile, catalog, lang).0,
    ];
    parts.push(
        match (
            Choice::current(&profile.filters),
            profile.filters.lut_preset(),
        ) {
            (Choice::None, None) => lang.text("No filter", "Sem filtro").to_owned(),
            (Choice::None, Some(preset)) => format!("LUT · {}", preset.label(lang)),
            (choice, None) => choice.label(lang),
            (choice, Some(preset)) => {
                format!("{} + LUT · {}", choice.label(lang), preset.label(lang))
            }
        },
    );
    if profile.fullscreen {
        parts.push(lang.text("Fullscreen", "Tela cheia").to_owned());
    }
    if let Some(monitor) = &profile.monitor {
        parts.push(monitor.label(lang));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_profile_becomes_the_first_entry() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("profile.json");
        fs::write(
            &path,
            r#"{"video_device":"camera","video_mode":"mode","audio_input":null,"audio_output":"speakers","auto_open":true}"#,
        )?;
        let store = Store::load(&path)?.context("missing library")?;
        assert_eq!(store.profiles.len(), 1);
        let profile = &store.profiles[0];
        assert_eq!(profile.video_device, "camera");
        assert_eq!(profile.audio_output.as_deref(), Some("speakers"));
        assert!(profile.name.is_empty() && !profile.favorite && !profile.fullscreen);
        assert_ne!(profile.id, 0);
        // It reopens at startup as before.
        assert_eq!(store.startup().map(|p| p.id), Some(profile.id));

        // Saved, it is a library that reads back the same.
        let saved = directory.path().join("profiles.json");
        store.save(&saved)?;
        assert_eq!(Store::load(&saved)?, Some(store));
        Ok(())
    }

    #[test]
    fn a_profile_with_the_lut_as_its_filter_keeps_it_on() -> Result<()> {
        use crate::filter::Kind;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("profile.json");
        fs::write(
            &path,
            r#"{"video_device":"camera","video_mode":"mode","audio_input":null,"audio_output":null,"auto_open":false,"filters":{"kind":"grade","grade":{"preset":"neon","strength":70}}}"#,
        )?;
        let store = Store::load(&path)?.context("missing library")?;
        let filters = &store.profiles[0].filters;
        assert_eq!(filters.kind, Kind::None);
        assert_eq!(filters.lut_preset(), Some(crate::grade::Preset::Neon));
        assert_eq!(filters.grade.strength, 70);
        assert_eq!(
            summary(&store.profiles[0], None, Language::English)
                .rsplit(" · ")
                .next(),
            Some("Neon")
        );

        // Saved, the LUT reads back on, now beside a main filter.
        let mut store = store;
        store.profiles[0].filters.kind = Kind::Crt;
        let saved = directory.path().join("profiles.json");
        store.save(&saved)?;
        let loaded = Store::load(&saved)?.context("missing library")?;
        assert_eq!(loaded, store);
        assert!(loaded.profiles[0].filters.active_lut().is_some());
        assert!(loaded.profiles[0].filters.active_crt().is_some());
        Ok(())
    }

    #[test]
    fn library_edits_keep_ids_apart() -> Result<()> {
        let mut store = Store::default();
        let first = store.ensure_one();
        assert_eq!(store.ensure_one(), first);
        store.get_mut(first).context("first")?.name = "PS2".into();
        let copy = store.duplicate(first, "(copy)").context("copy")?;
        assert_ne!(copy, first);
        assert_eq!(store.get(copy).map(|p| p.name.as_str()), Some("PS2 (copy)"));
        let third = store.add(Profile {
            favorite: true,
            ..Profile::default()
        });
        // Favorites come first; the copy sits right after its original.
        let order: Vec<_> = store.ordered().iter().map(|p| p.id).collect();
        assert_eq!(order, [third, first, copy]);
        store.last = Some(copy);
        assert!(store.remove(copy));
        assert_eq!(store.last, None);
        assert!(store.remove(third));
        assert!(!store.remove(first), "the last profile stays");
        Ok(())
    }

    #[test]
    fn imports_take_new_ids_and_exports_read_back() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut store = Store::default();
        let ps5 = store.add(Profile {
            name: "PS5".into(),
            video_device: "capture".into(),
            fullscreen: true,
            monitor: Some(MonitorRef {
                device: r"\\.\DISPLAY2".into(),
                name: "TV".into(),
            }),
            ..Profile::default()
        });
        let file = directory.path().join("PS5.json");
        store.export(ps5, &file)?;
        let ids = store.import(&fs::read(&file)?)?;
        assert_eq!(ids.len(), 1);
        assert_ne!(ids[0], ps5);
        let imported = store.get(ids[0]).context("imported")?;
        assert_eq!(
            Profile {
                id: ps5,
                ..imported.clone()
            },
            *store.get(ps5).context("original")?
        );

        // A whole library imports every profile in it.
        let library = directory.path().join("library.json");
        store.save(&library)?;
        assert_eq!(store.import(&fs::read(&library)?)?.len(), 2);
        assert_eq!(store.profiles.len(), 4);
        assert!(store.import(b"{\"profiles\":[]}").is_err());
        assert!(store.import(b"not json").is_err());
        Ok(())
    }

    #[test]
    fn duplicate_ids_in_a_file_are_replaced() -> Result<()> {
        let store = Store::parse(
            br#"{"profiles":[
                {"id":4,"video_device":"a","video_mode":"m","auto_open":false},
                {"id":4,"video_device":"b","video_mode":"m","auto_open":false,"icon":"hologram"}
            ],"last":9}"#,
        )?;
        assert_eq!(store.profiles[0].id, 4);
        assert_eq!(store.profiles[1].id, 5);
        assert_eq!(store.profiles[1].icon, ProfileIcon::Gamepad);
        assert_eq!(store.last, None);
        Ok(())
    }

    #[test]
    fn templates_start_from_the_selected_capture_device() {
        let base = Profile {
            video_device: "capture".into(),
            video_mode: "1080p".into(),
            audio_output: Some("headset".into()),
            ..Profile::default()
        };
        let lang = Language::English;
        let retro = Template::Retro.profile(Some(&base), lang);
        assert_eq!(retro.video_device, "capture");
        assert_eq!(retro.audio_output.as_deref(), Some("headset"));
        assert_eq!(retro.scaling, crate::present::Scaling::Integer);
        assert_eq!(retro.filters.kind, crate::filter::Kind::Crt);
        let ps2 = Template::Interlaced.profile(None, lang);
        assert_eq!(ps2.picture.aspect, crate::picture::Aspect::R4x3);
        assert_eq!(
            ps2.picture.deinterlace,
            crate::picture::Deinterlace::Adaptive
        );
        assert!(Template::HdConsole.profile(None, lang).fullscreen);
    }

    #[test]
    fn the_preferred_monitor_is_found_where_it_moved() {
        let monitor = |device: &str, name: &str| MonitorRef {
            device: device.into(),
            name: name.into(),
        };
        let connected = [
            monitor(r"\\.\DISPLAY1", "DELL U2720Q"),
            monitor(r"\\.\DISPLAY2", "LG TV"),
        ];
        assert_eq!(best_match(&connected, &connected[1]), Some(1));
        // The TV moved to another output.
        assert_eq!(
            best_match(&connected, &monitor(r"\\.\DISPLAY3", "LG TV")),
            Some(1)
        );
        // Another monitor now on the TV's output is not the TV.
        assert_eq!(
            best_match(&connected, &monitor(r"\\.\DISPLAY2", "Projector")),
            None
        );
        // Without names, the output decides.
        assert_eq!(
            best_match(&connected, &monitor(r"\\.\DISPLAY1", "")),
            Some(0)
        );
        assert_eq!(
            monitor(r"\\.\DISPLAY2", "").label(Language::Portuguese),
            "Tela 2"
        );
    }

    #[test]
    fn export_names_are_valid_file_names() {
        let profile = Profile {
            name: "PS2: 480i/CRT?".into(),
            ..Profile::default()
        };
        assert_eq!(export_name(&profile, Language::English), "PS2 480iCRT.json");
        assert_eq!(
            export_name(&Profile::default(), Language::Portuguese),
            "perfil.json"
        );
    }
}
