use egui::{
    Color32, CornerRadius, FontFamily, FontId, Painter, Rect, RichText, Shape, Stroke, StrokeKind,
    Vec2, vec2,
};

pub const BG: Color32 = Color32::from_rgb(14, 16, 20);
pub const SURFACE: Color32 = Color32::from_rgb(22, 25, 31);
pub const RAISED: Color32 = Color32::from_rgb(30, 34, 41);
pub const LINE: Color32 = Color32::from_rgb(40, 44, 52);
pub const TEXT: Color32 = Color32::from_rgb(236, 238, 242);
pub const SOFT: Color32 = Color32::from_rgb(201, 205, 212);
pub const MUTED: Color32 = Color32::from_rgb(172, 178, 189);
pub const ACCENT: Color32 = Color32::from_rgb(155, 225, 93);
pub const ACCENT_TINT: Color32 = Color32::from_rgb(38, 54, 30);
pub const WARN: Color32 = Color32::from_rgb(245, 190, 95);

/// Corner radius of controls, the pause menu's: gently rounded, never
/// pill-shaped.
const RADIUS: u8 = 5;

pub fn configure(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Inter".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/Inter-Variable.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter".into());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push("Inter".into());
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        for (kind, size) in [
            (egui::TextStyle::Body, 15.0),
            (egui::TextStyle::Button, 15.0),
            (egui::TextStyle::Small, 13.0),
            (egui::TextStyle::Monospace, 14.0),
        ] {
            style
                .text_styles
                .insert(kind, FontId::new(size, FontFamily::Proportional));
        }
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            FontId::new(14.0, FontFamily::Monospace),
        );
        style.text_styles.insert(
            egui::TextStyle::Heading,
            FontId::new(24.0, FontFamily::Proportional),
        );
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(14.0, 8.0);
        style.spacing.interact_size.y = 38.0;
        style.spacing.combo_height = 320.0;
        style.spacing.slider_width = 200.0;
        style.spacing.menu_margin = egui::Margin::same(6);
        style.interaction.selectable_labels = false;
        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = None;
        v.window_fill = Color32::from_rgb(30, 34, 42);
        v.panel_fill = BG;
        v.extreme_bg_color = Color32::from_rgb(11, 12, 15);
        v.faint_bg_color = RAISED;
        v.window_corner_radius = CornerRadius::same(RADIUS);
        v.menu_corner_radius = CornerRadius::same(RADIUS);
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_shadow = egui::Shadow {
            offset: [0, 16],
            blur: 40,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        v.popup_shadow = egui::Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(100),
        };
        v.weak_text_color = Some(MUTED);
        v.warn_fg_color = WARN;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT_TINT;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.slider_trailing_fill = true;
        v.collapsing_header_frame = false;
        // Default widgets, such as text fields and check boxes, take the
        // pause menu's tiles.
        use crate::overlay::{TILE, TILE_HOVER};
        for (widget, fill, edge, text) in [
            (&mut v.widgets.noninteractive, SURFACE, LINE, SOFT),
            (&mut v.widgets.inactive, TILE, Color32::TRANSPARENT, TEXT),
            (
                &mut v.widgets.hovered,
                TILE_HOVER,
                Color32::TRANSPARENT,
                TEXT,
            ),
            (&mut v.widgets.active, TILE_HOVER, ACCENT, TEXT),
            (&mut v.widgets.open, TILE_HOVER, Color32::TRANSPARENT, TEXT),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, edge);
            widget.fg_stroke = Stroke::new(1.5, text);
            widget.corner_radius = CornerRadius::same(RADIUS);
            widget.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    });
}

/// A down chevron for lists, turned right when `openness` is 0, as in a
/// collapsed section. The pause menu uses the same shape.
pub fn paint_chevron(painter: &Painter, center: egui::Pos2, openness: f32, color: Color32) {
    let angle = (1.0 - openness) * -std::f32::consts::FRAC_PI_2;
    let rotate = |v: Vec2| {
        let (sin, cos) = angle.sin_cos();
        center + vec2(v.x * cos - v.y * sin, v.x * sin + v.y * cos)
    };
    painter.add(Shape::line(
        vec![
            rotate(vec2(-5.0, -2.5)),
            rotate(vec2(0.0, 2.5)),
            rotate(vec2(5.0, -2.5)),
        ],
        Stroke::new(1.8, color),
    ));
}

/// Inter is a variable font, so weights are axis coordinates rather than separate faces.
pub fn text(value: impl Into<String>, size: f32, weight: f32) -> RichText {
    RichText::new(value).size(size).variation("wght", weight)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Display,
    Video,
    Audio,
    Signal,
    Keyboard,
    Sliders,
    Home,
    Refresh,
    Play,
    Fullscreen,
    Close,
    Pin,
    Camera,
    Gauge,
    Filters,
    Link,
    Unlink,
}

pub fn paint_icon(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let s = rect.width() / 24.0;
    let at = |x: f32, y: f32| rect.min + vec2(x * s, y * s);
    let stroke = Stroke::new((1.8 * s).max(1.2), color);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            stroke,
        ));
    };
    let closed = |points: &[(f32, f32)]| {
        painter.add(Shape::closed_line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            stroke,
        ));
    };
    let frame = |a: (f32, f32), b: (f32, f32)| {
        painter.rect_stroke(
            Rect::from_min_max(at(a.0, a.1), at(b.0, b.1)),
            2.0 * s,
            stroke,
            StrokeKind::Middle,
        );
    };
    let arc = |center: (f32, f32), radius: f32, from: f32, to: f32| {
        let steps = 18;
        let points = (0..=steps)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / steps as f32).to_radians();
                at(center.0 + radius * a.cos(), center.1 + radius * a.sin())
            })
            .collect();
        painter.add(Shape::line(points, stroke));
    };
    match icon {
        Icon::Display => {
            frame((3.0, 4.0), (21.0, 17.0));
            line(&[(8.0, 21.0), (16.0, 21.0)]);
            line(&[(12.0, 17.0), (12.0, 21.0)]);
        }
        Icon::Video => {
            frame((2.0, 6.0), (16.0, 18.0));
            closed(&[(16.0, 10.0), (22.0, 7.0), (22.0, 17.0), (16.0, 14.0)]);
        }
        Icon::Audio => {
            closed(&[
                (3.0, 9.0),
                (7.0, 9.0),
                (12.0, 5.0),
                (12.0, 19.0),
                (7.0, 15.0),
                (3.0, 15.0),
            ]);
            arc((12.0, 12.0), 4.5, -50.0, 50.0);
            arc((12.0, 12.0), 8.5, -50.0, 50.0);
        }
        Icon::Signal => line(&[
            (2.0, 12.0),
            (6.5, 12.0),
            (9.5, 5.0),
            (14.5, 19.0),
            (17.5, 12.0),
            (22.0, 12.0),
        ]),
        Icon::Keyboard => {
            frame((2.0, 6.0), (22.0, 18.0));
            for x in [6.0, 10.0, 14.0, 18.0] {
                painter.circle_filled(at(x, 10.0), 1.1 * s, color);
            }
            line(&[(7.0, 14.0), (17.0, 14.0)]);
        }
        Icon::Sliders => {
            for (y, knob) in [(6.0, 9.0), (12.0, 15.0), (18.0, 7.0)] {
                line(&[(3.0, y), (21.0, y)]);
                painter.circle_filled(at(knob, y), 2.6 * s, color);
            }
        }
        Icon::Home => closed(&[
            (3.0, 11.0),
            (12.0, 4.0),
            (21.0, 11.0),
            (21.0, 20.0),
            (15.0, 20.0),
            (15.0, 14.0),
            (9.0, 14.0),
            (9.0, 20.0),
            (3.0, 20.0),
        ]),
        Icon::Refresh => {
            arc((12.0, 12.0), 7.5, 40.0, 330.0);
            line(&[(19.5, 3.5), (19.5, 8.5), (14.5, 8.5)]);
        }
        Icon::Play => {
            painter.add(Shape::convex_polygon(
                vec![at(7.0, 4.5), at(19.5, 12.0), at(7.0, 19.5)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Fullscreen => {
            line(&[(3.0, 9.0), (3.0, 3.0), (9.0, 3.0)]);
            line(&[(15.0, 3.0), (21.0, 3.0), (21.0, 9.0)]);
            line(&[(21.0, 15.0), (21.0, 21.0), (15.0, 21.0)]);
            line(&[(9.0, 21.0), (3.0, 21.0), (3.0, 15.0)]);
        }
        Icon::Close => {
            line(&[(5.0, 5.0), (19.0, 19.0)]);
            line(&[(19.0, 5.0), (5.0, 19.0)]);
        }
        Icon::Pin => {
            closed(&[
                (9.0, 3.0),
                (15.0, 3.0),
                (14.0, 10.0),
                (18.0, 14.0),
                (6.0, 14.0),
                (10.0, 10.0),
            ]);
            line(&[(12.0, 14.0), (12.0, 21.0)]);
        }
        Icon::Camera => {
            closed(&[
                (3.0, 8.0),
                (7.5, 8.0),
                (9.0, 5.0),
                (15.0, 5.0),
                (16.5, 8.0),
                (21.0, 8.0),
                (21.0, 19.0),
                (3.0, 19.0),
            ]);
            arc((12.0, 13.5), 3.6, 0.0, 360.0);
        }
        Icon::Filters => {
            // Three overlapping lenses, like stacked colour filters.
            for (x, y) in [(9.0, 9.0), (15.0, 9.0), (12.0, 14.5)] {
                painter.circle_stroke(at(x, y), 5.5 * s, stroke);
            }
        }
        Icon::Link | Icon::Unlink => {
            // Two chain links, joined or pulled apart.
            let (left, right) = if icon == Icon::Link {
                ((2.0, 13.5), (10.5, 22.0))
            } else {
                ((2.0, 10.0), (14.0, 22.0))
            };
            for (from, to) in [left, right] {
                painter.rect_stroke(
                    Rect::from_min_max(at(from, 8.0), at(to, 16.0)),
                    4.0 * s,
                    stroke,
                    StrokeKind::Middle,
                );
            }
            if icon == Icon::Unlink {
                line(&[(12.0, 3.0), (12.0, 6.0)]);
                line(&[(12.0, 18.0), (12.0, 21.0)]);
            }
        }
        Icon::Gauge => {
            arc((12.0, 16.0), 9.0, 160.0, 380.0);
            line(&[(12.0, 16.0), (16.0, 10.5)]);
            painter.circle_filled(at(12.0, 16.0), 1.6 * s, color);
        }
    }
}

/// The PlayPort logo, the same as the app icon, decoded once and kept as a
/// texture.
pub fn paint_logo(ctx: &egui::Context, painter: &Painter, rect: Rect) {
    let id = egui::Id::unique("playport logo");
    let texture = ctx.data(|data| data.get_temp::<egui::TextureHandle>(id));
    let texture = match texture {
        Some(texture) => texture,
        None => {
            let Some(image) = logo_image() else { return };
            let texture = ctx.load_texture(
                "playport logo",
                image,
                egui::TextureOptions {
                    magnification: egui::TextureFilter::Linear,
                    minification: egui::TextureFilter::Linear,
                    mipmap_mode: Some(egui::TextureFilter::Linear),
                    ..Default::default()
                },
            );
            ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
            texture
        }
    };
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn logo_image() -> Option<egui::ColorImage> {
    let bytes = include_bytes!("../assets/playport-logo-256.png");
    let decoder = png::Decoder::new(std::io::Cursor::new(&bytes[..]));
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [info.width as usize, info.height as usize],
        &pixels[..info.buffer_size()],
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_logo_decodes() {
        let logo = super::logo_image().expect("the embedded logo decodes");
        assert_eq!(logo.resolution(), [256, 256]);
    }
}
