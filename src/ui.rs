use egui::{Align2, Color32, Frame, Margin, RichText, Stroke, vec2};

const BACKGROUND: Color32 = Color32::from_rgb(17, 15, 27);
const PANEL: Color32 = Color32::from_rgb(28, 24, 43);
const FIELD: Color32 = Color32::from_rgb(38, 33, 56);
const BORDER: Color32 = Color32::from_rgb(66, 56, 92);
pub const ACCENT: Color32 = Color32::from_rgb(111, 245, 163);

pub fn configure(context: &egui::Context) -> egui::TextureHandle {
    context.set_theme(egui::Theme::Dark);
    context.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = vec2(9.0, 7.0);
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.combo_height = 270.0;
        style.spacing.slider_width = 130.0;
        let visuals = &mut style.visuals;
        visuals.window_fill = PANEL;
        visuals.window_stroke = Stroke::new(1.0, BORDER);
        visuals.extreme_bg_color = BACKGROUND;
        visuals.panel_fill = BACKGROUND;
        visuals.widgets.noninteractive.fg_stroke =
            Stroke::new(1.0, Color32::from_rgb(237, 231, 248));
        visuals.weak_text_color = Some(Color32::from_rgb(176, 169, 195));
        visuals.hyperlink_color = ACCENT;
        visuals.selection.bg_fill = Color32::from_rgb(54, 70, 68);
        visuals.selection.stroke = Stroke::new(1.0, ACCENT);
        visuals.slider_trailing_fill = true;
        for (widget, fill, outline) in [
            (&mut visuals.widgets.inactive, FIELD, BORDER),
            (
                &mut visuals.widgets.hovered,
                Color32::from_rgb(53, 45, 76),
                Color32::from_rgb(137, 112, 200),
            ),
            (
                &mut visuals.widgets.active,
                Color32::from_rgb(57, 46, 82),
                ACCENT,
            ),
            (
                &mut visuals.widgets.open,
                Color32::from_rgb(53, 45, 76),
                Color32::from_rgb(137, 112, 200),
            ),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, outline);
            widget.corner_radius = 6.into();
        }
    });
    context.load_texture(
        "PlayPort logo",
        egui::ColorImage::from_rgba_unmultiplied(
            [128, 128],
            include_bytes!("../assets/playport-mark.rgba"),
        ),
        egui::TextureOptions::LINEAR,
    )
}

pub fn panel(padding: i8) -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(12)
        .inner_margin(Margin::same(padding))
}

pub fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).strong().color(BACKGROUND))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
}

pub fn logo(ui: &mut egui::Ui, texture: &egui::TextureHandle, size: f32) {
    ui.add(egui::Image::new((texture.id(), vec2(size, size))));
}

pub fn startup(root: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui)) {
    let rect = root.ctx().content_rect();
    let painter = root.painter();
    painter.rect_filled(rect, 0.0, BACKGROUND);
    let grid = Stroke::new(1.0, Color32::from_rgb(24, 21, 39));
    for x in (0..=(rect.width() as usize)).step_by(40) {
        let x = rect.center().x + x as f32 - (rect.width() / 80.0).floor() * 40.0;
        painter.vline(x, rect.y_range(), grid);
    }
    for y in (0..=(rect.height() as usize)).step_by(40) {
        let y = rect.top() + y as f32;
        painter.hline(rect.x_range(), y, grid);
    }
    let width = (rect.width() - 32.0).clamp(1.0, 510.0);
    let height = (rect.height() - 28.0).max(1.0);
    let area = egui::Area::new(egui::Id::unique("device setup"))
        .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .default_size(vec2(width, height))
        .fade_in(false)
        .show(root.ctx(), |ui| {
            ui.set_max_size(vec2(width, height));
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(width);
                    draw(ui);
                });
        });
    if area.response.rect.center().distance(rect.center()) > 2.0 {
        root.ctx().request_repaint();
    }
}

pub fn draw_mix(ui: &mut egui::Ui, mix: &mut crate::audio::Mix) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Volume");
        ui.add(
            egui::Slider::new(&mut mix.volume, 0..=100)
                .suffix("%")
                .trailing_fill(true),
        );
        ui.checkbox(&mut mix.muted, "Mute");
    });
}
