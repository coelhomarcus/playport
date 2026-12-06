//! The pause overlay: a dimmed preview with a clock and status header, floating
//! tool windows and an icon taskbar whose labels appear on hover.

use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Margin, Rect, Response, Sense, Stroke, StrokeKind,
    TextWrapMode, Ui, Vec2, pos2, vec2,
};

use crate::ui::{ACCENT, BG, Icon, MUTED, SOFT, TEXT, WARN, paint_icon, text};

pub const ROW_LINE: Color32 = Color32::from_rgb(44, 49, 59);
pub const TILE: Color32 = Color32::from_rgb(55, 61, 73);
pub const TILE_HOVER: Color32 = Color32::from_rgb(80, 88, 103);
const RADIUS: u8 = 3;
pub const WINDOW_WIDTH: f32 = 380.0;

fn line_galley(ui: &Ui, rich: egui::RichText, width: f32) -> std::sync::Arc<egui::Galley> {
    egui::WidgetText::from(rich).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        width.max(1.0),
        egui::FontSelection::Default,
    )
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            f32::from(RADIUS) + 2.0,
            Stroke::new(2.0, ACCENT),
            StrokeKind::Outside,
        );
    }
}

/// A square tile button with an icon, as used in the taskbar and window chrome.
fn tile(ui: &Ui, rect: Rect, id: Id, icon: Icon, label: &str, active: bool) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    let fill = match (active, response.hovered()) {
        (true, false) => ACCENT,
        (true, true) => Color32::from_rgb(180, 238, 128),
        (false, true) => TILE_HOVER,
        (false, false) => TILE,
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    focus_ring(ui, &response, rect);
    let size = (rect.width() * 0.5).round();
    paint_icon(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(size)),
        if active { BG } else { TEXT },
    );
    response
}

/// Dims the blurred preview behind the overlay.
pub fn backdrop(root: &mut Ui) {
    let screen = root.ctx().content_rect();
    root.painter()
        .rect_filled(screen, 0.0, Color32::from_black_alpha(110));
    // Swallow clicks on empty space so they never reach the preview.
    root.interact(screen, Id::unique("overlay backdrop"), Sense::click());
}

pub struct Header<'a> {
    pub time: Option<String>,
    pub date: Option<String>,
    pub session: String,
    pub title: &'a str,
    pub details: String,
    pub status: String,
    pub healthy: bool,
    pub back: &'a str,
    pub back_hint: &'a str,
    pub home: &'a str,
}

#[derive(Default)]
pub struct HeaderResponse {
    pub close: bool,
    pub home: bool,
    /// The space left between the header and the taskbar.
    pub bottom: f32,
}

pub fn header(root: &mut Ui, header: &Header<'_>) -> HeaderResponse {
    let screen = root.ctx().content_rect();
    let compact = screen.width() < 820.0 || screen.height() < 520.0;
    let painter = root.painter().clone();
    let margin = if compact { 14.0 } else { 40.0 };
    let top = screen.top() + if compact { 12.0 } else { 26.0 };
    let mut response = HeaderResponse::default();

    // Left: clock, date, session length and the way back to the home screen.
    let mut y = top;
    if let Some(time) = &header.time {
        let galley = painter.layout_no_wrap(
            time.clone(),
            FontId::proportional(if compact { 20.0 } else { 26.0 }),
            TEXT,
        );
        y += galley.size().y;
        painter.galley(pos2(screen.left() + margin, top), galley, TEXT);
    }
    if !compact {
        for (line, size, color) in [
            (header.date.as_deref(), 14.0, SOFT),
            (Some(header.session.as_str()), 13.0, MUTED),
        ] {
            if let Some(line) = line {
                let rect = painter.text(
                    pos2(screen.left() + margin, y + 2.0),
                    Align2::LEFT_TOP,
                    line,
                    FontId::proportional(size),
                    color,
                );
                y = rect.bottom();
            }
        }
    }
    let label = line_galley(
        root,
        text(header.home.to_uppercase(), 12.5, 650.0)
            .color(TEXT)
            .extra_letter_spacing(0.4),
        240.0,
    );
    let button = Rect::from_min_size(
        pos2(screen.left() + margin, y + 10.0),
        label.size() + vec2(42.0, 14.0),
    );
    let home = root.interact(button, Id::unique("overlay home"), Sense::click());
    home.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, header.home));
    painter.rect_filled(
        button,
        RADIUS,
        if home.hovered() { TILE_HOVER } else { TILE },
    );
    focus_ring(root, &home, button);
    paint_icon(
        &painter,
        Icon::Home,
        Rect::from_center_size(
            pos2(button.left() + 18.0, button.center().y),
            Vec2::splat(14.0),
        ),
        TEXT,
    );
    painter.galley(
        pos2(
            button.left() + 30.0,
            button.center().y - label.size().y / 2.0,
        ),
        label,
        TEXT,
    );
    response.home = home.clicked();
    let mut bottom = button.bottom();

    // Right: back to the preview, as text and as a close tile.
    let close = Rect::from_min_size(pos2(screen.right() - margin - 44.0, top), Vec2::splat(44.0));
    let mut close_clicked = tile(
        root,
        close,
        Id::unique("overlay close"),
        Icon::Close,
        header.back,
        false,
    )
    .clicked();
    let mut right_edge = close.left();
    if !compact {
        let title =
            painter.layout_no_wrap(header.back.to_owned(), FontId::proportional(18.0), TEXT);
        let hint = painter.layout_no_wrap(
            header.back_hint.to_owned(),
            FontId::proportional(13.0),
            MUTED,
        );
        let width = title.size().x.max(hint.size().x);
        let area = Rect::from_min_max(
            pos2(close.left() - 14.0 - width, close.top()),
            pos2(close.left() - 10.0, close.bottom()),
        );
        let back = root.interact(area, Id::unique("overlay back"), Sense::click());
        let color = if back.hovered() { ACCENT } else { TEXT };
        let title_height = title.size().y;
        painter.galley(
            pos2(area.right() - title.size().x, area.top() + 2.0),
            title,
            color,
        );
        painter.galley(
            pos2(
                area.right() - hint.size().x,
                area.top() + 4.0 + title_height,
            ),
            hint,
            MUTED,
        );
        close_clicked |= back.clicked();
        right_edge = area.left();
    }
    response.close = close_clicked;

    // Center: the input, its mode and the signal state.
    if !compact {
        let center = screen.center().x;
        let half = (center - (screen.left() + margin + 220.0))
            .min(right_edge - 20.0 - center)
            .max(0.0);
        if half > 80.0 {
            let width = half * 2.0;
            let title = line_galley(root, text(header.title, 26.0, 700.0).color(TEXT), width);
            let details = line_galley(root, text(&header.details, 13.5, 450.0).color(SOFT), width);
            let status = line_galley(
                root,
                text(&header.status, 13.0, 550.0).color(if header.healthy { ACCENT } else { WARN }),
                width - 16.0,
            );
            let mut y = top - 2.0;
            let title_height = title.size().y;
            painter.galley(pos2(center - title.size().x / 2.0, y), title, TEXT);
            y += title_height + 2.0;
            let details_height = details.size().y;
            painter.galley(pos2(center - details.size().x / 2.0, y), details, SOFT);
            y += details_height + 4.0;
            let total = status.size().x + 14.0;
            let left = center - total / 2.0;
            painter.circle_filled(
                pos2(left + 4.0, y + status.size().y / 2.0),
                4.0,
                if header.healthy { ACCENT } else { WARN },
            );
            let status_height = status.size().y;
            painter.galley(pos2(left + 14.0, y), status, TEXT);
            bottom = bottom.max(y + status_height);
        }
    }
    response.bottom = bottom.max(close.bottom()) + if compact { 10.0 } else { 18.0 };
    response
}

pub struct Tool<'a> {
    pub icon: Icon,
    pub label: &'a str,
    pub active: bool,
}

/// Evenly spaced square icon tiles centered at the bottom. The label of the
/// hovered tile is drawn under it.
pub fn taskbar(root: &mut Ui, tools: &[Tool<'_>]) -> (Option<usize>, Rect) {
    let screen = root.ctx().content_rect();
    let compact = screen.width() < 820.0 || screen.height() < 520.0;
    let size = if compact { 38.0 } else { 48.0 };
    let gap = if compact { 6.0 } else { 10.0 };
    let label_space = if compact { 22.0 } else { 34.0 };
    let width = tools.len() as f32 * size + tools.len().saturating_sub(1) as f32 * gap;
    let top = screen.bottom() - label_space - size - if compact { 4.0 } else { 14.0 };
    let mut x = screen.center().x - width / 2.0;
    let mut clicked = None;
    let mut hovered = None;
    for (index, tool) in tools.iter().enumerate() {
        let rect = Rect::from_min_size(pos2(x, top), Vec2::splat(size));
        let response = tile(
            root,
            rect,
            Id::unique(("overlay tool", index)),
            tool.icon,
            tool.label,
            tool.active,
        );
        if response.clicked() {
            clicked = Some(index);
        }
        if response.hovered() || response.has_focus() {
            hovered = Some((rect, tool.label));
        }
        x = rect.right() + gap;
    }
    if let Some((rect, label)) = hovered {
        let galley = root.painter().layout_no_wrap(
            label.to_owned(),
            FontId::proportional(if compact { 13.0 } else { 15.0 }),
            TEXT,
        );
        let x = (rect.center().x - galley.size().x / 2.0)
            .clamp(screen.left() + 8.0, screen.right() - 8.0 - galley.size().x);
        root.painter()
            .galley(pos2(x, rect.bottom() + 6.0), galley, TEXT);
    }
    let bar = Rect::from_min_size(
        pos2(screen.center().x - width / 2.0, top),
        vec2(width, size),
    );
    (clicked, bar)
}

/// Which tool windows are open or pinned. Kept in egui memory for the session.
#[derive(Clone, Default)]
pub struct Windows {
    pub open: Vec<bool>,
    pub pinned: Vec<bool>,
}

impl Windows {
    fn id() -> Id {
        Id::unique("overlay windows")
    }

    pub fn load(ctx: &egui::Context, count: usize, initially_open: usize) -> Self {
        let mut state = ctx
            .data(|d| d.get_temp::<Self>(Self::id()))
            .unwrap_or_else(|| Self {
                open: (0..count).map(|i| i == initially_open).collect(),
                pinned: vec![false; count],
            });
        state.open.resize(count, false);
        state.pinned.resize(count, false);
        state
    }

    pub fn store(self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(Self::id(), self));
    }

    pub fn any_pinned(&self) -> bool {
        self.open
            .iter()
            .zip(&self.pinned)
            .any(|(open, pinned)| *open && *pinned)
    }
}

/// A floating tool window. When `interactive` is false the window is shown
/// pinned over the running preview and ignores the pointer.
#[allow(clippy::too_many_arguments)]
pub fn window(
    ctx: &egui::Context,
    index: usize,
    title: &str,
    default_pos: egui::Pos2,
    area: Rect,
    interactive: bool,
    state: &mut Windows,
    content: impl FnOnce(&mut Ui),
) -> Option<Rect> {
    let frame = egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            30,
            34,
            42,
            if interactive { 250 } else { 225 },
        ))
        .stroke(Stroke::new(1.0, Color32::from_rgb(52, 58, 70)))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 12,
            bottom: 16,
        })
        .shadow(egui::Shadow {
            offset: [0, 14],
            blur: 36,
            spread: 0,
            color: Color32::from_black_alpha(120),
        });
    let width = WINDOW_WIDTH.min(area.width() - 8.0).max(200.0);
    let mut open = state.open[index];
    let mut pinned = state.pinned[index];
    let shown = egui::Window::new(title)
        .id(Id::unique(("overlay window", index)))
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .frame(frame)
        .default_pos(default_pos)
        .constrain_to(area)
        .interactable(interactive)
        .show(ctx, |ui| {
            ui.set_width(width - 32.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.label(text(title, if interactive { 21.0 } else { 16.0 }, 700.0).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if interactive {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                        if chrome_button(ui, rect, ("close", index), Icon::Close, "Close", false)
                            .clicked()
                        {
                            open = false;
                            pinned = false;
                        }
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                        if chrome_button(ui, rect, ("pin", index), Icon::Pin, "Pin", pinned)
                            .on_hover_text(if pinned {
                                "Unpin"
                            } else {
                                "Pin over the preview"
                            })
                            .clicked()
                        {
                            pinned = !pinned;
                        }
                    } else {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                        paint_icon(ui.painter(), Icon::Pin, rect, ACCENT);
                    }
                });
            });
            ui.add_space(10.0);
            egui::ScrollArea::vertical()
                .id_salt(("overlay window body", index))
                .max_height((area.height() - 90.0).max(60.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    content(ui);
                });
        });
    state.open[index] = open;
    state.pinned[index] = pinned;
    shown.map(|shown| shown.response.rect)
}

fn chrome_button(
    ui: &Ui,
    rect: Rect,
    salt: (&str, usize),
    icon: Icon,
    label: &str,
    active: bool,
) -> Response {
    let response = ui.interact(rect, Id::unique(("overlay chrome", salt)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    if response.hovered() {
        ui.painter().rect_filled(rect, RADIUS, TILE);
    }
    focus_ring(ui, &response, rect);
    paint_icon(
        ui.painter(),
        icon,
        rect.shrink(7.0),
        if active {
            ACCENT
        } else if response.hovered() {
            TEXT
        } else {
            MUTED
        },
    );
    response
}

/// A quiet uppercase label over a group of rows.
pub fn section(ui: &mut Ui, label: &str) {
    let galley = line_galley(
        ui,
        text(label.to_uppercase(), 11.5, 650.0)
            .color(MUTED)
            .extra_letter_spacing(0.9),
        ui.available_width() - 20.0,
    );
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), galley.size().y + 12.0),
        Sense::hover(),
    );
    ui.painter().galley(
        pos2(rect.left() + 10.0, rect.bottom() - 4.0 - galley.size().y),
        galley,
        MUTED,
    );
}

/// Space between two sections.
pub fn gap(ui: &mut Ui) {
    ui.add_space(16.0);
}

fn separator(ui: &Ui, rect: Rect) {
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, ROW_LINE),
    );
}

/// A list row with a label and a value. Long values move under the label.
pub fn row(ui: &mut Ui, label: &str, value: &str) {
    let width = ui.available_width();
    let pad = 10.0;
    let label_galley = line_galley(ui, text(label, 14.0, 450.0).color(SOFT), width * 0.45);
    let inline = egui::WidgetText::from(text(value, 14.0, 550.0).color(TEXT)).into_galley(
        ui,
        Some(TextWrapMode::Wrap),
        width - 3.0 * pad - label_galley.size().x,
        egui::FontSelection::Default,
    );
    if inline.rows.len() <= 1 {
        let (rect, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
        ui.painter().galley(
            pos2(
                rect.left() + pad,
                rect.center().y - label_galley.size().y / 2.0,
            ),
            label_galley,
            SOFT,
        );
        ui.painter().galley(
            pos2(
                rect.right() - pad - inline.size().x,
                rect.center().y - inline.size().y / 2.0,
            ),
            inline,
            TEXT,
        );
        separator(ui, rect);
    } else {
        let stacked = egui::WidgetText::from(text(value, 14.0, 550.0).color(TEXT)).into_galley(
            ui,
            Some(TextWrapMode::Wrap),
            width - 2.0 * pad,
            egui::FontSelection::Default,
        );
        let height = 10.0 + label_galley.size().y + 3.0 + stacked.size().y + 10.0;
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let label_height = label_galley.size().y;
        ui.painter().galley(
            pos2(rect.left() + pad, rect.top() + 10.0),
            label_galley,
            SOFT,
        );
        ui.painter().galley(
            pos2(rect.left() + pad, rect.top() + 13.0 + label_height),
            stacked,
            TEXT,
        );
        separator(ui, rect);
    }
}

/// A list row with a key chip on the right.
pub fn key_row(ui: &mut Ui, key: &str, label: &str) {
    let width = ui.available_width();
    let chip = line_galley(ui, text(key, 12.5, 650.0).color(TEXT), 140.0);
    let chip_size = chip.size() + vec2(14.0, 8.0);
    let label = line_galley(
        ui,
        text(label, 14.0, 450.0).color(SOFT),
        width - chip_size.x - 30.0,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(width, 38.0), Sense::hover());
    ui.painter().galley(
        pos2(rect.left() + 10.0, rect.center().y - label.size().y / 2.0),
        label,
        SOFT,
    );
    let chip_rect = Rect::from_min_size(
        pos2(
            rect.right() - 10.0 - chip_size.x,
            rect.center().y - chip_size.y / 2.0,
        ),
        chip_size,
    );
    ui.painter().rect_filled(chip_rect, 2.0, TILE);
    ui.painter()
        .galley(chip_rect.center() - chip.size() / 2.0, chip, TEXT);
    separator(ui, rect);
}

/// A clickable list row with a square check on the right.
pub fn toggle_row(ui: &mut Ui, value: &mut bool, label: &str, hint: Option<&str>) {
    let width = ui.available_width();
    let label_galley = line_galley(ui, text(label, 14.0, 500.0).color(TEXT), width - 60.0);
    let hint = hint.map(|hint| line_galley(ui, text(hint, 12.5, 400.0).color(MUTED), width - 60.0));
    let height = if hint.is_some() { 50.0 } else { 38.0 };
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *value, label));
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 2.0, Color32::from_white_alpha(8));
    }
    focus_ring(ui, &response, rect);
    let text_height = label_galley.size().y + hint.as_ref().map_or(0.0, |h| h.size().y + 2.0);
    let top = rect.center().y - text_height / 2.0;
    let label_height = label_galley.size().y;
    ui.painter()
        .galley(pos2(rect.left() + 10.0, top), label_galley, TEXT);
    if let Some(hint) = hint {
        ui.painter().galley(
            pos2(rect.left() + 10.0, top + label_height + 2.0),
            hint,
            MUTED,
        );
    }
    let check = Rect::from_center_size(
        pos2(rect.right() - 20.0, rect.center().y),
        Vec2::splat(20.0),
    );
    if *value {
        ui.painter().rect_filled(check, 2.0, ACCENT);
        ui.painter().add(egui::Shape::line(
            vec![
                check.left_center() + vec2(4.5, 0.5),
                check.center() + vec2(-1.5, 5.0),
                check.right_top() + vec2(-4.5, 5.5),
            ],
            Stroke::new(2.2, BG),
        ));
    } else {
        ui.painter()
            .rect_stroke(check, 2.0, Stroke::new(1.5, MUTED), StrokeKind::Inside);
    }
    separator(ui, rect);
}

fn chevron(painter: &egui::Painter, center: egui::Pos2, open: bool, color: Color32) {
    let (tip, wing) = if open { (-3.0, 3.0) } else { (3.0, -3.0) };
    painter.add(egui::Shape::line(
        vec![
            center + vec2(-5.0, wing),
            center + vec2(0.0, tip),
            center + vec2(5.0, wing),
        ],
        Stroke::new(1.8, color),
    ));
}

/// A field that opens a list of options, each with a short description.
/// Returns the newly picked index.
pub fn dropdown(ui: &mut Ui, id: &str, options: &[(&str, &str)], selected: usize) -> Option<usize> {
    ui.add_space(6.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let current = options.get(selected).map_or("", |(label, _)| *label);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), current));
    let popup_id = Id::unique(("overlay dropdown", id));
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    ui.painter().rect_filled(
        rect,
        2.0,
        if response.hovered() || open {
            TILE_HOVER
        } else {
            TILE
        },
    );
    focus_ring(ui, &response, rect);
    let galley = line_galley(
        ui,
        text(current, 14.5, 600.0).color(TEXT),
        rect.width() - 50.0,
    );
    ui.painter().galley(
        pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        TEXT,
    );
    chevron(
        ui.painter(),
        pos2(rect.right() - 18.0, rect.center().y),
        open,
        SOFT,
    );

    let mut picked = None;
    egui::Popup::from_toggle_button_response(&response)
        .id(popup_id)
        .width(rect.width())
        .gap(4.0)
        .align(egui::RectAlign::BOTTOM_START)
        .frame(
            egui::Frame::new()
                .fill(Color32::from_rgb(40, 45, 55))
                .stroke(Stroke::new(1.0, Color32::from_rgb(62, 69, 82)))
                .corner_radius(CornerRadius::same(RADIUS))
                .inner_margin(Margin::same(4))
                .shadow(egui::Shadow {
                    offset: [0, 10],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(110),
                }),
        )
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (index, (label, detail)) in options.iter().enumerate() {
                let width = ui.available_width();
                let title = line_galley(ui, text(*label, 14.0, 600.0).color(TEXT), width - 44.0);
                let note = egui::WidgetText::from(text(*detail, 12.5, 400.0).color(MUTED))
                    .into_galley(
                        ui,
                        Some(TextWrapMode::Wrap),
                        width - 44.0,
                        egui::FontSelection::Default,
                    );
                let height = 10.0 + title.size().y + 2.0 + note.size().y + 10.0;
                let (row, option) = ui.allocate_exact_size(vec2(width, height), Sense::click());
                let active = index == selected;
                option.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, *label)
                });
                if option.hovered() {
                    ui.painter().rect_filled(row, 2.0, TILE_HOVER);
                }
                let title_height = title.size().y;
                ui.painter().galley(
                    pos2(row.left() + 12.0, row.top() + 10.0),
                    title,
                    if active { ACCENT } else { TEXT },
                );
                ui.painter().galley(
                    pos2(row.left() + 12.0, row.top() + 12.0 + title_height),
                    note,
                    MUTED,
                );
                if active {
                    let center = pos2(row.right() - 18.0, row.top() + 10.0 + title_height / 2.0);
                    ui.painter().add(egui::Shape::line(
                        vec![
                            center + vec2(-5.0, 0.0),
                            center + vec2(-1.5, 3.5),
                            center + vec2(5.0, -3.5),
                        ],
                        Stroke::new(2.0, ACCENT),
                    ));
                }
                if option.clicked() && !active {
                    picked = Some(index);
                }
            }
        });
    picked
}

/// A muted note under a control.
pub fn note(ui: &mut Ui, message: &str, color: Color32) {
    ui.add_space(8.0);
    ui.add(egui::Label::new(text(message, 13.0, 400.0).color(color)).wrap());
    ui.add_space(4.0);
}

pub fn volume(ui: &mut Ui, mix: &mut crate::audio::Mix, label: &str) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.label(text(label, 14.0, 500.0).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(10.0);
            ui.label(text(format!("{}%", mix.volume), 14.0, 650.0).color(ACCENT));
        });
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.spacing_mut().slider_width = ui.available_width() - 10.0;
        ui.add(
            egui::Slider::new(&mut mix.volume, 0..=100)
                .show_value(false)
                .trailing_fill(true),
        );
    });
    ui.add_space(10.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    separator(ui, rect);
}
