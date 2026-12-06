//! What the filters that draw the picture through their own passes share:
//! the picture is decoded at the game's own pixels, its color treated
//! there, then drawn into the window with a pixel grid. The LCD looks use
//! all of it; color LUTs grade the picture at its own size, or behind a
//! grid for the retro handheld; the artistic filters change its colors at
//! the game's pixels. The shader is `look.wgsl`; the passes are in
//! `present/look_pass.rs`.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};

use crate::art::Art;
use crate::grade::{Grade, Lut};
use crate::lcd::Lcd;

/// A filter drawn by the look passes, with its settings.
#[derive(Clone, Debug)]
pub enum Look {
    Lcd(Lcd),
    /// A color LUT and the table it grades with.
    Grade(Grade, Arc<Lut>),
    Art(Art),
}

impl Look {
    /// Columns and lines the picture is decoded at, for a `width` ×
    /// `height` source.
    pub fn grid(&self, width: u32, height: u32) -> (u32, u32) {
        let (columns, lines) = match self {
            Self::Lcd(lcd) => lcd.grid(width, height),
            Self::Grade(grade, _) => grade.grid(width, height),
            Self::Art(art) => art.grid(width, height),
        };
        (columns.max(1), lines.max(1))
    }

    /// The share of the previous frame each new frame keeps. With none,
    /// the passes may run again on the same frame.
    pub fn persistence(&self) -> f32 {
        match self {
            Self::Lcd(lcd) => lcd.persistence(),
            Self::Grade(..) | Self::Art(_) => 0.0,
        }
    }

    /// The table to grade with, if any.
    pub fn lut(&self) -> Option<&Arc<Lut>> {
        match self {
            Self::Grade(_, lut) => Some(lut),
            Self::Lcd(_) | Self::Art(_) => None,
        }
    }

    /// Settings for a `width` × `height` source drawn into `rect`.
    /// `srgb_target` is true when the target encodes sRGB itself.
    pub fn uniforms(&self, width: u32, height: u32, rect: [f32; 4], srgb_target: bool) -> Uniforms {
        let (columns, lines) = self.grid(width, height);
        let mut uniforms = Uniforms {
            rect,
            grid: [columns as f32, lines as f32, 0.0, 0.0],
            options: [0.0, f32::from(srgb_target), 0.0, 0.0],
            screen: [0.0, 1.0, 1.0, 0.0],
            ..Uniforms::default()
        };
        match self {
            Self::Lcd(lcd) => lcd.write(&mut uniforms),
            Self::Grade(grade, lut) => grade.write(lut, &mut uniforms),
            Self::Art(art) => art.write(&mut uniforms),
        }
        uniforms
    }
}

/// Matches `struct Look` in `look.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Uniforms {
    /// Picture rectangle in the target: left, top, width, height.
    pub rect: [f32; 4],
    /// Columns and lines, how strongly the grid shows (0 to 1), and the
    /// width of its lines in parts of a pixel.
    pub grid: [f32; 4],
    /// Screen (0 none, 1 Game Boy, 2 Pocket, 3 Color, 4 Advance, 5 generic
    /// LCD), color strength (0 to 1), contrast (1 is none), and the share of
    /// the previous frame kept.
    pub screen: [f32; 4],
    /// 1 for RGB subpixels, 1 when the target encodes sRGB itself, 1 to
    /// ignore the previous frame, 1 for four shades.
    pub options: [f32; 4],
    /// The unlit panel's color, gamma encoded, and 1 when the grid shows
    /// it instead of darkness.
    pub background: [f32; 4],
    /// Four shades, dark to light, gamma encoded.
    pub shades: [[f32; 4]; 4],
    /// LUT strength (0 to 1), its size, 1 when it is used, then unused.
    pub lut: [f32; 4],
    /// The input range the LUT covers: its low and high ends per channel.
    pub lut_low: [f32; 4],
    pub lut_high: [f32; 4],
    /// Artistic style (0 none, 1 cartoon, 2 posterize, 3 palette, 4 dither,
    /// 5 monochrome), tones per channel, outline strength, and how far a
    /// palette dither spreads.
    pub art: [f32; 4],
    /// The monochrome color, gamma encoded.
    pub tint: [f32; 4],
    /// Colors in `palette`, the dither pattern's size, then unused.
    pub palette_size: [f32; 4],
    /// The limited palette, gamma encoded.
    pub palette: [[f32; 4]; 16],
}
