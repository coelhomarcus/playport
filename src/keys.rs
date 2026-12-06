//! The keyboard shortcuts the user can change, saved as `keys.json` beside the
//! settings. Esc and the mouse gestures stay fixed: Esc always opens and closes
//! the menu, so it can never be lost.

use std::{
    collections::BTreeMap,
    path::Path,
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
    ToggleRecording,
}

impl Action {
    pub const ALL: [Self; 5] = [
        Self::Screenshot,
        Self::Mute,
        Self::SwitchOutput,
        Self::SaveReplay,
        Self::ToggleRecording,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Screenshot => lang.text("Save a screenshot", "Salvar um print da tela"),
            Self::Mute => lang.text("Mute or unmute", "Ativar ou desativar o mudo"),
            Self::SwitchOutput => lang.text("Switch audio output", "Trocar saída de áudio"),
            Self::SaveReplay => lang.text(
                "Save the last 30 or 60 seconds",
                "Salvar os últimos 30 ou 60 segundos",
            ),
            Self::ToggleRecording => {
                lang.text("Start or stop recording", "Iniciar ou parar a gravação")
            }
        }
    }

    fn default_binding(self) -> Binding {
        let key = match self {
            Self::Screenshot => egui::Key::F12,
            Self::Mute => egui::Key::M,
            Self::SwitchOutput => egui::Key::O,
            Self::SaveReplay => egui::Key::F9,
            Self::ToggleRecording => egui::Key::F8,
        };
        Binding {
            key,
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

/// A key with its modifiers, written as text such as `Ctrl+Shift+F9`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: egui::Key,
    pub modifiers: Mods,
}

impl Binding {
    pub fn text(self) -> String {
        let mut text = String::new();
        if self.modifiers.ctrl {
            text.push_str("Ctrl+");
        }
        if self.modifiers.shift {
            text.push_str("Shift+");
        }
        if self.modifiers.alt {
            text.push_str("Alt+");
        }
        text.push_str(self.key.name());
        text
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut modifiers = Mods::default();
        let mut rest = text.trim();
        loop {
            if let Some(after) = rest.strip_prefix("Ctrl+") {
                modifiers.ctrl = true;
                rest = after;
            } else if let Some(after) = rest.strip_prefix("Shift+") {
                modifiers.shift = true;
                rest = after;
            } else if let Some(after) = rest.strip_prefix("Alt+") {
                modifiers.alt = true;
                rest = after;
            } else {
                break;
            }
        }
        let key = egui::Key::from_name(rest)?;
        // Esc belongs to the menu.
        (key != egui::Key::Escape && !is_modifier(key)).then_some(Self { key, modifiers })
    }
}

/// The shortcut of each action; `None` when the user cleared it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    bindings: BTreeMap<Action, Option<Binding>>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            bindings: Action::ALL
                .into_iter()
                .map(|action| (action, Some(action.default_binding())))
                .collect(),
        }
    }
}

impl Keymap {
    /// The saved shortcuts; actions the file leaves out keep their defaults.
    pub fn load(path: &Path) -> Self {
        let saved: BTreeMap<Action, Option<String>> = std::fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        let mut map = Self::default();
        for (action, text) in saved {
            map.bindings
                .insert(action, text.as_deref().and_then(Binding::parse));
        }
        map
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let saved: BTreeMap<Action, Option<String>> = self
            .bindings
            .iter()
            .map(|(action, binding)| (*action, binding.map(Binding::text)))
            .collect();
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

    /// The action bound to `key` with exactly these modifiers.
    pub fn action(&self, key: egui::Key, modifiers: Mods) -> Option<Action> {
        let pressed = Some(Binding { key, modifiers });
        self.bindings
            .iter()
            .find(|(_, binding)| **binding == pressed)
            .map(|(action, _)| *action)
    }
}

struct State {
    keymap: Option<Keymap>,
    /// The action waiting for its new key, while the user picks one.
    capturing: Option<Action>,
    /// Whether a Shortcuts view drew this frame; a capture ends when none did.
    shown: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    keymap: None,
    capturing: None,
    shown: false,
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

pub fn set(keymap: Keymap) {
    state().keymap = Some(keymap);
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
                key,
                modifiers: mods,
            }),
        ),
    }
    set(map);
    set_capturing(None);
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_text_round_trips() {
        let binding = Binding {
            key: egui::Key::F9,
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
    }

    #[test]
    fn setting_a_taken_key_moves_it() {
        let mut map = Keymap::default();
        let m = map.get(Action::Mute);
        map.set(Action::Screenshot, m);
        assert_eq!(map.get(Action::Mute), None);
        assert_eq!(
            map.action(egui::Key::M, Mods::default()),
            Some(Action::Screenshot)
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
