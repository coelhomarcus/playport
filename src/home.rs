//! The home screen's building blocks: a sidebar of pages, a header with the
//! page title and the main actions, and cards of settings, one per row,
//! with the name on the left and the value or a dropdown on the right.

use std::sync::Arc;

use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Id, Margin, Pos2, Rect, Response, Sense, Stroke,
    TextWrapMode, Ui, pos2, vec2,
};

use crate::ui::{ACCENT, Icon, WARN, paint_icon, text};

/// The window behind everything: sidebar, title bar and page.
pub const BG: Color32 = Color32::from_rgb(0x19, 0x19, 0x19);
const HEADER: Color32 = Color32::from_rgb(0x29, 0x29, 0x29);
const CARD_HEAD: Color32 = Color32::from_rgb(0x22, 0x22, 0x22);
const ROW_LINE: Color32 = Color32::from_rgb(0x22, 0x22, 0x22);
const ROW_HOVER: Color32 = Color32::from_rgb(0x22, 0x22, 0x22);
const CELL_HOVER: Color32 = Color32::from_rgb(0x41, 0x41, 0x41);
const POPUP: Color32 = Color32::from_rgb(0x39, 0x39, 0x39);
const OPTION_HOVER: Color32 = Color32::from_rgb(0x46, 0x46, 0x46);
const BUTTON: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3A);
const BUTTON_HOVER: Color32 = Color32::from_rgb(0x48, 0x48, 0x48);
/// Names and values.
pub const LABEL: Color32 = Color32::from_rgb(0xBA, 0xBA, 0xBA);
/// Titles and what is selected.
pub const BRIGHT: Color32 = Color32::from_rgb(0xE8, 0xE8, 0xE8);
/// Values that cannot be changed right now.
pub const DIM: Color32 = Color32::from_rgb(0x5E, 0x5E, 0x5E);

pub const SIDEBAR_WIDTH: f32 = 88.0;
const SIDEBAR_ITEM: f32 = 68.0;
const HEADER_HEIGHT: f32 = 56.0;
const CARD_HEADER: f32 = 52.0;
const ROW: f32 = 49.0;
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
    ui.painter().rect_filled(screen, 0.0, BG);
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
        HEADER,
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
    for (index, page) in pages.iter().enumerate() {
        let rect = Rect::from_min_size(
            pos2(area.left(), area.top() + index as f32 * SIDEBAR_ITEM),
            vec2(area.width(), SIDEBAR_ITEM),
        );
        let response = ui.interact(rect, Id::unique(("home page", index)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Tab, true, page.active, page.label)
        });
        let color = if page.active || response.hovered() {
            BRIGHT
        } else {
            LABEL
        };
        let painter = ui.painter();
        if page.active {
            painter.rect_filled(
                Rect::from_min_size(pos2(rect.left() + 7.0, rect.top() + 12.0), vec2(3.0, 44.0)),
                1.5,
                ACCENT,
            );
        }
        paint_icon(
            painter,
            page.icon,
            Rect::from_center_size(pos2(rect.center().x, rect.top() + 24.0), vec2(22.0, 22.0)),
            color,
        );
        let label = line(ui, page.label, 12.0, 500.0, color, rect.width() - 4.0);
        ui.painter().galley(
            pos2(rect.center().x - label.size().x / 2.0, rect.top() + 42.0),
            label,
            color,
        );
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect.shrink(4.0),
                4.0,
                Stroke::new(2.0, ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        if response.clicked() && !page.active {
            picked = Some(index);
        }
    }
    ui.painter().text(
        pos2(area.center().x, area.bottom() - 14.0),
        Align2::CENTER_BOTTOM,
        footer,
        FontId::proportional(11.0),
        DIM,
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
    pub languages: [(&'a str, &'a str); 2],
    pub language: usize,
}

#[derive(Default)]
pub struct HeaderResponse {
    pub start: bool,
    pub back: bool,
    pub switch_language: bool,
}

/// The page title on the left; the status, the language and the buttons
/// on the right.
pub fn header(ui: &mut Ui, area: Rect, header: &Header<'_>) -> HeaderResponse {
    let mut response = HeaderResponse::default();
    let painter = ui.painter().clone();
    let center = area.center().y;

    let mut right = area.right() - PAD;
    let primary = button(
        ui,
        &mut right,
        center,
        "home primary",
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
        response.back = button(ui, &mut right, center, "home back", back, None, true, false)
            .on_hover_text("Esc")
            .clicked();
    }

    // The language: the active one bright, the other a click away.
    right -= 14.0;
    for (index, (short, full)) in header.languages.iter().enumerate().rev() {
        let active = index == header.language;
        let galley =
            painter.layout_no_wrap((*short).to_owned(), FontId::proportional(13.0), BRIGHT);
        let rect = Rect::from_center_size(
            pos2(right - galley.size().x / 2.0 - 6.0, center),
            vec2(galley.size().x + 12.0, 28.0),
        );
        right = rect.left();
        let segment = ui.interact(rect, Id::unique(("home language", index)), Sense::click());
        segment.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, *full)
        });
        let color = if active {
            ACCENT
        } else if segment.hovered() {
            BRIGHT
        } else {
            LABEL
        };
        painter.galley(rect.center() - galley.size() / 2.0, galley, color);
        if segment.clicked() && !active {
            response.switch_language = true;
        }
        segment.on_hover_text(*full);
    }

    let title = line(
        ui,
        header.title,
        20.0,
        650.0,
        BRIGHT,
        (right - area.left() - 2.0 * PAD).max(40.0),
    );
    let title_right = area.left() + PAD + title.size().x;
    painter.galley(
        pos2(area.left() + PAD, center - title.size().y / 2.0),
        title,
        BRIGHT,
    );

    // The status, where it fits between the title and the controls.
    let room = right - 20.0 - (title_right + 24.0);
    if room > 80.0 {
        let color = if header.ready { ACCENT } else { WARN };
        let status = line(ui, header.status, 13.0, 500.0, LABEL, room - 14.0);
        let left = right - 20.0 - status.size().x - 14.0;
        painter.circle_filled(pos2(left + 4.0, center), 4.0, color);
        painter.galley(
            pos2(left + 14.0, center - status.size().y / 2.0),
            status,
            LABEL,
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
    salt: &str,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
    primary: bool,
) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(14.0), BRIGHT);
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
    let response = ui.interact(rect, Id::unique(("home button", salt)), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let (fill, color) = match (primary, enabled, response.hovered()) {
        (_, false, _) => (BUTTON, DIM),
        (true, true, hovered) => (
            if hovered {
                Color32::from_rgb(0xB4, 0xEC, 0x82)
            } else {
                ACCENT
            },
            Color32::from_rgb(0x10, 0x14, 0x0C),
        ),
        (false, true, hovered) => (if hovered { BUTTON_HOVER } else { BUTTON }, BRIGHT),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, fill);
    if response.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            6.0,
            Stroke::new(2.0, ACCENT),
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
        CARD_HEAD,
    );
    let mut clicked = false;
    let mut title_room = width - 2.0 * PAD;
    if let Some((label, enabled)) = action {
        let galley =
            ui.painter()
                .layout_no_wrap(label.to_uppercase(), FontId::proportional(13.5), BRIGHT);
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
            (false, _) => DIM,
            (true, true) => ACCENT,
            (true, false) => Color32::WHITE,
        };
        let galley = line(ui, &label.to_uppercase(), 13.5, 700.0, color, 400.0);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
        clicked = response.clicked();
    }
    let galley = line(ui, title, 16.0, 600.0, BRIGHT, title_room);
    ui.painter().galley(
        pos2(head.left() + PAD, head.center().y - galley.size().y / 2.0),
        galley,
        BRIGHT,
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
    let (left, right) = if width >= 720.0 {
        (rect.left() + width * 0.51, rect.left() + width * 0.84)
    } else {
        (rect.left() + width * 0.45, rect.right() - 8.0)
    };
    let cell = Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()));
    if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 0.0, ROW_HOVER);
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, ROW_LINE),
    );
    let room = cell.left() - rect.left() - PAD - if info.is_some() { 30.0 } else { 12.0 };
    let galley = line(ui, label, 14.0, 450.0, LABEL, room);
    let end = rect.left() + PAD + galley.size().x;
    ui.painter().galley(
        pos2(rect.left() + PAD, rect.center().y - galley.size().y / 2.0),
        galley,
        LABEL,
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
            if response.hovered() { BRIGHT } else { LABEL },
        );
        ui.painter().text(
            mark.center() + vec2(0.0, 0.5),
            Align2::CENTER_CENTER,
            "i",
            FontId::proportional(10.5),
            BG,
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
    let color = if dim { DIM } else { LABEL };
    value_text(ui, cell, value, color, cell.width() - 16.0);
    if !dim {
        ui.interact(cell, Id::unique(("row value", label)), Sense::hover())
            .on_hover_text(value);
    }
}

/// A row with a value in bright, bold text, such as a key.
pub fn key(ui: &mut Ui, label: &str, key: &str) {
    let cell = row(ui, label, None);
    let galley = line(ui, key, 14.0, 650.0, BRIGHT, cell.width() - 16.0);
    ui.painter().galley(
        pos2(cell.left() + 8.0, cell.center().y - galley.size().y / 2.0),
        galley,
        BRIGHT,
    );
}

/// A row with a list to choose from. A single choice is shown as fixed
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
    let fixed = choices.len() == 1 && selected == Some(0);
    if !enabled || fixed || choices.is_empty() {
        value_text(
            ui,
            cell,
            caption,
            if enabled && fixed { LABEL } else { DIM },
            cell.width() - 16.0,
        );
        if enabled {
            ui.interact(cell, Id::unique(("row value", salt)), Sense::hover())
                .on_hover_text(caption);
        }
        return None;
    }

    let popup_id = Id::unique(("home dropdown", salt));
    let filter_id = Id::unique(("home dropdown filter", salt));
    let response = ui.interact(cell, Id::unique(("home row", salt)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, caption));
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    if open || ui.rect_contains_pointer(cell) {
        ui.painter().rect_filled(cell, 0.0, CELL_HOVER);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            cell.shrink(2.0),
            2.0,
            Stroke::new(2.0, ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    value_text(ui, cell, caption, LABEL, cell.width() - 48.0);
    paint_caret(ui, pos2(cell.right() - 21.0, cell.center().y), open);

    // As wide as the longest choice, within the cell.
    let filtered = choices.len() > 8;
    let widest = choices
        .iter()
        .map(|choice| {
            ui.painter()
                .layout_no_wrap((*choice).to_owned(), FontId::proportional(14.0), LABEL)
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
        .gap(8.0)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            egui::Frame::new()
                .fill(POPUP)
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
                        let galley = line(ui, no_match, 13.5, 450.0, DIM, width - 2.0 * PAD);
                        ui.painter().galley(
                            pos2(rect.left() + PAD, rect.center().y - galley.size().y / 2.0),
                            galley,
                            DIM,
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
        ui.painter().rect_filled(rect, 0.0, OPTION_HOVER);
    }
    let color = if active { ACCENT } else { LABEL };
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
        LABEL,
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
    let cell = row(ui, label, None);
    let readout = format!("{value}%");
    let galley = line(
        ui,
        &readout,
        14.0,
        450.0,
        if enabled { LABEL } else { DIM },
        60.0,
    );
    ui.painter().galley(
        pos2(
            cell.right() - 8.0 - galley.size().x,
            cell.center().y - galley.size().y / 2.0,
        ),
        galley,
        if enabled { LABEL } else { DIM },
    );
    let track = Rect::from_min_max(
        pos2(cell.left() + 8.0, cell.center().y - 2.0),
        pos2(cell.right() - 64.0, cell.center().y + 2.0),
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
    response.widget_info(|| egui::WidgetInfo::slider(enabled, f64::from(*value), label));
    let before = *value;
    if response.double_clicked() {
        *value = default;
    } else if let Some(at) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        let t = ((at.x - track.left()) / track.width()).clamp(0.0, 1.0);
        *value = (t * 100.0).round() as u8;
    }
    if response.has_focus() {
        let step = ui.input(|input| {
            i32::from(input.key_pressed(egui::Key::ArrowRight))
                - i32::from(input.key_pressed(egui::Key::ArrowLeft))
        });
        *value = (i32::from(*value) + step * 5).clamp(0, 100) as u8;
    }
    let t = f32::from(*value) / 100.0;
    let knob = pos2(track.left() + t * track.width(), track.center().y);
    let (fill, rest, knob_color) = if enabled {
        (
            ACCENT,
            CELL_HOVER,
            if response.hovered() || response.dragged() {
                Color32::WHITE
            } else {
                BRIGHT
            },
        )
    } else {
        (DIM, CARD_HEAD, DIM)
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
            .circle_stroke(knob, 10.0, Stroke::new(2.0, ACCENT));
    }
    *value != before
}

/// A message over the page, such as a device that could not be opened.
pub fn notice(ui: &mut Ui, message: &str, warning: bool) {
    let color = if warning { WARN } else { ACCENT };
    egui::Frame::new()
        .fill(CARD_HEAD)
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
                ui.add(egui::Label::new(text(message, 13.5, 500.0).color(BRIGHT)).wrap());
            });
        });
    ui.add_space(12.0);
}
