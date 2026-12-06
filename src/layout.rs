//! Where the pause menu's tool windows are, saved beside the profile so a
//! pinned frame counter stays in its corner across sessions.

use std::{collections::BTreeMap, fs, io::ErrorKind, path::PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// Each tool window by its key, such as "display".
    #[serde(default)]
    pub windows: BTreeMap<String, WindowLayout>,
    /// Bumped to give every window a fresh place. Not saved.
    #[serde(skip)]
    pub generation: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowLayout {
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub pinned: bool,
    /// The top-left corner as a fraction of the app window, so the layout
    /// follows the window when it changes size.
    #[serde(default)]
    pub position: Option<[f32; 2]>,
    #[serde(default)]
    pub width: Option<f32>,
    /// The most height the window takes, when it is less than the screen
    /// allows. Without it the window follows its content.
    #[serde(default)]
    pub height: Option<f32>,
}

impl Layout {
    pub fn path() -> Result<PathBuf> {
        Ok(crate::setup::Profile::path()?.with_file_name("layout.json"))
    }

    /// The saved layout, or an empty one when there is none or it is unreadable.
    pub fn load() -> Self {
        let Ok(path) = Self::path() else {
            return Self::default();
        };
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                eprintln!("Ignoring the window layout in {}: {error}", path.display());
                Self::default()
            }),
            Err(error) if error.kind() == ErrorKind::NotFound => Self::default(),
            Err(error) => {
                eprintln!("Could not read {}: {error}", path.display());
                Self::default()
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).with_context(|| format!("create {}", folder.display()))?;
        }
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("write {}", temporary.display()))?;
        fs::rename(&temporary, &path).with_context(|| format!("replace {}", path.display()))
    }

    /// A window's state. A window never seen before is open only when
    /// `open_by_default` says so.
    pub fn window(&mut self, key: &str, open_by_default: bool) -> &mut WindowLayout {
        self.windows
            .entry(key.to_owned())
            .or_insert_with(|| WindowLayout {
                open: open_by_default,
                ..WindowLayout::default()
            })
    }

    /// Returns every window to its first place and size, keeping which are
    /// open and pinned.
    pub fn rearrange(&mut self) {
        for window in self.windows.values_mut() {
            window.position = None;
            window.width = None;
            window.height = None;
        }
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn any_pinned(&self) -> bool {
        self.windows
            .values()
            .any(|window| window.open && window.pinned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_ignores_the_generation() {
        let mut layout = Layout::default();
        *layout.window("performance", false) = WindowLayout {
            open: true,
            pinned: true,
            position: Some([0.8, 0.05]),
            width: Some(260.0),
            height: None,
        };
        layout.generation = 3;
        let json = serde_json::to_string(&layout).unwrap();
        let read: Layout = serde_json::from_str(&json).unwrap();
        assert_eq!(read.windows, layout.windows);
        assert_eq!(read.generation, 0);
        assert!(read.any_pinned());
    }

    #[test]
    fn rearranging_keeps_open_windows() {
        let mut layout = Layout::default();
        layout.window("display", true).width = Some(500.0);
        layout.rearrange();
        let display = layout.window("display", false);
        assert!(display.open);
        assert_eq!(display.width, None);
        assert_eq!(layout.generation, 1);
    }
}
