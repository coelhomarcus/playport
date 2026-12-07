//! The home screen's building blocks: a sidebar of pages, a header with the
//! page title and the main actions, and cards of settings, one per row,
//! with the name on the left and the value or a dropdown on the right.

use std::sync::Arc;

use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Id, Margin, Pos2, Rect, Response, Sense, Stroke,
    TextWrapMode, Ui, pos2, vec2,
};

use crate::ui::{Icon, WARN, paint_icon, text};

/// The current theme's colors.
fn pal() -> &'static crate::theme::Palette {
    crate::theme::palette()
}

pub const SIDEBAR_WIDTH: f32 = 88.0;
const SIDEBAR_ITEM: f32 = 68.0;
/// The tightest a page may sit in the sidebar: its icon and name still fit.
const SIDEBAR_ITEM_MIN: f32 = 60.0;
/// The room kept below the pages for the version.
const SIDEBAR_FOOTER: f32 = 30.0;
const HEADER_HEIGHT: f32 = 56.0;
const CARD_HEADER: f32 = 52.0;
pub(crate) const ROW: f32 = 49.0;
const OPTION: f32 = 44.0;
const PAD: f32 = 16.0;

fn line(ui: &Ui, value: &str, size: f32, weight: f32, color: Color32, width: f32) -> Arc<Galley> {
    egui::WidgetText::from(text(value, size, weight).color(color)).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        width.max(1.0),
        egui::FontSelection::Default,
    )
}

/// Where the parts of the screen go.
pub struct Layout {
    pub sidebar: Rect,
    pub header: Rect,
    pub body: Rect,
}

/// Paints the background and splits `screen` into sidebar, header and page.
pub fn layout(ui: &Ui, screen: Rect) -> Layout {
    ui.painter().rect_filled(screen, 0.0, pal().bg);
    let sidebar = Rect::from_min_max(
        screen.min,
        pos2(screen.left() + SIDEBAR_WIDTH, screen.bottom()),
    );
    let header = Rect::from_min_max(
        pos2(sidebar.right(), screen.top()),
        pos2(screen.right(), screen.top() + HEADER_HEIGHT),
    );
    let body = Rect::from_min_max(pos2(sidebar.right(), header.bottom()), screen.max);
    ui.painter().rect_filled(
        header,
        CornerRadius {
            nw: 8,
            ..Default::default()
        },
        pal().header,
    );
    Layout {
        sidebar,
        header,
        body,
    }
}

/// One page in the sidebar.
pub struct Page<'a> {
    pub icon: Icon,
    pub label: &'a str,
    pub active: bool,
}

/// The column of pages on the left, the active one marked by an accent bar.
/// Returns the page clicked.
pub fn sidebar(ui: &mut Ui, area: Rect, pages: &[Page<'_>], footer: &str) -> Option<usize> {
    let mut picked = None;
    // Pages draw closer together when a short window would push the last
    // one onto the version below.
    let item = ((area.height() - SIDEBAR_FOOTER) / pages.len().max(1) as f32)
        .clamp(SIDEBAR_ITEM_MIN, SIDEBAR_ITEM);
    let squeeze = (SIDEBAR_ITEM - item) / 2.0;
    for (index, page) in pages.iter().enumerate() {
        let rect = Rect::from_min_size(
            pos2(area.left(), area.top() + index as f32 * item),
            vec2(area.width(), item),
        );
        let response = ui.interact(rect, Id::unique(("home page", index)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Tab, true, page.active, page.label)
        });
        let color = if page.active || response.hovered() {
            pal().bright
        } else {
            pal().label
        };
        let painter = ui.painter();
        if page.active {
            crate::theme::paint_gradient(
                painter,
                Rect::from_min_size(
                    pos2(rect.left() + 7.0, rect.top() + 12.0 - squeeze),
                    vec2(3.0, 44.0),
                ),
                1.5,
                pal().mark,
                true,
                pal().accent,
            );
        }
        paint_icon(
            painter,
            page.icon,
            Rect::from_center_size(
                pos2(rect.center().x, rect.top() + 24.0 - squeeze),
                vec2(22.0, 22.0),
            ),
            color,
        );
        let label = line(ui, page.label, 12.0, 500.0, color, rect.width() - 4.0);
        ui.painter().galley(
            pos2(
                rect.center().x - label.size().x / 2.0,
                rect.top() + 42.0 - squeeze,
            ),
            label,
            color,
        );
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect.shrink(4.0),
                4.0,
                Stroke::new(2.0, pal().accent),
                egui::StrokeKind::Inside,
            );
        }
        if response.clicked() && !page.active {
            picked = Some(index);
        }
    }
    // The version only where the pages leave room for it.
    let footer = if area.top() + pages.len() as f32 * item <= area.bottom() - SIDEBAR_FOOTER + 4.0 {
        footer
    } else {
        ""
    };
    ui.painter().text(
        pos2(area.center().x, area.bottom() - 14.0),
        Align2::CENTER_BOTTOM,
        footer,
        FontId::proportional(11.0),
        pal().dim,
    );
    picked
}

pub struct Header<'a> {
    pub title: &'a str,
    /// What the selection lacks, or that it is ready.
    pub status: &'a str,
    pub ready: bool,
    pub back: Option<&'a str>,
    pub primary: &'a str,
    pub can_start: bool,
}

#[derive(Default)]
pub struct HeaderResponse {
    pub start: bool,
    pub back: bool,
}

/// The page title on the left; the status and the buttons on the right.
pub fn header(ui: &mut Ui, area: Rect, header: &Header<'_>) -> HeaderResponse {
    let mut response = HeaderResponse::default();
    let painter = ui.painter().clone();
    let center = area.center().y;

    let mut right = area.right() - PAD;
    let primary = button(
        ui,
        &mut right,
        center,
        Id::unique(("home button", "home primary")),
        header.primary,
        Some(Icon::Play),
        header.can_start,
        true,
    );
    response.start = primary.clicked();
    let primary = primary.on_hover_text(header.status);
    let _ = primary;
    if let Some(back) = header.back {
        right -= 8.0;
        response.back = button(
            ui,
            &mut right,
            center,
            Id::unique(("home button", "home back")),
            back,
            None,
            true,
            false,
        )
        .on_hover_text("Esc")
        .clicked();
    }

    right -= 14.0;

    let title = line(
        ui,
        header.title,
        20.0,
        650.0,
        pal().bright,
        (right - area.left() - 2.0 * PAD).max(40.0),
    );
    let title_right = area.left() + PAD + title.size().x;
    painter.galley(
        pos2(area.left() + PAD, center - title.size().y / 2.0),
        title,
        pal().bright,
    );

    // The status, where it fits between the title and the controls.
    let room = right - 20.0 - (title_right + 24.0);
    if room > 80.0 {
        let color = if header.ready { pal().accent } else { WARN };
        let status = line(ui, header.status, 13.0, 500.0, pal().label, room - 14.0);
        let left = right - 20.0 - status.size().x - 14.0;
        painter.circle_filled(pos2(left + 4.0, center), 4.0, color);
        painter.galley(
            pos2(left + 14.0, center - status.size().y / 2.0),
            status,
            pal().label,
        );
    }
    response
}

/// A header button laid out leftwards from `right`.
#[allow(clippy::too_many_arguments)]
fn button(
    ui: &mut Ui,
    right: &mut f32,
    center: f32,
    id: Id,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
    primary: bool,
) -> Response {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(14.0), pal().bright);
    let icon_width = if icon.is_some() { 22.0 } else { 0.0 };
    let width = galley.size().x + icon_width + 32.0;
    let rect = Rect::from_min_max(
        pos2(*right - width, center - 17.0),
        pos2(*right, center + 17.0),
    );
    *right = rect.left();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let (fill, color) = match (primary, enabled, response.hovered()) {
        (_, false, _) => (pal().button, pal().dim),
        (true, true, hovered) => (
            if hovered {
                pal().accent_hover
            } else {
                pal().accent
            },
            pal().on_accent,
        ),
        (false, true, hovered) => (
            if hovered {
                pal().button_hover
            } else {
                pal().button
            },
            pal().bright,
        ),
    };
    let painter = ui.painter();
    if primary && enabled {
        // A gradient theme fills the main action with it, lighter on hover.
        crate::theme::paint_flowing_gradient(painter, rect, 4.0, pal().accent_fill, fill);
        if response.hovered() && !pal().accent_fill.is_empty() {
            painter.rect_filled(rect, 4.0, Color32::from_white_alpha(36));
        }
    } else {
        painter.rect_filled(rect, 4.0, fill);
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            6.0,
            Stroke::new(2.0, pal().accent),
            egui::StrokeKind::Outside,
        );
    }
    let mut x = rect.left() + 16.0;
    if let Some(icon) = icon {
        paint_icon(
            painter,
            icon,
            Rect::from_center_size(pos2(x + 8.0, center), vec2(16.0, 16.0)),
            color,
        );
        x += icon_width;
    }
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(14.0), color);
    ui.painter()
        .galley(pos2(x, center - galley.size().y / 2.0), galley, color);
    response
}

/// The page under the header: scrolls, with the page's margins.
pub fn body(ui: &mut Ui, area: Rect, add: impl FnOnce(&mut Ui)) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().scroll = crate::overlay::scroll_style();
                egui::Frame::new()
                    .inner_margin(Margin {
                        left: 24,
                        right: 24,
                        top: 18,
                        bottom: 24,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        add(ui);
                    });
            });
    });
}

/// A titled group of rows, with an optional text action on the right of
/// its title, such as a refresh. Returns whether the action was clicked.
pub fn card(
    ui: &mut Ui,
    title: &str,
    action: Option<(&str, bool)>,
    add: impl FnOnce(&mut Ui),
) -> bool {
    let width = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(width, CARD_HEADER), Sense::hover());
    ui.painter().rect_filled(
        head,
        CornerRadius {
            nw: 4,
            ne: 4,
            ..Default::default()
        },
        pal().card_head,
    );
    let mut clicked = false;
    let mut title_room = width - 2.0 * PAD;
    if let Some((label, enabled)) = action {
        let galley = ui.painter().layout_no_wrap(
            label.to_uppercase(),
            FontId::proportional(13.5),
            pal().bright,
        );
        let rect = Rect::from_center_size(
            pos2(head.right() - 30.0 - galley.size().x / 2.0, head.center().y),
            galley.size() + vec2(16.0, 16.0),
        );
        title_room -= rect.width() + 30.0;
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(rect, Id::unique(("card action", title)), sense);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
        let color = match (enabled, response.hovered()) {
            (false, _) => pal().dim,
            (true, true) => pal().accent,
            (true, false) => Color32::WHITE,
        };
        let galley = line(ui, &label.to_uppercase(), 13.5, 700.0, color, 400.0);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
        clicked = response.clicked();
    }
    let galley = line(ui, title, 16.0, 600.0, pal().bright, title_room);
    ui.painter().galley(
        pos2(head.left() + PAD, head.center().y - galley.size().y / 2.0),
        galley,
        pal().bright,
    );
    add(ui);
    ui.add_space(20.0);
    clicked
}

/// Lays out a row with its name and an info mark that shows `info` on hover,
/// and returns the value cell on its right.
fn row(ui: &mut Ui, label: &str, info: Option<&str>) -> Rect {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
    // The value runs from about the middle to the row's right edge.
    let left = rect.left() + width * if width >= 720.0 { 0.51 } else { 0.45 };
    let cell = Rect::from_min_max(
        pos2(left, rect.top()),
        pos2(rect.right() - 8.0, rect.bottom()),
    );
    if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 0.0, pal().row_hover);
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, pal().row_line),
    );
    let room = cell.left() - rect.left() - PAD - if info.is_some() { 30.0 } else { 12.0 };
    let galley = line(ui, label, 14.0, 450.0, pal().label, room);
    let end = rect.left() + PAD + galley.size().x;
    ui.painter().galley(
        pos2(rect.left() + PAD, rect.center().y - galley.size().y / 2.0),
        galley,
        pal().label,
    );
    if let Some(info) = info {
        let mark = Rect::from_center_size(pos2(end + 14.0, rect.center().y), vec2(14.0, 14.0));
        let response = ui.interact(
            mark.expand(4.0),
            Id::unique(("row info", label)),
            Sense::hover(),
        );
        ui.painter().circle_filled(
            mark.center(),
            6.5,
            if response.hovered() {
                pal().bright
            } else {
                pal().label
            },
        );
        ui.painter().text(
            mark.center() + vec2(0.0, 0.5),
            Align2::CENTER_CENTER,
            "i",
            FontId::proportional(10.5),
            pal().bg,
        );
        response.on_hover_text(info);
    }
    cell
}

fn value_text(ui: &Ui, cell: Rect, value: &str, color: Color32, room: f32) {
    let galley = line(ui, value, 14.0, 450.0, color, room);
    ui.painter().galley(
        pos2(cell.left() + 8.0, cell.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
}

/// A row whose value is only shown, dimmed when it does not apply now.
pub fn value(ui: &mut Ui, label: &str, info: Option<&str>, value: &str, dim: bool) {
    let cell = row(ui, label, info);
    let color = if dim { pal().dim } else { pal().label };
    value_text(ui, cell, value, color, cell.width() - 16.0);
    if !dim {
        ui.interact(cell, Id::unique(("row value", label)), Sense::hover())
            .on_hover_text(value);
    }
}

/// A row with a value in bright, bold text, such as a key.
pub fn key(ui: &mut Ui, label: &str, key: &str) {
    let cell = row(ui, label, None);
    let galley = line(ui, key, 14.0, 650.0, pal().bright, cell.width() - 16.0);
    ui.painter().galley(
        pos2(cell.left() + 8.0, cell.center().y - galley.size().y / 2.0),
        galley,
        pal().bright,
    );
}

/// A key row whose value is a button that listens for a new key;
/// `listening` highlights it while it waits. Returns whether it was clicked.
pub fn key_button(ui: &mut Ui, label: &str, key: &str, listening: bool) -> bool {
    let cell = row(ui, label, None);
    let accent = crate::theme::accent();
    let color = if listening { accent } else { pal().bright };
    let galley = line(ui, key, 14.0, 650.0, color, cell.width() - 40.0);
    let button = Rect::from_min_size(
        pos2(cell.left(), cell.center().y - 15.0),
        vec2((galley.size().x + 24.0).max(64.0), 30.0),
    );
    let response = ui.interact(button, Id::unique(("key button", label)), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{label} {key}"))
    });
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if response.hovered() || listening {
        pal().cell_hover
    } else {
        pal().row_line
    };
    ui.painter().rect_filled(button, 3.0, fill);
    if listening {
        ui.painter().rect_stroke(
            button,
            3.0,
            Stroke::new(1.0, accent),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        pos2(
            button.left() + 12.0,
            button.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    response.clicked()
}

/// A row with a list to choose from. A single choice still opens as a list
/// text; long lists get a filter. Returns the index picked.
#[allow(clippy::too_many_arguments)]
pub fn dropdown(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    info: Option<&str>,
    choices: &[&str],
    selected: Option<usize>,
    placeholder: &str,
    enabled: bool,
    filter_hint: &str,
    no_match: &str,
) -> Option<usize> {
    let cell = row(ui, label, info);
    let caption = selected
        .and_then(|index| choices.get(index))
        .copied()
        .unwrap_or(placeholder);
    if !enabled || choices.is_empty() {
        value_text(ui, cell, caption, pal().dim, cell.width() - 16.0);
        return None;
    }

    let popup_id = Id::unique(("home dropdown", salt));
    let filter_id = Id::unique(("home dropdown filter", salt));
    let response = ui.interact(cell, Id::unique(("home row", salt)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, caption));
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    if open || ui.rect_contains_pointer(cell) {
        ui.painter().rect_filled(cell, 0.0, pal().cell_hover);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            cell.shrink(2.0),
            2.0,
            Stroke::new(2.0, pal().accent),
            egui::StrokeKind::Inside,
        );
    }
    value_text(ui, cell, caption, pal().label, cell.width() - 48.0);
    paint_caret(ui, pos2(cell.right() - 21.0, cell.center().y), open);

    // As wide as the longest choice, within the cell.
    let filtered = choices.len() > 8;
    let widest = choices
        .iter()
        .map(|choice| {
            ui.painter()
                .layout_no_wrap(
                    (*choice).to_owned(),
                    FontId::proportional(14.0),
                    pal().label,
                )
                .size()
                .x
        })
        .fold(0.0, f32::max);
    let width = if filtered {
        cell.width()
    } else {
        (widest + 2.0 * PAD).clamp(160.0_f32.min(cell.width()), cell.width())
    };

    let mut picked = None;
    let shown = egui::Popup::from_toggle_button_response(&response)
        .id(popup_id)
        .anchor(cell)
        .align(egui::RectAlign::BOTTOM_END)
        .align_alternatives(&[egui::RectAlign::TOP_END])
        .gap(0.0)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            egui::Frame::new()
                .fill(pal().popup)
                .corner_radius(2)
                .shadow(egui::Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(140),
                }),
        )
        .show(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let mut filter = String::new();
            if filtered {
                filter = ui
                    .data_mut(|data| data.get_temp(filter_id))
                    .unwrap_or_default();
                egui::Frame::new()
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut filter)
                                .hint_text(filter_hint)
                                .margin(vec2(10.0, 8.0))
                                .desired_width(ui.available_width()),
                        );
                    });
                ui.data_mut(|data| data.insert_temp(filter_id, filter.clone()));
                filter = filter.to_lowercase();
            }
            egui::ScrollArea::vertical()
                .max_height(OPTION * 8.0)
                .show(ui, |ui| {
                    ui.spacing_mut().scroll = crate::overlay::scroll_style();
                    let mut any = false;
                    for (index, choice) in choices.iter().enumerate() {
                        if !filter.is_empty() && !choice.to_lowercase().contains(&filter) {
                            continue;
                        }
                        any = true;
                        if option(ui, choice, selected == Some(index)).clicked() {
                            picked = Some(index);
                            ui.close();
                        }
                    }
                    if !any {
                        let (rect, _) = ui.allocate_exact_size(vec2(width, OPTION), Sense::hover());
                        let galley = line(ui, no_match, 13.5, 450.0, pal().dim, width - 2.0 * PAD);
                        ui.painter().galley(
                            pos2(rect.left() + PAD, rect.center().y - galley.size().y / 2.0),
                            galley,
                            pal().dim,
                        );
                    }
                });
        });
    if shown.is_none() {
        ui.data_mut(|data| data.remove::<String>(filter_id));
    }
    if !open {
        response.on_hover_text(caption);
    }
    picked.filter(|index| Some(*index) != selected)
}

/// One choice in an open dropdown: the chosen one in the accent color.
fn option(ui: &mut Ui, label: &str, active: bool) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, OPTION), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, label));
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().option_hover);
    }
    let color = if active { pal().accent } else { pal().label };
    let galley = line(ui, label, 14.0, 450.0, color, width - 2.0 * PAD);
    ui.painter().galley(
        pos2(rect.left() + PAD, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    response
}

/// The small filled triangle that marks a dropdown.
fn paint_caret(ui: &Ui, center: Pos2, open: bool) {
    let (top, bottom) = if open { (2.5, -2.5) } else { (-2.5, 2.5) };
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            center + vec2(-5.0, top),
            center + vec2(5.0, top),
            center + vec2(0.0, bottom),
        ],
        pal().label,
        Stroke::NONE,
    ));
}

/// An on/off setting as a dropdown, the way the rest of the page reads.
#[allow(clippy::too_many_arguments)]
pub fn switch(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    info: Option<&str>,
    value: &mut bool,
    labels: [&str; 2],
    enabled: bool,
) -> bool {
    match dropdown(
        ui,
        salt,
        label,
        info,
        &labels,
        Some(usize::from(*value)),
        labels[0],
        enabled,
        "",
        "",
    ) {
        Some(index) => {
            *value = index == 1;
            true
        }
        None => false,
    }
}

/// A row with a slider and its value. Double-clicking restores `default`.
pub fn slider(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    value: &mut u8,
    default: u8,
    enabled: bool,
) -> bool {
    let mut step = usize::from(*value);
    let changed = step_slider(
        ui,
        salt,
        label,
        None,
        &mut step,
        100,
        usize::from(default),
        5,
        |step| format!("{step}%"),
        enabled,
    );
    *value = step as u8;
    changed
}

/// A row with a slider over the steps `0..=last` and a readout of the
/// current one. Double-clicking restores `default`, and the arrow keys move
/// `key_step` steps.
#[allow(clippy::too_many_arguments)]
pub fn step_slider(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    info: Option<&str>,
    value: &mut usize,
    last: usize,
    default: usize,
    key_step: usize,
    readout: impl Fn(usize) -> String,
    enabled: bool,
) -> bool {
    let cell = row(ui, label, info);
    // Room for the widest readout, so the track stays put while dragging.
    let widest = [last, last.saturating_sub(1)]
        .map(|step| {
            ui.painter()
                .layout_no_wrap(readout(step), FontId::proportional(14.0), pal().label)
                .size()
                .x
        })
        .into_iter()
        .fold(0.0, f32::max);
    let readout_room = (widest + 16.0).max(64.0);
    let track = Rect::from_min_max(
        pos2(cell.left() + 8.0, cell.center().y - 2.0),
        pos2(cell.right() - readout_room, cell.center().y + 2.0),
    );
    let hit = Rect::from_min_max(
        pos2(track.left() - 8.0, cell.top() + 8.0),
        pos2(track.right() + 8.0, cell.bottom() - 8.0),
    );
    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let response = ui.interact(hit, Id::unique(("home slider", salt)), sense);
    response.widget_info(|| egui::WidgetInfo::slider(enabled, *value as f64, label));
    let last = last.max(1);
    let before = *value;
    if response.double_clicked() {
        *value = default;
    } else if let Some(at) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        let t = ((at.x - track.left()) / track.width()).clamp(0.0, 1.0);
        *value = (t * last as f32).round() as usize;
    }
    if response.has_focus() {
        let step = ui.input(|input| {
            isize::from(input.key_pressed(egui::Key::ArrowRight))
                - isize::from(input.key_pressed(egui::Key::ArrowLeft))
        });
        *value = (*value as isize + step * key_step as isize).clamp(0, last as isize) as usize;
    }
    *value = (*value).min(last);
    let color = if enabled { pal().label } else { pal().dim };
    let galley = line(ui, &readout(*value), 14.0, 450.0, color, readout_room - 8.0);
    ui.painter().galley(
        pos2(
            cell.right() - 8.0 - galley.size().x,
            cell.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    let t = *value as f32 / last as f32;
    let knob = pos2(track.left() + t * track.width(), track.center().y);
    let (fill, rest, knob_color) = if enabled {
        (
            pal().accent,
            pal().cell_hover,
            if response.hovered() || response.dragged() {
                Color32::WHITE
            } else {
                pal().bright
            },
        )
    } else {
        (pal().dim, pal().card_head, pal().dim)
    };
    ui.painter().rect_filled(track, 2.0, rest);
    ui.painter().rect_filled(
        Rect::from_min_max(track.min, pos2(knob.x, track.bottom())),
        2.0,
        fill,
    );
    ui.painter().circle_filled(knob, 7.0, knob_color);
    if response.has_focus() {
        ui.painter()
            .circle_stroke(knob, 10.0, Stroke::new(2.0, pal().accent));
    }
    *value != before
}

/// A message over the page, such as a device that could not be opened.
pub fn notice(ui: &mut Ui, message: &str, warning: bool) {
    let color = if warning { WARN } else { pal().accent };
    egui::Frame::new()
        .fill(pal().card_head)
        .corner_radius(4)
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (rect, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 4.0, color);
                ui.add(egui::Label::new(text(message, 13.5, 500.0).color(pal().bright)).wrap());
            });
        });
    ui.add_space(12.0);
}

/// A row with a one-line text field, such as a profile's name. Returns
/// whether the text changed.
pub fn text_field(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    value: &mut String,
    hint: &str,
    limit: usize,
) -> bool {
    let cell = row(ui, label, None);
    let field = Rect::from_min_max(
        pos2(cell.left() + 4.0, cell.top() + 7.0),
        pos2(cell.right(), cell.bottom() - 7.0),
    );
    // The field takes the theme's button color rather than egui's black.
    ui.scope(|ui| {
        let visuals = ui.visuals_mut();
        visuals.extreme_bg_color = pal().button;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, pal().button_hover);
        visuals.selection.stroke = Stroke::new(1.5, pal().accent);
        ui.put(
            field,
            egui::TextEdit::singleline(value)
                .id(Id::unique(("home text", salt)))
                .hint_text(hint)
                .char_limit(limit)
                .margin(vec2(10.0, 6.0))
                .font(FontId::proportional(14.0))
                .text_color(pal().bright),
        )
        .changed()
    })
    .inner
}

/// A row of icons to pick one from, each named on hover. Returns the index
/// picked.
pub fn icon_choice(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    icons: &[(Icon, &str)],
    selected: usize,
) -> Option<usize> {
    const SIZE: f32 = 34.0;
    let cell = row(ui, label, None);
    let mut picked = None;
    for (index, (icon, name)) in icons.iter().enumerate() {
        let rect = Rect::from_min_size(
            pos2(
                cell.left() + 8.0 + index as f32 * (SIZE + 6.0),
                cell.center().y - SIZE / 2.0,
            ),
            vec2(SIZE, SIZE),
        );
        if rect.right() > cell.right() {
            break;
        }
        let active = index == selected;
        let response = ui.interact(rect, Id::unique(("home icon", salt, index)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, *name)
        });
        let fill = if active {
            pal().accent_tint
        } else if response.hovered() {
            pal().button_hover
        } else {
            pal().button
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 4.0, fill);
        if active {
            painter.rect_stroke(
                rect,
                4.0,
                Stroke::new(1.5, pal().accent),
                egui::StrokeKind::Inside,
            );
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect.expand(2.0),
                6.0,
                Stroke::new(2.0, pal().accent),
                egui::StrokeKind::Outside,
            );
        }
        let color = if active { pal().accent } else { pal().bright };
        paint_icon(painter, *icon, rect.shrink(7.0), color);
        if response.on_hover_text(*name).clicked() && !active {
            picked = Some(index);
        }
    }
    picked
}

/// A row whose value leads to the page that changes it, marked by a
/// chevron. Returns whether it was clicked.
pub fn link(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    info: Option<&str>,
    value: &str,
    warning: bool,
) -> bool {
    let cell = row(ui, label, info);
    let response = ui.interact(cell, Id::unique(("home link", salt)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, value));
    if response.hovered() {
        ui.painter().rect_filled(cell, 0.0, pal().cell_hover);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            cell.shrink(2.0),
            2.0,
            Stroke::new(2.0, pal().accent),
            egui::StrokeKind::Inside,
        );
    }
    let color = if warning { WARN } else { pal().label };
    value_text(ui, cell, value, color, cell.width() - 48.0);
    let tip = pos2(cell.right() - 18.0, cell.center().y);
    ui.painter().add(egui::Shape::line(
        vec![tip + vec2(-4.5, -5.0), tip, tip + vec2(-4.5, 5.0)],
        Stroke::new(1.8, pal().label),
    ));
    response.on_hover_text(value).clicked()
}

/// The names of a profile row's buttons.
pub struct ProfileLabels<'a> {
    pub play: &'a str,
    pub play_unavailable: &'a str,
    pub favorite: &'a str,
    pub unfavorite: &'a str,
    pub duplicate: &'a str,
    pub export: &'a str,
    pub delete: &'a str,
}

/// One profile in the list.
pub struct ProfileRow<'a> {
    pub icon: Icon,
    pub name: &'a str,
    pub detail: &'a str,
    pub favorite: bool,
    /// The profile the pages edit.
    pub selected: bool,
    /// A tag after the name, such as "Playing".
    pub badge: Option<&'a str>,
    pub can_play: bool,
    pub can_delete: bool,
    /// The question and its two answers while a delete waits for an answer.
    pub confirm: Option<[&'a str; 3]>,
    pub labels: &'a ProfileLabels<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileAction {
    Select,
    Play,
    Favorite,
    Duplicate,
    Export,
    Delete,
    ConfirmDelete,
    CancelDelete,
}

/// A profile as a row of the list: its icon, name and summary, the button
/// that opens its preview, and its favorite, duplicate, export and delete
/// buttons. Clicking the rest of the row selects it.
pub fn profile_row(ui: &mut Ui, salt: u64, profile: &ProfileRow<'_>) -> Option<ProfileAction> {
    const HEIGHT: f32 = 72.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    if profile.selected {
        ui.painter().rect_filled(rect, 0.0, pal().row_hover);
        crate::theme::paint_gradient(
            ui.painter(),
            Rect::from_min_size(pos2(rect.left(), rect.top() + 14.0), vec2(3.0, 44.0)),
            1.5,
            pal().mark,
            true,
            pal().accent,
        );
    } else if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 0.0, pal().row_hover);
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, pal().row_line),
    );

    let center = rect.center().y;
    let mut right = rect.right() - PAD;
    let mut action = None;
    let id = |name: &str| Id::unique(("profile row", salt, name));
    if let Some([question, yes, no]) = profile.confirm {
        if button(ui, &mut right, center, id("cancel"), no, None, true, false).clicked() {
            action = Some(ProfileAction::CancelDelete);
        }
        right -= 8.0;
        if button(
            ui,
            &mut right,
            center,
            id("confirm"),
            yes,
            Some(Icon::Trash),
            true,
            false,
        )
        .clicked()
        {
            action = Some(ProfileAction::ConfirmDelete);
        }
        right -= 12.0;
        let galley = line(ui, question, 13.5, 600.0, WARN, 260.0);
        right -= galley.size().x;
        ui.painter()
            .galley(pos2(right, center - galley.size().y / 2.0), galley, WARN);
    } else {
        let labels = profile.labels;
        for (name, icon, tip, enabled, active, chosen) in [
            (
                "delete",
                Icon::Trash,
                labels.delete,
                profile.can_delete,
                false,
                ProfileAction::Delete,
            ),
            (
                "export",
                Icon::Export,
                labels.export,
                true,
                false,
                ProfileAction::Export,
            ),
            (
                "duplicate",
                Icon::Copy,
                labels.duplicate,
                true,
                false,
                ProfileAction::Duplicate,
            ),
            (
                "favorite",
                if profile.favorite {
                    Icon::StarFilled
                } else {
                    Icon::Star
                },
                if profile.favorite {
                    labels.unfavorite
                } else {
                    labels.favorite
                },
                true,
                profile.favorite,
                ProfileAction::Favorite,
            ),
        ] {
            if icon_button(ui, &mut right, center, id(name), icon, tip, enabled, active).clicked() {
                action = Some(chosen);
            }
            right -= 2.0;
        }
        right -= 10.0;
        let play = button(
            ui,
            &mut right,
            center,
            id("play"),
            labels.play,
            Some(Icon::Play),
            profile.can_play,
            true,
        );
        let play = if profile.can_play {
            play
        } else {
            play.on_hover_text(labels.play_unavailable)
        };
        if play.clicked() {
            action = Some(ProfileAction::Play);
        }
    }

    let body = Rect::from_min_max(rect.min, pos2(right - 8.0, rect.bottom()));
    let response = ui.interact(body, id("select"), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, profile.selected, profile.name)
    });
    if response.clicked() && action.is_none() {
        action = Some(ProfileAction::Select);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            body.shrink(3.0),
            4.0,
            Stroke::new(2.0, pal().accent),
            egui::StrokeKind::Inside,
        );
    }

    let tile = Rect::from_center_size(pos2(rect.left() + PAD + 22.0, center), vec2(44.0, 44.0));
    let painter = ui.painter();
    painter.rect_filled(tile, 6.0, pal().button);
    let color = if profile.selected {
        pal().accent
    } else {
        pal().bright
    };
    paint_icon(painter, profile.icon, tile.shrink(10.0), color);

    let left = tile.right() + 14.0;
    let room = (body.right() - left - 8.0).max(20.0);
    let name = line(ui, profile.name, 15.5, 620.0, pal().bright, room);
    let name_size = name.size();
    painter.galley(pos2(left, center - name_size.y - 1.0), name, pal().bright);
    if let Some(badge) = profile.badge {
        let galley = line(ui, badge, 11.5, 650.0, pal().accent, 160.0);
        let tag = Rect::from_min_size(
            pos2(left + name_size.x + 10.0, center - name_size.y / 2.0 - 10.0),
            galley.size() + vec2(12.0, 4.0),
        );
        if tag.right() < body.right() {
            painter.rect_filled(tag, 3.0, pal().accent_tint);
            painter.galley(tag.min + vec2(6.0, 2.0), galley, pal().accent);
        }
    }
    let detail = line(ui, profile.detail, 13.0, 450.0, pal().dim, room);
    painter.galley(pos2(left, center + 3.0), detail, pal().dim);
    action
}

/// A square button with an icon, laid out leftwards from `right`, named on
/// hover.
#[allow(clippy::too_many_arguments)]
fn icon_button(
    ui: &mut Ui,
    right: &mut f32,
    center: f32,
    id: Id,
    icon: Icon,
    tip: &str,
    enabled: bool,
    active: bool,
) -> Response {
    let rect = Rect::from_min_max(
        pos2(*right - 34.0, center - 17.0),
        pos2(*right, center + 17.0),
    );
    *right = rect.left();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    let painter = ui.painter();
    if enabled && response.hovered() {
        painter.rect_filled(rect, 4.0, pal().button_hover);
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            6.0,
            Stroke::new(2.0, pal().accent),
            egui::StrokeKind::Outside,
        );
    }
    let color = match (enabled, active, response.hovered()) {
        (false, _, _) => pal().dim,
        (true, true, _) => pal().accent,
        (true, false, true) => pal().bright,
        (true, false, false) => pal().label,
    };
    paint_icon(painter, icon, rect.shrink(8.0), color);
    response.on_hover_text(tip)
}
