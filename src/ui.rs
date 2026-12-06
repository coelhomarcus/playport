use crate::i18n::Language;
use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Id, Layout, Painter, Rect, Response,
    RichText, Sense, Shape, Stroke, StrokeKind, TextWrapMode, Ui, UiBuilder, Vec2, pos2, vec2,
};

pub const BG: Color32 = Color32::from_rgb(14, 16, 20);
pub const SIDEBAR: Color32 = Color32::from_rgb(18, 20, 25);
pub const SURFACE: Color32 = Color32::from_rgb(22, 25, 31);
pub const RAISED: Color32 = Color32::from_rgb(30, 34, 41);
pub const HOVER: Color32 = Color32::from_rgb(39, 44, 53);
pub const PRESSED: Color32 = Color32::from_rgb(47, 53, 63);
pub const LINE: Color32 = Color32::from_rgb(40, 44, 52);
pub const TEXT: Color32 = Color32::from_rgb(236, 238, 242);
pub const SOFT: Color32 = Color32::from_rgb(201, 205, 212);
pub const MUTED: Color32 = Color32::from_rgb(154, 161, 173);
pub const ACCENT: Color32 = Color32::from_rgb(155, 225, 93);
pub const ACCENT_TINT: Color32 = Color32::from_rgb(38, 54, 30);
pub const WARN: Color32 = Color32::from_rgb(245, 190, 95);

const RADIUS: u8 = 10;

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
        v.window_fill = SURFACE;
        v.panel_fill = BG;
        v.extreme_bg_color = Color32::from_rgb(11, 12, 15);
        v.faint_bg_color = RAISED;
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(12);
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
        for (widget, fill, edge, text) in [
            (&mut v.widgets.noninteractive, SURFACE, LINE, SOFT),
            (&mut v.widgets.inactive, RAISED, Color32::TRANSPARENT, TEXT),
            (&mut v.widgets.hovered, HOVER, Color32::TRANSPARENT, TEXT),
            (&mut v.widgets.active, PRESSED, ACCENT, TEXT),
            (&mut v.widgets.open, HOVER, Color32::TRANSPARENT, TEXT),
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

/// Inter is a variable font, so weights are axis coordinates rather than separate faces.
pub fn text(value: impl Into<String>, size: f32, weight: f32) -> RichText {
    RichText::new(value).size(size).variation("wght", weight)
}

fn galley(ui: &Ui, text: RichText, width: f32) -> std::sync::Arc<egui::Galley> {
    egui::WidgetText::from(text).into_galley(
        ui,
        Some(TextWrapMode::Wrap),
        width.max(1.0),
        egui::FontSelection::Default,
    )
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: f32) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            radius + 2.0,
            Stroke::new(2.0, ACCENT),
            StrokeKind::Outside,
        );
    }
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
    }
}

/// The PlayPort mark: a rounded accent tile holding a play glyph.
pub fn paint_mark(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, rect.width() * 0.28, ACCENT);
    paint_icon(painter, Icon::Play, rect.shrink(rect.width() * 0.26), BG);
}

pub fn section(ui: &mut Ui, label: &str) {
    ui.add_space(4.0);
    ui.label(
        text(label.to_uppercase(), 12.0, 600.0)
            .color(MUTED)
            .extra_letter_spacing(0.6),
    );
}

pub fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(text(label, 15.0, 650.0).color(BG))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(RADIUS)
        .min_size(vec2(0.0, 40.0))
}

pub fn secondary(label: &str) -> egui::Button<'_> {
    egui::Button::new(text(label, 15.0, 500.0).color(TEXT))
        .fill(RAISED)
        .stroke(Stroke::NONE)
        .corner_radius(RADIUS)
        .min_size(vec2(0.0, 40.0))
}

/// A button with a trailing keyboard hint.
pub fn keyed<'a>(button: egui::Button<'a>, key: &'a str, on_accent: bool) -> egui::Button<'a> {
    let color = if on_accent {
        Color32::from_rgb(40, 66, 20)
    } else {
        MUTED
    };
    button.right_text(text(key, 12.0, 600.0).color(color))
}

pub fn icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let fill = if !ui.is_enabled() {
        SURFACE
    } else if response.hovered() {
        HOVER
    } else {
        RAISED
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    focus_ring(ui, &response, rect, RADIUS as f32);
    let color = if ui.is_enabled() { TEXT } else { MUTED };
    paint_icon(ui.painter(), icon, rect.shrink(10.0), color);
    response.on_hover_text(label)
}

fn paint_switch(ui: &Ui, rect: Rect, on: bool, id: Id) {
    let t = ui.ctx().animate_bool_responsive(id, on);
    let track = Color32::from_rgb(58, 63, 73).lerp_to_gamma(ACCENT, t);
    ui.painter().rect_filled(rect, rect.height() / 2.0, track);
    let x = egui::lerp(rect.left() + 13.0..=rect.right() - 13.0, t);
    let knob = TEXT.lerp_to_gamma(BG, t);
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), 10.0, knob);
}

struct RowText<'a> {
    label: &'a str,
    hint: Option<&'a str>,
}

/// Lays out a rounded row and returns it with the space reserved on the right.
fn row(ui: &mut Ui, content: RowText<'_>, trailing: Vec2, sense: Sense) -> (Response, Rect) {
    let width = ui.available_width();
    let pad = 14.0;
    let text_width = width - 2.0 * pad - trailing.x - if trailing.x > 0.0 { 12.0 } else { 0.0 };
    let label = galley(ui, text(content.label, 15.0, 500.0).color(TEXT), text_width);
    let hint = content
        .hint
        .map(|hint| galley(ui, text(hint, 13.0, 400.0).color(MUTED), text_width));
    let text_height = label.size().y + hint.as_ref().map_or(0.0, |h| h.size().y + 2.0);
    let height = (text_height + 2.0 * 12.0).max(trailing.y + 20.0).max(48.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    let fill = if sense.senses_click() && response.is_pointer_button_down_on() {
        PRESSED
    } else if sense.senses_click() && response.hovered() {
        HOVER
    } else {
        RAISED
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    focus_ring(ui, &response, rect, 12.0);
    let mut y = rect.center().y - text_height / 2.0;
    let label_height = label.size().y;
    ui.painter().galley(pos2(rect.left() + pad, y), label, TEXT);
    y += label_height + 2.0;
    if let Some(hint) = hint {
        ui.painter().galley(pos2(rect.left() + pad, y), hint, MUTED);
    }
    let trailing = Rect::from_center_size(
        pos2(rect.right() - pad - trailing.x / 2.0, rect.center().y),
        trailing,
    );
    (response, trailing)
}

/// A whole-row toggle: clicking anywhere on the row flips the switch.
pub fn toggle_row(ui: &mut Ui, value: &mut bool, label: &str, hint: Option<&str>) -> Response {
    let (mut response, knob) = row(
        ui,
        RowText { label, hint },
        vec2(44.0, 26.0),
        Sense::click(),
    );
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *value, label)
    });
    paint_switch(ui, knob, *value, response.id);
    response
}

/// A label with a short value on the right, such as a key binding.
pub fn key_row(ui: &mut Ui, keys: &str, label: &str) {
    let chip = galley(ui, text(keys, 13.0, 600.0).color(TEXT), 200.0);
    let size = chip.size() + vec2(16.0, 8.0);
    let (_, rect) = row(ui, RowText { label, hint: None }, size, Sense::hover());
    ui.painter()
        .rect_filled(rect, 7.0, Color32::from_rgb(48, 54, 64));
    ui.painter()
        .galley(rect.center() - chip.size() / 2.0, chip, TEXT);
}

/// A stacked label and value; values such as color descriptions can wrap.
pub fn info_row(ui: &mut Ui, label: &str, value: &str) {
    egui::Frame::new()
        .fill(RAISED)
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(text(label, 12.0, 500.0).color(MUTED));
            ui.add(egui::Label::new(text(value, 15.0, 550.0).color(TEXT)).wrap());
        });
}

/// A selectable card with an icon, a title and a subtitle.
pub fn choice_row(
    ui: &mut Ui,
    selected: bool,
    icon: Icon,
    title: &str,
    subtitle: &str,
) -> Response {
    let width = ui.available_width();
    let text_width = width - 14.0 - 36.0 - 12.0 - 14.0 - 24.0;
    let title_galley = galley(ui, text(title, 15.0, 600.0).color(TEXT), text_width);
    let sub = galley(ui, text(subtitle, 13.0, 400.0).color(MUTED), text_width);
    let height = (title_galley.size().y + sub.size().y + 2.0 + 24.0).max(60.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, title));
    let fill = if response.hovered() { HOVER } else { RAISED };
    let painter = ui.painter();
    painter.rect_filled(rect, 12.0, fill);
    if selected {
        painter.rect_stroke(rect, 12.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    }
    focus_ring(ui, &response, rect, 12.0);
    let tile = Rect::from_min_size(
        pos2(rect.left() + 14.0, rect.center().y - 18.0),
        vec2(36.0, 36.0),
    );
    painter.rect_filled(tile, 10.0, if selected { ACCENT_TINT } else { PRESSED });
    paint_icon(
        painter,
        icon,
        tile.shrink(8.0),
        if selected { ACCENT } else { SOFT },
    );
    let x = tile.right() + 12.0;
    let top = rect.center().y - (title_galley.size().y + sub.size().y + 2.0) / 2.0;
    let title_height = title_galley.size().y;
    painter.galley(pos2(x, top), title_galley, TEXT);
    painter.galley(pos2(x, top + title_height + 2.0), sub, MUTED);
    if selected {
        painter.circle_filled(pos2(rect.right() - 22.0, rect.center().y), 5.0, ACCENT);
    }
    response
}

/// Equal-width choices in a rounded track. Returns the newly picked index.
pub fn segmented(ui: &mut Ui, id: &str, options: &[&str], selected: usize) -> Option<usize> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    ui.painter().rect_filled(rect, 12.0, RAISED);
    let inner = rect.shrink(4.0);
    let width = inner.width() / options.len().max(1) as f32;
    let base = ui.make_persistent_id(id);
    let mut picked = None;
    for (index, label) in options.iter().enumerate() {
        let cell = Rect::from_min_size(
            pos2(inner.left() + width * index as f32, inner.top()),
            vec2(width, inner.height()),
        );
        let response = ui.interact(cell, base.with(index), Sense::click());
        let active = index == selected;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, *label)
        });
        let fill = if active {
            TEXT
        } else if response.hovered() {
            HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(cell, 9.0, fill);
        focus_ring(ui, &response, cell, 9.0);
        let label =
            egui::WidgetText::from(text(*label, 14.0, 600.0).color(if active { BG } else { SOFT }))
                .into_galley(
                    ui,
                    Some(TextWrapMode::Truncate),
                    cell.width() - 8.0,
                    egui::FontSelection::Default,
                );
        ui.painter()
            .galley(cell.center() - label.size() / 2.0, label, TEXT);
        if response.clicked() && !active {
            picked = Some(index);
        }
    }
    picked
}

pub fn banner(ui: &mut Ui, message: &str, warning: bool) {
    let (fill, dot) = if warning {
        (Color32::from_rgb(56, 44, 24), WARN)
    } else {
        (ACCENT_TINT, ACCENT)
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 4.0, dot);
                ui.add(egui::Label::new(text(message, 14.0, 500.0).color(TEXT)).wrap());
            });
        });
}

pub fn draw_mix(ui: &mut Ui, mix: &mut crate::audio::Mix, lang: Language) {
    egui::Frame::new()
        .fill(RAISED)
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    text(
                        lang.text("Monitor volume", "Volume do monitor"),
                        15.0,
                        500.0,
                    )
                    .color(TEXT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(text(format!("{}%", mix.volume), 15.0, 650.0).color(ACCENT));
                });
            });
            ui.spacing_mut().slider_width = ui.available_width();
            ui.add(
                egui::Slider::new(&mut mix.volume, 0..=100)
                    .show_value(false)
                    .trailing_fill(true),
            );
        });
    toggle_row(
        ui,
        &mut mix.muted,
        lang.text("Mute", "Mudo"),
        Some(lang.text(
            "Keeps the audio session open · M",
            "Mantém a sessão de áudio aberta · M",
        )),
    );
}

fn scroll_body(ui: &mut Ui, salt: &str, rect: Rect, draw: impl FnOnce(&mut Ui)) {
    ui.scope_builder(UiBuilder::new().id_salt(salt).max_rect(rect), |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical()
            .id_salt(salt)
            .auto_shrink([false, false])
            .max_height(rect.height())
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                draw(ui);
                ui.add_space(4.0);
            });
    });
}

fn nav_button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    icon: Icon,
    label: &str,
    active: bool,
    show_label: bool,
) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, active, label));
    let fill = if active {
        ACCENT_TINT
    } else if response.hovered() {
        HOVER
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, fill);
    focus_ring(ui, &response, rect, 10.0);
    let color = if active {
        ACCENT
    } else if response.hovered() {
        TEXT
    } else {
        MUTED
    };
    if show_label {
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), Vec2::splat(19.0));
        paint_icon(painter, icon, icon_rect, color);
        painter.text(
            pos2(rect.left() + 42.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.5),
            if active { ACCENT } else { SOFT },
        );
    } else {
        paint_icon(
            painter,
            icon,
            Rect::from_center_size(rect.center(), Vec2::splat(21.0)),
            color,
        );
    }
    response
}

pub struct SetupLayout {
    pub content: Rect,
    pub footer: Rect,
    pub switch_language: bool,
}

/// The home screen: a sidebar of pages, a scrolling page body and a fixed action footer.
pub fn setup_shell(
    root: &mut Ui,
    lang: Language,
    pages: &[(Icon, &str)],
    selected: &mut usize,
) -> SetupLayout {
    let screen = root.ctx().content_rect();
    let painter = root.painter().clone();
    painter.rect_filled(screen, 0.0, BG);
    let compact = screen.width() < 660.0;
    let footer_height = if compact { 64.0 } else { 76.0 };
    let mut switch_language = false;
    let languages = [
        ("Português", Language::Portuguese),
        ("English", Language::English),
    ];
    let current = languages.iter().position(|(_, l)| *l == lang).unwrap_or(0);
    let body = if compact {
        let bar = Rect::from_min_size(screen.min, vec2(screen.width(), 100.0));
        painter.rect_filled(bar, 0.0, SIDEBAR);
        painter.hline(bar.x_range(), bar.bottom(), Stroke::new(1.0, LINE));
        let mark = Rect::from_min_size(bar.min + vec2(14.0, 12.0), Vec2::splat(26.0));
        paint_mark(&painter, mark);
        painter.text(
            pos2(mark.right() + 9.0, mark.center().y),
            Align2::LEFT_CENTER,
            "PlayPort",
            FontId::proportional(15.0),
            TEXT,
        );
        let other = languages[1 - current].0;
        let button = Rect::from_min_max(
            pos2(bar.right() - 104.0, bar.top() + 8.0),
            pos2(bar.right() - 12.0, bar.top() + 42.0),
        );
        if root
            .put(
                button,
                egui::Button::new(text(other, 13.0, 600.0))
                    .fill(RAISED)
                    .corner_radius(8),
            )
            .clicked()
        {
            switch_language = true;
        }
        let width = (bar.width() - 16.0) / pages.len() as f32;
        for (index, &(icon, label)) in pages.iter().enumerate() {
            let rect = Rect::from_min_size(
                pos2(bar.left() + 8.0 + width * index as f32, bar.top() + 52.0),
                vec2(width - 4.0, 40.0),
            );
            if nav_button(
                root,
                rect,
                Id::unique(("setup nav", index)),
                icon,
                label,
                index == *selected,
                false,
            )
            .on_hover_text(label)
            .clicked()
            {
                *selected = index;
            }
        }
        Rect::from_min_max(pos2(screen.left(), bar.bottom() + 1.0), screen.max)
    } else {
        let side = Rect::from_min_size(screen.min, vec2(232.0, screen.height()));
        painter.rect_filled(side, 0.0, SIDEBAR);
        painter.vline(side.right(), side.y_range(), Stroke::new(1.0, LINE));
        let mark = Rect::from_min_size(side.min + vec2(22.0, 24.0), Vec2::splat(32.0));
        paint_mark(&painter, mark);
        painter.text(
            pos2(mark.right() + 11.0, mark.center().y - 8.0),
            Align2::LEFT_CENTER,
            "PlayPort",
            FontId::proportional(16.0),
            TEXT,
        );
        painter.text(
            pos2(mark.right() + 11.0, mark.center().y + 10.0),
            Align2::LEFT_CENTER,
            concat!("v", env!("CARGO_PKG_VERSION")),
            FontId::proportional(12.0),
            MUTED,
        );
        let mut y = mark.bottom() + 28.0;
        for (index, &(icon, label)) in pages.iter().enumerate() {
            let rect =
                Rect::from_min_size(pos2(side.left() + 12.0, y), vec2(side.width() - 24.0, 42.0));
            if nav_button(
                root,
                rect,
                Id::unique(("setup nav", index)),
                icon,
                label,
                index == *selected,
                true,
            )
            .clicked()
            {
                *selected = index;
            }
            y += 46.0;
        }
        let track = Rect::from_min_max(
            pos2(side.left() + 14.0, side.bottom() - 58.0),
            pos2(side.right() - 14.0, side.bottom() - 18.0),
        );
        root.scope_builder(UiBuilder::new().id_salt("language").max_rect(track), |ui| {
            let labels: Vec<_> = languages.iter().map(|(label, _)| *label).collect();
            if segmented(ui, "language", &labels, current).is_some() {
                switch_language = true;
            }
        });
        Rect::from_min_max(pos2(side.right() + 1.0, screen.top()), screen.max)
    };
    let footer = Rect::from_min_max(pos2(body.left(), body.bottom() - footer_height), body.max);
    painter.rect_filled(footer, 0.0, SIDEBAR);
    painter.hline(footer.x_range(), footer.top(), Stroke::new(1.0, LINE));
    let pad = if compact { 14.0 } else { 40.0 };
    let content = Rect::from_min_max(
        pos2(
            body.left() + pad,
            body.top() + if compact { 14.0 } else { 32.0 },
        ),
        pos2(body.right() - pad, footer.top() - 8.0),
    );
    SetupLayout {
        content,
        footer: footer.shrink2(vec2(pad, 0.0)),
        switch_language,
    }
}

pub fn page(ui: &mut Ui, rect: Rect, title: &str, lead: &str, draw: impl FnOnce(&mut Ui)) {
    let compact = rect.width() < 520.0;
    let width = rect.width().min(760.0);
    let rect = Rect::from_min_size(rect.min, vec2(width, rect.height()));
    let heading = galley(
        ui,
        text(title, if compact { 22.0 } else { 28.0 }, 700.0).color(TEXT),
        width,
    );
    let lead = galley(ui, text(lead, 14.0, 400.0).color(MUTED), width);
    let heading_height = heading.size().y;
    ui.painter().galley(rect.min, heading, TEXT);
    let lead_top = rect.top() + heading_height + 4.0;
    let lead_height = lead.size().y;
    ui.painter()
        .galley(pos2(rect.left(), lead_top), lead, MUTED);
    let body = Rect::from_min_max(pos2(rect.left(), lead_top + lead_height + 18.0), rect.max);
    if body.height() > 20.0 {
        scroll_body(ui, title, body, draw);
    }
}

pub struct Summary<'a> {
    pub icon: Icon,
    pub title: &'a str,
    pub detail: &'a str,
    pub active: bool,
}

/// The setup footer: actions on the right, the current selection on the left.
pub fn footer(ui: &mut Ui, rect: Rect, summary: &[Summary<'_>], actions: impl FnOnce(&mut Ui)) {
    let used = ui
        .scope_builder(
            UiBuilder::new()
                .id_salt("setup footer")
                .max_rect(rect)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                actions(ui);
                ui.min_rect()
            },
        )
        .inner;
    let gap = 20.0;
    let space = used.left() - 28.0 - rect.left();
    let mut count = summary.len();
    while count > 0 && (space - gap * (count - 1) as f32) / (count as f32) < 180.0 {
        count -= 1;
    }
    if count == 0 {
        return;
    }
    let width = ((space - gap * (count - 1) as f32) / count as f32).min(340.0);
    for (index, item) in summary.iter().take(count).enumerate() {
        let area = Rect::from_min_size(
            pos2(
                rect.left() + index as f32 * (width + gap),
                rect.center().y - 20.0,
            ),
            vec2(width, 40.0),
        );
        let tile = Rect::from_min_size(area.min, Vec2::splat(40.0));
        let painter = ui.painter();
        painter.rect_filled(tile, 11.0, if item.active { ACCENT_TINT } else { RAISED });
        paint_icon(
            painter,
            item.icon,
            tile.shrink(10.0),
            if item.active { ACCENT } else { MUTED },
        );
        let text_width = area.width() - 52.0;
        let title = egui::WidgetText::from(text(item.title, 14.0, 600.0).color(TEXT)).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            text_width,
            egui::FontSelection::Default,
        );
        let detail = egui::WidgetText::from(text(item.detail, 12.5, 400.0).color(MUTED))
            .into_galley(
                ui,
                Some(TextWrapMode::Truncate),
                text_width,
                egui::FontSelection::Default,
            );
        let height = title.size().y + detail.size().y + 2.0;
        let top = area.center().y - height / 2.0;
        let title_height = title.size().y;
        ui.painter()
            .galley(pos2(tile.right() + 12.0, top), title, TEXT);
        ui.painter().galley(
            pos2(tile.right() + 12.0, top + title_height + 2.0),
            detail,
            MUTED,
        );
    }
}

pub struct Chip {
    pub label: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Good,
    Warn,
}

pub struct OverlayLayout {
    pub content: Rect,
    pub footer: Rect,
    pub panel: Rect,
    pub tab: usize,
    pub close: bool,
    pub compact: bool,
}

/// The pause overlay: a status bar, a side panel with a tab rail and an action dock.
pub fn overlay(root: &mut Ui, title: &str, chips: &[Chip], tabs: &[(Icon, &str)]) -> OverlayLayout {
    let screen = root.ctx().content_rect();
    let painter = root.painter().clone();
    painter.rect_filled(screen, 0.0, Color32::from_black_alpha(70));
    let compact = screen.width() < 760.0 || screen.height() < 480.0;
    let close = root
        .interact(screen, Id::unique("overlay backdrop"), Sense::click())
        .clicked();
    let margin = if compact { 8.0 } else { 16.0 };
    let mut top = screen.top() + margin;
    if !compact {
        let bar = Rect::from_min_size(screen.min, vec2(screen.width(), 60.0));
        painter.rect_filled(bar, 0.0, Color32::from_rgba_unmultiplied(14, 16, 20, 225));
        painter.hline(bar.x_range(), bar.bottom(), Stroke::new(1.0, LINE));
        root.interact(bar, Id::unique("overlay bar"), Sense::click());
        let mark = Rect::from_min_size(
            pos2(bar.left() + 22.0, bar.center().y - 14.0),
            Vec2::splat(28.0),
        );
        paint_mark(&painter, mark);
        let name = painter.text(
            pos2(mark.right() + 10.0, bar.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(16.0),
            TEXT,
        );
        let mut x = name.right() + 18.0;
        for chip in chips {
            let color = match chip.tone {
                Tone::Plain => SOFT,
                Tone::Good => Color32::from_rgb(184, 236, 140),
                Tone::Warn => WARN,
            };
            let label =
                painter.layout_no_wrap(chip.label.clone(), FontId::proportional(13.0), color);
            let dot = if chip.tone == Tone::Plain { 0.0 } else { 14.0 };
            let size = vec2(label.size().x + 20.0 + dot, 30.0);
            if x + size.x > bar.right() - 20.0 {
                break;
            }
            let rect = Rect::from_min_size(pos2(x, bar.center().y - 15.0), size);
            painter.rect_filled(
                rect,
                8.0,
                match chip.tone {
                    Tone::Plain => Color32::from_white_alpha(14),
                    Tone::Good => Color32::from_rgba_unmultiplied(155, 225, 93, 30),
                    Tone::Warn => Color32::from_rgba_unmultiplied(245, 190, 95, 30),
                },
            );
            if dot > 0.0 {
                painter.circle_filled(pos2(rect.left() + 14.0, rect.center().y), 3.5, color);
            }
            painter.galley(
                pos2(
                    rect.left() + 10.0 + dot,
                    rect.center().y - label.size().y / 2.0,
                ),
                label,
                color,
            );
            x = rect.right() + 8.0;
        }
        top = bar.bottom() + margin;
    }
    let dock_height = if compact { 52.0 } else { 64.0 };
    let dock = Rect::from_min_max(
        pos2(
            screen.left() + margin,
            screen.bottom() - margin - dock_height,
        ),
        pos2(screen.right() - margin, screen.bottom() - margin),
    );
    let panel_width = if compact {
        dock.width()
    } else {
        460.0_f32.min(screen.width() - 2.0 * margin)
    };
    let panel = Rect::from_min_max(
        pos2(screen.right() - margin - panel_width, top),
        pos2(screen.right() - margin, (dock.top() - 12.0).max(top + 1.0)),
    );
    let glass = Color32::from_rgba_unmultiplied(22, 25, 31, 238);
    for (rect, radius) in [(panel, 16.0), (dock, 16.0)] {
        painter.add(
            egui::Shadow {
                offset: [0, 18],
                blur: 44,
                spread: 0,
                color: Color32::from_black_alpha(90),
            }
            .as_shape(rect, radius),
        );
        painter.rect(
            rect,
            radius,
            glass,
            Stroke::new(1.0, LINE),
            StrokeKind::Inside,
        );
    }
    root.interact(panel, Id::unique("overlay panel"), Sense::click());
    root.interact(dock, Id::unique("overlay dock"), Sense::click());
    let rail_width = if compact { 52.0 } else { 68.0 };
    let rail = Rect::from_min_size(panel.min, vec2(rail_width, panel.height()));
    painter.vline(
        rail.right(),
        rail.y_range().shrink(1.0),
        Stroke::new(1.0, LINE),
    );
    let tab_id = Id::unique("overlay tab");
    let mut tab = root
        .data(|d| d.get_temp::<usize>(tab_id))
        .unwrap_or(0)
        .min(tabs.len().saturating_sub(1));
    // Shrink the tabs rather than hide any when the panel is short.
    let gap = if compact { 4.0 } else { 6.0 };
    let count = tabs.len().max(1) as f32;
    let size = (rail_width - 18.0)
        .min((rail.height() - 18.0 - gap * (count - 1.0)) / count)
        .max(20.0);
    for (index, &(icon, label)) in tabs.iter().enumerate() {
        let rect = Rect::from_min_size(
            pos2(
                rail.center().x - size / 2.0,
                rail.top() + 9.0 + index as f32 * (size + gap),
            ),
            Vec2::splat(size),
        );
        if nav_button(
            root,
            rect,
            Id::unique(("overlay nav", index)),
            icon,
            label,
            index == tab,
            false,
        )
        .on_hover_text(label)
        .clicked()
        {
            tab = index;
        }
    }
    root.data_mut(|d| d.insert_temp(tab_id, tab));
    let inner = Rect::from_min_max(
        pos2(
            rail.right() + if compact { 12.0 } else { 20.0 },
            panel.top() + if compact { 12.0 } else { 18.0 },
        ),
        pos2(
            panel.right() - if compact { 12.0 } else { 20.0 },
            panel.bottom() - 10.0,
        ),
    );
    let heading = tabs.get(tab).map_or("", |(_, label)| *label);
    painter.text(
        inner.min,
        Align2::LEFT_TOP,
        heading,
        FontId::proportional(if compact { 17.0 } else { 20.0 }),
        TEXT,
    );
    let content = Rect::from_min_max(
        pos2(
            inner.left(),
            inner.top() + if compact { 30.0 } else { 40.0 },
        ),
        inner.max,
    );
    OverlayLayout {
        content,
        footer: dock.shrink2(vec2(10.0, 0.0)),
        panel,
        tab,
        close,
        compact,
    }
}

pub fn overlay_content(ui: &mut Ui, rect: Rect, draw: impl FnOnce(&mut Ui)) {
    if rect.height() > 8.0 {
        scroll_body(ui, "overlay content", rect, draw);
    }
}

pub fn overlay_dock(ui: &mut Ui, rect: Rect, draw: impl FnOnce(&mut Ui)) {
    ui.scope_builder(
        UiBuilder::new()
            .id_salt("overlay dock")
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing.x = 8.0;
            draw(ui);
        },
    );
}
