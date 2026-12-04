use crate::i18n::Language;
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Stroke, pos2, vec2};

const BLACK: Color32 = Color32::from_rgb(4, 9, 4);
pub const ACCENT: Color32 = Color32::from_rgb(133, 220, 83);
const DIM: Color32 = Color32::from_rgb(113, 176, 84);
const LINE: Color32 = Color32::from_rgb(53, 85, 41);

pub struct Textures {
    glass: egui::TextureHandle,
    mark: egui::TextureHandle,
}

pub fn configure(ctx: &egui::Context) -> Textures {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Departure Mono".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/DepartureMono-Regular.otf"))
            .into(),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "Departure Mono".into());
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        for (kind, size) in [
            (egui::TextStyle::Body, 17.0),
            (egui::TextStyle::Button, 17.0),
            (egui::TextStyle::Small, 15.0),
            (egui::TextStyle::Monospace, 17.0),
            (egui::TextStyle::Heading, 30.0),
        ] {
            style.text_styles.insert(kind, FontId::monospace(size));
        }
        style.spacing.item_spacing = vec2(8.0, 5.0);
        style.spacing.button_padding = vec2(8.0, 2.0);
        style.spacing.interact_size.y = 28.0;
        style.spacing.combo_height = 198.0;
        style.spacing.slider_width = 125.0;
        let v = &mut style.visuals;
        v.window_fill = BLACK;
        v.panel_fill = BLACK;
        v.extreme_bg_color = BLACK;
        v.faint_bg_color = Color32::from_rgb(14, 26, 12);
        v.window_corner_radius = 0.into();
        v.menu_corner_radius = 0.into();
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_shadow = Default::default();
        v.popup_shadow = Default::default();
        v.weak_text_color = Some(DIM);
        v.warn_fg_color = Color32::from_rgb(196, 238, 119);
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, BLACK);
        v.slider_trailing_fill = true;
        for (widget, fill, edge) in [
            (&mut v.widgets.noninteractive, BLACK, LINE),
            (&mut v.widgets.inactive, Color32::from_rgb(15, 28, 12), LINE),
            (
                &mut v.widgets.hovered,
                Color32::from_rgb(30, 53, 20),
                ACCENT,
            ),
            (&mut v.widgets.active, Color32::from_rgb(45, 69, 28), ACCENT),
            (&mut v.widgets.open, Color32::from_rgb(26, 44, 19), ACCENT),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, edge);
            widget.fg_stroke = Stroke::new(1.0, ACCENT);
            widget.corner_radius = 0.into();
            widget.expansion = 0.0;
        }
    });
    // Static grain and edge wear stay locked to the menu glass at every frame rate.
    let side = 512;
    let mut noise = 947u32;
    let mut pixels = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
            let grain = (noise >> 29) as u8;
            let dx = (x as f32 / 511.0 - 0.5) * 2.0;
            let dy = (y as f32 / 511.0 - 0.5) * 2.0;
            let glow = (1.0 - 0.65 * dx * dx - 0.7 * dy * dy).max(0.0);
            let edge = x.min(y).min(511 - x).min(511 - y);
            let wear = if edge < 3 {
                grain * (3 - edge as u8)
            } else {
                0
            };
            let luma = 2 + grain / 3 + wear;
            pixels.push(Color32::from_rgb(
                luma,
                luma + (5.0 * glow) as u8 + grain / 3,
                luma.saturating_sub(1),
            ));
        }
    }
    let glass = ctx.load_texture(
        "VHS menu glass",
        egui::ColorImage::new([side, side], pixels),
        egui::TextureOptions::NEAREST,
    );
    let mark = ctx.load_texture(
        "PlayPort mark",
        egui::ColorImage::from_rgba_unmultiplied(
            [128, 128],
            include_bytes!("../assets/playport-mark.rgba"),
        ),
        egui::TextureOptions::LINEAR,
    );
    Textures { glass, mark }
}

// The chrome follows the reference's square title-safe composition inside a resizable window.
pub fn screen(
    root: &mut egui::Ui,
    textures: &Textures,
    title: &str,
    home: bool,
    lang: Language,
    draw: impl FnOnce(&mut egui::Ui),
) -> bool {
    let rect = root.ctx().content_rect();
    let painter = root.painter().clone();
    painter.image(
        textures.glass.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    let framing = rect.shrink(3.0);
    painter.rect_stroke(
        framing,
        4,
        Stroke::new(1.0, Color32::from_rgb(32, 43, 24)),
        egui::StrokeKind::Inside,
    );
    let compact = rect.height() < 460.0 || rect.width() < 440.0;
    let inset = (rect.width() * 0.06).clamp(14.0, 54.0);
    let top = rect.top() + if compact { 8.0 } else { rect.height() * 0.055 };
    let small = FontId::monospace(if compact { 14.0 } else { 18.0 });
    let mark_size = if compact { 24.0 } else { 36.0 };
    let mark = Rect::from_min_size(pos2(rect.left() + inset, top), vec2(mark_size, mark_size));
    painter.image(
        textures.mark.id(),
        mark,
        Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    let brand = painter.text(
        pos2(mark.right() + 8.0, mark.center().y),
        Align2::LEFT_CENTER,
        concat!("PLAYPORT ", env!("CARGO_PKG_VERSION")),
        small.clone(),
        ACCENT,
    );
    let switch_language = home
        && root
            .scope_builder(
                egui::UiBuilder::new()
                    .id_salt("language")
                    .max_rect(Rect::from_min_max(
                        pos2(brand.right(), top),
                        pos2(rect.right() - inset, mark.bottom()),
                    ))
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
                |ui| {
                    ui.button(RichText::new(lang.text("Português", "English")).size(small.size))
                        .on_hover_text(lang.text("Switch to Portuguese", "Mudar para inglês"))
                        .clicked()
                },
            )
            .inner;
    let width = (rect.width() * 0.58)
        .clamp(420.0, 548.0)
        .min(rect.width() - 2.0 * inset);
    let title_y = rect.top() + if compact { 46.0 } else { rect.height() * 0.155 };
    let heading = painter.text(
        pos2(rect.center().x, title_y),
        Align2::CENTER_CENTER,
        title,
        FontId::monospace(if compact { 23.0 } else { 34.0 }),
        ACCENT,
    );
    let span = width;
    for dir in [-1.0, 1.0] {
        let mut x = heading.width() * 0.5 + 14.0;
        while x + 12.0 < span * 0.5 {
            let pos = pos2(rect.center().x + dir * x, title_y + 1.0);
            painter.line_segment([pos, pos + vec2(dir * 12.0, 0.0)], Stroke::new(3.0, ACCENT));
            x += 22.0;
        }
    }
    let body_top = if compact {
        title_y + 22.0
    } else {
        rect.top() + rect.height() * 0.244
    };
    let body_bottom = if compact {
        rect.bottom() - 10.0
    } else {
        rect.bottom() - rect.height() * 0.158
    };
    let body = Rect::from_min_max(
        pos2(rect.center().x - width / 2.0, body_top),
        pos2(rect.center().x + width / 2.0, body_bottom),
    );
    root.scope_builder(
        egui::UiBuilder::new()
            .id_salt(("setup", title))
            .max_rect(body),
        |ui| {
            ui.set_clip_rect(body);
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .max_height(body.height())
                .show(ui, draw);
        },
    );
    if !compact {
        footer(&painter, rect, inset, lang);
    }
    scanlines(&painter, rect);
    switch_language
}

fn scanlines(painter: &egui::Painter, rect: Rect) {
    for y in (0..rect.height() as usize).step_by(3) {
        painter.hline(
            rect.x_range(),
            rect.top() + y as f32,
            Stroke::new(0.7, Color32::from_black_alpha(31)),
        );
    }
}

fn footer(p: &egui::Painter, rect: Rect, inset: f32, lang: Language) {
    let base = rect.bottom() - rect.height() * 0.055;
    let left = rect.left() + inset;
    let right = rect.right() - inset;
    let small = FontId::monospace(13.0);
    p.text(
        pos2(rect.center().x, base - 13.0),
        Align2::CENTER_BOTTOM,
        "PLAYPORT",
        FontId::monospace(if rect.width() < 490.0 { 27.0 } else { 40.0 }),
        ACCENT,
    );
    p.text(
        pos2(rect.center().x, base),
        Align2::CENTER_BOTTOM,
        env!("CARGO_PKG_VERSION"),
        small.clone(),
        ACCENT,
    );
    if rect.width() < 490.0 {
        return;
    }
    let center = pos2(left + 19.0, base - 28.0);
    for radius in [19.0, 12.0, 5.0] {
        p.add(egui::Shape::ellipse_stroke(
            center,
            vec2(radius, 10.0),
            Stroke::new(1.0, ACCENT),
        ));
    }
    for y in [-4.0, 3.0] {
        p.line_segment(
            [center + vec2(-17.0, y), center + vec2(17.0, y)],
            Stroke::new(1.0, ACCENT),
        );
    }
    p.text(
        pos2(left, base),
        Align2::LEFT_BOTTOM,
        lang.text("VIDEO I/O", "E/S DE VÍDEO"),
        small.clone(),
        DIM,
    );
    let mut x = right;
    for byte in concat!("PLAYPORT", env!("CARGO_PKG_VERSION")).bytes() {
        for shift in [0, 2, 4, 6] {
            let w = 0.8 + (byte >> shift & 3) as f32 * 0.45;
            x -= w;
            p.rect_filled(
                Rect::from_min_size(pos2(x, base - 41.0), vec2(w, 20.0)),
                0,
                ACCENT,
            );
            x -= 0.75;
        }
    }
    p.text(
        pos2(right, base),
        Align2::RIGHT_BOTTOM,
        lang.text("DEVICE SETUP", "CONFIG. DE DISPOSITIVOS"),
        small,
        DIM,
    );
}

pub fn preview_modal(
    ctx: &egui::Context,
    textures: &Textures,
    lang: Language,
    draw: impl FnOnce(&mut egui::Ui),
) -> bool {
    let viewport = ctx.content_rect().size();
    let compact = viewport.y < 430.0 || viewport.x < 440.0;
    let padding: i8 = if compact { 12 } else { 20 };
    let margin = if compact { 12.0 } else { 32.0 };
    let outer = vec2(
        (viewport.x - 2.0 * margin).clamp(1.0, 504.0),
        (viewport.y - 2.0 * margin).clamp(1.0, 396.0),
    );
    let inner =
        (outer - egui::Vec2::splat(2.0 * (f32::from(padding) + 1.0))).max(egui::Vec2::splat(1.0));
    let id = egui::Id::unique("preview controls modal");
    let modal = egui::Modal::new(id)
        .area(
            egui::Modal::default_area(id)
                .default_size(outer)
                .fade_in(false),
        )
        .backdrop_color(Color32::from_black_alpha(104))
        .frame(
            egui::Frame::new()
                .fill(BLACK)
                .inner_margin(padding)
                .stroke(Stroke::new(1.0, LINE)),
        )
        .show(ctx, |ui| {
            ui.set_width(inner.x);
            ui.set_max_height(inner.y);
            let grain = ui.painter().add(egui::Shape::Noop);
            ui.horizontal(|ui| {
                let side = if compact { 30.0 } else { 42.0 };
                ui.image((textures.mark.id(), vec2(side, side)));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("PLAYPORT").size(12.0).color(DIM));
                    ui.label(
                        RichText::new(lang.text("PREVIEW", "PRÉVIA")).size(if compact {
                            17.0
                        } else {
                            23.0
                        }),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("×")
                        .on_hover_text(lang.text("Close menu (Esc)", "Fechar menu (Esc)"))
                        .clicked()
                    {
                        ui.close();
                    }
                });
            });
            ui.separator();
            draw(ui);
            let panel = ui.min_rect().expand(f32::from(padding));
            ui.painter().set(
                grain,
                egui::Shape::image(
                    textures.glass.id(),
                    panel,
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    Color32::WHITE,
                ),
            );
            scanlines(ui.painter(), panel);
        });
    modal.should_close()
}

pub fn picker<'a, T: Copy>(
    ui: &mut egui::Ui,
    lang: Language,
    salt: &str,
    selected: Option<impl PartialEq<T>>,
    choices: impl Iterator<Item = (T, &'a str)> + Clone,
) -> Option<T> {
    let caption = choices
        .clone()
        .find(|(id, _)| selected.as_ref().is_some_and(|s| s == id))
        .map_or(
            if selected.is_some() {
                lang.text("Selection unavailable", "Seleção indisponível")
            } else {
                lang.text("Choose…", "Selecionar…")
            },
            |(_, label)| label,
        );
    let filter_id = ui.make_persistent_id(("filter", salt));
    let mut picked = None;
    let width = ui.available_width();
    let response = egui::ComboBox::from_id_salt(salt)
        .width(width)
        .truncate()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .selected_text(caption)
        .show_ui(ui, |ui| {
            ui.set_width((width - 20.0).max(1.0));
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            let mut filter = String::new();
            if choices.clone().take(9).count() > 8 {
                filter = ui
                    .data_mut(|data| data.get_temp(filter_id))
                    .unwrap_or_default();
                ui.add(
                    egui::TextEdit::singleline(&mut filter)
                        .hint_text(lang.text("Filter options…", "Filtrar opções…"))
                        .desired_width(ui.available_width()),
                );
                ui.data_mut(|data| data.insert_temp(filter_id, filter.clone()));
                filter = filter.to_lowercase();
            }
            let mut any = false;
            for (id, label) in choices
                .filter(|(_, label)| filter.is_empty() || label.to_lowercase().contains(&filter))
            {
                any = true;
                let row =
                    egui::Button::selectable(selected.as_ref().is_some_and(|s| s == &id), label)
                        .min_size(vec2(ui.available_width(), ui.spacing().interact_size.y));
                if ui.add(row).clicked() {
                    picked = Some(id);
                    ui.close();
                }
            }
            if !any {
                ui.weak(lang.text("No matching options", "Nenhuma opção encontrada"));
            }
        });
    if response.inner.is_none() {
        ui.data_mut(|data| data.remove::<String>(filter_id));
    }
    response.response.on_hover_text(caption);
    picked
}

pub fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label.to_uppercase()).color(BLACK))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
}

pub fn section(ui: &mut egui::Ui, label: &str) {
    ui.label(RichText::new(label).size(16.0).color(DIM));
}

pub fn toggle(ui: &mut egui::Ui, value: &mut bool, label: &str, lang: Language) {
    let button = egui::Button::new(label.to_uppercase()).right_text(if *value {
        lang.text("[ ON ]", "[ SIM ]")
    } else {
        lang.text("[ OFF ]", "[ NÃO ]")
    });
    if ui
        .add_sized(vec2(ui.available_width(), 30.0), button)
        .clicked()
    {
        *value = !*value;
    }
}

pub fn draw_mix(ui: &mut egui::Ui, mix: &mut crate::audio::Mix, lang: Language) {
    ui.horizontal_wrapped(|ui| {
        ui.label("VOLUME");
        ui.add(
            egui::Slider::new(&mut mix.volume, 0..=100)
                .suffix("%")
                .trailing_fill(true),
        );
        ui.checkbox(&mut mix.muted, lang.text("MUTE", "MUDO"));
    });
}

/// A single focus cursor serves the mouse, arrow keys and Tab navigation.
pub fn menu(
    ui: &mut egui::Ui,
    items: &[(&str, bool)],
    last_line: &str,
    lang: Language,
) -> Option<usize> {
    let mut action = None;
    let mut initial_focus = ui.memory(|m| m.focused().is_none());
    let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
    let compact = ui.available_width() < 490.0 || ui.ctx().content_rect().height() < 460.0;
    let size = if compact { 21.0 } else { 27.0 };
    ui.spacing_mut().item_spacing.y = 1.0;
    for (index, &(label, enabled)) in items.iter().enumerate() {
        let id = ui.next_auto_id();
        let active = enabled && (ui.memory(|m| m.has_focus(id)) || initial_focus);
        let text = RichText::new(label)
            .size(size)
            .color(if active { BLACK } else { ACCENT });
        let button = egui::Button::new(text)
            .right_text(
                RichText::new(if active { "▶" } else { "" })
                    .size(14.0)
                    .color(BLACK),
            )
            .min_size(vec2(
                ui.available_width(),
                if compact { 29.0 } else { 36.0 },
            ))
            .fill(if active { ACCENT } else { Color32::TRANSPARENT })
            .stroke(Stroke::NONE);
        let response = ui.add_enabled(enabled, button);
        if enabled && (initial_focus || (moved && response.hovered())) {
            response.request_focus();
            initial_focus = false;
        }
        if response.clicked() {
            action = Some(index);
        }
    }
    ui.add_space(if compact { 8.0 } else { 18.0 });
    let w = ui.available_width();
    let (line, _) = ui.allocate_exact_size(vec2(w, 1.0), egui::Sense::hover());
    ui.painter()
        .hline(line.x_range(), line.center().y, Stroke::new(1.5, ACCENT));
    ui.add_space(8.0);
    ui.label(
        RichText::new(format!(
            "{}\n{last_line}",
            lang.text(
                "SELECT : ↑ ↓ KEY\nSET    : ENTER",
                "SELECIONAR : ↑ ↓\nCONFIRMAR  : ENTER"
            )
        ))
        .size(if compact { 16.0 } else { 21.0 }),
    );
    action
}
