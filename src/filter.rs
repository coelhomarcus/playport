//! Picture filters. One main filter is on at a time, and each keeps its own
//! settings so switching between them loses nothing. The color LUT is set
//! apart from it, so it can go with any of them.
//!
//! The passes run in a fixed order: the video is decoded, sharpened, its
//! picture controls applied and then graded through the LUT, all in the
//! decode pass; then the resampling method or a screen filter (CRT, LCD or
//! artistic) draws it into the window.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::art::Art;
use crate::crt::{Crt, Preset};
use crate::grade::{Grade, Lut};
use crate::i18n::Language;
use crate::lcd::Lcd;
use crate::look::Look;

/// The main filter drawn over the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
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
    /// Cartoon, posterize, palettes, dithering and monochrome.
    Art,
}

impl Kind {
    pub const ALL: [Self; 5] = [Self::None, Self::Crt, Self::Lcd, Self::Art, Self::Sharpen];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::None => lang.text("None", "Nenhum"),
            Self::Crt => "CRT",
            Self::Sharpen => lang.text("Sharpen", "Nitidez"),
            Self::Lcd => lang.text("LCD and handheld", "LCD e portátil"),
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
            Self::Art => lang.text(
                "Cartoon, palettes, dithering",
                "Desenho, paletas, pontilhado",
            ),
        }
    }
}

/// One entry of a short list of filters, as the profile page offers them:
/// a main filter, with its display or screen for those that have one. The
/// color LUT is picked apart, with [`Filters::lut_preset`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    None,
    Crt(Preset),
    Lcd(crate::lcd::Screen),
    Art(crate::art::Style),
    Sharpen,
}

impl Choice {
    pub fn all() -> Vec<Self> {
        let mut all = vec![Self::None];
        all.extend(Preset::DISPLAYS.map(Self::Crt));
        all.extend(crate::lcd::Screen::ALL.map(Self::Lcd));
        all.extend(crate::art::Style::ALL.map(Self::Art));
        all.push(Self::Sharpen);
        all
    }

    pub fn label(self, lang: Language) -> String {
        match self {
            Self::None => Kind::None.label(lang).to_owned(),
            Self::Crt(preset) => format!("CRT · {}", preset.label(lang)),
            Self::Lcd(screen) => format!("LCD · {}", screen.label(lang)),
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

    /// Contrast-adaptive sharpening's sharpness, 0 to 1; 0 leaves the
    /// picture as captured.
    pub fn strength(self) -> f32 {
        self.amount.clamp(*Self::RANGE.start(), *Self::RANGE.end()) as f32 / 100.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Saved")]
pub struct Filters {
    /// The main filter.
    pub kind: Kind,
    /// Whether the color LUT grades the picture, with any main filter.
    pub lut: bool,
    /// Whether the LUT grades the picture the CRT, LCD or artistic filter
    /// drew, instead of the picture they start from.
    pub lut_last: bool,
    pub crt: Crt,
    pub sharpen: Sharpen,
    pub lcd: Lcd,
    pub grade: Grade,
    pub art: Art,
    /// Saves screenshots without the filters.
    pub plain_screenshots: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            kind: Kind::None,
            lut: false,
            lut_last: false,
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

/// The main filter as profiles save it. Profiles from before the LUT stood
/// apart saved it as the filter, `grade`.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SavedKind {
    #[default]
    None,
    Crt,
    Sharpen,
    Lcd,
    Grade,
    Art,
}

/// Filters as profiles save them, read field by field so that a missing
/// one keeps its default.
#[derive(Deserialize)]
#[serde(default)]
struct Saved {
    kind: SavedKind,
    lut: bool,
    lut_last: bool,
    crt: Crt,
    sharpen: Sharpen,
    lcd: Lcd,
    grade: Grade,
    art: Art,
    plain_screenshots: bool,
}

impl Default for Saved {
    fn default() -> Self {
        let defaults = Filters::default();
        Self {
            kind: SavedKind::None,
            lut: defaults.lut,
            lut_last: defaults.lut_last,
            crt: defaults.crt,
            sharpen: defaults.sharpen,
            lcd: defaults.lcd,
            grade: defaults.grade,
            art: defaults.art,
            plain_screenshots: defaults.plain_screenshots,
        }
    }
}

impl From<Saved> for Filters {
    fn from(saved: Saved) -> Self {
        let kind = match saved.kind {
            SavedKind::None | SavedKind::Grade => Kind::None,
            SavedKind::Crt => Kind::Crt,
            SavedKind::Sharpen => Kind::Sharpen,
            SavedKind::Lcd => Kind::Lcd,
            SavedKind::Art => Kind::Art,
        };
        Self {
            kind,
            lut: saved.lut || matches!(saved.kind, SavedKind::Grade),
            lut_last: saved.lut_last,
            crt: saved.crt,
            sharpen: saved.sharpen,
            lcd: saved.lcd,
            grade: saved.grade,
            art: saved.art,
            plain_screenshots: saved.plain_screenshots,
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

    /// The same settings with every filter and the LUT off, for the
    /// original picture shown while its shortcut is held.
    pub fn original(&self) -> Self {
        Self {
            kind: Kind::None,
            lut: false,
            ..self.clone()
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

    /// The color LUT's look when it is on.
    pub fn lut_preset(&self) -> Option<crate::grade::Preset> {
        self.lut.then_some(self.grade.preset)
    }

    /// Turns the color LUT on with `preset`, or off, keeping the main
    /// filter and the LUT's other settings.
    pub fn set_lut_preset(&mut self, preset: Option<crate::grade::Preset>) {
        self.lut = preset.is_some();
        if let Some(preset) = preset {
            self.grade.preset = preset;
        }
    }

    /// Whether the retro handheld LUT draws its own grid: when it is on
    /// with no main filter.
    fn handheld_grid(&self) -> bool {
        self.lut
            && self.kind == Kind::None
            && self.grade.preset == crate::grade::Preset::RetroHandheld
    }

    /// The filter drawn by the look passes, when one is on.
    pub fn active_look(&self) -> Option<Look> {
        match self.kind {
            Kind::Lcd => Some(Look::Lcd(self.lcd)),
            Kind::Art => Some(Look::Art(self.art)),
            // The retro handheld LUT alone grades behind its grid, in the
            // look passes.
            Kind::None if self.handheld_grid() => self
                .grade
                .lut()
                .ok()
                .map(|lut| Look::Grade(self.grade.clone(), lut)),
            Kind::None | Kind::Crt | Kind::Sharpen => None,
        }
    }

    /// The LUT the decode pass grades with, before the resampling method
    /// or the screen filter. A LUT file that cannot be read leaves the
    /// picture as it is; the Filters window says why.
    pub fn active_lut(&self) -> Option<(&Grade, Arc<Lut>)> {
        if !self.lut || self.handheld_grid() {
            return None;
        }
        self.grade.lut().ok().map(|lut| (&self.grade, lut))
    }

    /// Whether the LUT grades after the filter that draws the picture: on,
    /// asked to go last, and with a CRT, LCD or artistic filter to follow.
    pub fn grades_last(&self) -> bool {
        self.lut_last
            && self.kind != Kind::None
            && self.draws_picture()
            && self.active_lut().is_some()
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
    fn the_lut_goes_last_only_after_a_screen_filter() {
        let mut filters = Filters {
            lut: true,
            lut_last: true,
            ..Filters::default()
        };
        assert!(!filters.grades_last(), "no filter to follow");
        filters.kind = Kind::Sharpen;
        assert!(!filters.grades_last(), "sharpening is in the decode pass");
        for kind in [Kind::Crt, Kind::Lcd, Kind::Art] {
            filters.kind = kind;
            assert!(filters.grades_last());
        }
        filters.lut_last = false;
        assert!(!filters.grades_last());
        filters.lut_last = true;
        let saved = serde_json::to_string(&filters).unwrap();
        let read: Filters = serde_json::from_str(&saved).unwrap();
        assert!(read.lut_last);
        let older: Filters = serde_json::from_str(r#"{"kind":"crt","lut":true}"#).unwrap();
        assert!(!older.lut_last);
    }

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
        assert_eq!(filters.sharpen_strength(), 0.5);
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
        // The LUT goes with the main filter, graded in the decode pass.
        filters.lut = true;
        assert!(filters.active_lut().is_some());
        assert!(matches!(filters.active_look(), Some(Look::Lcd(_))));
        // A LUT file that cannot be read grades nothing.
        filters.grade.preset = crate::grade::Preset::File;
        assert!(filters.active_lut().is_none());
        filters.grade.preset = crate::grade::Preset::Warm;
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
        // The LUT is picked apart and keeps the main filter.
        Choice::Crt(Preset::Pvm).apply(&mut filters);
        for preset in crate::grade::Preset::ALL {
            filters.set_lut_preset(Some(preset));
            assert_eq!(filters.lut_preset(), Some(preset));
            assert_eq!(Choice::current(&filters), Choice::Crt(Preset::Pvm));
        }
        filters.set_lut_preset(None);
        assert_eq!(filters.lut_preset(), None);
        assert_eq!(filters.grade.preset, crate::grade::Preset::File);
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

    #[test]
    fn the_lut_goes_with_every_main_filter() {
        let mut filters = Filters {
            lut: true,
            ..Filters::default()
        };
        for kind in Kind::ALL {
            filters.kind = kind;
            let (grade, _) = filters.active_lut().expect("the LUT grades");
            assert_eq!(grade.preset, crate::grade::Preset::Warm);
        }
        // Sharpen stays in the decode pass, before the LUT.
        filters.kind = Kind::Sharpen;
        assert!(filters.sharpen_strength() > 0.0 && !filters.draws_picture());
        // The CRT draws the graded picture.
        filters.kind = Kind::Crt;
        assert!(filters.active_crt().is_some() && filters.active_lut().is_some());
        // Alone, the retro handheld LUT grades behind its grid in the look
        // passes, and not twice.
        filters.kind = Kind::None;
        filters.grade.preset = crate::grade::Preset::RetroHandheld;
        assert!(matches!(filters.active_look(), Some(Look::Grade(..))));
        assert!(filters.active_lut().is_none());
        // With a main filter it only grades.
        filters.kind = Kind::Crt;
        assert!(filters.active_look().is_none() && filters.active_lut().is_some());
        filters.lut = false;
        assert!(filters.active_lut().is_none());
    }

    #[test]
    fn the_original_picture_draws_nothing_of_the_filters() {
        for kind in Kind::ALL {
            let filters = Filters {
                kind,
                lut: true,
                ..Filters::default()
            };
            let original = filters.original();
            assert!(original.active_crt().is_none() && original.active_look().is_none());
            assert!(original.active_lut().is_none() && original.sharpen_strength() == 0.0);
            assert!(!original.draws_picture());
            // Only what is drawn changes: the settings stay for afterwards.
            assert_eq!(original.grade, filters.grade);
        }
    }

    #[test]
    fn profiles_with_the_lut_as_the_filter_keep_it_on() {
        let old =
            r#"{"kind":"grade","grade":{"preset":"cinema","strength":60},"sharpen":{"amount":30}}"#;
        let filters: Filters = serde_json::from_str(old).unwrap();
        assert_eq!(filters.kind, Kind::None);
        assert!(filters.lut);
        assert_eq!(filters.grade.preset, crate::grade::Preset::Cinema);
        assert_eq!(filters.grade.strength, 60);
        assert_eq!(filters.sharpen.amount, 30);
        assert_eq!(Choice::current(&filters), Choice::None);
        assert_eq!(filters.lut_preset(), Some(crate::grade::Preset::Cinema));
        // Saved again, the LUT is its own setting next to the main filter.
        let json: serde_json::Value = serde_json::to_value(&filters).unwrap();
        assert_eq!(json["kind"], "none");
        assert_eq!(json["lut"], true);
        let combined = Filters {
            kind: Kind::Crt,
            ..filters
        };
        let json = serde_json::to_string(&combined).unwrap();
        assert_eq!(serde_json::from_str::<Filters>(&json).unwrap(), combined);
        // Other filters from before stay off the LUT.
        let crt: Filters = serde_json::from_str(r#"{"kind":"crt"}"#).unwrap();
        assert!(!crt.lut && crt.kind == Kind::Crt);
    }
}
