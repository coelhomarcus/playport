//! The pause overlay: a dimmed preview with a clock and status header, floating
//! tool windows and an icon taskbar whose labels appear on hover.

use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Margin, Rect, Response, Sense, Stroke, StrokeKind,
    TextWrapMode, Ui, Vec2, pos2, vec2,
};

use crate::ui::{ACCENT, ACCENT_TINT, BG, Icon, MUTED, SOFT, TEXT, WARN, paint_icon, text};

pub const ROW_LINE: Color32 = Color32::from_rgb(44, 49, 59);
pub const TILE: Color32 = Color32::from_rgb(55, 61, 73);
/// A tile that is on: a lighter tile, marked by an accent bar.
const TILE_ACTIVE: Color32 = Color32::from_rgb(70, 78, 92);
pub const TILE_HOVER: Color32 = Color32::from_rgb(84, 93, 109);
/// How long windows take to open, close, and slide into a snapped place.
const WINDOW_ANIMATION: f32 = 0.12;
const RADIUS: u8 = 5;
pub const WINDOW_WIDTH: f32 = 380.0;
const MIN_WINDOW_WIDTH: f32 = 260.0;
const MIN_WINDOW_HEIGHT: f32 = 140.0;
/// The widest a window gets, relative to its default width.
const MAX_WIDTH_FACTOR: f32 = 1.5;

fn line_galley(ui: &Ui, rich: egui::RichText, width: f32) -> std::sync::Arc<egui::Galley> {
    egui::WidgetText::from(rich).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        width.max(1.0),
        egui::FontSelection::Default,
    )
}

pub(crate) fn focus_ring(ui: &Ui, response: &Response, rect: Rect) {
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
pub(crate) fn tile(ui: &Ui, rect: Rect, id: Id, icon: Icon, label: &str, active: bool) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    let fill = if response.hovered() {
        TILE_HOVER
    } else if active {
        TILE_ACTIVE
    } else {
        TILE
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    focus_ring(ui, &response, rect);
    let size = (rect.width() * 0.46).round();
    paint_icon(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(size)),
        if active || response.hovered() {
            TEXT
        } else {
            SOFT
        },
    );
    if active {
        let bar = Rect::from_center_size(
            pos2(rect.center().x, rect.bottom() - 4.0),
            vec2((rect.width() * 0.34).round(), 3.0),
        );
        ui.painter().rect_filled(bar, 1.5, ACCENT);
    }
    response
}

/// Shades the preview behind the menu. The picture stays sharp so each
/// change shows as it is made, with darker bands that keep the header and
/// the taskbar readable over bright video.
pub fn backdrop(root: &mut Ui) -> Response {
    let screen = root.ctx().content_rect();
    let painter = root.painter();
    painter.rect_filled(screen, 0.0, Color32::from_black_alpha(30));
    let band = (screen.height() * 0.24).min(210.0);
    let solid = band * 0.6;
    let top = screen.top();
    let bottom = screen.bottom();
    let strip =
        |from: f32, to: f32| Rect::from_x_y_ranges(screen.x_range(), from.min(to)..=from.max(to));
    fade(painter, strip(top, top + solid), 200, 170);
    fade(painter, strip(top + solid, top + band), 170, 0);
    fade(painter, strip(bottom - band, bottom - solid), 0, 170);
    fade(painter, strip(bottom - solid, bottom), 170, 200);
    // Swallow clicks on empty space so they never reach the preview.
    root.interact(screen, Id::unique("overlay backdrop"), Sense::click())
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
    /// Short names of the languages, with their full names for the hover
    /// text, and the one in use.
    pub languages: [(&'a str, &'a str); 2],
    pub language: usize,
}

#[derive(Default)]
pub struct HeaderResponse {
    pub close: bool,
    pub home: bool,
    pub switch_language: bool,
    /// The space left between the header and the taskbar.
    pub bottom: f32,
}

pub fn header(root: &mut Ui, header: &Header<'_>) -> HeaderResponse {
    let screen = root.ctx().content_rect();
    let compact = is_compact(screen);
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

    // Beside it, the language as a two-part switch.
    response.switch_language = language_switch(
        root,
        Rect::from_min_size(
            pos2(button.right() + 8.0, button.top()),
            vec2(0.0, button.height()),
        ),
        &header.languages,
        header.language,
    )
    .0;

    // Right: back to the preview, as text and as a close tile.
    let back = back_control(
        root,
        screen,
        margin,
        top,
        compact,
        header.back,
        header.back_hint,
    );
    response.close = back.clicked;

    // Center: the input, its mode and the signal state.
    if !compact {
        let left = screen.left() + margin + 220.0;
        if let Some(end) = center_block(
            root,
            left..=back.left - 20.0,
            top,
            header.title,
            &header.details,
            &header.status,
            header.healthy,
        ) {
            bottom = bottom.max(end);
        }
    }
    response.bottom = bottom.max(back.bottom) + if compact { 10.0 } else { 18.0 };
    response
}

/// Narrow or short windows get the compact header and taskbar.
pub fn is_compact(screen: Rect) -> bool {
    screen.width() < 820.0 || screen.height() < 520.0
}

/// The language as a two-part switch whose left edge and height are those of
/// `at`. Returns whether the other language was picked, and the switch.
pub fn language_switch(
    root: &mut Ui,
    at: Rect,
    languages: &[(&str, &str); 2],
    language: usize,
) -> (bool, Rect) {
    let painter = root.painter().clone();
    let mut switch = false;
    let mut x = at.left();
    for (index, (short, full)) in languages.iter().enumerate() {
        let active = index == language;
        let label = painter.layout_no_wrap(
            (*short).to_owned(),
            FontId::proportional(12.5),
            if active { ACCENT } else { MUTED },
        );
        let rect = Rect::from_min_size(pos2(x, at.top()), vec2(label.size().x + 20.0, at.height()));
        let segment = root.interact(
            rect,
            Id::unique(("overlay language", index)),
            Sense::click(),
        );
        segment.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, *full)
        });
        let corners = if index == 0 {
            CornerRadius {
                nw: RADIUS,
                sw: RADIUS,
                ne: 0,
                se: 0,
            }
        } else {
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: RADIUS,
                se: RADIUS,
            }
        };
        let fill = if segment.hovered() {
            TILE_HOVER
        } else if active {
            TILE_ACTIVE
        } else {
            TILE
        };
        painter.rect_filled(rect, corners, fill);
        focus_ring(root, &segment, rect);
        painter.galley(
            rect.center() - label.size() / 2.0,
            label,
            if active { ACCENT } else { MUTED },
        );
        if segment.clicked() && !active {
            switch = true;
        }
        segment.on_hover_text(*full);
        x = rect.right();
    }
    (switch, Rect::from_min_max(at.min, pos2(x, at.bottom())))
}

pub struct Back {
    pub clicked: bool,
    /// Where the control starts, for whatever sits to its left.
    pub left: f32,
    pub bottom: f32,
}

/// The way back to the preview at the top right: a title with its key over
/// it and a close tile. Compact headers show only the tile.
pub fn back_control(
    root: &mut Ui,
    screen: Rect,
    margin: f32,
    top: f32,
    compact: bool,
    label: &str,
    hint: &str,
) -> Back {
    let painter = root.painter().clone();
    let close = Rect::from_min_size(pos2(screen.right() - margin - 44.0, top), Vec2::splat(44.0));
    let mut clicked = tile(
        root,
        close,
        Id::unique("overlay close"),
        Icon::Close,
        label,
        false,
    )
    .clicked();
    let mut left = close.left();
    if !compact {
        let title = painter.layout_no_wrap(label.to_owned(), FontId::proportional(18.0), TEXT);
        let hint = painter.layout_no_wrap(hint.to_owned(), FontId::proportional(13.0), MUTED);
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
        clicked |= back.clicked();
        left = area.left();
    }
    Back {
        clicked,
        left,
        bottom: close.bottom(),
    }
}

/// A title, a line of details and a status dot, centered on the screen
/// between `span`'s ends. Returns its bottom, or nothing when it has no room.
pub fn center_block(
    root: &Ui,
    span: std::ops::RangeInclusive<f32>,
    top: f32,
    title: &str,
    details: &str,
    status: &str,
    healthy: bool,
) -> Option<f32> {
    let painter = root.painter();
    let center = root.ctx().content_rect().center().x;
    let half = (center - span.start()).min(span.end() - center).max(0.0);
    if half <= 80.0 {
        return None;
    }
    let width = half * 2.0;
    let title = line_galley(root, text(title, 26.0, 700.0).color(TEXT), width);
    let details = line_galley(root, text(details, 13.5, 450.0).color(SOFT), width);
    let status = line_galley(
        root,
        text(status, 13.0, 550.0).color(if healthy { ACCENT } else { WARN }),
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
        if healthy { ACCENT } else { WARN },
    );
    let status_height = status.size().y;
    painter.galley(pos2(left + 14.0, y), status, TEXT);
    Some(y + status_height)
}

pub struct Tool<'a> {
    pub icon: Icon,
    pub label: &'a str,
    pub active: bool,
}

/// Evenly spaced square icon tiles centered at the bottom. The label of the
/// hovered tile is drawn under it.
/// The icon bar. A thin divider goes before `actions`, the index of the first
/// tool that acts instead of opening a window. The tiles shrink to fit
/// narrow windows.
pub fn taskbar(root: &mut Ui, tools: &[Tool<'_>], actions: usize) -> (Option<usize>, Rect) {
    let screen = root.ctx().content_rect();
    let compact = is_compact(screen);
    let mut size: f32 = if compact { 38.0 } else { 48.0 };
    let mut gap: f32 = if compact { 6.0 } else { 10.0 };
    let label_space = if compact { 22.0 } else { 34.0 };
    let gaps = tools.len().saturating_sub(1) as f32 + if actions < tools.len() { 2.0 } else { 0.0 };
    let full = tools.len() as f32 * size + gaps * gap;
    let fit = ((screen.width() - 16.0) / full).min(1.0);
    size = (size * fit).floor();
    gap = (gap * fit).floor().max(2.0);
    let width = tools.len() as f32 * size + gaps * gap;
    let top = screen.bottom() - label_space - size - if compact { 4.0 } else { 14.0 };
    let mut x = screen.center().x - width / 2.0;
    let mut clicked = None;
    let mut hovered = None;
    for (index, tool) in tools.iter().enumerate() {
        if index == actions && index > 0 {
            // The divider sits in a gap twice as wide as the others.
            let divider = x + gap / 2.0;
            root.painter().vline(
                divider,
                (top + size * 0.2)..=(top + size * 0.8),
                Stroke::new(1.0, Color32::from_white_alpha(40)),
            );
            x += gap * 2.0;
        }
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

/// The look of a tool window, also used by the home screen's panel:
/// `opacity` lets a pinned window show some of the picture through it.
pub fn window_frame(opacity: u8) -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(30, 34, 42, opacity))
        .stroke(Stroke::new(1.0, Color32::from_rgb(52, 58, 70)))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin {
            left: 14,
            right: 12,
            top: 10,
            bottom: 14,
        })
        .shadow(egui::Shadow {
            offset: [0, 14],
            blur: 36,
            spread: 0,
            color: Color32::from_black_alpha(120),
        })
}

/// The scroll bar of window bodies. It takes its own lane, clear of the
/// controls: a thin, light bar that widens under the pointer and stays
/// visible while the content scrolls.
pub fn scroll_style() -> egui::style::ScrollStyle {
    egui::style::ScrollStyle {
        floating: true,
        floating_allocated_width: 16.0,
        floating_width: 4.0,
        bar_width: 7.0,
        bar_inner_margin: 0.0,
        bar_outer_margin: 0.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.2,
        interact_background_opacity: 0.3,
        dormant_handle_opacity: 0.35,
        active_handle_opacity: 0.55,
        interact_handle_opacity: 0.8,
        ..egui::style::ScrollStyle::floating()
    }
}

/// The frame of the lists that drop from a field.
pub fn popup_frame() -> egui::Frame {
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
        })
}

pub struct HomeHeader<'a> {
    pub version: &'a str,
    pub caption: &'a str,
    pub title: &'a str,
    pub details: &'a str,
    pub status: &'a str,
    pub healthy: bool,
    /// The way back to a running preview, with its key.
    pub back: Option<(&'a str, &'a str)>,
    pub languages: [(&'a str, &'a str); 2],
    pub language: usize,
}

/// The home screen's header, laid out like the pause menu's: the app where
/// the clock is, the language switch under it, the chosen input in the
/// center and, over a running preview, the way back to it on the right.
pub fn home_header(root: &mut Ui, header: &HomeHeader<'_>) -> HeaderResponse {
    let screen = root.ctx().content_rect();
    let compact = is_compact(screen);
    let painter = root.painter().clone();
    let margin = if compact { 14.0 } else { 40.0 };
    let top = screen.top() + if compact { 12.0 } else { 26.0 };
    let mut response = HeaderResponse::default();

    let mark = Rect::from_min_size(
        pos2(screen.left() + margin, top + 1.0),
        Vec2::splat(if compact { 28.0 } else { 36.0 }),
    );
    crate::ui::paint_logo(root.ctx(), &painter, mark);
    let name = painter.layout_no_wrap(
        "PlayPort".to_owned(),
        FontId::proportional(if compact { 20.0 } else { 26.0 }),
        TEXT,
    );
    let name_rect = Rect::from_min_size(
        pos2(mark.right() + 10.0, mark.center().y - name.size().y / 2.0),
        name.size(),
    );
    painter.galley(name_rect.min, name, TEXT);
    let mut y = mark.bottom().max(name_rect.bottom());
    let switch_at = if compact {
        Rect::from_min_size(
            pos2(name_rect.right() + 14.0, mark.center().y - 14.0),
            vec2(0.0, 28.0),
        )
    } else {
        for (line, size, color) in [(header.version, 14.0, SOFT), (header.caption, 13.0, MUTED)] {
            let rect = painter.text(
                pos2(screen.left() + margin, y + 4.0),
                Align2::LEFT_TOP,
                line,
                FontId::proportional(size),
                color,
            );
            y = rect.bottom() - 2.0;
        }
        Rect::from_min_size(pos2(screen.left() + margin, y + 12.0), vec2(0.0, 30.0))
    };
    let (switch, switch_rect) =
        language_switch(root, switch_at, &header.languages, header.language);
    response.switch_language = switch;
    let mut bottom = switch_rect.bottom().max(mark.bottom());

    let mut right = screen.right() - margin;
    if let Some((label, hint)) = header.back {
        let back = back_control(root, screen, margin, top, compact, label, hint);
        response.close = back.clicked;
        right = back.left;
        bottom = bottom.max(back.bottom);
    }
    if !compact
        && let Some(end) = center_block(
            root,
            (screen.left() + margin + 220.0)..=right - 20.0,
            top,
            header.title,
            header.details,
            header.status,
            header.healthy,
        )
    {
        bottom = bottom.max(end);
    }
    response.bottom = bottom + if compact { 10.0 } else { 18.0 };
    response
}

pub struct HomeBar<'a> {
    /// The pages; the active one is open.
    pub pages: &'a [Tool<'a>],
    pub refresh: &'a str,
    pub can_refresh: bool,
    pub primary: &'a str,
    pub can_start: bool,
}

#[derive(Default)]
pub struct HomeBarResponse {
    pub page: Option<usize>,
    pub refresh: bool,
    pub start: bool,
    pub top: f32,
}

/// The home screen's bar, where the pause menu has its icon bar: the pages
/// as named tiles, then, after a divider, refreshing the devices and
/// opening the preview. Narrow windows keep only the pages' icons, with the
/// name of the hovered one under it.
pub fn home_bar(root: &mut Ui, bar: &HomeBar<'_>) -> HomeBarResponse {
    let screen = root.ctx().content_rect();
    let compact = is_compact(screen);
    let size: f32 = if compact { 38.0 } else { 48.0 };
    let gap: f32 = if compact { 6.0 } else { 10.0 };
    let label_space = if compact { 22.0 } else { 34.0 };
    let top = screen.bottom() - label_space - size - if compact { 4.0 } else { 14.0 };
    let painter = root.painter().clone();

    let names: Vec<_> = bar
        .pages
        .iter()
        .map(|page| {
            line_galley(
                root,
                text(page.label.to_uppercase(), 12.5, 650.0)
                    .color(TEXT)
                    .extra_letter_spacing(0.4),
                240.0,
            )
        })
        .collect();
    let primary = line_galley(root, text(bar.primary, 15.0, 650.0).color(BG), 320.0);
    let primary_full = primary.size().x + 64.0;
    let fixed = 2.0 * gap + size + gap;
    let labeled: f32 = names.iter().map(|name| name.size().x + 54.0).sum::<f32>()
        + gap * (names.len().saturating_sub(1)) as f32;
    let icons = bar.pages.len() as f32 * size + gap * (bar.pages.len().saturating_sub(1)) as f32;
    let room = screen.width() - 2.0 * if compact { 12.0 } else { 32.0 };
    let (with_labels, with_name) = if labeled + fixed + primary_full <= room {
        (true, true)
    } else if icons + fixed + primary_full <= room {
        (false, true)
    } else {
        (false, false)
    };
    let pages_width = if with_labels { labeled } else { icons };
    let primary_width = if with_name { primary_full } else { size };
    let width = pages_width + fixed + primary_width;
    let mut x = screen.center().x - width / 2.0;
    let mut response = HomeBarResponse {
        top,
        ..Default::default()
    };
    let mut hovered = None;
    for (index, (page, name)) in bar.pages.iter().zip(names).enumerate() {
        let id = Id::unique(("home page", index));
        let rect = if with_labels {
            let rect = Rect::from_min_size(pos2(x, top), vec2(name.size().x + 54.0, size));
            let tab = root.interact(rect, id, Sense::click());
            tab.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Tab, true, page.active, page.label)
            });
            let fill = if tab.hovered() {
                TILE_HOVER
            } else if page.active {
                TILE_ACTIVE
            } else {
                TILE
            };
            painter.rect_filled(rect, RADIUS, fill);
            focus_ring(root, &tab, rect);
            let color = if page.active || tab.hovered() {
                TEXT
            } else {
                SOFT
            };
            paint_icon(
                &painter,
                page.icon,
                Rect::from_center_size(
                    pos2(rect.left() + 27.0, rect.center().y),
                    Vec2::splat(18.0),
                ),
                color,
            );
            painter.galley(
                pos2(rect.left() + 44.0, rect.center().y - name.size().y / 2.0),
                name,
                color,
            );
            if page.active {
                let accent = Rect::from_center_size(
                    pos2(rect.center().x, rect.bottom() - 4.0),
                    vec2((size * 0.34).round(), 3.0),
                );
                painter.rect_filled(accent, 1.5, ACCENT);
            }
            if tab.clicked() {
                response.page = Some(index);
            }
            rect
        } else {
            let rect = Rect::from_min_size(pos2(x, top), Vec2::splat(size));
            let tab = tile(root, rect, id, page.icon, page.label, page.active);
            if tab.hovered() || tab.has_focus() {
                hovered = Some((rect, page.label));
            }
            if tab.clicked() {
                response.page = Some(index);
            }
            rect
        };
        x = rect.right() + gap;
    }

    // The divider sits in a gap twice as wide as the others.
    painter.vline(
        x,
        (top + size * 0.2)..=(top + size * 0.8),
        Stroke::new(1.0, Color32::from_white_alpha(40)),
    );
    x += gap;
    let refresh = Rect::from_min_size(pos2(x, top), Vec2::splat(size));
    let refresh_id = Id::unique("home refresh");
    if bar.can_refresh {
        let tile = tile(root, refresh, refresh_id, Icon::Refresh, bar.refresh, false);
        if tile.hovered() || tile.has_focus() {
            hovered = Some((refresh, bar.refresh));
        }
        response.refresh = tile.clicked();
    } else {
        painter.rect_filled(refresh, RADIUS, TILE.gamma_multiply(0.5));
        paint_icon(
            &painter,
            Icon::Refresh,
            Rect::from_center_size(refresh.center(), Vec2::splat((size * 0.46).round())),
            MUTED,
        );
    }
    x = refresh.right() + gap;

    let rect = Rect::from_min_size(pos2(x, top), vec2(primary_width, size));
    let start = root.interact(
        rect,
        Id::unique("home start"),
        if bar.can_start {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    start.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, bar.can_start, bar.primary));
    let (fill, ink) = if !bar.can_start {
        (TILE.gamma_multiply(0.5), MUTED)
    } else if start.hovered() {
        (ACCENT.lerp_to_gamma(Color32::WHITE, 0.14), BG)
    } else {
        (ACCENT, BG)
    };
    painter.rect_filled(rect, RADIUS, fill);
    focus_ring(root, &start, rect);
    let icon_size = 16.0;
    if with_name {
        paint_icon(
            &painter,
            Icon::Play,
            Rect::from_center_size(
                pos2(rect.left() + 26.0, rect.center().y),
                Vec2::splat(icon_size),
            ),
            ink,
        );
        painter.galley(
            pos2(rect.left() + 44.0, rect.center().y - primary.size().y / 2.0),
            primary,
            ink,
        );
    } else {
        paint_icon(
            &painter,
            Icon::Play,
            Rect::from_center_size(rect.center(), Vec2::splat(icon_size)),
            ink,
        );
        if start.hovered() || start.has_focus() {
            hovered = Some((rect, bar.primary));
        }
    }
    response.start = bar.can_start && start.clicked();

    if let Some((rect, label)) = hovered {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            FontId::proportional(if compact { 13.0 } else { 15.0 }),
            TEXT,
        );
        let x = (rect.center().x - galley.size().x / 2.0)
            .clamp(screen.left() + 8.0, screen.right() - 8.0 - galley.size().x);
        painter.galley(pos2(x, rect.bottom() + 6.0), galley, TEXT);
    }
    response
}

/// A fixed tool window, as the home screen's page: the icon and title of a
/// tool window, a line under them saying what the page is for, and a body
/// that scrolls.
pub fn panel(
    root: &mut Ui,
    rect: Rect,
    icon: Icon,
    title: &str,
    lead: &str,
    content: impl FnOnce(&mut Ui),
) {
    let frame = window_frame(255);
    let inner = rect - frame.total_margin();
    root.scope_builder(
        egui::UiBuilder::new()
            .id_salt(("home panel", title))
            .max_rect(rect),
        |ui| {
            frame.show(ui, |ui| {
                ui.set_min_size(inner.size());
                ui.set_max_size(inner.size());
                ui.spacing_mut().item_spacing.y = 0.0;
                let title_left = ui
                    .allocate_ui_with_layout(
                        vec2(ui.available_width(), 24.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add_space(2.0);
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            paint_icon(ui.painter(), icon, rect, SOFT);
                            ui.add_space(8.0);
                            ui.label(text(title, 16.0, 650.0).color(TEXT)).rect.left()
                        },
                    )
                    .inner;
                // The lead sits under the title, past the icon.
                let indent = title_left - ui.max_rect().left();
                let lead = egui::WidgetText::from(text(lead, 13.0, 400.0).color(MUTED))
                    .into_galley(
                        ui,
                        Some(TextWrapMode::Wrap),
                        ui.available_width() - indent,
                        egui::FontSelection::Default,
                    );
                let (rect, _) = ui.allocate_exact_size(
                    vec2(ui.available_width(), lead.size().y + 2.0),
                    Sense::hover(),
                );
                ui.painter()
                    .galley(pos2(rect.left() + indent, rect.top() + 2.0), lead, MUTED);
                ui.add_space(8.0);
                ui.spacing_mut().scroll = scroll_style();
                egui::ScrollArea::vertical()
                    .id_salt(("home body", title))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        content(ui);
                        ui.add_space(6.0);
                    });
            });
        },
    );
}

/// The id of a tool window.
pub fn window_id(index: usize) -> Id {
    Id::unique(("overlay window", index))
}

/// Space kept between snapped windows, and how close an edge must come to
/// snap.
const SNAP_GAP: f32 = 8.0;
const SNAP_DISTANCE: f32 = 14.0;

/// Where a window dropped at `rect` comes to rest: an edge within reach of
/// the area's edges, or of another window's, lines up with it. Returns the
/// new corner and the lines it lined up with, to draw while dragging.
pub fn snap(rect: Rect, area: Rect, others: &[Rect]) -> (egui::Pos2, [Option<f32>; 2]) {
    let size = rect.size();
    let mut corner = rect.min;
    let mut guides = [None; 2];
    for axis in 0..2 {
        let (start, end, length) = if axis == 0 {
            (area.left(), area.right(), size.x)
        } else {
            (area.top(), area.bottom(), size.y)
        };
        // Candidate corners, each with the line it lines up with.
        let mut candidates = vec![(start, start), (end - length, end)];
        for other in others {
            let (low, high) = if axis == 0 {
                (other.left(), other.right())
            } else {
                (other.top(), other.bottom())
            };
            // Beside or after it, then edges aligned with its edges.
            candidates.push((high + SNAP_GAP, high));
            candidates.push((low - SNAP_GAP - length, low));
            candidates.push((low, low));
            candidates.push((high - length, high));
        }
        let current = corner[axis];
        if let Some((value, line)) = candidates
            .into_iter()
            .filter(|(value, _)| (value - current).abs() <= SNAP_DISTANCE)
            .filter(|(value, _)| *value >= start - 0.5 && value + length <= end + 0.5)
            .min_by(|a, b| (a.0 - current).abs().total_cmp(&(b.0 - current).abs()))
        {
            corner[axis] = value;
            guides[axis] = Some(line);
        }
    }
    (corner, guides)
}

/// A floating tool window. When `interactive` is false the window is shown
/// pinned over the running preview and ignores the pointer. `state` holds
/// where it was left, and is updated with where it is now. `others` are the
/// other open windows, for snapping.
#[allow(clippy::too_many_arguments)]
pub fn window(
    ctx: &egui::Context,
    id: Id,
    icon: Icon,
    title: &str,
    default_pos: egui::Pos2,
    area: Rect,
    interactive: bool,
    width: f32,
    others: &[Rect],
    state: &mut crate::layout::WindowLayout,
    content: impl FnOnce(&mut Ui),
) -> Option<Rect> {
    // Opening and closing: egui fades the window, and it grows from 96%.
    let shown = ctx.animate_bool_with_time_and_easing(
        id.with("shown"),
        state.open,
        WINDOW_ANIMATION,
        egui::emath::easing::cubic_out,
    );
    if !state.open && shown <= 0.0 {
        return None;
    }
    let layer = egui::LayerId::new(egui::Order::Middle, id);
    let scale = 0.96 + 0.04 * shown;
    match ctx.memory(|memory| memory.area_rect(id)) {
        Some(last) if scale < 1.0 => {
            let center = last.center().to_vec2();
            ctx.set_transform_layer(
                layer,
                egui::emath::TSTransform::from_translation(center * (1.0 - scale))
                    * egui::emath::TSTransform::from_scaling(scale),
            );
        }
        _ => ctx.set_transform_layer(layer, egui::emath::TSTransform::IDENTITY),
    }

    let frame = window_frame(if interactive { 250 } else { 225 });
    let screen = ctx.content_rect();
    let saved_pos = state
        .position
        .map(|[x, y]| screen.min + vec2(x * screen.width(), y * screen.height()));
    // Windows resize between a readable minimum and half again their
    // default width, and never past the space they have.
    let max_size = vec2(
        (width * MAX_WIDTH_FACTOR).min(area.width() - 8.0),
        area.height(),
    )
    .max(vec2(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT));
    let width = state
        .width
        .unwrap_or(width)
        .clamp(MIN_WINDOW_WIDTH, max_size.x);
    let mut open = state.open;
    let mut visible = state.open;
    let mut pinned = state.pinned;
    let snap_target = id.with("snap target");
    let slide_id = id.with("snap slide");
    let dragging = ctx.is_being_dragged(id.with("move"));
    // A dropped window slides to where it snaps.
    let slide = ctx
        .data(|d| d.get_temp::<(egui::Pos2, egui::Pos2, f64)>(slide_id))
        .filter(|_| !dragging)
        .map(|(from, to, start)| {
            let age = (ctx.input(|input| input.time) - start) as f32;
            let t = egui::emath::easing::cubic_out((age / WINDOW_ANIMATION).clamp(0.0, 1.0));
            if t >= 1.0 {
                ctx.data_mut(|d| d.remove::<(egui::Pos2, egui::Pos2, f64)>(slide_id));
            } else {
                ctx.request_repaint();
            }
            from + (to - from) * t
        });
    if dragging {
        ctx.data_mut(|d| d.remove::<(egui::Pos2, egui::Pos2, f64)>(slide_id));
    }
    // Dragging an edge or corner sets the width and the most height the
    // window takes; shorter content shrinks it. A pinned window keeps the
    // size it had in the menu.
    let mut window = egui::Window::new(title)
        .id(id)
        .open(&mut visible)
        .title_bar(false)
        .resizable(interactive && state.open)
        .collapsible(false)
        .frame(frame)
        .default_pos(saved_pos.unwrap_or(default_pos))
        .default_width(width)
        .default_height(state.height.unwrap_or(area.height()))
        .min_width(MIN_WINDOW_WIDTH)
        .min_height(MIN_WINDOW_HEIGHT)
        .max_size(max_size)
        .constrain_to(area)
        .interactable(interactive && state.open);
    if let Some(position) = slide {
        window = window.current_pos(position);
    }
    let mut overflowing = false;
    let shown = window.show(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 24.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add_space(2.0);
                let size = if interactive { 18.0 } else { 15.0 };
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
                paint_icon(ui.painter(), icon, rect, SOFT);
                ui.add_space(8.0);
                ui.label(text(title, if interactive { 16.0 } else { 14.0 }, 650.0).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if interactive {
                        if chrome_button(ui, (title, 0), Icon::Close, "Close", false).clicked() {
                            open = false;
                            pinned = false;
                        }
                        ui.add_space(2.0);
                        if chrome_button(ui, (title, 1), Icon::Pin, "Pin", pinned)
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
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        paint_icon(ui.painter(), Icon::Pin, rect, ACCENT);
                    }
                });
            },
        );
        ui.add_space(8.0);
        ui.spacing_mut().scroll = scroll_style();
        let body = egui::ScrollArea::vertical()
            .id_salt(id.with("body"))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                content(ui);
            });
        overflowing = body.content_size.y > body.inner_rect.height() + 1.0;
    });
    if state.open {
        state.open = open;
        state.pinned = pinned;
    }
    let rect = shown.map(|shown| shown.response.rect)?;
    if !state.open {
        // Fading out: keep the saved place as it was.
        return Some(rect);
    }

    // Snapping: while the window is dragged, show what it will line up
    // with; when it is dropped, slide it there.
    if interactive {
        if dragging {
            let (target, guides) = snap(rect, area, others);
            ctx.data_mut(|d| d.insert_temp(snap_target, target));
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                Id::unique("overlay snap guides"),
            ));
            let stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.7));
            if let Some(x) = guides[0] {
                painter.vline(x, area.y_range(), stroke);
            }
            if let Some(y) = guides[1] {
                painter.hline(area.x_range(), y, stroke);
            }
        } else if let Some(target) = ctx.data_mut(|d| d.remove_temp::<egui::Pos2>(snap_target))
            && target != rect.min
        {
            let now = ctx.input(|input| input.time);
            ctx.data_mut(|d| d.insert_temp(slide_id, (rect.min, target, now)));
            ctx.request_repaint();
        }
    }
    // While sliding, save where the window will end up.
    let resting = ctx
        .data(|d| d.get_temp::<(egui::Pos2, egui::Pos2, f64)>(slide_id))
        .map_or(rect.min, |(_, to, _)| to);

    let round = |value: f32| (value * 10_000.0).round() / 10_000.0;
    state.position = Some([
        round((resting.x - screen.left()) / screen.width()),
        round((resting.y - screen.top()) / screen.height()),
    ]);
    state.width = Some(rect.width().round());
    // A height is kept only when it is the user's limit, not the content's
    // or the screen's.
    state.height =
        (overflowing && rect.height() < area.height() - 2.0).then(|| rect.height().round());
    Some(rect)
}

/// A small icon button in a window's title row. It takes little room in the
/// row but answers to clicks a few points around the icon.
fn chrome_button(
    ui: &mut Ui,
    salt: (&str, usize),
    icon: Icon,
    label: &str,
    active: bool,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
    let target = rect.expand2(vec2(3.0, 5.0));
    let response = ui.interact(target, Id::unique(("overlay chrome", salt)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    let fill = if response.hovered() {
        Some(TILE)
    } else if active {
        Some(ACCENT_TINT)
    } else {
        None
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(target, RADIUS, fill);
    }
    focus_ring(ui, &response, target);
    paint_icon(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
        if active {
            ACCENT
        } else if response.hovered() {
            TEXT
        } else {
            SOFT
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

/// A section label with a text action on the right, such as a reset. The
/// action shows only when it would change something; returns true on click.
pub fn section_action(ui: &mut Ui, label: &str, action: &str, available: bool) -> bool {
    section_tools(ui, label, available.then_some(action), None).0
}

/// An icon toggle in a section's label row, such as a link between two
/// controls.
pub struct SectionToggle<'a> {
    pub on: Icon,
    pub off: Icon,
    pub label: &'a str,
    pub active: bool,
}

/// A section label with an optional text action and an optional icon toggle
/// on the right. Returns whether each was clicked.
pub fn section_tools(
    ui: &mut Ui,
    label: &str,
    action: Option<&str>,
    toggle: Option<SectionToggle<'_>>,
) -> (bool, bool) {
    let top = ui.cursor().top();
    section(ui, label);
    let line = Rect::from_x_y_ranges(ui.max_rect().x_range(), top + 2.0..=ui.cursor().top());
    let mut right = line.right() - 6.0;
    let mut toggled = false;
    if let Some(toggle) = toggle {
        let rect = Rect::from_min_max(pos2(right - 26.0, line.top()), pos2(right, line.bottom()));
        let response = ui.interact(rect, Id::unique(("section toggle", label)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::CheckBox, true, toggle.active, toggle.label)
        });
        if response.hovered() {
            ui.painter().rect_filled(rect, RADIUS, TILE);
        } else if toggle.active {
            ui.painter().rect_filled(rect, RADIUS, ACCENT_TINT);
        }
        focus_ring(ui, &response, rect);
        paint_icon(
            ui.painter(),
            if toggle.active { toggle.on } else { toggle.off },
            Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
            if toggle.active { ACCENT } else { SOFT },
        );
        toggled = response.on_hover_text(toggle.label).clicked();
        right = rect.left() - 4.0;
    }
    let mut clicked = false;
    if let Some(action) = action {
        let galley = line_galley(ui, text(action, 12.5, 600.0).color(ACCENT), 160.0);
        let rect = Rect::from_min_max(
            pos2(right - galley.size().x - 12.0, line.top()),
            pos2(right, line.bottom()),
        );
        let response = ui.interact(rect, Id::unique(("section action", label)), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, action));
        if response.hovered() {
            ui.painter().rect_filled(rect, RADIUS, TILE);
        }
        focus_ring(ui, &response, rect);
        ui.painter().galley(
            pos2(
                rect.right() - 6.0 - galley.size().x,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            if response.hovered() { TEXT } else { ACCENT },
        );
        clicked = response.clicked();
    }
    (clicked, toggled)
}

/// A compact slider row: label, track and value on one line. Double-click
/// the track to return to `default`.
pub fn slider(
    ui: &mut Ui,
    value: &mut i32,
    range: std::ops::RangeInclusive<i32>,
    default: i32,
    label: &str,
    shown: impl Fn(i32) -> String,
) -> bool {
    let width = ui.available_width();
    let label_width = 104.0;
    let value_width = 52.0;
    let mut changed = false;
    ui.allocate_ui_with_layout(
        vec2(width, 34.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(10.0);
            let galley = line_galley(ui, text(label, 14.0, 500.0).color(TEXT), label_width);
            let (rect, _) = ui.allocate_exact_size(vec2(label_width, 34.0), Sense::hover());
            ui.painter().galley(
                pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
                galley,
                TEXT,
            );
            let track_width = (width - label_width - value_width - 28.0).max(40.0);
            changed |= slider_track(ui, value, &range, default, track_width, label);
            let galley = line_galley(
                ui,
                text(shown(*value), 13.5, 650.0).color(if *value == default {
                    SOFT
                } else {
                    ACCENT
                }),
                value_width,
            );
            let (rect, _) = ui.allocate_exact_size(vec2(value_width, 34.0), Sense::hover());
            ui.painter().galley(
                pos2(
                    rect.right() - galley.size().x,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                TEXT,
            );
        },
    );
    changed
}

/// The draggable part of [`slider`]: a thin rail, an accent fill and a round
/// knob. Arrow keys step it while it has focus.
fn slider_track(
    ui: &mut Ui,
    value: &mut i32,
    range: &std::ops::RangeInclusive<i32>,
    default: i32,
    width: f32,
    label: &str,
) -> bool {
    let (min, max) = (*range.start(), *range.end());
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click_and_drag());
    let rail = rect.shrink2(vec2(8.0, 0.0));
    let before = *value;
    if response.double_clicked() {
        *value = default;
    } else if let Some(pointer) = response
        .interact_pointer_pos()
        .filter(|_| response.dragged() || response.clicked())
    {
        let t = ((pointer.x - rail.left()) / rail.width().max(1.0)).clamp(0.0, 1.0);
        *value = min + (t * (max - min) as f32).round() as i32;
    }
    if response.has_focus() {
        let step = ui.input(|input| {
            i32::from(input.key_pressed(egui::Key::ArrowRight))
                - i32::from(input.key_pressed(egui::Key::ArrowLeft))
        });
        *value = (*value + step).clamp(min, max);
    }
    response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(*value), label));
    let t = (*value - min) as f32 / (max - min).max(1) as f32;
    let knob = pos2(rail.left() + t * rail.width(), rail.center().y);
    let painter = ui.painter();
    let bar = |from: f32, to: f32| {
        Rect::from_min_max(
            pos2(from, rail.center().y - 2.0),
            pos2(to, rail.center().y + 2.0),
        )
    };
    painter.rect_filled(bar(rail.left(), rail.right()), 2.0, TILE);
    painter.rect_filled(bar(rail.left(), knob.x), 2.0, ACCENT);
    let active = response.hovered() || response.dragged();
    painter.circle_filled(knob, if active { 8.0 } else { 7.0 }, TEXT);
    if response.has_focus() {
        painter.circle_stroke(knob, 10.0, Stroke::new(2.0, ACCENT));
    }
    *value != before
}

/// A vertical black gradient from `top` to `bottom` alpha.
fn fade(painter: &egui::Painter, rect: Rect, top: u8, bottom: u8) {
    let mut mesh = egui::Mesh::default();
    let (high, low) = (
        Color32::from_black_alpha(top),
        Color32::from_black_alpha(bottom),
    );
    for (pos, color) in [
        (rect.left_top(), high),
        (rect.right_top(), high),
        (rect.right_bottom(), low),
        (rect.left_bottom(), low),
    ] {
        mesh.colored_vertex(pos, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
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

/// A clickable list row with a switch on the right.
pub fn toggle_row(ui: &mut Ui, value: &mut bool, label: &str, hint: Option<&str>) {
    let width = ui.available_width();
    let label_galley = line_galley(ui, text(label, 14.0, 500.0).color(TEXT), width - 66.0);
    let hint = hint.map(|hint| line_galley(ui, text(hint, 12.5, 400.0).color(MUTED), width - 66.0));
    let height = if hint.is_some() { 50.0 } else { 38.0 };
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *value, label));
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
    let track =
        Rect::from_center_size(pos2(rect.right() - 28.0, rect.center().y), vec2(36.0, 20.0));
    let t = ui.ctx().animate_bool_responsive(response.id, *value);
    ui.painter()
        .rect_filled(track, 10.0, TILE_HOVER.lerp_to_gamma(ACCENT, t));
    let knob = pos2(
        egui::lerp(track.left() + 10.0..=track.right() - 10.0, t),
        track.center().y,
    );
    ui.painter()
        .circle_filled(knob, 7.0, TEXT.lerp_to_gamma(BG, t));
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
    let current = options.get(selected).map_or("", |(label, _)| *label);
    let popup_id = Id::unique(("overlay dropdown", id));
    let response = field(ui, popup_id, current);
    let rect = response.rect;

    let mut picked = None;
    egui::Popup::from_toggle_button_response(&response)
        .id(popup_id)
        .width(rect.width())
        .gap(4.0)
        .align(egui::RectAlign::BOTTOM_START)
        .frame(popup_frame())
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
                    check(
                        ui.painter(),
                        pos2(row.right() - 18.0, row.top() + 10.0 + title_height / 2.0),
                    );
                }
                if option.clicked() && !active {
                    picked = Some(index);
                }
            }
        });
    picked
}

/// The closed form of a dropdown: the current choice and a chevron that
/// turns while `popup_id` is open.
pub fn field(ui: &mut Ui, popup_id: Id, current: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), current));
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
    response
}

/// A field with a single possible value: it reads as fixed, not as a menu.
pub fn fixed_field(ui: &mut Ui, value: &str) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    ui.painter()
        .rect_stroke(rect, 2.0, Stroke::new(1.0, TILE), StrokeKind::Inside);
    let galley = line_galley(
        ui,
        text(value, 14.5, 500.0).color(SOFT),
        rect.width() - 24.0,
    );
    ui.painter().galley(
        pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        SOFT,
    );
    response.on_hover_text(value);
}

/// One option in a dropped list: the chosen one is in the accent color and
/// checked.
pub fn list_option(ui: &mut Ui, label: &str, active: bool) -> Response {
    let width = ui.available_width();
    let galley = egui::WidgetText::from(text(label, 14.0, 550.0).color(TEXT)).into_galley(
        ui,
        Some(TextWrapMode::Wrap),
        width - 44.0,
        egui::FontSelection::Default,
    );
    let height = (galley.size().y + 18.0).max(36.0);
    let (row, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, label));
    if response.hovered() {
        ui.painter().rect_filled(row, 2.0, TILE_HOVER);
    }
    focus_ring(ui, &response, row);
    ui.painter().galley(
        pos2(row.left() + 12.0, row.center().y - galley.size().y / 2.0),
        galley,
        if active { ACCENT } else { TEXT },
    );
    if active {
        check(ui.painter(), pos2(row.right() - 18.0, row.center().y));
    }
    response
}

fn check(painter: &egui::Painter, center: egui::Pos2) {
    painter.add(egui::Shape::line(
        vec![
            center + vec2(-5.0, 0.0),
            center + vec2(-1.5, 3.5),
            center + vec2(5.0, -3.5),
        ],
        Stroke::new(2.0, ACCENT),
    ));
}

/// A list row to pick one of several things, such as a capture device: an
/// icon, a title and a detail. The chosen row is checked, like a dropdown's
/// option.
pub fn option_row(ui: &mut Ui, selected: bool, icon: Icon, title: &str, detail: &str) -> Response {
    let width = ui.available_width();
    let text_width = width - 10.0 - 32.0 - 12.0 - 40.0;
    let title_galley = line_galley(ui, text(title, 14.5, 600.0).color(TEXT), text_width);
    let detail = line_galley(ui, text(detail, 12.5, 400.0).color(MUTED), text_width);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 56.0), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, title));
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 2.0, Color32::from_white_alpha(8));
    }
    focus_ring(ui, &response, rect);
    let badge = Rect::from_min_size(
        pos2(rect.left() + 10.0, rect.center().y - 16.0),
        Vec2::splat(32.0),
    );
    painter.rect_filled(badge, RADIUS, if selected { ACCENT_TINT } else { TILE });
    paint_icon(
        painter,
        icon,
        badge.shrink(8.0),
        if selected { ACCENT } else { SOFT },
    );
    let x = badge.right() + 12.0;
    let height = title_galley.size().y + 2.0 + detail.size().y;
    let top = rect.center().y - height / 2.0;
    let title_height = title_galley.size().y;
    painter.galley(
        pos2(x, top),
        title_galley,
        if selected { ACCENT } else { TEXT },
    );
    painter.galley(pos2(x, top + title_height + 2.0), detail, MUTED);
    if selected {
        check(painter, pos2(rect.right() - 18.0, rect.center().y));
    }
    separator(ui, rect);
    response
}

/// A section label that opens and closes what follows it. Returns whether
/// it is open.
pub fn disclosure(ui: &mut Ui, salt: &str, label: &str) -> bool {
    let id = Id::unique(("overlay disclosure", salt));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let galley = line_galley(
        ui,
        text(label.to_uppercase(), 11.5, 650.0)
            .color(MUTED)
            .extra_letter_spacing(0.9),
        ui.available_width() - 40.0,
    );
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), galley.size().y + 16.0),
        Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, label));
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 2.0, Color32::from_white_alpha(8));
    }
    focus_ring(ui, &response, rect);
    let openness = ui.ctx().animate_bool_responsive(id, open);
    crate::ui::paint_chevron(
        ui.painter(),
        pos2(rect.left() + 16.0, rect.center().y),
        openness,
        if response.hovered() { TEXT } else { MUTED },
    );
    ui.painter().galley(
        pos2(rect.left() + 30.0, rect.center().y - galley.size().y / 2.0),
        galley,
        if response.hovered() { TEXT } else { MUTED },
    );
    open
}

/// A message about the whole window, such as a missing device: a tinted
/// strip with a status dot.
pub fn notice(ui: &mut Ui, message: &str, warning: bool) {
    let (fill, dot) = if warning {
        (Color32::from_rgba_unmultiplied(245, 190, 95, 22), WARN)
    } else {
        (Color32::from_rgba_unmultiplied(155, 225, 93, 22), ACCENT)
    };
    ui.add_space(6.0);
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (rect, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 4.0, dot);
                ui.add(egui::Label::new(text(message, 13.5, 500.0).color(TEXT)).wrap());
            });
        });
    ui.add_space(6.0);
}

/// A muted note under a control.
pub fn note(ui: &mut Ui, message: &str, color: Color32) {
    ui.add_space(8.0);
    ui.add(egui::Label::new(text(message, 13.0, 400.0).color(color)).wrap());
    ui.add_space(4.0);
}

pub fn volume(ui: &mut Ui, mix: &mut crate::audio::Mix, label: &str) {
    let mut value = i32::from(mix.volume);
    if slider(ui, &mut value, 0..=100, 100, label, |value| {
        format!("{value}%")
    }) {
        mix.volume = value.clamp(0, 100) as u8;
    }
}

/// A short notice at the top of the window, such as a saved screenshot.
pub fn toast(ctx: &egui::Context, title: &str, detail: Option<&str>, ok: bool) {
    let area = ctx.content_rect();
    egui::Area::new(Id::unique("overlay toast"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(pos2(area.center().x, area.top() + 18.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(BG)
                .stroke(Stroke::new(1.0, ROW_LINE))
                .corner_radius(CornerRadius::same(RADIUS))
                .inner_margin(Margin::symmetric(14, 10))
                .shadow(egui::Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(110),
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 2.0);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                        paint_icon(
                            ui.painter(),
                            Icon::Camera,
                            rect,
                            if ok { ACCENT } else { WARN },
                        );
                        ui.vertical(|ui| {
                            ui.label(text(title, 14.0, 650.0).color(TEXT));
                            if let Some(detail) = detail {
                                ui.add(
                                    egui::Label::new(text(detail, 12.5, 400.0).color(MUTED))
                                        .truncate(),
                                );
                            }
                        });
                    });
                });
        });
}

/// A bar graph of frame intervals in milliseconds, newest on the right, with
/// a line at the expected interval. Late frames are drawn in the warning color.
pub fn frame_graph(
    ui: &mut Ui,
    intervals: &[f32],
    slots: usize,
    expected: Option<f32>,
    height: f32,
) {
    let width = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let rect = outer.shrink2(vec2(10.0, 0.0));
    let painter = ui.painter_at(outer);
    painter.rect_filled(rect, RADIUS, Color32::from_white_alpha(6));
    let worst = intervals.iter().copied().fold(0.0, f32::max);
    let top = expected
        .map_or(worst, |expected| (expected * 2.0).max(worst * 1.1))
        .max(1.0);
    let y = |ms: f32| rect.bottom() - (ms / top).min(1.0) * (rect.height() - 4.0);
    let slot = rect.width() / slots.max(1) as f32;
    let first = slots.saturating_sub(intervals.len());
    for (index, &ms) in intervals.iter().enumerate() {
        if ms <= 0.0 {
            continue;
        }
        let left = rect.left() + (first + index) as f32 * slot;
        let late = expected.is_some_and(|expected| ms > expected * 1.5);
        let color = if late {
            WARN
        } else {
            ACCENT.gamma_multiply(0.75)
        };
        painter.rect_filled(
            Rect::from_min_max(
                pos2(left, y(ms)),
                pos2(left + (slot - 1.0).max(1.0), rect.bottom()),
            ),
            0.0,
            color,
        );
    }
    if let Some(expected) = expected {
        let line = y(expected);
        let mut x = rect.left();
        while x < rect.right() {
            painter.hline(
                x..=(x + 4.0).min(rect.right()),
                line,
                Stroke::new(1.0, Color32::from_white_alpha(70)),
            );
            x += 8.0;
        }
        let label = painter.layout_no_wrap(
            format!("{expected:.1} ms"),
            FontId::proportional(10.5),
            SOFT,
        );
        let at = pos2(
            rect.left() + 4.0,
            (line - label.size().y / 2.0).max(rect.top() + 2.0),
        );
        painter.rect_filled(
            Rect::from_min_size(at, label.size()).expand2(vec2(3.0, 1.0)),
            2.0,
            BG.gamma_multiply(0.85),
        );
        painter.galley(at, label, SOFT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_snap_to_the_area_and_beside_each_other() {
        let area = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 600.0));
        let other = Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(300.0, 200.0));
        let size = egui::vec2(200.0, 150.0);

        // Near the left edge of the area.
        let (corner, guides) = snap(
            Rect::from_min_size(egui::pos2(9.0, 400.0), size),
            area,
            &[other],
        );
        assert_eq!(corner, egui::pos2(0.0, 400.0));
        assert_eq!(guides, [Some(0.0), None]);

        // Near the other window's right side: lands one gap away, with the
        // tops lined up.
        let (corner, _) = snap(
            Rect::from_min_size(egui::pos2(415.0, 108.0), size),
            area,
            &[other],
        );
        assert_eq!(corner, egui::pos2(400.0 + SNAP_GAP, 100.0));

        // Far from everything: stays put.
        let free = Rect::from_min_size(egui::pos2(600.0, 330.0), size);
        assert_eq!(snap(free, area, &[other]), (free.min, [None, None]));
    }
}
