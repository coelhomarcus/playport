//! Picture filters. One is on at a time, and each keeps its own settings so
//! switching between them loses nothing.

use serde::{Deserialize, Serialize};

use crate::crt::{Crt, Preset};
use crate::i18n::Language;

/// The filter drawn over the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    None,
    /// A tube display: scanlines, phosphor mask and glow.
    Crt,
    /// Restores detail that capture scaling softened.
    Sharpen,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::None, Self::Crt, Self::Sharpen];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::None => lang.text("None", "Nenhum"),
            Self::Crt => "CRT",
            Self::Sharpen => lang.text("Sharpen", "Nitidez"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::None => lang.text("Picture as captured", "Imagem como capturada"),
            Self::Crt => lang.text("Tube display", "Tela de tubo"),
            Self::Sharpen => lang.text(
                "Crisper detail for HD consoles",
                "Detalhes mais nítidos em consoles HD",
            ),
        }
    }
}

/// How strongly the sharpen filter restores edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sharpen {
    /// 0 to 100 percent.
    pub amount: i32,
}

impl Default for Sharpen {
    fn default() -> Self {
        Self { amount: 50 }
    }
}

impl Sharpen {
    pub const RANGE: std::ops::RangeInclusive<i32> = 0..=100;

    /// The shader's weight: at 100% an edge gains one and a half times its
    /// difference from its neighbours.
    pub fn strength(self) -> f32 {
        self.amount.clamp(*Self::RANGE.start(), *Self::RANGE.end()) as f32 / 100.0 * 1.5
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    pub kind: Kind,
    pub crt: Crt,
    pub sharpen: Sharpen,
    /// Saves screenshots without the filter.
    pub plain_screenshots: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            kind: Kind::None,
            crt: Crt {
                preset: Preset::Arcade,
                ..Crt::default()
            },
            sharpen: Sharpen::default(),
            plain_screenshots: false,
        }
    }
}

impl Filters {
    /// Settings from before filters, when the CRT stood alone.
    pub fn from_crt(crt: Crt, plain_screenshots: bool) -> Self {
        let defaults = Self::default();
        Self {
            kind: if crt.enabled() { Kind::Crt } else { Kind::None },
            crt: if crt.enabled() { crt } else { defaults.crt },
            plain_screenshots,
            ..defaults
        }
    }

    /// The CRT settings to draw with, when the CRT filter is on.
    pub fn active_crt(&self) -> Option<Crt> {
        (self.kind == Kind::Crt).then(|| {
            let mut crt = self.crt;
            if !crt.enabled() {
                crt.preset = Preset::Arcade;
            }
            crt
        })
    }

    /// The sharpen weight for the video shader; 0 unless it is the filter.
    pub fn sharpen_strength(&self) -> f32 {
        if self.kind == Kind::Sharpen {
            self.sharpen.strength()
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_crt_settings_become_the_crt_filter() {
        let tube = Crt {
            preset: Preset::Tube,
            ..Crt::default()
        };
        let filters = Filters::from_crt(tube, true);
        assert_eq!(filters.kind, Kind::Crt);
        assert_eq!(filters.active_crt(), Some(tube));
        assert!(filters.plain_screenshots);

        let off = Filters::from_crt(Crt::default(), false);
        assert_eq!(off.kind, Kind::None);
        assert_eq!(off.active_crt(), None);
        assert_eq!(off.sharpen_strength(), 0.0);
    }

    #[test]
    fn each_filter_keeps_its_settings() {
        let mut filters = Filters {
            kind: Kind::Sharpen,
            ..Filters::default()
        };
        filters.crt.preset = Preset::Pvm;
        assert_eq!(filters.active_crt(), None);
        assert_eq!(filters.sharpen_strength(), 0.75);
        filters.kind = Kind::Crt;
        assert_eq!(
            filters.active_crt().map(|crt| crt.preset),
            Some(Preset::Pvm)
        );
        assert_eq!(filters.sharpen_strength(), 0.0);
        let json = serde_json::to_string(&filters).unwrap();
        assert_eq!(serde_json::from_str::<Filters>(&json).unwrap(), filters);
        assert_eq!(
            serde_json::from_str::<Filters>("{}").unwrap(),
            Filters::default()
        );
    }
}
