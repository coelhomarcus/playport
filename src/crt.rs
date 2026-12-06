//! CRT simulation settings: scanlines, phosphor mask and screen curvature.
//! The shader is `crt.wgsl`, written from the ideas in Timothy Lottes'
//! public domain CRT shader.

use bytemuck::{Pod, Zeroable};
use serde::{Deserialize, Serialize};

use crate::i18n::Language;

/// The kind of display being simulated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[default]
    Off,
    /// Arcade monitor: flat, sharp, aperture grille.
    Arcade,
    /// Consumer TV: curved glass, slot mask, softer beam and glow.
    Tube,
    /// Professional monitor: flat, very sharp, strong scanline gaps.
    Pvm,
}

impl Preset {
    /// The display types to pick from once the CRT filter is on.
    pub const DISPLAYS: [Self; 3] = [Self::Arcade, Self::Tube, Self::Pvm];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Off => lang.text("Off", "Desligado"),
            Self::Arcade => lang.text("Arcade monitor", "Monitor de fliperama"),
            Self::Tube => lang.text("Tube TV", "TV de tubo"),
            Self::Pvm => lang.text("Studio monitor", "Monitor de estúdio"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Off => lang.text("Picture as captured", "Imagem como capturada"),
            Self::Arcade => lang.text("Flat and sharp", "Plano e nítido"),
            Self::Tube => lang.text("Curved and soft", "Curvo e suave"),
            Self::Pvm => lang.text("Strong scanlines", "Linhas marcadas"),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "off" => Self::Off,
            "arcade" => Self::Arcade,
            "tube" => Self::Tube,
            "pvm" => Self::Pvm,
            _ => return None,
        })
    }
}

/// How many lines the simulated beam draws. Capture devices often deliver
/// a 240-line game already scaled to 480, 720 or 1080 lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lines {
    #[default]
    Auto,
    #[serde(rename = "240")]
    L240,
    #[serde(rename = "480")]
    L480,
    Native,
}

impl Lines {
    pub const ALL: [Self; 4] = [Self::Auto, Self::L240, Self::L480, Self::Native];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Auto => lang.text("Automatic", "Automático"),
            Self::L240 => "240",
            Self::L480 => "480",
            Self::Native => lang.text("Source lines", "Linhas da fonte"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Auto => lang.text("From the input", "Pela entrada"),
            Self::L240 => lang.text("8 to 32-bit consoles", "Consoles de 8 a 32 bits"),
            Self::L480 => lang.text("PS2, GameCube, Wii", "PS2, GameCube, Wii"),
            Self::Native => lang.text("One per captured line", "Uma por linha capturada"),
        }
    }

    /// The simulated line count for a source of `height` lines.
    pub fn count(self, height: u32) -> u32 {
        let lines = match self {
            Self::Auto if height <= 288 => height,
            Self::Auto if height <= 576 => height / 2,
            Self::Auto | Self::L240 => 240,
            Self::L480 => 480,
            Self::Native => height,
        };
        lines.clamp(1, height.max(1))
    }
}

/// The video connection being simulated. Narrower connections blur color
/// more than brightness, as NTSC did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    #[default]
    Rgb,
    SVideo,
    Composite,
}

impl Signal {
    pub const ALL: [Self; 3] = [Self::Rgb, Self::SVideo, Self::Composite];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::SVideo => lang.text("S-Video", "S-Vídeo"),
            Self::Composite => lang.text("Composite", "Composto"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Rgb => lang.text("Clean colors", "Cores limpas"),
            Self::SVideo => lang.text("Slightly soft color", "Cor levemente suave"),
            Self::Composite => lang.text("Color bleeds at edges", "Cor vaza nas bordas"),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "rgb" => Self::Rgb,
            "s-video" => Self::SVideo,
            "composite" => Self::Composite,
            _ => return None,
        })
    }

    fn kind(self) -> f32 {
        match self {
            Self::Rgb => 0.0,
            Self::SVideo => 1.0,
            Self::Composite => 2.0,
        }
    }
}

/// Picture elements per simulated line. Consoles drew fewer than capture
/// devices deliver, and matching them makes each game pixel one phosphor
/// dot wide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Columns {
    /// Keep the source's shape for the chosen line count.
    #[default]
    Auto,
    #[serde(rename = "256")]
    C256,
    #[serde(rename = "320")]
    C320,
    #[serde(rename = "512")]
    C512,
    #[serde(rename = "640")]
    C640,
}

impl Columns {
    pub const ALL: [Self; 5] = [Self::Auto, Self::C256, Self::C320, Self::C512, Self::C640];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Auto => lang.text("Automatic", "Automático"),
            Self::C256 => "256",
            Self::C320 => "320",
            Self::C512 => "512",
            Self::C640 => "640",
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Auto => lang.text("From the input", "Pela entrada"),
            Self::C256 => "NES, SNES, Mega Drive",
            Self::C320 => "PS1, Saturn, Mega Drive",
            Self::C512 => lang.text("High-resolution modes", "Modos de alta resolução"),
            Self::C640 => "PS2, GameCube, Wii",
        }
    }

    pub(crate) fn count(self) -> Option<u32> {
        match self {
            Self::Auto => None,
            Self::C256 => Some(256),
            Self::C320 => Some(320),
            Self::C512 => Some(512),
            Self::C640 => Some(640),
        }
    }
}

/// Fine adjustments over the chosen display type, in percent of its own
/// look, except `sharpness`, which is a step either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    /// How dark the gaps between scanlines are, 0 to 150.
    pub scanlines: i32,
    /// How strongly the phosphor mask shows, 0 to 150.
    pub mask: i32,
    /// Softer or sharper pixels, -100 to 100.
    pub sharpness: i32,
    /// Glow around bright areas, 0 to 200.
    pub glow: i32,
    /// Bend of the glass, 0 to 200. A flat display has none to scale.
    pub curvature: i32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            scanlines: 100,
            mask: 100,
            sharpness: 0,
            glow: 100,
            curvature: 100,
        }
    }
}

impl Tuning {
    pub const SCANLINES: std::ops::RangeInclusive<i32> = 0..=150;
    pub const MASK: std::ops::RangeInclusive<i32> = 0..=150;
    pub const SHARPNESS: std::ops::RangeInclusive<i32> = -100..=100;
    pub const GLOW: std::ops::RangeInclusive<i32> = 0..=200;
    pub const CURVATURE: std::ops::RangeInclusive<i32> = 0..=200;

    fn clamped(self) -> Self {
        Self {
            scanlines: self
                .scanlines
                .clamp(*Self::SCANLINES.start(), *Self::SCANLINES.end()),
            mask: self.mask.clamp(*Self::MASK.start(), *Self::MASK.end()),
            sharpness: self
                .sharpness
                .clamp(*Self::SHARPNESS.start(), *Self::SHARPNESS.end()),
            glow: self.glow.clamp(*Self::GLOW.start(), *Self::GLOW.end()),
            curvature: self
                .curvature
                .clamp(*Self::CURVATURE.start(), *Self::CURVATURE.end()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crt {
    #[serde(default)]
    pub preset: Preset,
    #[serde(default)]
    pub lines: Lines,
    #[serde(default)]
    pub columns: Columns,
    #[serde(default)]
    pub signal: Signal,
    #[serde(default)]
    pub tuning: Tuning,
    /// Draws each frame as a rolling scan over several display refreshes.
    #[serde(default)]
    pub scan: bool,
}

/// Columns and lines of a simulated grid over a `width` × `height` source:
/// `lines` as given, and `columns` when given, or as many as keep the
/// source's shape. Never more columns than the source has.
pub(crate) fn grid(width: u32, height: u32, lines: u32, columns: Option<u32>) -> (u32, u32) {
    let lines = lines.clamp(1, height.max(1));
    let columns = columns.map_or_else(
        || (u64::from(width) * u64::from(lines)).div_ceil(u64::from(height.max(1))),
        u64::from,
    );
    (columns.clamp(1, u64::from(width.max(1))) as u32, lines)
}

/// Display refreshes per video frame for the rolling scan, when the display
/// refreshes at least twice per frame.
pub fn scan_cycle(display_millihertz: u32, rate: crate::video::Rate) -> Option<u32> {
    let display = f64::from(display_millihertz) / 1000.0;
    let video = f64::from(rate.numerator) / f64::from(rate.denominator);
    // 119.88 Hz shows 59.94 fps in two refreshes.
    let refreshes = (display / video + 0.02).floor();
    (2.0..=16.0)
        .contains(&refreshes)
        .then_some(refreshes as u32)
}

impl Crt {
    pub fn enabled(self) -> bool {
        self.preset != Preset::Off
    }

    /// Simulated columns and lines for a `width` × `height` source. Columns
    /// keep the source's shape.
    pub fn grid(self, width: u32, height: u32) -> (u32, u32) {
        grid(
            width,
            height,
            self.lines.count(height),
            self.columns.count(),
        )
    }

    /// Settings for the pass that reduces the source to the simulated grid.
    pub fn signal_uniforms(self, width: u32, height: u32) -> [f32; 4] {
        let (columns, lines) = self.grid(width, height);
        [columns as f32, lines as f32, self.signal.kind(), 0.0]
    }
}

/// Matches `struct Crt` in `crt.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Uniforms {
    /// Picture rectangle in physical pixels: left, top, width, height.
    pub rect: [f32; 4],
    /// Simulated columns and lines, how deep the scanline gaps are (0 to
    /// 1), then unused.
    pub grid: [f32; 4],
    /// Scanline hardness, pixel hardness, horizontal and vertical curvature.
    pub beam: [f32; 4],
    /// Mask kind (0 none, 1 aperture grille, 2 slot mask), dark and light
    /// levels, and the width of one phosphor stripe in pixels.
    pub mask: [f32; 4],
    /// Brightness gain, glow, corner radius, and 1 to encode sRGB on output.
    pub finish: [f32; 4],
    /// Vignette strength, then unused.
    pub look: [f32; 4],
    /// Refreshes per frame for the rolling scan (1 when off), this refresh's
    /// place in the cycle, then unused.
    pub scan: [f32; 4],
}

impl Uniforms {
    /// Settings for a source of `width` × `height` drawn into `rect`.
    /// `scale_factor` is the display's pixels per point.
    pub fn new(
        crt: Crt,
        width: u32,
        height: u32,
        rect: [f32; 4],
        scale_factor: f32,
        encode_srgb: bool,
    ) -> Self {
        let (columns, lines) = crt.grid(width, height);
        // Stripe width relative to the display density: fine stripes stay
        // one pixel wide, coarse ones grow on high-density displays.
        let stripe = |coarse: bool| {
            let points = if coarse { 1.0 } else { 0.5 };
            (scale_factor * points).round().max(1.0)
        };
        let (mut beam, mut mask, mut finish, look) = match crt.preset {
            Preset::Off | Preset::Arcade => (
                [-10.0, -3.0, 0.0, 0.0],
                [1.0, 0.5, 1.5, stripe(false)],
                [1.3, 0.10, 0.0],
                0.0,
            ),
            Preset::Tube => (
                [-7.5, -2.0, 0.031, 0.041],
                [2.0, 0.55, 1.45, stripe(true)],
                [1.4, 0.18, 0.035],
                0.25,
            ),
            Preset::Pvm => (
                [-14.0, -4.5, 0.0, 0.0],
                [1.0, 0.6, 1.4, stripe(false)],
                [1.4, 0.04, 0.0],
                0.0,
            ),
        };
        // Fine adjustments over the preset.
        let tuning = crt.tuning.clamped();
        let percent = |value: i32| value as f32 / 100.0;
        let scanlines = percent(tuning.scanlines);
        // Past 100% the gaps cannot get deeper, so the lines get thinner.
        beam[0] *= scanlines.max(1.0);
        beam[1] *= 2f32.powf(tuning.sharpness as f32 / 50.0);
        beam[2] *= percent(tuning.curvature);
        beam[3] *= percent(tuning.curvature);
        let strength = percent(tuning.mask);
        mask[1] = (1.0 + (mask[1] - 1.0) * strength).max(0.0);
        mask[2] = 1.0 + (mask[2] - 1.0) * strength;
        // The preset's gain makes up for the light the gaps and the mask
        // take away, so it shrinks with them.
        let darkening = (scanlines.min(1.0) + strength.min(1.0)) / 2.0;
        finish[0] = 1.0 + (finish[0] - 1.0) * darkening;
        finish[1] *= percent(tuning.glow);
        finish[2] *= percent(tuning.curvature).min(1.0);
        Self {
            rect,
            grid: [columns as f32, lines as f32, scanlines.min(1.0), 0.0],
            beam,
            mask,
            finish: [finish[0], finish[1], finish[2], f32::from(encode_srgb)],
            look: [look, 0.0, 0.0, 0.0],
            scan: [1.0, 0.0, 0.0, 0.0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_counts_follow_the_source() {
        assert_eq!(Lines::Auto.count(224), 224);
        assert_eq!(Lines::Auto.count(480), 240);
        assert_eq!(Lines::Auto.count(576), 288);
        assert_eq!(Lines::Auto.count(1080), 240);
        assert_eq!(Lines::L480.count(1080), 480);
        assert_eq!(Lines::L480.count(240), 240);
        assert_eq!(Lines::Native.count(720), 720);
    }

    #[test]
    fn columns_keep_the_source_shape() {
        let crt = Crt {
            preset: Preset::Arcade,
            ..Crt::default()
        };
        assert_eq!(crt.grid(1920, 1080), (427, 240));
        assert_eq!(crt.grid(720, 480), (360, 240));
        assert_eq!(crt.grid(256, 224), (256, 224));
    }

    #[test]
    fn rolling_scan_needs_two_refreshes_per_frame() {
        let rate = |n, d| crate::video::Rate::new(n, d).unwrap();
        assert_eq!(scan_cycle(60_000, rate(60, 1)), None);
        assert_eq!(scan_cycle(120_000, rate(60, 1)), Some(2));
        assert_eq!(scan_cycle(119_880, rate(60_000, 1001)), Some(2));
        assert_eq!(scan_cycle(240_000, rate(60, 1)), Some(4));
        assert_eq!(scan_cycle(144_000, rate(60, 1)), Some(2));
        assert_eq!(scan_cycle(120_000, rate(30, 1)), Some(4));
    }

    #[test]
    fn settings_round_trip() {
        let crt = Crt {
            preset: Preset::Tube,
            lines: Lines::L240,
            columns: Columns::C320,
            signal: Signal::SVideo,
            tuning: Tuning {
                scanlines: 120,
                mask: 40,
                sharpness: -30,
                glow: 0,
                curvature: 150,
            },
            scan: true,
        };
        let json = serde_json::to_string(&crt).unwrap();
        assert_eq!(
            json,
            r#"{"preset":"tube","lines":"240","columns":"320","signal":"s_video","tuning":{"scanlines":120,"mask":40,"sharpness":-30,"glow":0,"curvature":150},"scan":true}"#
        );
        assert_eq!(serde_json::from_str::<Crt>(&json).unwrap(), crt);
        assert_eq!(serde_json::from_str::<Crt>("{}").unwrap(), Crt::default());
        // Profiles from before the adjustments keep the preset's look.
        let old = r#"{"preset":"arcade","lines":"auto","signal":"rgb","scan":false,"plain_screenshots":false}"#;
        assert_eq!(
            serde_json::from_str::<Crt>(old).unwrap().tuning,
            Tuning::default()
        );
    }

    #[test]
    fn console_widths_set_the_columns() {
        let crt = Crt {
            preset: Preset::Arcade,
            columns: Columns::C256,
            ..Crt::default()
        };
        assert_eq!(crt.grid(1920, 1080), (256, 240));
        // Never more columns than the source has.
        let crt = Crt {
            columns: Columns::C640,
            ..crt
        };
        assert_eq!(crt.grid(320, 240), (320, 240));
    }

    #[test]
    fn default_tuning_keeps_the_preset() {
        let crt = Crt {
            preset: Preset::Tube,
            ..Crt::default()
        };
        let uniforms = Uniforms::new(crt, 720, 480, [0.0; 4], 2.0, false);
        assert_eq!(uniforms.beam, [-7.5, -2.0, 0.031, 0.041]);
        assert_eq!(uniforms.finish[..3], [1.4, 0.18, 0.035]);
        assert_eq!(uniforms.grid[2], 1.0);

        // No scanlines and no mask: no gain to make up for them.
        let flat = Crt {
            tuning: Tuning {
                scanlines: 0,
                mask: 0,
                curvature: 0,
                ..Tuning::default()
            },
            ..crt
        };
        let uniforms = Uniforms::new(flat, 720, 480, [0.0; 4], 2.0, false);
        assert_eq!(uniforms.grid[2], 0.0);
        assert_eq!(uniforms.mask[1..3], [1.0, 1.0]);
        assert_eq!(uniforms.finish[0], 1.0);
        assert_eq!(uniforms.beam[2..], [0.0, 0.0]);
    }
}
