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
    pub const ALL: [Self; 4] = [Self::Off, Self::Arcade, Self::Tube, Self::Pvm];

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
            Self::Off => lang.text("The picture as captured.", "A imagem como foi capturada."),
            Self::Arcade => lang.text(
                "Flat and sharp, with an aperture grille.",
                "Plano e nítido, com grade de abertura.",
            ),
            Self::Tube => lang.text(
                "Curved glass, slot mask and a soft glow.",
                "Vidro curvo, máscara de fendas e brilho suave.",
            ),
            Self::Pvm => lang.text(
                "Very sharp, with strong scanlines.",
                "Muito nítido, com linhas marcadas.",
            ),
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
            Self::Auto => lang.text(
                "Half of 480 or 576 lines, 240 for HD inputs.",
                "Metade de 480 ou 576 linhas, 240 para entradas HD.",
            ),
            Self::L240 => lang.text(
                "Most 8, 16 and 32-bit consoles.",
                "A maioria dos consoles de 8, 16 e 32 bits.",
            ),
            Self::L480 => lang.text(
                "PlayStation 2, GameCube, Dreamcast and Wii.",
                "PlayStation 2, GameCube, Dreamcast e Wii.",
            ),
            Self::Native => lang.text(
                "One scanline per captured line.",
                "Uma linha por linha capturada.",
            ),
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
            Self::Rgb => lang.text("Clean, separate colors.", "Cores limpas e separadas."),
            Self::SVideo => lang.text(
                "Sharp detail with slightly soft color.",
                "Detalhes nítidos com cor levemente suave.",
            ),
            Self::Composite => lang.text(
                "Softer picture with color bleeding past edges.",
                "Imagem mais suave, com a cor vazando nas bordas.",
            ),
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crt {
    #[serde(default)]
    pub preset: Preset,
    #[serde(default)]
    pub lines: Lines,
    #[serde(default)]
    pub signal: Signal,
    /// Draws each frame as a rolling scan over several display refreshes.
    #[serde(default)]
    pub scan: bool,
    /// Saves screenshots without the simulation.
    #[serde(default)]
    pub plain_screenshots: bool,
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
        let lines = self.lines.count(height);
        let columns = (u64::from(width) * u64::from(lines)).div_ceil(u64::from(height.max(1)));
        (columns.clamp(1, u64::from(width.max(1))) as u32, lines)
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
    /// Simulated columns and lines, then unused.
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
        let (beam, mask, finish, look) = match crt.preset {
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
        Self {
            rect,
            grid: [columns as f32, lines as f32, 0.0, 0.0],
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
            signal: Signal::SVideo,
            scan: true,
            plain_screenshots: true,
        };
        let json = serde_json::to_string(&crt).unwrap();
        assert_eq!(
            json,
            r#"{"preset":"tube","lines":"240","signal":"s_video","scan":true,"plain_screenshots":true}"#
        );
        assert_eq!(serde_json::from_str::<Crt>(&json).unwrap(), crt);
        assert_eq!(serde_json::from_str::<Crt>("{}").unwrap(), Crt::default());
    }
}
