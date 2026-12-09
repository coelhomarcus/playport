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
}

/// What a window keeps its distance to along one axis: the left or top edge
/// of the screen, its middle, or the right or bottom edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Anchor {
    #[default]
    Start,
    Center,
    End,
}

/// Where a window sits on the screen, so that one left against an edge stays
/// against it when the app window changes size, and one docked to the bottom
/// keeps its bottom edge when its content grows or shrinks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// Across, then down.
    pub anchor: [Anchor; 2],
    /// How far from the anchor, as a fraction of the screen's width or
    /// height.
    pub offset: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowLayout {
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub place: Option<Place>,
    /// The top-left corner as a fraction of the app window, which is how
    /// layouts saved before `place` kept it. It places the window once and
    /// is not written again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 2]>,
    #[serde(default)]
    pub width: Option<f32>,
    /// The most height the window takes, when it is less than its content
    /// asks for. Without it the window follows its content.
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
    fn round_trips() {
        let mut layout = Layout::default();
        *layout.window("performance", false) = WindowLayout {
            open: true,
            pinned: true,
            place: Some(Place {
                anchor: [Anchor::End, Anchor::Start],
                offset: [0.0, 0.05],
            }),
            position: None,
            width: Some(260.0),
            height: None,
        };
        let json = serde_json::to_string(&layout).unwrap();
        assert!(json.contains(r#""anchor":["end","start"]"#), "{json}");
        assert!(!json.contains("position"), "{json}");
        let read: Layout = serde_json::from_str(&json).unwrap();
        assert_eq!(read.windows, layout.windows);
        assert!(read.any_pinned());
    }

    #[test]
    fn reads_a_layout_saved_before_windows_had_a_place() {
        let json = r#"{"windows":{"display":{"open":true,"pinned":false,
            "position":[0.4,0.2],"width":380.0,"height":null}}}"#;
        let read: Layout = serde_json::from_str(json).unwrap();
        let window = read.windows["display"];
        assert_eq!(window.position, Some([0.4, 0.2]));
        assert_eq!(window.place, None);
        // The old corner is kept until the window is placed from it.
        assert!(serde_json::to_string(&read).unwrap().contains("position"));
    }
}
