//! The keyboard shortcuts the user can change, saved as `keys.json` beside the
//! settings. Esc and the mouse gestures stay fixed: Esc always opens and closes
//! the menu, so it can never be lost.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use serde::{Deserialize, Serialize};

use crate::i18n::Language;

/// What a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Screenshot,
    Mute,
    SwitchOutput,
    SaveReplay,
    /// Saves only the last few seconds of the replay.
    SaveShortReplay,
    ToggleRecording,
    /// Shows the picture without filters, the LUT, the picture adjustments,
    /// deinterlacing and the resampling method while it is held.
    ShowOriginal,
    /// Shrinks the preview into a small window above the others, or brings
    /// it back.
    MiniPlayer,
}

impl Action {
    pub const ALL: [Self; 8] = [
        Self::Screenshot,
        Self::Mute,
        Self::SwitchOutput,
        Self::SaveReplay,
        Self::SaveShortReplay,
        Self::ToggleRecording,
        Self::ShowOriginal,
        Self::MiniPlayer,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Screenshot => lang.text("Save a screenshot", "Salvar um print da tela"),
            Self::Mute => lang.text("Mute or unmute", "Ativar ou desativar o mudo"),
            Self::SwitchOutput => lang.text("Switch audio output", "Trocar saída de áudio"),
            Self::SaveReplay => lang.text(
                "Save the last seconds (replay)",
                "Salvar os últimos segundos (replay)",
            ),
            Self::SaveShortReplay => lang.text(
                "Save only the last few seconds",
                "Salvar só os últimos segundos",
            ),
            Self::ToggleRecording => {
                lang.text("Start or stop recording", "Iniciar ou parar a gravação")
            }
            Self::ShowOriginal => lang.text(
                "Hold to see the original picture",
                "Segurar para ver a imagem original",
            ),
            Self::MiniPlayer => lang.text(
                "Mini player, above other windows",
                "Mini player, acima das outras janelas",
            ),
        }
    }

    /// Whether the action lasts while its shortcut is held, instead of
    /// running once when it is pressed.
    pub fn held(self) -> bool {
        self == Self::ShowOriginal
    }

    /// Whether the action can run while another window has the focus. One
    /// that lasts while held cannot: Windows reports only the press.
    pub fn global(self) -> bool {
        !self.held()
    }

    fn default_binding(self) -> Binding {
        // The short replay is the replay's key with Shift.
        if self == Self::SaveShortReplay {
            return Binding {
                input: Input::Key(egui::Key::F9),
                modifiers: Mods {
                    shift: true,
                    ..Mods::default()
                },
            };
        }
        let key = match self {
            Self::Screenshot => egui::Key::F12,
            Self::Mute => egui::Key::M,
            Self::SwitchOutput => egui::Key::O,
            Self::SaveReplay | Self::SaveShortReplay => egui::Key::F9,
            Self::ToggleRecording => egui::Key::F8,
            Self::ShowOriginal => egui::Key::C,
            Self::MiniPlayer => egui::Key::P,
        };
        Binding {
            input: Input::Key(key),
            modifiers: Mods::default(),
        }
    }
}

/// Ctrl, Shift and Alt, the modifiers a shortcut can carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    fn union(self, other: Self) -> Self {
        Self {
            ctrl: self.ctrl || other.ctrl,
            shift: self.shift || other.shift,
            alt: self.alt || other.alt,
        }
    }
}

impl From<egui::Modifiers> for Mods {
    fn from(m: egui::Modifiers) -> Self {
        Self {
            ctrl: m.ctrl,
            shift: m.shift,
            alt: m.alt,
        }
    }
}

impl From<winit::keyboard::ModifiersState> for Mods {
    fn from(m: winit::keyboard::ModifiersState) -> Self {
        Self {
            ctrl: m.control_key(),
            shift: m.shift_key(),
            alt: m.alt_key(),
        }
    }
}

/// The mouse buttons a shortcut can use: left clicks belong to the
/// interface and right clicks to the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    Middle,
    Back,
    Forward,
}

impl Mouse {
    const ALL: [(Self, &'static str); 3] = [
        (Self::Middle, "Mouse3"),
        (Self::Back, "Mouse4"),
        (Self::Forward, "Mouse5"),
    ];

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(b, _)| *b == self)
            .map_or("", |(_, n)| n)
    }

    pub fn from_winit(button: winit::event::MouseButton) -> Option<Self> {
        use winit::event::MouseButton;
        match button {
            MouseButton::Middle => Some(Self::Middle),
            MouseButton::Back => Some(Self::Back),
            MouseButton::Forward => Some(Self::Forward),
            _ => None,
        }
    }
}

/// What, besides the modifiers, triggers a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Key(egui::Key),
    Mouse(Mouse),
    /// The modifiers alone, pressed and released without anything else.
    Alone,
}

/// A key, mouse button or modifiers alone, written as text such as
/// `Ctrl+Shift+F9`, `Mouse4` or `Shift`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub input: Input,
    pub modifiers: Mods,
}

impl Binding {
    pub fn text(self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.ctrl {
            parts.push("Ctrl");
        }
        if self.modifiers.shift {
            parts.push("Shift");
        }
        if self.modifiers.alt {
            parts.push("Alt");
        }
        match self.input {
            Input::Key(key) => parts.push(key.name()),
            Input::Mouse(button) => parts.push(button.name()),
            Input::Alone => {}
        }
        parts.join("+")
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut modifiers = Mods::default();
        let mut input = Input::Alone;
        for (index, part) in text.trim().split('+').enumerate() {
            if input != Input::Alone {
                return None;
            }
            match part {
                "Ctrl" => modifiers.ctrl = true,
                "Shift" => modifiers.shift = true,
                "Alt" => modifiers.alt = true,
                // `Plus` is the key's name, so an empty part is malformed.
                "" if index > 0 => return None,
                name => {
                    input = if let Some((button, _)) = Mouse::ALL.iter().find(|(_, n)| *n == name) {
                        Input::Mouse(*button)
                    } else {
                        let key = egui::Key::from_name(name)?;
                        // Esc belongs to the menu.
                        if key == egui::Key::Escape || is_modifier(key) {
                            return None;
                        }
                        Input::Key(key)
                    };
                }
            }
        }
        (input != Input::Alone || !modifiers.is_empty()).then_some(Self { input, modifiers })
    }
}

/// Follows the modifiers so that one pressed and released alone, with no
/// key or button in between, counts as a shortcut of its own.
#[derive(Default)]
pub struct ModifierTap {
    held: Mods,
    peak: Mods,
    spoiled: bool,
}

impl ModifierTap {
    /// The modifiers changed; returns those tapped once all are released.
    pub fn changed(&mut self, now: Mods) -> Option<Mods> {
        let tapped =
            (now.is_empty() && !self.held.is_empty() && !self.spoiled).then_some(self.peak);
        if now.is_empty() {
            self.peak = Mods::default();
            self.spoiled = false;
        } else {
            self.peak = self.peak.union(now);
        }
        self.held = now;
        tapped
    }

    /// A key or button was pressed: held modifiers are part of a combination.
    pub fn other_input(&mut self) {
        if !self.held.is_empty() {
            self.spoiled = true;
        }
    }
}

/// The shortcut of each action; `None` when the user cleared it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    bindings: BTreeMap<Action, Option<Binding>>,
    /// Whether the shortcuts also work while another window has the focus.
    pub global: bool,
}

/// The name `keys.json` gives the `global` setting, beside the actions.
const GLOBAL: &str = "global";

impl Default for Keymap {
    fn default() -> Self {
        Self {
            bindings: Action::ALL
                .into_iter()
                .map(|action| (action, Some(action.default_binding())))
                .collect(),
            global: false,
        }
    }
}

impl Keymap {
    /// The saved shortcuts; actions the file leaves out keep their defaults.
    pub fn load(path: &Path) -> Self {
        let saved: BTreeMap<String, serde_json::Value> = std::fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        let mut map = Self::default();
        for (name, value) in saved {
            if name == GLOBAL {
                map.global = value.as_bool().unwrap_or(false);
            } else if let Ok(action) = serde_json::from_value(serde_json::Value::String(name)) {
                map.bindings
                    .insert(action, value.as_str().and_then(Binding::parse));
            }
        }
        map
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let mut saved = serde_json::Map::new();
        for (action, binding) in &self.bindings {
            if let serde_json::Value::String(name) = serde_json::to_value(action)? {
                saved.insert(name, serde_json::to_value(binding.map(Binding::text))?);
            }
        }
        saved.insert(GLOBAL.into(), self.global.into());
        crate::setup::save_json(path, &saved)
    }

    pub fn get(&self, action: Action) -> Option<Binding> {
        self.bindings.get(&action).copied().flatten()
    }

    /// Gives `action` the binding, taking it from any action that had it.
    pub fn set(&mut self, action: Action, binding: Option<Binding>) {
        if binding.is_some() {
            for other in self.bindings.values_mut() {
                if *other == binding {
                    *other = None;
                }
            }
        }
        self.bindings.insert(action, binding);
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The shortcuts Windows can deliver while another window has the
    /// focus: those of the actions that run on a press, bound to a key.
    pub fn global_bindings(&self) -> Vec<(Action, egui::Key, Mods)> {
        if !self.global {
            return Vec::new();
        }
        self.bindings
            .iter()
            .filter(|(action, _)| action.global())
            .filter_map(|(action, binding)| match binding {
                Some(Binding {
                    input: Input::Key(key),
                    modifiers,
                }) => Some((*action, *key, *modifiers)),
                _ => None,
            })
            .collect()
    }

    /// The action bound to `input` with exactly these modifiers.
    pub fn action(&self, input: Input, modifiers: Mods) -> Option<Action> {
        let pressed = Some(Binding { input, modifiers });
        self.bindings
            .iter()
            .find(|(_, binding)| **binding == pressed)
            .map(|(action, _)| *action)
    }
}

struct State {
    keymap: Option<Keymap>,
    /// Where `set` saves the shortcuts, once `open` named the file.
    path: Option<PathBuf>,
    /// The action waiting for its new key, while the user picks one.
    capturing: Option<Action>,
    /// Whether a Shortcuts view drew this frame; a capture ends when none did.
    shown: bool,
    /// The global shortcuts Windows refused, as another app holds them.
    refused: Vec<Action>,
}

static STATE: Mutex<State> = Mutex::new(State {
    keymap: None,
    path: None,
    capturing: None,
    shown: false,
    refused: Vec::new(),
});

/// Called before the interface draws.
pub fn begin_frame() {
    state().shown = false;
}

/// Called after the interface drew: a capture whose view closed ends.
pub fn end_frame() {
    let mut state = state();
    if !state.shown {
        state.capturing = None;
    }
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub fn current() -> Keymap {
    state().keymap.clone().unwrap_or_default()
}

/// Loads the shortcuts saved at `path`, where every later change is saved.
pub fn open(path: PathBuf) {
    let keymap = Keymap::load(&path);
    let mut state = state();
    state.keymap = Some(keymap);
    state.path = Some(path);
}

/// Makes `keymap` the current shortcuts and saves them at once when they
/// changed, wherever the change came from: a key on a Shortcuts page, a
/// mouse button or modifier the window reported, or Restore defaults.
pub fn set(keymap: Keymap) {
    let path = {
        let mut state = state();
        if state.keymap.as_ref() == Some(&keymap) {
            return;
        }
        state.keymap = Some(keymap.clone());
        state.path.clone()
    };
    if let Some(path) = path
        && let Err(error) = keymap.save(&path)
    {
        eprintln!("Could not save the shortcuts: {error:#}");
    }
}

/// The global shortcuts Windows refused when they were last registered.
pub fn refused() -> Vec<Action> {
    state().refused.clone()
}

pub fn set_refused(actions: Vec<Action>) {
    state().refused = actions;
}

/// The action's current shortcut as text, such as `F9`, if it has one.
/// Text that names a shortcut reads it from here, so it follows the user's
/// changes on the Shortcuts page.
pub fn shortcut(action: Action) -> Option<String> {
    current().get(action).map(Binding::text)
}

/// The action's current shortcut in parentheses after a space, such as
/// ` (F9)`, or nothing when it has none.
pub fn in_parens(action: Action) -> String {
    shortcut(action)
        .map(|text| format!(" ({text})"))
        .unwrap_or_default()
}

/// The action listening for a key, if any. Shortcuts and Esc's menu toggle
/// wait while one does.
pub fn capturing() -> Option<Action> {
    state().capturing
}

pub fn set_capturing(action: Option<Action>) {
    state().capturing = action;
}

/// The egui key for a winit key, as egui-winit reads it.
pub fn from_winit(key: &winit::keyboard::Key) -> Option<egui::Key> {
    use winit::keyboard::{Key, NamedKey};
    match key {
        Key::Character(text) => egui::Key::from_name(text.as_str())
            .or_else(|| egui::Key::from_name(&text.to_uppercase())),
        Key::Named(named) => Some(match named {
            NamedKey::Enter => egui::Key::Enter,
            NamedKey::Tab => egui::Key::Tab,
            NamedKey::Space => egui::Key::Space,
            NamedKey::ArrowDown => egui::Key::ArrowDown,
            NamedKey::ArrowLeft => egui::Key::ArrowLeft,
            NamedKey::ArrowRight => egui::Key::ArrowRight,
            NamedKey::ArrowUp => egui::Key::ArrowUp,
            NamedKey::End => egui::Key::End,
            NamedKey::Home => egui::Key::Home,
            NamedKey::PageDown => egui::Key::PageDown,
            NamedKey::PageUp => egui::Key::PageUp,
            NamedKey::Backspace => egui::Key::Backspace,
            NamedKey::Delete => egui::Key::Delete,
            NamedKey::Insert => egui::Key::Insert,
            NamedKey::Escape => egui::Key::Escape,
            NamedKey::F1 => egui::Key::F1,
            NamedKey::F2 => egui::Key::F2,
            NamedKey::F3 => egui::Key::F3,
            NamedKey::F4 => egui::Key::F4,
            NamedKey::F5 => egui::Key::F5,
            NamedKey::F6 => egui::Key::F6,
            NamedKey::F7 => egui::Key::F7,
            NamedKey::F8 => egui::Key::F8,
            NamedKey::F9 => egui::Key::F9,
            NamedKey::F10 => egui::Key::F10,
            NamedKey::F11 => egui::Key::F11,
            NamedKey::F12 => egui::Key::F12,
            NamedKey::F13 => egui::Key::F13,
            NamedKey::F14 => egui::Key::F14,
            NamedKey::F15 => egui::Key::F15,
            NamedKey::F16 => egui::Key::F16,
            NamedKey::F17 => egui::Key::F17,
            NamedKey::F18 => egui::Key::F18,
            NamedKey::F19 => egui::Key::F19,
            NamedKey::F20 => egui::Key::F20,
            NamedKey::F21 => egui::Key::F21,
            NamedKey::F22 => egui::Key::F22,
            NamedKey::F23 => egui::Key::F23,
            NamedKey::F24 => egui::Key::F24,
            NamedKey::MediaPlayPause => egui::Key::MediaPlayPause,
            NamedKey::MediaTrackNext => egui::Key::MediaTrackNext,
            NamedKey::MediaTrackPrevious => egui::Key::MediaTrackPrevious,
            NamedKey::MediaStop => egui::Key::MediaStop,
            _ => return None,
        }),
        _ => None,
    }
}

/// Ctrl, Shift, Alt and Windows on their own, which egui also reports as keys.
fn is_modifier(key: egui::Key) -> bool {
    use egui::Key;
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
    )
}

/// While `action` listens, takes the next key press from egui's input and
/// binds it. Esc cancels; Backspace and Delete clear the shortcut.
pub fn capture_input(ctx: &egui::Context) {
    state().shown = true;
    let Some(action) = capturing() else {
        return;
    };
    let pressed = ctx.input_mut(|input| {
        let mut found = None;
        input.events.retain(|event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if found.is_none() && !is_modifier(*key) => {
                found = Some((*key, *modifiers));
                false
            }
            egui::Event::Text(_) => false,
            _ => true,
        });
        found
    });
    let Some((key, modifiers)) = pressed else {
        return;
    };
    let mods = Mods::from(modifiers);
    let mut map = current();
    match key {
        egui::Key::Escape => {}
        egui::Key::Backspace | egui::Key::Delete if mods == Mods::default() => {
            map.set(action, None);
        }
        key => map.set(
            action,
            Some(Binding {
                input: Input::Key(key),
                modifiers: mods,
            }),
        ),
    }
    set(map);
    set_capturing(None);
    ctx.request_repaint();
}

/// Binds a mouse button or modifiers alone, which the window reports, to the
/// action listening for one. Returns whether one was listening.
pub fn capture_other(binding: Binding) -> bool {
    let Some(action) = capturing() else {
        return false;
    };
    let mut map = current();
    map.set(action, Some(binding));
    set(map);
    set_capturing(None);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_text_round_trips() {
        let binding = Binding {
            input: Input::Key(egui::Key::F9),
            modifiers: Mods {
                ctrl: true,
                shift: true,
                alt: false,
            },
        };
        assert_eq!(binding.text(), "Ctrl+Shift+F9");
        assert_eq!(Binding::parse("Ctrl+Shift+F9"), Some(binding));
        assert_eq!(Binding::parse("Escape"), None);
        assert_eq!(Binding::parse("Ctrl+ControlLeft"), None);
        for text in ["Shift", "Ctrl+Alt", "Mouse4", "Ctrl+Mouse5", "Plus"] {
            assert_eq!(
                Binding::parse(text).map(Binding::text).as_deref(),
                Some(text)
            );
        }
        assert_eq!(Binding::parse(""), None);
        assert_eq!(Binding::parse("M+Shift"), None);
    }

    #[test]
    fn setting_a_taken_key_moves_it() {
        let mut map = Keymap::default();
        let m = map.get(Action::Mute);
        map.set(Action::Screenshot, m);
        assert_eq!(map.get(Action::Mute), None);
        assert_eq!(
            map.action(Input::Key(egui::Key::M), Mods::default()),
            Some(Action::Screenshot)
        );
    }

    #[test]
    fn a_modifier_alone_counts_only_without_other_input() {
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let mut tap = ModifierTap::default();
        assert_eq!(tap.changed(shift), None);
        assert_eq!(tap.changed(Mods::default()), Some(shift));
        tap.changed(shift);
        tap.other_input();
        assert_eq!(tap.changed(Mods::default()), None);
        assert_eq!(tap.changed(shift), None);
        assert_eq!(tap.changed(Mods::default()), Some(shift));
    }

    #[test]
    fn keys_files_from_before_the_original_view_bind_it_to_c() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.json");
        std::fs::write(&path, r#"{"mute":"Ctrl+K"}"#).unwrap();
        let map = Keymap::load(&path);
        assert_eq!(map.get(Action::ShowOriginal).unwrap().text(), "C");
        assert!(Action::ShowOriginal.held() && !Action::Screenshot.held());
        // A key taken from it leaves it unbound, as for any action.
        let mut map = map;
        map.set(Action::Screenshot, Binding::parse("C"));
        assert_eq!(map.get(Action::ShowOriginal), None);
    }

    #[test]
    fn the_global_setting_is_saved_beside_the_actions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.json");
        let mut map = Keymap::default();
        assert!(!map.global && map.global_bindings().is_empty());
        map.global = true;
        map.set(Action::Mute, Binding::parse("Mouse4"));
        map.save(&path).unwrap();
        let loaded = Keymap::load(&path);
        assert_eq!(loaded, map);
        // Keys only, and never the action that lasts while held.
        let global: Vec<_> = loaded
            .global_bindings()
            .into_iter()
            .map(|(action, ..)| action)
            .collect();
        assert_eq!(
            global,
            [
                Action::Screenshot,
                Action::SwitchOutput,
                Action::SaveReplay,
                Action::SaveShortReplay,
                Action::ToggleRecording,
                Action::MiniPlayer
            ]
        );
    }

    #[test]
    fn missing_actions_keep_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.json");
        std::fs::write(&path, r#"{"mute":"Ctrl+K","screenshot":null}"#).unwrap();
        let map = Keymap::load(&path);
        assert_eq!(map.get(Action::Mute).unwrap().text(), "Ctrl+K");
        assert_eq!(map.get(Action::Screenshot), None);
        assert_eq!(map.get(Action::SaveReplay).unwrap().text(), "F9");
        map.save(&path).unwrap();
        assert_eq!(Keymap::load(&path), map);
    }
}
