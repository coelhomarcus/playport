//! Color grading with 3D lookup tables: `.cube` files, the format FFmpeg's
//! `lut3d` filter reads, and built-in presets made the same way. A LUT maps
//! each gamma-encoded SDR color to another, so it expects SDR video; HDR
//! previews are shown without it.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::i18n::Language;
use crate::lcd::{Columns, Lines, Screen};

/// The largest `LUT_3D_SIZE` accepted. 128³ entries take 8 MB on the GPU;
/// common files are 17, 33 or 65.
pub const MAX_SIZE: usize = 128;

/// A 3D lookup table: `size`³ output colors, red changing fastest, then
/// green, then blue, as `.cube` files list them.
#[derive(Clone, Debug, PartialEq)]
pub struct Lut {
    pub size: usize,
    pub entries: Vec<[f32; 3]>,
    /// The input range the table covers, per channel.
    pub domain: [[f32; 3]; 2],
}

impl Lut {
    /// A table of `size`³ entries from a function of the input color.
    pub fn from_fn(size: usize, color: impl Fn([f32; 3]) -> [f32; 3]) -> Self {
        let step = 1.0 / (size - 1) as f32;
        let mut entries = Vec::with_capacity(size * size * size);
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    entries.push(color([r as f32 * step, g as f32 * step, b as f32 * step]));
                }
            }
        }
        Self {
            size,
            entries,
            domain: [[0.0; 3], [1.0; 3]],
        }
    }

    /// The entry at red, green and blue indices.
    #[cfg(test)]
    pub fn at(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        self.entries[r + self.size * (g + self.size * b)]
    }

    /// Reads a `.cube` file's text. Accepts `TITLE`, `LUT_3D_SIZE`,
    /// `DOMAIN_MIN`, `DOMAIN_MAX`, `LUT_3D_INPUT_RANGE` and comments, and
    /// skips other keywords as FFmpeg does.
    pub fn parse_cube(text: &str) -> Result<Self> {
        let mut size = None;
        let mut domain = [[0.0f32; 3], [1.0f32; 3]];
        let mut entries = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let number = index + 1;
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut words = line.split_whitespace();
            let first = words.next().unwrap_or_default();
            let floats = |words: std::str::SplitWhitespace<'_>, count: usize| -> Result<Vec<f32>> {
                let values = words
                    .map(|word| word.parse::<f32>().ok().filter(|value| value.is_finite()))
                    .collect::<Option<Vec<_>>>()
                    .with_context(|| format!("line {number}: expected numbers"))?;
                ensure!(
                    values.len() == count,
                    "line {number}: expected {count} numbers"
                );
                Ok(values)
            };
            if first.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.')) {
                let size = size.context("the entries come before LUT_3D_SIZE")?;
                let values = floats(line.split_whitespace(), 3)?;
                ensure!(
                    entries.len() < size * size * size,
                    "line {number}: more than {size}³ entries"
                );
                entries.push([values[0], values[1], values[2]]);
                continue;
            }
            match first {
                "LUT_3D_SIZE" => {
                    ensure!(size.is_none(), "line {number}: LUT_3D_SIZE given twice");
                    let value = words
                        .next()
                        .and_then(|word| word.parse::<usize>().ok())
                        .with_context(|| format!("line {number}: LUT_3D_SIZE needs a number"))?;
                    ensure!(
                        (2..=MAX_SIZE).contains(&value),
                        "LUT_3D_SIZE is {value}; PlayPort reads 2 to {MAX_SIZE}"
                    );
                    size = Some(value);
                    entries.reserve(value * value * value);
                }
                "LUT_1D_SIZE" => bail!("this is a 1D LUT; PlayPort reads 3D LUTs"),
                "DOMAIN_MIN" => {
                    let values = floats(words, 3)?;
                    domain[0] = [values[0], values[1], values[2]];
                }
                "DOMAIN_MAX" => {
                    let values = floats(words, 3)?;
                    domain[1] = [values[0], values[1], values[2]];
                }
                "LUT_3D_INPUT_RANGE" => {
                    let values = floats(words, 2)?;
                    domain = [[values[0]; 3], [values[1]; 3]];
                }
                // TITLE and keywords this reader does not use.
                _ => {}
            }
        }
        let size = size.context("there is no LUT_3D_SIZE")?;
        ensure!(
            entries.len() == size * size * size,
            "{} entries for LUT_3D_SIZE {size}, which needs {}",
            entries.len(),
            size * size * size
        );
        ensure!(
            (0..3).all(|channel| domain[1][channel] > domain[0][channel]),
            "DOMAIN_MAX must be above DOMAIN_MIN"
        );
        Ok(Self {
            size,
            entries,
            domain,
        })
    }

    /// Reads a `.cube` file.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        Self::parse_cube(&text)
    }
}

/// The last LUT file read and what came of it, so the window and every
/// frame can ask for it without reading the file again.
type Loaded = Option<(PathBuf, Result<Arc<Lut>, String>)>;
static FILE: Mutex<Loaded> = Mutex::new(None);

/// The LUT in `path`, read once until [`forget`] is called.
pub fn load_file(path: &Path) -> Result<Arc<Lut>, String> {
    let mut loaded = FILE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached, result)) = loaded.as_ref()
        && cached == path
    {
        return result.clone();
    }
    let result = Lut::load(path)
        .map(Arc::new)
        .map_err(|error| format!("{error:#}"));
    *loaded = Some((path.to_owned(), result.clone()));
    result
}

/// Reads LUT files again on their next use, as after an import that may
/// have replaced a file.
pub fn forget() {
    *FILE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// A look to grade with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[default]
    Warm,
    Cool,
    Cinema,
    Neon,
    BlackAndWhite,
    /// Soft handheld color behind an LCD grid.
    RetroHandheld,
    /// The imported `.cube` file.
    File,
}

impl Preset {
    pub const ALL: [Self; 7] = [
        Self::Warm,
        Self::Cool,
        Self::Cinema,
        Self::Neon,
        Self::BlackAndWhite,
        Self::RetroHandheld,
        Self::File,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Warm => lang.text("Warm", "Quente"),
            Self::Cool => lang.text("Cool", "Frio"),
            Self::Cinema => lang.text("Cinema", "Cinema"),
            Self::Neon => "Neon",
            Self::BlackAndWhite => lang.text("Black and white", "Preto e branco"),
            Self::RetroHandheld => lang.text("Retro handheld", "Portátil retrô"),
            Self::File => lang.text(".cube file", "Arquivo .cube"),
        }
    }

    pub fn detail(self, lang: Language) -> &'static str {
        match self {
            Self::Warm => lang.text("Golden, softer blues", "Dourado, azuis suaves"),
            Self::Cool => lang.text("Crisp, bluer whites", "Nítido, brancos azulados"),
            Self::Cinema => lang.text(
                "Teal shadows, warm highlights",
                "Sombras azuladas, luzes quentes",
            ),
            Self::Neon => lang.text("Vivid color, deep contrast", "Cores vivas, contraste forte"),
            Self::BlackAndWhite => {
                lang.text("A classic channel mix", "Uma mistura de canais clássica")
            }
            Self::RetroHandheld => {
                lang.text("Soft color and an LCD grid", "Cor suave e grade de LCD")
            }
            Self::File => lang.text("Your own 3D LUT", "Sua própria LUT 3D"),
        }
    }

    /// A preset by its command-line name; not [`Preset::File`].
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "warm" => Self::Warm,
            "cool" => Self::Cool,
            "cinema" => Self::Cinema,
            "neon" => Self::Neon,
            "black-and-white" => Self::BlackAndWhite,
            "retro-handheld" => Self::RetroHandheld,
            _ => return None,
        })
    }

    /// The preset's table, made once. `None` for [`Preset::File`].
    pub fn lut(self) -> Option<Arc<Lut>> {
        static TABLES: OnceLock<[Arc<Lut>; 6]> = OnceLock::new();
        let tables = TABLES.get_or_init(|| {
            [
                Self::Warm,
                Self::Cool,
                Self::Cinema,
                Self::Neon,
                Self::BlackAndWhite,
                Self::RetroHandheld,
            ]
            .map(|preset| Arc::new(Lut::from_fn(33, |rgb| preset.color(rgb))))
        });
        let index = Self::ALL.iter().position(|p| *p == self)?;
        tables.get(index).cloned()
    }

    /// The preset's color for a gamma-encoded input, from channel mixes
    /// and simple tone curves.
    fn color(self, [r, g, b]: [f32; 3]) -> [f32; 3] {
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        let mix =
            |rows: [[f32; 3]; 3], offset: f32| rows.map(|[x, y, z]| x * r + y * g + z * b + offset);
        let saturate = |rgb: [f32; 3], amount: f32| rgb.map(|c| luma + (c - luma) * amount);
        let contrast = |rgb: [f32; 3], amount: f32| rgb.map(|c| (c - 0.5) * amount + 0.5);
        let out = match self {
            Self::Warm => mix(
                [[1.07, 0.03, -0.02], [0.01, 1.00, 0.00], [-0.02, 0.02, 0.86]],
                0.01,
            ),
            Self::Cool => mix(
                [[0.90, 0.04, 0.02], [0.00, 0.99, 0.03], [0.02, 0.04, 1.06]],
                0.0,
            ),
            Self::Cinema => {
                // Teal shadows and orange highlights, slightly muted, with a
                // gentle S-curve.
                let toward = ((luma - 0.2) / 0.6).clamp(0.0, 1.0);
                let toward = toward * toward * (3.0 - 2.0 * toward);
                let tint = [-0.035 + 0.085 * toward, 0.01, 0.045 - 0.095 * toward];
                let muted = saturate([r, g, b], 0.85);
                let tinted = [0, 1, 2].map(|i| muted[i] + tint[i]);
                tinted.map(|c| {
                    let c = c.clamp(0.0, 1.0);
                    c + 0.35 * (c * c * (3.0 - 2.0 * c) - c)
                })
            }
            Self::Neon => {
                let vivid = contrast(saturate([r, g, b], 1.6), 1.15);
                // Magenta and cyan glow lifts the shadows.
                let shadow = (1.0 - luma * 2.0).max(0.0);
                [
                    vivid[0] + 0.05 * shadow,
                    vivid[1] + 0.01 * shadow,
                    vivid[2] + 0.07 * shadow,
                ]
            }
            Self::BlackAndWhite => {
                // A mix that favors red, as a red-tinted lens did on film.
                let gray = 0.40 * r + 0.45 * g + 0.15 * b;
                contrast([gray; 3], 1.1)
            }
            Self::RetroHandheld => {
                // Washed handheld color with lifted blacks: the channel mix
                // of the Game Boy Color filter, a touch warmer.
                let washed = mix(
                    [
                        [13.0 / 16.0, 2.0 / 16.0, 1.0 / 16.0],
                        [0.0, 3.0 / 4.0, 1.0 / 4.0],
                        [3.0 / 16.0, 2.0 / 16.0, 11.0 / 16.0],
                    ],
                    0.0,
                );
                [
                    0.06 + 0.92 * washed[0],
                    0.06 + 0.90 * washed[1],
                    0.05 + 0.86 * washed[2],
                ]
            }
            Self::File => [r, g, b],
        };
        out.map(|c| c.clamp(0.0, 1.0))
    }
}

/// Settings of the color LUT filter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grade {
    pub preset: Preset,
    /// The imported `.cube` file, kept while another preset is chosen.
    pub file: Option<PathBuf>,
    /// How much of the graded color shows, 0 to 100.
    pub strength: i32,
    /// Game lines and pixels per line of the retro handheld's grid.
    pub lines: Lines,
    pub columns: Columns,
}

impl Default for Grade {
    fn default() -> Self {
        Self {
            preset: Preset::default(),
            file: None,
            strength: 100,
            lines: Lines::Auto,
            columns: Columns::Auto,
        }
    }
}

impl Grade {
    pub const STRENGTH: std::ops::RangeInclusive<i32> = 0..=100;

    /// Default settings for the same preset and file.
    pub fn restored(&self) -> Self {
        Self {
            preset: self.preset,
            file: self.file.clone(),
            ..Self::default()
        }
    }

    /// The table to grade with, or why there is none.
    pub fn lut(&self) -> Result<Arc<Lut>, String> {
        match self.preset {
            Preset::File => match &self.file {
                Some(path) => load_file(path),
                None => Err(String::new()),
            },
            preset => Ok(preset.lut().expect("every preset but File has a table")),
        }
    }

    /// The strength as a share, 0 to 1.
    pub fn share(&self) -> f32 {
        self.strength
            .clamp(*Self::STRENGTH.start(), *Self::STRENGTH.end()) as f32
            / 100.0
    }

    /// The retro handheld's grid of game pixels; otherwise the source's own.
    pub fn grid(&self, width: u32, height: u32) -> (u32, u32) {
        if self.preset == Preset::RetroHandheld {
            crate::crt::grid(
                width,
                height,
                self.lines.count(Screen::Generic, height),
                self.columns.count(),
            )
        } else {
            (width, height)
        }
    }

    /// The decode pass's LUT settings: strength, size and 1 for on, then
    /// the input range's low and high ends per channel.
    pub fn decode_settings(&self, lut: &Lut) -> [[f32; 4]; 3] {
        [
            [self.share(), lut.size as f32, 1.0, 0.0],
            [lut.domain[0][0], lut.domain[0][1], lut.domain[0][2], 0.0],
            [lut.domain[1][0], lut.domain[1][1], lut.domain[1][2], 0.0],
        ]
    }

    /// The grading part of the shader settings.
    pub(crate) fn write(&self, lut: &Lut, uniforms: &mut crate::look::Uniforms) {
        uniforms.lut = [self.share(), lut.size as f32, 1.0, 0.0];
        uniforms.lut_low = [lut.domain[0][0], lut.domain[0][1], lut.domain[0][2], 0.0];
        uniforms.lut_high = [lut.domain[1][0], lut.domain[1][1], lut.domain[1][2], 0.0];
        if self.preset == Preset::RetroHandheld {
            uniforms.grid[2] = 0.5;
            uniforms.grid[3] = 0.12;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTITY_2: &str = "# made by hand\nTITLE \"identity\"\nLUT_3D_SIZE 2\n\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

    #[test]
    fn cube_files_list_red_fastest() {
        let lut = Lut::parse_cube(IDENTITY_2).unwrap();
        assert_eq!(lut.size, 2);
        assert_eq!(lut.domain, [[0.0; 3], [1.0; 3]]);
        assert_eq!(lut.at(1, 0, 0), [1.0, 0.0, 0.0]);
        assert_eq!(lut.at(0, 1, 0), [0.0, 1.0, 0.0]);
        assert_eq!(lut.at(0, 0, 1), [0.0, 0.0, 1.0]);
        assert_eq!(lut.at(1, 1, 1), [1.0, 1.0, 1.0]);
        // The table made in code lists its entries the same way.
        assert_eq!(Lut::from_fn(2, |rgb| rgb), lut);
    }

    #[test]
    fn cube_files_with_domains_and_windows_line_ends() {
        let text =
            "\u{feff}TITLE \"x\"\r\nDOMAIN_MIN 0 0 0\r\nDOMAIN_MAX 2 2 2\r\nLUT_3D_SIZE 2\r\n"
                .to_owned()
                + &"0.5 0.25 1e-1\r\n".repeat(8);
        let lut = Lut::parse_cube(&text).unwrap();
        assert_eq!(lut.domain, [[0.0; 3], [2.0; 3]]);
        assert_eq!(lut.at(1, 1, 1), [0.5, 0.25, 0.1]);
        let resolve =
            "LUT_3D_INPUT_RANGE 0.0 4.0\nLUT_3D_SIZE 2\n".to_owned() + &"0 0 0\n".repeat(8);
        assert_eq!(Lut::parse_cube(&resolve).unwrap().domain[1], [4.0; 3]);
        // Unknown keywords are skipped, as FFmpeg does.
        let extra = "LUT_IN_VIDEO_RANGE\n".to_owned() + IDENTITY_2;
        assert!(Lut::parse_cube(&extra).is_ok());
    }

    #[test]
    fn broken_cube_files_say_why() {
        let error = |text: &str| format!("{:#}", Lut::parse_cube(text).unwrap_err());
        assert!(error("LUT_1D_SIZE 16\n").contains("1D LUT"));
        assert!(error("0 0 0\n").contains("before LUT_3D_SIZE"));
        assert!(error("TITLE \"empty\"\n").contains("no LUT_3D_SIZE"));
        assert!(error("LUT_3D_SIZE 1\n").contains("2 to 128"));
        assert!(error("LUT_3D_SIZE 256\n").contains("2 to 128"));
        assert!(
            error("LUT_3D_SIZE 2\n0 0 0\n").contains("1 entries for LUT_3D_SIZE 2, which needs 8")
        );
        assert!(error("LUT_3D_SIZE 2\n0 0\n").contains("line 2: expected 3 numbers"));
        assert!(error("LUT_3D_SIZE 2\n0 zero 0\n").contains("line 2: expected numbers"));
        assert!(error(&(IDENTITY_2.to_owned() + "1 1 1\n")).contains("more than 2³"));
        let backwards = "DOMAIN_MIN 1 1 1\nDOMAIN_MAX 0 0 0\n".to_owned() + IDENTITY_2;
        assert!(error(&backwards).contains("DOMAIN_MAX"));
    }

    #[test]
    fn presets_keep_their_promises() {
        for preset in Preset::ALL {
            let Some(lut) = preset.lut() else {
                assert_eq!(preset, Preset::File);
                continue;
            };
            assert_eq!(lut.size, 33);
            assert!(
                lut.entries
                    .iter()
                    .flatten()
                    .all(|c| (0.0..=1.0).contains(c))
            );
        }
        let gray = Preset::BlackAndWhite.lut().unwrap();
        let [r, g, b] = gray.at(30, 5, 12);
        assert!(r == g && g == b, "black and white is gray");
        let warm = Preset::Warm.lut().unwrap();
        let [r, _, b] = warm.at(16, 16, 16);
        assert!(r > b + 0.05, "warm gray leans red");
        let cool = Preset::Cool.lut().unwrap();
        let [r, _, b] = cool.at(16, 16, 16);
        assert!(b > r + 0.05, "cool gray leans blue");
        let neon = Preset::Neon.lut().unwrap();
        let [r, g, _] = neon.at(24, 8, 8);
        let [r0, g0] = [24.0 / 32.0, 8.0 / 32.0];
        assert!(r - g > r0 - g0, "neon is more saturated");
    }

    #[test]
    fn settings_round_trip() {
        let grade = Grade {
            preset: Preset::File,
            file: Some(PathBuf::from(r"C:\LUTs\film.cube")),
            strength: 65,
            lines: Lines::L160,
            columns: Columns::C240,
        };
        let json = serde_json::to_string(&grade).unwrap();
        assert_eq!(
            json,
            r#"{"preset":"file","file":"C:\\LUTs\\film.cube","strength":65,"lines":"160","columns":"240"}"#
        );
        assert_eq!(serde_json::from_str::<Grade>(&json).unwrap(), grade);
        assert_eq!(
            serde_json::from_str::<Grade>("{}").unwrap(),
            Grade::default()
        );
        assert_eq!(grade.restored().file, grade.file);
        assert_eq!(grade.restored().strength, 100);
        assert_eq!(
            Preset::parse("black-and-white"),
            Some(Preset::BlackAndWhite)
        );
        assert_eq!(Preset::parse("file"), None);
        // A file that is missing is an error to show, not a crash.
        assert!(
            Grade {
                file: Some(PathBuf::from("Z:/missing/none.cube")),
                ..grade
            }
            .lut()
            .is_err()
        );
    }

    #[test]
    fn only_the_retro_handheld_reduces_the_picture() {
        let grade = Grade::default();
        assert_eq!(grade.grid(1920, 1080), (1920, 1080));
        let retro = Grade {
            preset: Preset::RetroHandheld,
            lines: Lines::L144,
            columns: Columns::C160,
            ..grade
        };
        assert_eq!(retro.grid(1920, 1080), (160, 144));
    }
}
