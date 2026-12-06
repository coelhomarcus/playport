//! LCD and handheld looks: the screens of the Game Boy family and a generic
//! retro LCD. Each draws the game's own pixels as cells with a grid between
//! them, treats color the way its screen did, and can leave trails behind
//! moving objects, as slow LCDs did. The grid and the trails are separate
//! settings, so the screen's look can come with clean motion.
//!
//! Written from published descriptions of these screens: the four shades
//! of the original Game Boy, the channel mix emulators publish for the Game
//! Boy Color, and the darker, desaturated gamma of the Game Boy Advance.

use serde::{Deserialize, Serialize};

use crate::i18n::Language;

/// The screen being simulated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Screen {
    /// Four shades of green over the unlit, pale green panel.
    #[default]
    GameBoy,
    /// Four shades of gray with a contrast wheel.
    Pocket,
    /// Washed color, as the unlit color panel showed it.
    Color,
    /// The darker, desaturated panel of the original Advance.
    Advance,
    /// A generic LCD: pixel cells or RGB subpixels, neutral color.
    Generic,
}

impl Screen {
    pub const ALL: [Self; 5] = [
        Self::GameBoy,
        Self::Pocket,
        Self::Color,
        Self::Advance,
        Self::Generic,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::GameBoy => "Game Boy",
            Self::Pocket => "Game Boy Pocket",
            Self::Color => "Game Boy Color",
            Self::Advance => "Game Boy Advance",
            Self::Generic => lang.text("Retro LCD", "LCD retrô"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::GameBoy => lang.text("Green shades, pale panel", "Tons de verde, painel claro"),
            Self::Pocket => lang.text(
                "Gray shades, adjustable contrast",
                "Tons de cinza, contraste ajustável",
            ),
            Self::Color => lang.text("Pixel grid and soft color", "Grade de pixels e cor suave"),
            Self::Advance => lang.text("Darker, calmer color", "Cor mais escura e contida"),
            Self::Generic => lang.text(
                "Pixel cells or RGB subpixels",
                "Células de pixel ou subpixels RGB",
            ),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "gb" => Self::GameBoy,
            "pocket" => Self::Pocket,
            "gbc" => Self::Color,
            "gba" => Self::Advance,
            "lcd" => Self::Generic,
            _ => return None,
        })
    }

    /// The screen's own resolution: columns and lines.
    pub fn native(self) -> Option<(u32, u32)> {
        match self {
            Self::GameBoy | Self::Pocket | Self::Color => Some((160, 144)),
            Self::Advance => Some((240, 160)),
            Self::Generic => None,
        }
    }

    /// Screens with four shades of one color instead of full color.
    pub fn monochrome(self) -> bool {
        matches!(self, Self::GameBoy | Self::Pocket)
    }

    /// Whether the screen changes color, so its strength can be adjusted.
    pub fn treats_color(self) -> bool {
        self != Self::Generic
    }

    /// The shader's number for the screen.
    pub(crate) fn kind(self) -> f32 {
        match self {
            Self::GameBoy => 1.0,
            Self::Pocket => 2.0,
            Self::Color => 3.0,
            Self::Advance => 4.0,
            Self::Generic => 5.0,
        }
    }

    /// The four shades, dark to light, gamma encoded, and the color of the
    /// unlit panel between the pixels.
    pub(crate) fn shades(self) -> ([[f32; 3]; 4], [f32; 3]) {
        match self {
            Self::GameBoy => (
                [
                    [0.11, 0.22, 0.09],
                    [0.25, 0.40, 0.15],
                    [0.53, 0.65, 0.16],
                    [0.64, 0.74, 0.20],
                ],
                [0.67, 0.76, 0.25],
            ),
            Self::Pocket => (
                [
                    [0.09, 0.10, 0.09],
                    [0.33, 0.35, 0.32],
                    [0.60, 0.62, 0.57],
                    [0.80, 0.81, 0.76],
                ],
                [0.83, 0.84, 0.79],
            ),
            Self::Color | Self::Advance | Self::Generic => ([[0.0; 3]; 4], [0.0; 3]),
        }
    }
}

/// How many lines the game drew. A capture often holds a 144 or 160-line
/// game already scaled up to 480, 720 or 1080 lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lines {
    /// The screen's own: 144 for the Game Boy, 160 for the Advance.
    #[default]
    Auto,
    #[serde(rename = "144")]
    L144,
    #[serde(rename = "160")]
    L160,
    #[serde(rename = "240")]
    L240,
    /// One per captured line.
    Source,
}

impl Lines {
    pub const ALL: [Self; 5] = [Self::Auto, Self::L144, Self::L160, Self::L240, Self::Source];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Auto => lang.text("Automatic", "Automático"),
            Self::L144 => "144",
            Self::L160 => "160",
            Self::L240 => "240",
            Self::Source => lang.text("Source lines", "Linhas da fonte"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Auto => lang.text("From the screen", "Pela tela"),
            Self::L144 => "Game Boy, Game Boy Color",
            Self::L160 => "Game Boy Advance",
            Self::L240 => lang.text("8 to 32-bit consoles", "Consoles de 8 a 32 bits"),
            Self::Source => lang.text("One per captured line", "Uma por linha capturada"),
        }
    }

    /// The line count for a source of `height` lines on `screen`.
    pub fn count(self, screen: Screen, height: u32) -> u32 {
        match self {
            Self::Auto => match screen.native() {
                Some((_, lines)) => lines,
                // As the CRT filter counts them.
                None => crate::crt::Lines::Auto.count(height),
            },
            Self::L144 => 144,
            Self::L160 => 160,
            Self::L240 => 240,
            Self::Source => height,
        }
    }
}

/// Game pixels per line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Columns {
    /// Keep the source's shape for the chosen line count, so each cell is
    /// square, as the game's pixels are in a capture scaled evenly.
    #[default]
    Auto,
    #[serde(rename = "160")]
    C160,
    #[serde(rename = "240")]
    C240,
    #[serde(rename = "256")]
    C256,
    #[serde(rename = "320")]
    C320,
}

impl Columns {
    pub const ALL: [Self; 5] = [Self::Auto, Self::C160, Self::C240, Self::C256, Self::C320];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Auto => lang.text("Automatic", "Automático"),
            Self::C160 => "160",
            Self::C240 => "240",
            Self::C256 => "256",
            Self::C320 => "320",
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Auto => lang.text("Square pixels", "Pixels quadrados"),
            Self::C160 => "Game Boy, Game Boy Color",
            Self::C240 => "Game Boy Advance",
            Self::C256 => "NES, SNES, Mega Drive",
            Self::C320 => "PS1, Saturn, Mega Drive",
        }
    }

    pub(crate) fn count(self) -> Option<u32> {
        match self {
            Self::Auto => None,
            Self::C160 => Some(160),
            Self::C240 => Some(240),
            Self::C256 => Some(256),
            Self::C320 => Some(320),
        }
    }
}

/// Settings of the LCD filter. Restoring defaults gives the chosen screen's
/// own, from [`Lcd::for_screen`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lcd {
    pub screen: Screen,
    pub lines: Lines,
    pub columns: Columns,
    /// How strongly the grid between pixels shows, 0 to 100. 0 is none.
    pub grid: i32,
    /// Width of the grid lines, in percent of a pixel, 0 to 40.
    pub spacing: i32,
    /// Contrast of the panel, 50 to 150.
    pub contrast: i32,
    /// Strength of the screen's color treatment, 0 to 100.
    pub color: i32,
    /// How much of the previous frames stays on screen, 0 to 90. 0 keeps
    /// motion clean.
    pub ghosting: i32,
    /// Maps the picture to the screen's four shades, instead of a smooth
    /// ramp between them. For the Game Boy and the Pocket.
    pub four_shades: bool,
    /// Draws each pixel as red, green and blue stripes. For color screens.
    pub subpixels: bool,
}

impl Default for Lcd {
    fn default() -> Self {
        Self::for_screen(Screen::default())
    }
}

impl Lcd {
    pub const GRID: std::ops::RangeInclusive<i32> = 0..=100;
    pub const SPACING: std::ops::RangeInclusive<i32> = 0..=40;
    pub const CONTRAST: std::ops::RangeInclusive<i32> = 50..=150;
    pub const COLOR: std::ops::RangeInclusive<i32> = 0..=100;
    pub const GHOSTING: std::ops::RangeInclusive<i32> = 0..=90;

    /// A screen's own look. The Advance's grid is optional and starts off.
    pub fn for_screen(screen: Screen) -> Self {
        let (grid, spacing, subpixels) = match screen {
            Screen::GameBoy => (60, 12, false),
            Screen::Pocket => (50, 10, false),
            Screen::Color => (45, 10, false),
            Screen::Advance => (0, 10, false),
            Screen::Generic => (70, 15, true),
        };
        Self {
            screen,
            lines: Lines::Auto,
            columns: Columns::Auto,
            grid,
            spacing,
            contrast: 100,
            color: 100,
            ghosting: 0,
            four_shades: true,
            subpixels,
        }
    }

    /// The same settings with the chosen screen's defaults for everything
    /// but the resolution.
    pub fn restored(self) -> Self {
        Self {
            lines: self.lines,
            columns: self.columns,
            ..Self::for_screen(self.screen)
        }
    }

    /// Switches the screen. Settings left at the old screen's defaults take
    /// the new screen's; changed ones stay.
    pub fn switch(&mut self, screen: Screen) {
        let untouched = *self == self.restored();
        self.screen = screen;
        if untouched {
            *self = self.restored();
        }
    }

    /// Game pixels: columns and lines for a `width` × `height` source.
    pub fn grid(self, width: u32, height: u32) -> (u32, u32) {
        crate::crt::grid(
            width,
            height,
            self.lines.count(self.screen, height),
            self.columns.count(),
        )
    }

    /// The share of the previous frame each new frame keeps, 0 to 0.9.
    pub fn persistence(self) -> f32 {
        self.ghosting
            .clamp(*Self::GHOSTING.start(), *Self::GHOSTING.end()) as f32
            / 100.0
    }

    /// The LCD part of the shader settings.
    pub(crate) fn write(self, uniforms: &mut crate::look::Uniforms) {
        let clamp = |value: i32, range: std::ops::RangeInclusive<i32>| {
            value.clamp(*range.start(), *range.end()) as f32 / 100.0
        };
        uniforms.grid[2] = clamp(self.grid, Self::GRID);
        uniforms.grid[3] = clamp(self.spacing, Self::SPACING);
        uniforms.screen = [
            self.screen.kind(),
            clamp(self.color, Self::COLOR),
            clamp(self.contrast, Self::CONTRAST),
            self.persistence(),
        ];
        uniforms.options[0] = f32::from(self.subpixels && !self.screen.monochrome());
        uniforms.options[3] = f32::from(self.four_shades && self.screen.monochrome());
        let (shades, background) = self.screen.shades();
        for (slot, shade) in uniforms.shades.iter_mut().zip(shades) {
            *slot = [shade[0], shade[1], shade[2], 1.0];
        }
        uniforms.background = [
            background[0],
            background[1],
            background[2],
            f32::from(self.screen.monochrome()),
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_find_their_game_pixels() {
        // A Game Boy game scaled to 1080 lines and cropped to its 10:9 area.
        let gb = Lcd::for_screen(Screen::GameBoy);
        assert_eq!(gb.grid(1200, 1080), (160, 144));
        // Uncropped in a 16:9 frame the cells stay square.
        assert_eq!(gb.grid(1920, 1080), (256, 144));
        let gba = Lcd::for_screen(Screen::Advance);
        assert_eq!(gba.grid(1440, 960), (240, 160));
        // Already at its own size.
        assert_eq!(gba.grid(240, 160), (240, 160));
        let generic = Lcd::for_screen(Screen::Generic);
        assert_eq!(generic.grid(1920, 1080), (427, 240));
        assert_eq!(generic.grid(256, 224), (256, 224));
        let fixed = Lcd {
            lines: Lines::L160,
            columns: Columns::C240,
            ..gb
        };
        assert_eq!(fixed.grid(1920, 1080), (240, 160));
        // Never more pixels than the source has.
        let source = Lcd {
            lines: Lines::Source,
            columns: Columns::C320,
            ..gb
        };
        assert_eq!(source.grid(160, 144), (160, 144));
    }

    #[test]
    fn switching_screens_keeps_changed_settings() {
        let mut lcd = Lcd::for_screen(Screen::GameBoy);
        lcd.lines = Lines::L144;
        lcd.switch(Screen::Advance);
        // Untouched settings take the Advance's own, the resolution stays.
        assert_eq!(lcd.grid, 0);
        assert_eq!(lcd.lines, Lines::L144);
        lcd.ghosting = 40;
        lcd.switch(Screen::Generic);
        assert_eq!(lcd.ghosting, 40);
        assert_eq!(lcd.grid, 0);
        assert!(!lcd.subpixels);
        assert_eq!(
            lcd.restored(),
            Lcd {
                lines: Lines::L144,
                ..Lcd::for_screen(Screen::Generic)
            }
        );
    }

    #[test]
    fn grid_and_ghosting_are_separate() {
        let mut uniforms = crate::look::Uniforms::default();
        let lcd = Lcd {
            grid: 0,
            ghosting: 60,
            ..Lcd::for_screen(Screen::Color)
        };
        lcd.write(&mut uniforms);
        assert_eq!(uniforms.grid[2], 0.0);
        assert_eq!(uniforms.screen[3], 0.6);
        let lcd = Lcd {
            grid: 80,
            ghosting: 0,
            ..lcd
        };
        lcd.write(&mut uniforms);
        assert_eq!(uniforms.grid[2], 0.8);
        assert_eq!(uniforms.screen[3], 0.0);
        // Out-of-range values from a hand-edited profile are held in range.
        let wild = Lcd {
            ghosting: 500,
            contrast: -3,
            ..lcd
        };
        wild.write(&mut uniforms);
        assert_eq!(uniforms.screen[3], 0.9);
        assert_eq!(uniforms.screen[2], 0.5);
    }

    #[test]
    fn settings_round_trip() {
        let lcd = Lcd {
            screen: Screen::Pocket,
            lines: Lines::L144,
            columns: Columns::C160,
            grid: 35,
            spacing: 20,
            contrast: 130,
            color: 80,
            ghosting: 45,
            four_shades: false,
            subpixels: true,
        };
        let json = serde_json::to_string(&lcd).unwrap();
        assert_eq!(
            json,
            r#"{"screen":"pocket","lines":"144","columns":"160","grid":35,"spacing":20,"contrast":130,"color":80,"ghosting":45,"four_shades":false,"subpixels":true}"#
        );
        assert_eq!(serde_json::from_str::<Lcd>(&json).unwrap(), lcd);
        assert_eq!(serde_json::from_str::<Lcd>("{}").unwrap(), Lcd::default());
        assert_eq!(Screen::parse("gba"), Some(Screen::Advance));
        assert_eq!(Screen::parse("gameboy"), None);
    }
}
