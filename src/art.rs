//! Artistic filters: cartoon edges and flat color, posterized tones, a
//! limited palette, ordered dithering and monochrome screens. Each works on
//! the game's own pixels when its resolution is given, so a dither pattern
//! or a palette swap lands on whole game pixels.

use serde::{Deserialize, Serialize};

use crate::i18n::Language;
use crate::lcd::{Columns, Lines, Screen};

/// The artistic filter's style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    /// Dark outlines along edges and flat areas of color.
    #[default]
    Cartoon,
    /// Fewer tones per channel.
    Posterize,
    /// Every pixel takes the nearest color of a small palette.
    Palette,
    /// Few tones per channel, with ordered patterns for the ones between.
    Dither,
    /// One color in shades from black, as monochrome monitors showed.
    Monochrome,
}

impl Style {
    pub const ALL: [Self; 5] = [
        Self::Cartoon,
        Self::Posterize,
        Self::Palette,
        Self::Dither,
        Self::Monochrome,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Cartoon => lang.text("Cartoon", "Desenho"),
            Self::Posterize => lang.text("Posterize", "Posterizar"),
            Self::Palette => lang.text("Limited palette", "Paleta limitada"),
            Self::Dither => lang.text("Retro dithering", "Pontilhado retrô"),
            Self::Monochrome => lang.text("Monochrome", "Monocromático"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Cartoon => lang.text("Outlines and flat color", "Contornos e cor chapada"),
            Self::Posterize => lang.text("Fewer tones", "Menos tons"),
            Self::Palette => lang.text("Colors of a chosen palette", "Cores de uma paleta"),
            Self::Dither => lang.text(
                "Patterns for tones between",
                "Padrões para tons intermediários",
            ),
            Self::Monochrome => lang.text(
                "Green, amber, gray or your color",
                "Verde, âmbar, cinza ou sua cor",
            ),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "cartoon" => Self::Cartoon,
            "posterize" => Self::Posterize,
            "palette" => Self::Palette,
            "dither" => Self::Dither,
            "mono" => Self::Monochrome,
            _ => return None,
        })
    }

    fn kind(self) -> f32 {
        match self {
            Self::Cartoon => 1.0,
            Self::Posterize => 2.0,
            Self::Palette => 3.0,
            Self::Dither => 4.0,
            Self::Monochrome => 5.0,
        }
    }
}

/// The colors a limited palette offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Palette {
    /// The four greens of the Game Boy look.
    #[default]
    Handheld,
    /// Black, cyan, magenta and white, as early PC graphics drew.
    Cga,
    /// The sixteen colors of later PC graphics.
    Ega,
    /// Four grays.
    Gray,
    /// Six browns from dark to cream.
    Sepia,
}

impl Palette {
    pub const ALL: [Self; 5] = [
        Self::Handheld,
        Self::Cga,
        Self::Ega,
        Self::Gray,
        Self::Sepia,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Handheld => lang.text("Handheld green", "Verde de portátil"),
            Self::Cga => "CGA",
            Self::Ega => "EGA",
            Self::Gray => lang.text("Four grays", "Quatro cinzas"),
            Self::Sepia => lang.text("Sepia", "Sépia"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Handheld => lang.text("4 greens", "4 verdes"),
            Self::Cga => lang.text(
                "Black, cyan, magenta, white",
                "Preto, ciano, magenta, branco",
            ),
            Self::Ega => lang.text("16 colors", "16 cores"),
            Self::Gray => lang.text("4 shades", "4 tons"),
            Self::Sepia => lang.text("6 browns", "6 marrons"),
        }
    }

    /// The palette's colors, gamma encoded, 16 at most.
    pub fn colors(self) -> Vec<[f32; 3]> {
        let hex =
            |value: u32| [value >> 16, value >> 8, value].map(|byte| (byte & 0xff) as f32 / 255.0);
        match self {
            Self::Handheld => Screen::GameBoy.shades().0.to_vec(),
            Self::Cga => [0x000000, 0x55ffff, 0xff55ff, 0xffffff].map(hex).to_vec(),
            Self::Ega => [
                0x000000, 0x0000aa, 0x00aa00, 0x00aaaa, 0xaa0000, 0xaa00aa, 0xaa5500, 0xaaaaaa,
                0x555555, 0x5555ff, 0x55ff55, 0x55ffff, 0xff5555, 0xff55ff, 0xffff55, 0xffffff,
            ]
            .map(hex)
            .to_vec(),
            Self::Gray => [0x000000, 0x555555, 0xaaaaaa, 0xffffff].map(hex).to_vec(),
            Self::Sepia => [0x2b1d0e, 0x4e3620, 0x7a5636, 0xa67c52, 0xcfae84, 0xf3e3c3]
                .map(hex)
                .to_vec(),
        }
    }
}

/// The color of a monochrome screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tint {
    #[default]
    Green,
    Amber,
    Gray,
    /// The color in [`Art::custom`].
    Custom,
}

impl Tint {
    pub const ALL: [Self; 4] = [Self::Green, Self::Amber, Self::Gray, Self::Custom];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Green => lang.text("Green", "Verde"),
            Self::Amber => lang.text("Amber", "Âmbar"),
            Self::Gray => lang.text("Gray", "Cinza"),
            Self::Custom => lang.text("Custom", "Personalizado"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Green => lang.text("Green phosphor terminal", "Terminal de fósforo verde"),
            Self::Amber => lang.text("Amber phosphor terminal", "Terminal de fósforo âmbar"),
            Self::Gray => lang.text("White phosphor", "Fósforo branco"),
            Self::Custom => lang.text("A color you pick", "Uma cor à sua escolha"),
        }
    }
}

/// The ordered dither pattern: a Bayer matrix of this many pixels a side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    #[serde(rename = "2")]
    Two,
    #[default]
    #[serde(rename = "4")]
    Four,
    #[serde(rename = "8")]
    Eight,
}

impl Pattern {
    pub const ALL: [Self; 3] = [Self::Two, Self::Four, Self::Eight];

    pub fn label(self) -> &'static str {
        match self {
            Self::Two => "2 × 2",
            Self::Four => "4 × 4",
            Self::Eight => "8 × 8",
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Two => lang.text(
                "Coarse, few in-between tones",
                "Grosso, poucos tons intermediários",
            ),
            Self::Four => lang.text("Classic crosshatch", "Hachura clássica"),
            Self::Eight => lang.text("Fine, smooth gradients", "Fino, gradientes suaves"),
        }
    }

    pub fn size(self) -> u32 {
        match self {
            Self::Two => 2,
            Self::Four => 4,
            Self::Eight => 8,
        }
    }
}

/// Settings of the artistic filter. Restoring defaults gives the chosen
/// style's own, from [`Art::for_style`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Art {
    pub style: Style,
    /// Game lines and pixels per line the filter works on. Source lines
    /// work on every captured pixel.
    pub lines: Lines,
    pub columns: Columns,
    /// Tones per channel, 2 to 8, for cartoon, posterize and dithering.
    pub levels: i32,
    /// How dark the cartoon outlines are, 0 to 100.
    pub edges: i32,
    pub palette: Palette,
    /// Dithers between the palette's colors.
    pub dither: bool,
    pub pattern: Pattern,
    pub tint: Tint,
    /// The custom monochrome color, sRGB.
    pub custom: [u8; 3],
}

impl Default for Art {
    fn default() -> Self {
        Self::for_style(Style::default())
    }
}

impl Art {
    pub const LEVELS: std::ops::RangeInclusive<i32> = 2..=8;
    pub const EDGES: std::ops::RangeInclusive<i32> = 0..=100;
    /// The game resolutions offered: automatic lines belong to screens.
    pub const LINES: [Lines; 4] = [Lines::Source, Lines::L144, Lines::L160, Lines::L240];

    pub fn for_style(style: Style) -> Self {
        Self {
            style,
            lines: Lines::Source,
            columns: Columns::Auto,
            levels: match style {
                Style::Cartoon => 6,
                Style::Dither => 2,
                _ => 4,
            },
            edges: 70,
            palette: Palette::Handheld,
            dither: true,
            pattern: Pattern::Four,
            tint: Tint::Green,
            custom: [255, 120, 200],
        }
    }

    /// The same settings with the chosen style's defaults for everything
    /// but the resolution.
    pub fn restored(self) -> Self {
        Self {
            lines: self.lines,
            columns: self.columns,
            ..Self::for_style(self.style)
        }
    }

    /// Switches the style. Settings left at the old style's defaults take
    /// the new style's; changed ones stay.
    pub fn switch(&mut self, style: Style) {
        let untouched = *self == self.restored();
        self.style = style;
        if untouched {
            *self = self.restored();
        }
    }

    /// Pixels the filter works on: columns and lines for a `width` ×
    /// `height` source.
    pub fn grid(self, width: u32, height: u32) -> (u32, u32) {
        crate::crt::grid(
            width,
            height,
            self.lines.count(Screen::Generic, height),
            self.columns.count(),
        )
    }

    /// The monochrome color, gamma encoded.
    pub fn tint_color(self) -> [f32; 3] {
        match self.tint {
            Tint::Green => [0.25, 1.0, 0.35],
            Tint::Amber => [1.0, 0.69, 0.12],
            Tint::Gray => [1.0, 1.0, 1.0],
            Tint::Custom => self.custom.map(|c| f32::from(c) / 255.0),
        }
    }

    /// The artistic part of the shader settings.
    pub(crate) fn write(self, uniforms: &mut crate::look::Uniforms) {
        let levels = self
            .levels
            .clamp(*Self::LEVELS.start(), *Self::LEVELS.end());
        let edges = self.edges.clamp(*Self::EDGES.start(), *Self::EDGES.end());
        let palette = self.palette.colors();
        // A dither between palette colors spreads by about the gap between
        // neighbouring colors.
        let spread = match self.style {
            Style::Palette if self.dither => 0.6 / (palette.len() as f32).sqrt(),
            _ => 0.0,
        };
        uniforms.art = [
            self.style.kind(),
            levels as f32,
            edges as f32 / 100.0,
            spread,
        ];
        let [r, g, b] = self.tint_color();
        uniforms.tint = [r, g, b, 1.0];
        uniforms.palette_size = [palette.len() as f32, self.pattern.size() as f32, 0.0, 0.0];
        for (slot, [r, g, b]) in uniforms.palette.iter_mut().zip(palette) {
            *slot = [r, g, b, 1.0];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_keep_changed_settings_when_switched() {
        let mut art = Art::for_style(Style::Posterize);
        art.lines = Lines::L240;
        art.switch(Style::Cartoon);
        assert_eq!(art.levels, 6);
        assert_eq!(art.lines, Lines::L240);
        art.levels = 3;
        art.switch(Style::Dither);
        assert_eq!(art.levels, 3);
        assert_eq!(art.restored().levels, 2);
        assert_eq!(art.restored().lines, Lines::L240);
    }

    #[test]
    fn the_filter_works_on_game_pixels_when_asked() {
        let art = Art::default();
        assert_eq!(art.grid(1920, 1080), (1920, 1080));
        let game = Art {
            lines: Lines::L240,
            ..art
        };
        assert_eq!(game.grid(1920, 1080), (427, 240));
    }

    #[test]
    fn palettes_fit_the_shader() {
        for palette in Palette::ALL {
            let colors = palette.colors();
            assert!((2..=16).contains(&colors.len()), "{palette:?}");
            assert!(colors.iter().flatten().all(|c| (0.0..=1.0).contains(c)));
        }
        let mut uniforms = crate::look::Uniforms::default();
        Art {
            style: Style::Palette,
            palette: Palette::Ega,
            ..Art::default()
        }
        .write(&mut uniforms);
        assert_eq!(uniforms.palette_size[0], 16.0);
        assert_eq!(uniforms.palette[9], [1.0 / 3.0, 1.0 / 3.0, 1.0, 1.0]);
        assert!((uniforms.art[3] - 0.15).abs() < 1e-6);
        // Out-of-range values from a hand-edited profile are held in range.
        Art {
            levels: 50,
            edges: -4,
            dither: false,
            ..Art::default()
        }
        .write(&mut uniforms);
        assert_eq!(uniforms.art, [1.0, 8.0, 0.0, 0.0]);
    }

    #[test]
    fn settings_round_trip() {
        let art = Art {
            style: Style::Monochrome,
            lines: Lines::L144,
            columns: Columns::C160,
            levels: 5,
            edges: 30,
            palette: Palette::Cga,
            dither: false,
            pattern: Pattern::Eight,
            tint: Tint::Custom,
            custom: [10, 20, 30],
        };
        let json = serde_json::to_string(&art).unwrap();
        assert_eq!(
            json,
            r#"{"style":"monochrome","lines":"144","columns":"160","levels":5,"edges":30,"palette":"cga","dither":false,"pattern":"8","tint":"custom","custom":[10,20,30]}"#
        );
        assert_eq!(serde_json::from_str::<Art>(&json).unwrap(), art);
        assert_eq!(serde_json::from_str::<Art>("{}").unwrap(), Art::default());
        assert_eq!(Style::parse("mono"), Some(Style::Monochrome));
        assert_eq!(art.tint_color(), [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0]);
    }
}
