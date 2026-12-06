//! Picture filters. One is on at a time, and each keeps its own settings so
//! switching between them loses nothing.

use serde::{Deserialize, Serialize};

use crate::art::Art;
use crate::crt::{Crt, Preset};
use crate::grade::Grade;
use crate::i18n::Language;
use crate::lcd::Lcd;
use crate::look::Look;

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
    /// A handheld or retro LCD: pixel grid, screen color and trails.
    Lcd,
    /// A 3D color LUT: a built-in preset or a `.cube` file.
    Grade,
    /// Cartoon, posterize, palettes, dithering and monochrome.
    Art,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Crt,
        Self::Lcd,
        Self::Grade,
        Self::Art,
        Self::Sharpen,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::None => lang.text("None", "Nenhum"),
            Self::Crt => "CRT",
            Self::Sharpen => lang.text("Sharpen", "Nitidez"),
            Self::Lcd => lang.text("LCD and handheld", "LCD e portátil"),
            Self::Grade => lang.text("Color LUT", "LUT de cor"),
            Self::Art => lang.text("Artistic", "Artístico"),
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
            Self::Lcd => lang.text(
                "Game Boy screens, LCD grid",
                "Telas de Game Boy, grade de LCD",
            ),
            Self::Grade => lang.text("Presets and .cube files", "Predefinições e arquivos .cube"),
            Self::Art => lang.text(
                "Cartoon, palettes, dithering",
                "Desenho, paletas, pontilhado",
            ),
        }
    }
}

/// One entry of a short list of filters, as the profile page offers them:
/// a filter, with its display or screen for those that have one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    None,
    Crt(Preset),
    Lcd(crate::lcd::Screen),
    Grade(crate::grade::Preset),
    Art(crate::art::Style),
    Sharpen,
}

impl Choice {
    pub fn all() -> Vec<Self> {
        let mut all = vec![Self::None];
        all.extend(Preset::DISPLAYS.map(Self::Crt));
        all.extend(crate::lcd::Screen::ALL.map(Self::Lcd));
        all.extend(crate::grade::Preset::ALL.map(Self::Grade));
        all.extend(crate::art::Style::ALL.map(Self::Art));
        all.push(Self::Sharpen);
        all
    }

    pub fn label(self, lang: Language) -> String {
        match self {
            Self::None => Kind::None.label(lang).to_owned(),
            Self::Crt(preset) => format!("CRT · {}", preset.label(lang)),
            Self::Lcd(screen) => format!("LCD · {}", screen.label(lang)),
            Self::Grade(preset) => format!("LUT · {}", preset.label(lang)),
            Self::Art(style) => format!("{} · {}", Kind::Art.label(lang), style.label(lang)),
            Self::Sharpen => Kind::Sharpen.label(lang).to_owned(),
        }
    }

    /// The entry for the filter that is on.
    pub fn current(filters: &Filters) -> Self {
        match filters.kind {
            Kind::None => Self::None,
            Kind::Crt => Self::Crt(filters.crt.preset),
            Kind::Lcd => Self::Lcd(filters.lcd.screen),
            Kind::Grade => Self::Grade(filters.grade.preset),
            Kind::Art => Self::Art(filters.art.style),
            Kind::Sharpen => Self::Sharpen,
        }
    }

    /// Turns this entry's filter on, keeping its other settings.
    pub fn apply(self, filters: &mut Filters) {
        match self {
            Self::None => filters.kind = Kind::None,
            Self::Crt(preset) => {
                filters.kind = Kind::Crt;
                filters.crt.preset = preset;
            }
            Self::Lcd(screen) => {
                filters.kind = Kind::Lcd;
                filters.lcd.switch(screen);
            }
            Self::Grade(preset) => {
                filters.kind = Kind::Grade;
                filters.grade.preset = preset;
            }
            Self::Art(style) => {
                filters.kind = Kind::Art;
                filters.art.switch(style);
            }
            Self::Sharpen => filters.kind = Kind::Sharpen,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    pub kind: Kind,
    pub crt: Crt,
    pub sharpen: Sharpen,
    pub lcd: Lcd,
    pub grade: Grade,
    pub art: Art,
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
            lcd: Lcd::default(),
            grade: Grade::default(),
            art: Art::default(),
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

    /// The filter drawn by the look passes, when one is on.
    pub fn active_look(&self) -> Option<Look> {
        match self.kind {
            Kind::Lcd => Some(Look::Lcd(self.lcd)),
            // A LUT file that cannot be read leaves the picture as it is;
            // the Filters window says why.
            Kind::Grade => self
                .grade
                .lut()
                .ok()
                .map(|lut| Look::Grade(self.grade.clone(), lut)),
            Kind::Art => Some(Look::Art(self.art)),
            Kind::None | Kind::Crt | Kind::Sharpen => None,
        }
    }

    /// Whether the filter draws the picture with its own passes, instead of
    /// the resampling method.
    pub fn draws_picture(&self) -> bool {
        self.active_crt().is_some() || self.active_look().is_some()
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
        filters.lcd.screen = crate::lcd::Screen::Advance;
        filters.kind = Kind::Lcd;
        assert_eq!(filters.active_crt(), None);
        assert!(filters.draws_picture());
        assert!(matches!(filters.active_look(), Some(Look::Lcd(lcd)) if lcd == filters.lcd));
        filters.kind = Kind::Grade;
        assert!(matches!(filters.active_look(), Some(Look::Grade(..))));
        // A LUT file that cannot be read draws nothing of its own.
        filters.grade.preset = crate::grade::Preset::File;
        assert!(filters.active_look().is_none() && !filters.draws_picture());
        filters.kind = Kind::Art;
        assert!(matches!(filters.active_look(), Some(Look::Art(art)) if art == filters.art));
        let json = serde_json::to_string(&filters).unwrap();
        assert_eq!(serde_json::from_str::<Filters>(&json).unwrap(), filters);
        assert_eq!(
            serde_json::from_str::<Filters>("{}").unwrap(),
            Filters::default()
        );
    }

    #[test]
    fn every_choice_reads_back_as_itself() {
        let mut filters = Filters::default();
        for choice in Choice::all() {
            choice.apply(&mut filters);
            assert_eq!(Choice::current(&filters), choice);
        }
    }

    #[test]
    fn profiles_from_before_the_lcd_filter_still_load() {
        let old = r#"{"kind":"crt","crt":{"preset":"tube"},"sharpen":{"amount":20},"plain_screenshots":true}"#;
        let filters: Filters = serde_json::from_str(old).unwrap();
        assert_eq!(filters.kind, Kind::Crt);
        assert_eq!(filters.sharpen.amount, 20);
        assert_eq!(filters.lcd, Lcd::default());
        assert_eq!(filters.grade, Grade::default());
        assert_eq!(filters.art, Art::default());
        assert!(filters.plain_screenshots);
    }
}
