//! The look of the app: its colors, gradients and logo. **Vice**, a sunset
//! of blue, magenta and orange over deep purple, is the default; **Classic**
//! keeps PlayPort's original green on gray. The choice is saved beside the
//! profile and applies to the whole window at once.

use std::{
    path::Path,
    sync::atomic::{AtomicU8, Ordering},
};

use egui::{Color32, TextureHandle, TextureId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    #[serde(rename = "vice")]
    Vice,
    #[serde(rename = "classic")]
    Classic,
}

impl Theme {
    pub const ALL: [Self; 2] = [Self::Vice, Self::Classic];

    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    /// The resource id of the theme's window icon in the executable.
    pub fn icon_resource(self) -> u16 {
        match self {
            Self::Vice => 1,
            Self::Classic => 2,
        }
    }

    pub fn palette(self) -> &'static Palette {
        match self {
            Self::Vice => &VICE,
            Self::Classic => &CLASSIC,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Theme {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Theme::Classic,
        _ => Theme::Vice,
    }
}

pub fn set(theme: Theme) {
    CURRENT.store(
        match theme {
            Theme::Vice => 0,
            Theme::Classic => 1,
        },
        Ordering::Relaxed,
    );
}

/// The current theme's colors.
pub fn palette() -> &'static Palette {
    current().palette()
}

/// The accent: what is selected, focused or ready.
pub fn accent() -> Color32 {
    palette().accent
}

pub struct Palette {
    pub accent: Color32,
    pub accent_hover: Color32,
    /// A dark wash of the accent, behind selected text.
    pub accent_tint: Color32,
    /// Text and icons on an accent fill.
    pub on_accent: Color32,
    /// Stops of the accent fill, left to right, when it is a gradient.
    pub accent_fill: &'static [Color32],
    /// Stops from top to bottom of the sidebar's mark for the open page.
    pub mark: &'static [Color32],

    /// The window behind everything: sidebar, title bar and page.
    pub bg: Color32,
    pub header: Color32,
    pub card_head: Color32,
    pub row_line: Color32,
    pub row_hover: Color32,
    pub cell_hover: Color32,
    pub popup: Color32,
    pub option_hover: Color32,
    pub button: Color32,
    pub button_hover: Color32,
    /// Names and values.
    pub label: Color32,
    /// Titles and what is selected.
    pub bright: Color32,
    /// Values that cannot be changed right now.
    pub dim: Color32,

    pub bar: Color32,
    pub bar_hover: Color32,
    pub bar_pressed: Color32,
    pub bar_title: Color32,
    pub bar_glyph: Color32,
}

const fn hex(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

/// The sunset that fills the logo, from top to bottom.
const SUNSET: [Color32; 9] = [
    hex(0x335FCF),
    hex(0x595CCE),
    hex(0x9E59D0),
    hex(0xCD3DC1),
    hex(0xF84FA2),
    hex(0xFF628F),
    hex(0xFF746C),
    hex(0xFF8B49),
    hex(0xFFC560),
];

static VICE: Palette = Palette {
    accent: hex(0xF84FA2),
    accent_hover: hex(0xFF628F),
    accent_tint: hex(0x4A1640),
    on_accent: hex(0x2A0838),
    accent_fill: &[hex(0xCD3DC1), hex(0xF84FA2), hex(0xFF746C), hex(0xFF8B49)],
    mark: &SUNSET,

    bg: hex(0x150D21),
    header: hex(0x26173B),
    card_head: hex(0x1F1430),
    row_line: hex(0x1F1430),
    row_hover: hex(0x1F1430),
    cell_hover: hex(0x3A2656),
    popup: hex(0x2E1E47),
    option_hover: hex(0x3E2961),
    button: hex(0x33224D),
    button_hover: hex(0x43305F),
    label: hex(0xC2B6D4),
    bright: hex(0xF3ECFB),
    dim: hex(0x66587D),

    bar: hex(0x120A1C),
    bar_hover: hex(0x2A1B40),
    bar_pressed: hex(0x36234F),
    bar_title: hex(0xF3ECFB),
    bar_glyph: hex(0xC2B6D4),
};

static CLASSIC: Palette = Palette {
    accent: hex(0x9BE15D),
    accent_hover: hex(0xB4EC82),
    accent_tint: hex(0x26361E),
    on_accent: hex(0x10140C),
    accent_fill: &[],
    mark: &[],

    bg: hex(0x191919),
    header: hex(0x292929),
    card_head: hex(0x222222),
    row_line: hex(0x222222),
    row_hover: hex(0x222222),
    cell_hover: hex(0x414141),
    popup: hex(0x393939),
    option_hover: hex(0x464646),
    button: hex(0x3A3A3A),
    button_hover: hex(0x484848),
    label: hex(0xBABABA),
    bright: hex(0xE8E8E8),
    dim: hex(0x5E5E5E),

    bar: hex(0x191919),
    bar_hover: hex(0x2D2D2D),
    bar_pressed: hex(0x383838),
    bar_title: hex(0xEAEAEA),
    bar_glyph: hex(0xBABABA),
};

/// Fills `rect` with `stops`, spread evenly, or with `fallback` when there
/// are none. Rounded corners are kept.
pub fn paint_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    stops: &[Color32],
    vertical: bool,
    fallback: Color32,
) {
    if stops.len() < 2 {
        painter.rect_filled(rect, radius, fallback);
        return;
    }
    if radius <= 0.0 {
        // Square corners take a mesh with a color at each stop: egui draws
        // a thin textured rectangle as a plain line.
        let mut mesh = egui::Mesh::default();
        let last = (stops.len() - 1) as f32;
        for (index, color) in stops.iter().enumerate() {
            let t = index as f32 / last;
            let (a, b) = if vertical {
                let y = rect.top() + t * rect.height();
                (egui::pos2(rect.left(), y), egui::pos2(rect.right(), y))
            } else {
                let x = rect.left() + t * rect.width();
                (egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom()))
            };
            mesh.colored_vertex(a, *color);
            mesh.colored_vertex(b, *color);
            if index > 0 {
                let i = 2 * index as u32;
                mesh.add_triangle(i - 2, i - 1, i);
                mesh.add_triangle(i - 1, i + 1, i);
            }
        }
        painter.add(mesh);
        return;
    }
    let texture = gradient_texture(painter.ctx(), stops, vertical, false);
    painter.add(
        egui::epaint::RectShape::filled(rect, radius, Color32::WHITE).with_texture(
            texture,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        ),
    );
}

/// How long the flowing gradient takes to slide by its own width.
const FLOW_SECONDS: f64 = 3.0;

/// Fills `rect` with `stops` sliding sideways, there and back, or with
/// `fallback` when there are none. Keeps the screen redrawing meanwhile.
pub fn paint_flowing_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    stops: &[Color32],
    fallback: Color32,
) {
    if stops.len() < 2 {
        painter.rect_filled(rect, radius, fallback);
        return;
    }
    let ctx = painter.ctx();
    // The texture mirrors past its ends, so every two widths repeat.
    let phase = (ctx.input(|input| input.time) / FLOW_SECONDS).rem_euclid(2.0) as f32;
    let texture = gradient_texture(ctx, stops, false, true);
    painter.add(
        egui::epaint::RectShape::filled(rect, radius, Color32::WHITE).with_texture(
            texture,
            egui::Rect::from_min_max(egui::pos2(phase, 0.0), egui::pos2(phase + 1.0, 1.0)),
        ),
    );
    ctx.request_repaint_after(std::time::Duration::from_millis(33));
}

/// A strip of the gradient, made once per set of stops and kept. A
/// mirrored one repeats back and forth past its ends.
fn gradient_texture(
    ctx: &egui::Context,
    stops: &[Color32],
    vertical: bool,
    mirrored: bool,
) -> TextureId {
    let id = egui::Id::unique(("gradient", stops, vertical, mirrored));
    if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture.id();
    }
    const STEPS: usize = 128;
    let pixels: Vec<Color32> = (0..STEPS)
        .map(|step| sample(stops, step as f32 / (STEPS - 1) as f32))
        .collect();
    let size = if vertical { [1, STEPS] } else { [STEPS, 1] };
    let texture = ctx.load_texture(
        "gradient",
        egui::ColorImage::new(size, pixels),
        if mirrored {
            egui::TextureOptions::LINEAR_MIRRORED_REPEAT
        } else {
            egui::TextureOptions::LINEAR
        },
    );
    let handle = texture.id();
    ctx.data_mut(|data| data.insert_temp(id, texture));
    handle
}

/// The color `t` of the way along `stops`, spread evenly from 0 to 1.
pub fn sample(stops: &[Color32], t: f32) -> Color32 {
    match stops {
        [] => Color32::TRANSPARENT,
        [only] => *only,
        _ => {
            let at = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
            let index = (at.floor() as usize).min(stops.len() - 2);
            lerp(stops[index], stops[index + 1], at - index as f32)
        }
    }
}

fn lerp(from: Color32, to: Color32, fraction: f32) -> Color32 {
    let mix =
        |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * fraction).round() as u8;
    Color32::from_rgb(
        mix(from.r(), to.r()),
        mix(from.g(), to.g()),
        mix(from.b(), to.b()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vice_is_the_default_and_both_themes_round_trip() {
        assert_eq!(Theme::default(), Theme::Vice);
        for theme in Theme::ALL {
            let json = serde_json::to_string(&theme).unwrap();
            assert_eq!(serde_json::from_str::<Theme>(&json).unwrap(), theme);
        }
        assert_eq!(serde_json::to_string(&Theme::Vice).unwrap(), "\"vice\"");
    }

    #[test]
    fn gradients_reach_both_ends() {
        let [from, to] = [hex(0x335FCF), hex(0xFFC560)];
        assert_eq!(lerp(from, to, 0.0), from);
        assert_eq!(lerp(from, to, 1.0), to);
    }
}
