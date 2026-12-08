//! How the picture is resampled to the size it has in the window. Nearest
//! neighbour keeps every source pixel sharp and needs no extra pass; the
//! other methods decode the picture into a texture first and rebuild it at
//! the window's size. The shaders are in `src/resample/`.

use serde::{Deserialize, Serialize};

use crate::crt::Columns;
use crate::i18n::Language;

/// The resampling method.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// Each window pixel shows the nearest source pixel.
    #[default]
    Nearest,
    /// Linear blend of the four nearest source pixels.
    Bilinear,
    /// Catmull-Rom cubic over four by four source pixels.
    Bicubic,
    /// Three-lobe Lanczos over six by six source pixels.
    Lanczos,
    /// Rounds pixel-art edges, after Zenju's xBRZ.
    Xbrz,
    /// Pixel-art edges from Sp00kyFox's ScaleFX.
    #[serde(rename = "scalefx")]
    ScaleFx,
    /// AMD FidelityFX Super Resolution 1: edge-adaptive upscaling and
    /// contrast-adaptive sharpening.
    Fsr,
}

impl Method {
    pub const ALL: [Self; 7] = [
        Self::Nearest,
        Self::Bilinear,
        Self::Bicubic,
        Self::Lanczos,
        Self::Xbrz,
        Self::ScaleFx,
        Self::Fsr,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Nearest => lang.text("Nearest", "Vizinho mais próximo"),
            Self::Bilinear => "Bilinear",
            Self::Bicubic => lang.text("Bicubic", "Bicúbico"),
            Self::Lanczos => "Lanczos",
            Self::Xbrz => "xBRZ",
            Self::ScaleFx => "ScaleFX",
            Self::Fsr => "FSR 1",
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Nearest => lang.text("Sharp pixels", "Pixels nítidos"),
            Self::Bilinear => lang.text("Smooth enlargement", "Ampliação suave"),
            Self::Bicubic => lang.text("Smooth, crisper edges", "Suave, bordas mais definidas"),
            Self::Lanczos => lang.text("Sharpest reconstruction", "Reconstrução mais nítida"),
            Self::Xbrz => lang.text("Rounded pixel-art edges", "Pixel art com bordas curvas"),
            Self::ScaleFx => lang.text("Smooth pixel-art slopes", "Pixel art com rampas suaves"),
            Self::Fsr => lang.text(
                "AMD upscaling for 3D and HD",
                "Ampliação da AMD para 3D e HD",
            ),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "nearest" => Self::Nearest,
            "bilinear" => Self::Bilinear,
            "bicubic" => Self::Bicubic,
            "lanczos" => Self::Lanczos,
            "xbrz" => Self::Xbrz,
            "scalefx" => Self::ScaleFx,
            "fsr" => Self::Fsr,
            _ => return None,
        })
    }

    /// Whether the method looks for the edges of pixel art, so it must run
    /// at the game's own resolution.
    pub fn pixel_art(self) -> bool {
        matches!(self, Self::Xbrz | Self::ScaleFx)
    }

    /// Whether the method only enlarges: drawn smaller than the source in
    /// both directions, the picture is averaged instead.
    pub fn enlarges_only(self) -> bool {
        matches!(self, Self::Xbrz | Self::ScaleFx | Self::Fsr)
    }

    /// The smooth shader's kernel: 0 nearest, 1 bilinear, 2 bicubic,
    /// 3 Lanczos.
    pub fn kernel(self) -> f32 {
        match self {
            Self::Nearest => 0.0,
            Self::Bicubic => 2.0,
            Self::Lanczos => 3.0,
            _ => 1.0,
        }
    }
}

/// How many lines the game drew. A capture often holds an older game
/// already scaled up, and the pixel-art methods must find its own pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lines {
    /// One per captured line.
    #[default]
    Source,
    #[serde(rename = "224")]
    L224,
    #[serde(rename = "240")]
    L240,
    #[serde(rename = "480")]
    L480,
}

impl Lines {
    pub const ALL: [Self; 4] = [Self::Source, Self::L224, Self::L240, Self::L480];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Source => lang.text("Source lines", "Linhas da fonte"),
            Self::L224 => "224",
            Self::L240 => "240",
            Self::L480 => "480",
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Source => lang.text("One per captured line", "Uma por linha capturada"),
            Self::L224 => lang.text("SNES and most NES games", "SNES e a maioria do NES"),
            Self::L240 => lang.text("Mega Drive, PS1, Saturn", "Mega Drive, PS1, Saturn"),
            Self::L480 => lang.text("PS2, GameCube, Wii", "PS2, GameCube, Wii"),
        }
    }

    /// The game's line count in a picture of `height` lines.
    pub fn count(self, height: u32) -> u32 {
        let lines = match self {
            Self::Source => height,
            Self::L224 => 224,
            Self::L240 => 240,
            Self::L480 => 480,
        };
        lines.clamp(1, height.max(1))
    }
}

/// How fine FSR's sharpening is, and the pixel grid of the pixel-art
/// methods. Each method keeps its settings while another is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Resample {
    pub method: Method,
    /// The game's lines, for the pixel-art methods.
    pub lines: Lines,
    /// The game's pixels per line, for the pixel-art methods.
    pub columns: Columns,
    /// FSR's sharpening, 0 to 100 percent.
    pub sharpness: i32,
    /// Smooths stair-stepped edges with FXAA before the method enlarges
    /// the picture.
    pub fxaa: bool,
}

impl Default for Resample {
    fn default() -> Self {
        Self {
            method: Method::Nearest,
            lines: Lines::Source,
            columns: Columns::Auto,
            sharpness: 80,
            fxaa: false,
        }
    }
}

impl Resample {
    pub const SHARPNESS: std::ops::RangeInclusive<i32> = 0..=100;

    /// The settings to draw with when the picture's visible `source`
    /// region is drawn at `output` size: drawn smaller in either direction,
    /// the resampling passes average the source pixels each screen pixel
    /// covers, and a method that only enlarges gives way to bilinear's
    /// average when it is smaller in both. `None` when the video shader
    /// draws the picture directly.
    pub fn for_size(self, source: (u32, u32), output: (f32, f32)) -> Option<Self> {
        let narrower = output.0 < source.0 as f32 - 0.5;
        let shorter = output.1 < source.1 as f32 - 0.5;
        if narrower && shorter && self.method.enlarges_only() {
            return Some(Self {
                method: Method::Bilinear,
                ..self
            });
        }
        (self.active().is_some() || narrower || shorter).then_some(self)
    }

    /// The method, when it or FXAA needs its own passes.
    pub fn active(self) -> Option<Method> {
        (self.method != Method::Nearest || self.fxaa).then_some(self.method)
    }

    /// The size the picture is resampled from, for a visible region of
    /// `width` × `height` source pixels: the game's own pixels for the
    /// pixel-art methods, otherwise every source pixel.
    pub fn grid(self, width: u32, height: u32) -> (u32, u32) {
        if !self.method.pixel_art() {
            return (width.max(1), height.max(1));
        }
        let lines = self.lines.count(height);
        let columns = self.columns.count().map_or_else(
            || (u64::from(width) * u64::from(lines)).div_ceil(u64::from(height.max(1))),
            u64::from,
        );
        (columns.clamp(1, u64::from(width.max(1))) as u32, lines)
    }

    /// RCAS's sharpening weight: at 100% none of it is held back, and each
    /// 50% less halves it, as AMD's stops do.
    pub fn rcas_sharpness(self) -> f32 {
        let percent = self
            .sharpness
            .clamp(*Self::SHARPNESS.start(), *Self::SHARPNESS.end());
        let stops = (100 - percent) as f32 / 50.0;
        (-stops).exp2()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_drawn_smaller_is_averaged() {
        let source = (1920, 1080);
        let nearest = Resample::default();
        // Enlarged or at its own size, nearest needs no passes.
        assert_eq!(nearest.for_size(source, (3840.0, 2160.0)), None);
        assert_eq!(nearest.for_size(source, (1920.0, 1080.0)), None);
        // Smaller in either direction, it is averaged in the passes.
        assert_eq!(nearest.for_size(source, (1280.0, 720.0)), Some(nearest));
        assert_eq!(nearest.for_size(source, (1600.0, 1080.0)), Some(nearest));
        // A method that only enlarges gives way to bilinear's average when
        // the picture is smaller both ways, and keeps its place otherwise.
        let fsr = Resample {
            method: Method::Fsr,
            ..Resample::default()
        };
        assert_eq!(
            fsr.for_size(source, (1280.0, 720.0)).map(|r| r.method),
            Some(Method::Bilinear)
        );
        assert_eq!(
            fsr.for_size(source, (1600.0, 1440.0)).map(|r| r.method),
            Some(Method::Fsr)
        );
        assert_eq!(fsr.for_size(source, (3840.0, 2160.0)), Some(fsr));
    }

    #[test]
    fn nearest_is_the_default_and_needs_no_pass() {
        assert_eq!(Resample::default().method, Method::Nearest);
        assert_eq!(Resample::default().active(), None);
        let fxaa = Resample {
            fxaa: true,
            ..Resample::default()
        };
        assert_eq!(fxaa.active(), Some(Method::Nearest));
        let lanczos = Resample {
            method: Method::Lanczos,
            ..Resample::default()
        };
        assert_eq!(lanczos.active(), Some(Method::Lanczos));
    }

    #[test]
    fn pixel_art_runs_at_the_game_resolution() {
        let mut resample = Resample {
            method: Method::Xbrz,
            lines: Lines::L240,
            ..Resample::default()
        };
        // A 240-line game scaled into 1080p, keeping the capture's shape.
        assert_eq!(resample.grid(1920, 1080), (427, 240));
        resample.columns = Columns::C320;
        assert_eq!(resample.grid(1440, 1080), (320, 240));
        // Never more pixels than the capture holds.
        assert_eq!(resample.grid(256, 224), (256, 224));
        resample.lines = Lines::Source;
        resample.columns = Columns::Auto;
        assert_eq!(resample.grid(256, 224), (256, 224));
        // Other methods always take every source pixel.
        resample.method = Method::Bilinear;
        resample.lines = Lines::L240;
        assert_eq!(resample.grid(1920, 1080), (1920, 1080));
    }

    #[test]
    fn fsr_sharpness_follows_amd_stops() {
        let at = |sharpness| {
            Resample {
                sharpness,
                ..Resample::default()
            }
            .rcas_sharpness()
        };
        assert_eq!(at(100), 1.0);
        assert_eq!(at(50), 0.5);
        assert_eq!(at(0), 0.25);
        assert_eq!(at(500), 1.0);
    }

    #[test]
    fn settings_round_trip() {
        let resample = Resample {
            method: Method::ScaleFx,
            lines: Lines::L224,
            columns: Columns::C256,
            sharpness: 40,
            fxaa: true,
        };
        let json = serde_json::to_string(&resample).unwrap();
        assert_eq!(
            json,
            r#"{"method":"scalefx","lines":"224","columns":"256","sharpness":40,"fxaa":true}"#
        );
        assert_eq!(serde_json::from_str::<Resample>(&json).unwrap(), resample);
        assert_eq!(
            serde_json::from_str::<Resample>("{}").unwrap(),
            Resample::default()
        );
    }
}
