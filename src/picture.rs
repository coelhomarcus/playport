//! Picture settings applied while decoding: aspect ratio, overscan crop,
//! color adjustments and deinterlacing, and how the picture is resampled to
//! the window.

use serde::{Deserialize, Serialize};

use crate::{i18n::Language, video::Mode};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    #[serde(default)]
    pub aspect: Aspect,
    #[serde(default)]
    pub crop: Crop,
    #[serde(default)]
    pub adjust: Adjust,
    #[serde(default)]
    pub deinterlace: Deinterlace,
    /// Shows the bottom field first when bobbing.
    #[serde(default)]
    pub bottom_field_first: bool,
    /// How the picture is resampled to its size in the window.
    #[serde(default)]
    pub resample: crate::resample::Resample,
    /// How an HDR input becomes the SDR picture.
    #[serde(default)]
    pub tone_map: ToneMap,
    /// Fills the bars beside a picture that does not fill the window with
    /// a blurred copy of it.
    #[serde(default)]
    pub ambient: bool,
    /// Sends each frame to the display as it arrives, so a display with a
    /// variable refresh rate follows the source's own timing.
    #[serde(default)]
    pub as_they_arrive: bool,
}

/// Tone mapping of an HDR input: the brightest light the game sends, in
/// cd/m². Light up to SDR white stays as it is and the rest, up to the peak,
/// is rolled off into the range left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToneMap {
    pub peak: i32,
}

impl Default for ToneMap {
    fn default() -> Self {
        Self { peak: 1000 }
    }
}

impl ToneMap {
    /// The peak is chosen in steps of 100 cd/m².
    pub const STEP: i32 = 100;
    pub const PEAK: std::ops::RangeInclusive<i32> = 400..=4000;

    pub fn clamped(self) -> Self {
        Self {
            peak: self.peak.clamp(*Self::PEAK.start(), *Self::PEAK.end()),
        }
    }

    /// The shader's setting: 0 for an SDR input, the peak for PQ and the
    /// peak negated for HLG.
    pub fn factor(self, transfer: Option<crate::video::HdrTransfer>) -> f32 {
        let peak = self.clamped().peak as f32;
        match transfer {
            None => 0.0,
            Some(crate::video::HdrTransfer::Pq) => peak,
            Some(crate::video::HdrTransfer::Hlg) => -peak,
        }
    }
}

/// The shape of the displayed picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aspect {
    /// The source's own shape, with its pixel aspect ratio.
    #[default]
    Source,
    #[serde(rename = "4:3")]
    R4x3,
    #[serde(rename = "16:9")]
    R16x9,
    /// Square pixels for 256 × 224 consoles such as the SNES.
    #[serde(rename = "8:7")]
    R8x7,
}

impl Aspect {
    pub const ALL: [Self; 4] = [Self::Source, Self::R4x3, Self::R16x9, Self::R8x7];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Source => lang.text("Source", "Da fonte"),
            Self::R4x3 => "4:3",
            Self::R16x9 => "16:9",
            Self::R8x7 => "8:7",
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Source => lang.text("As the input reports", "Como a entrada informa"),
            Self::R4x3 => lang.text("Tube TVs", "TVs de tubo"),
            Self::R16x9 => lang.text("Widescreen", "Tela larga"),
            Self::R8x7 => lang.text("Square pixels for SNES", "Pixels quadrados no SNES"),
        }
    }

    fn ratio(self) -> Option<(f32, f32)> {
        match self {
            Self::Source => None,
            Self::R4x3 => Some((4.0, 3.0)),
            Self::R16x9 => Some((16.0, 9.0)),
            Self::R8x7 => Some((8.0, 7.0)),
        }
    }
}

/// Source pixels removed from each edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crop {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Crop {
    /// The largest crop on one edge: a quarter of that dimension.
    pub fn limit(length: u32) -> u32 {
        length / 4
    }

    /// The visible region as left, top, width and height in source pixels.
    pub fn region(self, width: u32, height: u32) -> [u32; 4] {
        let left = self.left.min(Self::limit(width));
        let right = self.right.min(Self::limit(width));
        let top = self.top.min(Self::limit(height));
        let bottom = self.bottom.min(Self::limit(height));
        [
            left,
            top,
            width.saturating_sub(left + right).max(1),
            height.saturating_sub(top + bottom).max(1),
        ]
    }
}

/// Color adjustments in percent. Brightness is an offset, the others scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adjust {
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub gamma: i32,
}

impl Default for Adjust {
    fn default() -> Self {
        Self {
            brightness: 0,
            contrast: 100,
            saturation: 100,
            gamma: 100,
        }
    }
}

impl Adjust {
    pub const BRIGHTNESS: std::ops::RangeInclusive<i32> = -50..=50;
    pub const CONTRAST: std::ops::RangeInclusive<i32> = 50..=150;
    pub const SATURATION: std::ops::RangeInclusive<i32> = 0..=200;
    pub const GAMMA: std::ops::RangeInclusive<i32> = 50..=200;

    pub fn clamped(self) -> Self {
        Self {
            brightness: self
                .brightness
                .clamp(*Self::BRIGHTNESS.start(), *Self::BRIGHTNESS.end()),
            contrast: self
                .contrast
                .clamp(*Self::CONTRAST.start(), *Self::CONTRAST.end()),
            saturation: self
                .saturation
                .clamp(*Self::SATURATION.start(), *Self::SATURATION.end()),
            gamma: self.gamma.clamp(*Self::GAMMA.start(), *Self::GAMMA.end()),
        }
    }

    /// Brightness offset, contrast, saturation and gamma as shader factors.
    pub fn factors(self) -> [f32; 4] {
        let adjust = self.clamped();
        [
            adjust.brightness as f32 / 100.0,
            adjust.contrast as f32 / 100.0,
            adjust.saturation as f32 / 100.0,
            adjust.gamma as f32 / 100.0,
        ]
    }
}

/// Removes the comb pattern of interlaced video delivered as whole frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deinterlace {
    #[default]
    Off,
    /// Averages the two fields of each frame.
    Blend,
    /// Shows each field on its own, half a frame apart.
    Bob,
    /// Bob where the picture moves and both fields woven where it stands
    /// still, found by comparing each frame with the one before.
    Adaptive,
}

impl Deinterlace {
    pub const ALL: [Self; 4] = [Self::Off, Self::Blend, Self::Bob, Self::Adaptive];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Off => lang.text("Off", "Desligado"),
            Self::Blend => lang.text("Blend", "Mesclar"),
            Self::Bob => "Bob",
            Self::Adaptive => lang.text("Adaptive", "Adaptativo"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Off => lang.text("Progressive video", "Vídeo progressivo"),
            Self::Blend => lang.text("Steady, softer motion", "Estável, movimento suave"),
            Self::Bob => lang.text("Sharpest motion", "Movimento mais nítido"),
            Self::Adaptive => lang.text(
                "Full detail when still, bob in motion",
                "Detalhe total parado, bob em movimento",
            ),
        }
    }

    pub fn shader_mode(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Blend => 1.0,
            Self::Bob => 2.0,
            Self::Adaptive => 3.0,
        }
    }

    /// Whether each field shows on its own, the second half a frame after
    /// the first.
    pub fn bobs(self) -> bool {
        matches!(self, Self::Bob | Self::Adaptive)
    }
}

impl Picture {
    /// The visible region of `mode` as left, top, width and height.
    pub fn region(&self, mode: &Mode) -> [u32; 4] {
        self.crop.region(mode.width, mode.height)
    }

    /// Width and height of the displayed picture in source lines, before
    /// fitting it to the window.
    pub fn shape(&self, mode: &Mode) -> [f32; 2] {
        let [_, _, width, height] = self.region(mode);
        let (width, height) = (width as f32, height as f32);
        match self.aspect.ratio() {
            Some((x, y)) => [height * x / y, height],
            None => {
                let (horizontal, vertical) = mode.pixel_aspect.unwrap_or((1, 1));
                [width * horizontal as f32 / vertical as f32, height]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_keeps_most_of_the_picture() {
        let crop = Crop {
            left: 8,
            top: 500,
            right: 0,
            bottom: 2,
        };
        assert_eq!(crop.region(720, 480), [8, 120, 712, 358]);
        assert_eq!(Crop::default().region(1920, 1080), [0, 0, 1920, 1080]);
    }

    #[test]
    fn aspect_follows_the_cropped_height() -> anyhow::Result<()> {
        let mode = Mode {
            width: 1920,
            height: 1080,
            packing: crate::video::Packing::Nv12,
            rate: crate::video::Rate::new(60, 1)?,
            color: Default::default(),
            pixel_aspect: Some((1, 1)),
        };
        let mut picture = Picture {
            aspect: Aspect::R8x7,
            ..Picture::default()
        };
        assert_eq!(picture.shape(&mode), [1080.0 * 8.0 / 7.0, 1080.0]);
        picture.aspect = Aspect::Source;
        picture.crop.top = 60;
        assert_eq!(picture.shape(&mode), [1920.0, 1020.0]);
        Ok(())
    }

    #[test]
    fn adjustments_default_to_no_change() {
        assert_eq!(Adjust::default().factors(), [0.0, 1.0, 1.0, 1.0]);
        let json = serde_json::to_string(&Picture::default()).unwrap();
        assert_eq!(
            serde_json::from_str::<Picture>(&json).unwrap(),
            Picture::default()
        );
        assert_eq!(
            serde_json::from_str::<Picture>("{}").unwrap(),
            Picture::default()
        );
    }
}
