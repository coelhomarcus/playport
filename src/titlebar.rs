//! The window's own title bar. The Windows caption is turned off so the home
//! screen runs edge to edge; egui draws the bar and hands moving and the
//! window buttons back to Windows, which still resizes from the borders.

use egui::{
    Align2, Color32, FontId, Id, Order, Rect, Sense, Shape, Stroke, StrokeKind, pos2, vec2,
};
use winit::window::Window;

/// Height of the bar in logical pixels.
pub const HEIGHT: f32 = 30.0;
const CLOSE_HOVER: Color32 = Color32::from_rgb(0xC4, 0x2B, 0x1C);
const BUTTON_WIDTH: f32 = 46.0;
/// How far in from the window's border a press resizes it, in logical pixels.
const EDGE: f32 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Minimize,
    Maximize,
    Close,
}

/// Draws the bar across the top of the window. `scale` turns logical
/// pixels into points, so the bar keeps its size when the menu zooms.
/// Returns whether the window should close.
pub fn bar(ctx: &egui::Context, window: &Window, title: &str, scale: f32) -> bool {
    let viewport = ctx.viewport_rect();
    let rect = Rect::from_min_size(viewport.min, vec2(viewport.width(), HEIGHT * scale));
    let palette = crate::theme::palette();
    let mut close = false;
    egui::Area::new(Id::unique("title bar"))
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .show(ctx, |ui| {
            // The bar sits in the safe area egui keeps content out of, so it
            // widens its clip to the whole window.
            ui.set_clip_rect(viewport);
            let (_, drag) = ui.allocate_exact_size(rect.size(), Sense::click_and_drag());
            let painter = ui.painter().clone();
            painter.rect_filled(rect, 0.0, palette.bar);

            let logo = Rect::from_center_size(
                pos2(rect.left() + 18.0 * scale, rect.center().y),
                vec2(16.0, 16.0) * scale,
            );
            crate::ui::paint_logo(ctx, &painter, logo);
            painter.text(
                pos2(logo.right() + 9.0 * scale, rect.center().y),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(13.0 * scale),
                palette.bar_title,
            );

            if drag.double_clicked() {
                window.set_maximized(!window.is_maximized());
            } else if drag.drag_started() {
                let _ = window.drag_window();
            } else if drag.secondary_clicked()
                && let Some(at) = drag.interact_pointer_pos()
            {
                // The system menu: restore, move, size, minimize, close.
                let physical = (at.to_vec2() * ctx.pixels_per_point()).to_pos2();
                window.show_window_menu(winit::dpi::PhysicalPosition::new(
                    f64::from(physical.x),
                    f64::from(physical.y),
                ));
            }

            let maximized = window.is_maximized();
            for (index, button) in [Button::Close, Button::Maximize, Button::Minimize]
                .into_iter()
                .enumerate()
            {
                let right = rect.right() - index as f32 * BUTTON_WIDTH * scale;
                let area = Rect::from_min_max(
                    pos2(right - BUTTON_WIDTH * scale, rect.top()),
                    pos2(right, rect.bottom()),
                );
                let response =
                    ui.interact(area, Id::unique(("title button", index)), Sense::click());
                let label = match button {
                    Button::Minimize => "Minimize",
                    Button::Maximize if maximized => "Restore",
                    Button::Maximize => "Maximize",
                    Button::Close => "Close",
                };
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
                let fill = match (
                    button,
                    response.is_pointer_button_down_on(),
                    response.hovered(),
                ) {
                    (Button::Close, _, true) => CLOSE_HOVER,
                    (_, true, _) => palette.bar_pressed,
                    (_, _, true) => palette.bar_hover,
                    _ => Color32::TRANSPARENT,
                };
                painter.rect_filled(area, 0.0, fill);
                let color = if button == Button::Close && response.hovered() {
                    Color32::WHITE
                } else {
                    palette.bar_glyph
                };
                paint_glyph(&painter, button, maximized, area.center(), scale, color);
                if response.clicked() {
                    match button {
                        Button::Minimize => window.set_minimized(true),
                        Button::Maximize => window.set_maximized(!maximized),
                        Button::Close => close = true,
                    }
                }
            }
        });
    close
}

/// The thin line glyphs Windows 11 uses on its caption buttons.
fn paint_glyph(
    painter: &egui::Painter,
    button: Button,
    maximized: bool,
    center: egui::Pos2,
    scale: f32,
    color: Color32,
) {
    let stroke = Stroke::new(1.0 * scale, color);
    let half = 5.0 * scale;
    match button {
        Button::Minimize => {
            painter.line_segment(
                [center + vec2(-half, 0.0), center + vec2(half, 0.0)],
                stroke,
            );
        }
        Button::Maximize if maximized => {
            let back = Rect::from_min_max(
                center + vec2(-half + 2.0 * scale, -half),
                center + vec2(half, half - 2.0 * scale),
            );
            let front = Rect::from_min_max(
                center + vec2(-half, -half + 2.0 * scale),
                center + vec2(half - 2.0 * scale, half),
            );
            painter.add(Shape::line(
                vec![
                    pos2(back.left(), front.top()),
                    back.left_top(),
                    back.right_top(),
                    back.right_bottom(),
                    pos2(front.right(), back.bottom()),
                ],
                stroke,
            ));
            painter.rect_stroke(front, 1.0 * scale, stroke, StrokeKind::Middle);
        }
        Button::Maximize => {
            painter.rect_stroke(
                Rect::from_center_size(center, vec2(2.0 * half, 2.0 * half)),
                1.0 * scale,
                stroke,
                StrokeKind::Middle,
            );
        }
        Button::Close => {
            painter.line_segment(
                [center + vec2(-half, -half), center + vec2(half, half)],
                stroke,
            );
            painter.line_segment(
                [center + vec2(-half, half), center + vec2(half, -half)],
                stroke,
            );
        }
    }
}

/// Hands the client area back to the app. With the caption turned off,
/// Windows still hit-tests the top of the window as its own caption and
/// caption buttons, so presses there never reach the bar. Resizing from the
/// borders is kept, inside the window since it has no frame around it. In
/// fullscreen the picture also covers the whole screen: see `full_client`.
pub fn take_hit_testing(window: &Window) {
    use windows::Win32::{Foundation::HWND, UI::Shell::SetWindowSubclass};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut std::ffi::c_void);
    // SAFETY: the window belongs to this thread and outlives the subclass,
    // which Windows removes when the window is destroyed.
    let _ = unsafe { SetWindowSubclass(hwnd, Some(procedure), 1, 0) };
}

unsafe extern "system" fn procedure(
    hwnd: windows::Win32::Foundation::HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _subclass: usize,
    _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::{
        Foundation::{LRESULT, RECT},
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::DefSubclassProc,
            WindowsAndMessaging::{
                GWL_STYLE, GetWindowLongW, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT,
                HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, WM_NCCALCSIZE,
                WM_NCHITTEST, WS_SIZEBOX,
            },
        },
    };

    if message == WM_NCCALCSIZE && wparam.0 != 0 && full_client(lparam) {
        return LRESULT(0);
    }
    if message != WM_NCHITTEST {
        // SAFETY: forwards the message unchanged to the next procedure.
        return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    }
    // Screen coordinates, signed on monitors left of or above the primary.
    let x = i32::from(lparam.0 as u16 as i16);
    let y = i32::from((lparam.0 >> 16) as u16 as i16);
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is the window this procedure was installed on.
    let (resizable, maximized, dpi) = unsafe {
        (
            GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_SIZEBOX.0 != 0,
            IsZoomed(hwnd).as_bool(),
            GetDpiForWindow(hwnd),
        )
    };
    // SAFETY: as above, with a valid rectangle to fill.
    if !resizable || maximized || unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return LRESULT(HTCLIENT as isize);
    }
    let edge = (EDGE * dpi.max(96) as f32 / 96.0).round() as i32;
    let corner = 2 * edge;
    let north = y < rect.top + edge;
    let south = y >= rect.bottom - edge;
    let west = x < rect.left + edge;
    let east = x >= rect.right - edge;
    let near_north = y < rect.top + corner;
    let near_south = y >= rect.bottom - corner;
    let near_west = x < rect.left + corner;
    let near_east = x >= rect.right - corner;
    let code = if (north && near_west) || (west && near_north) {
        HTTOPLEFT
    } else if (north && near_east) || (east && near_north) {
        HTTOPRIGHT
    } else if (south && near_west) || (west && near_south) {
        HTBOTTOMLEFT
    } else if (south && near_east) || (east && near_south) {
        HTBOTTOMRIGHT
    } else if north {
        HTTOP
    } else if south {
        HTBOTTOM
    } else if west {
        HTLEFT
    } else if east {
        HTRIGHT
    } else {
        HTCLIENT
    };
    LRESULT(code as isize)
}

/// Whether the window is about to cover a whole monitor, as in fullscreen,
/// and its client area should be all of it. Left to winit, a window without
/// a frame has its client area 1 pixel down, which uncovered the screen's
/// top row and cut off the picture's last; and one that was maximized keeps
/// room for a frame, which Windows paints along the bottom of the screen.
fn full_client(lparam: windows::Win32::Foundation::LPARAM) -> bool {
    use windows::Win32::{
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect},
        UI::WindowsAndMessaging::NCCALCSIZE_PARAMS,
    };
    // SAFETY: with a nonzero `wparam`, `lparam` points at the parameters
    // Windows passes for this message, valid while it is handled.
    let proposed = unsafe { (*(lparam.0 as *const NCCALCSIZE_PARAMS)).rgrc[0] };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the monitor information is a local of the size it declares.
    unsafe {
        let monitor = MonitorFromRect(&proposed, MONITOR_DEFAULTTONULL);
        GetMonitorInfoW(monitor, &mut info).as_bool() && info.rcMonitor == proposed
    }
}
