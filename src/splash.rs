//! What the window shows before the GPU is ready. Starting the renderer
//! takes most of a second, during which the window thread answers no
//! messages, so Windows would show a white window with no icon in the
//! taskbar. Instead the window gets the theme's icons on its class, which
//! the shell reads without asking the window, and is painted with the
//! theme's background and logo through GDI before it first appears.

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateSolidBrush, DIB_RGB_COLORS,
                DeleteObject, FillRect, GdiFlush, GetDC, HALFTONE, ReleaseDC, SRCCOPY,
                SetStretchBltMode, StretchDIBits,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            GCLP_HICON, GCLP_HICONSM, GetClientRect, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED,
            LoadImageW, SetClassLongPtrW,
        },
    },
    core::PCWSTR,
};
use winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};

use crate::theme::Theme;

/// The logo's width in points.
const LOGO: f32 = 112.0;

pub(crate) fn hwnd(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// Gives the window the theme's icons: the small one in its title and the
/// large one in the taskbar, also on the window class, where the taskbar
/// finds them while the window is busy.
pub fn set_icons(window: &Window, theme: Theme) {
    use winit::platform::windows::{IconExtWindows, WindowExtWindows};
    let resource = theme.icon_resource();
    let icon = || winit::window::Icon::from_resource(resource, None).ok();
    window.set_window_icon(icon());
    window.set_taskbar_icon(icon());
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    // SAFETY: the icons are shared resources of this executable, which the
    // system frees, and `hwnd` is this thread's live window.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let name = PCWSTR(usize::from(resource) as *const u16);
        for (index, size) in [(GCLP_HICON, 0), (GCLP_HICONSM, 16)] {
            if let Ok(icon) = LoadImageW(
                Some(module.into()),
                name,
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTSIZE | LR_SHARED,
            ) {
                SetClassLongPtrW(hwnd, index, icon.0 as isize);
            }
        }
    }
}

/// Shows a window created hidden, already painted with the theme's
/// background and logo. The window stays cloaked while it is painted, so
/// it never appears blank.
pub fn show(window: &Window, theme: Theme) {
    let Some(hwnd) = hwnd(window) else {
        window.set_visible(true);
        return;
    };
    let cloak = |on: bool| {
        let value = i32::from(on);
        // SAFETY: the attribute is a BOOL read from a live local.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                (&raw const value).cast(),
                size_of::<i32>() as u32,
            )
        }
    };
    let cloaked = cloak(true).is_ok();
    window.set_visible(true);
    paint(hwnd, theme, window.scale_factor() as f32);
    if cloaked {
        let _ = cloak(false);
    }
}

fn paint(hwnd: HWND, theme: Theme, scale: f32) {
    let background = theme.palette().bg;
    // SAFETY: the device context belongs to this thread's live window and
    // is released before returning; the brush is deleted after use, and the
    // pixels outlive the call that reads them.
    unsafe {
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err() {
            return;
        }
        let dc = GetDC(Some(hwnd));
        if dc.is_invalid() {
            return;
        }
        let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(
            u32::from(background.r())
                | u32::from(background.g()) << 8
                | u32::from(background.b()) << 16,
        ));
        FillRect(dc, &client, brush);
        let _ = DeleteObject(brush.into());
        if let Some(logo) = crate::ui::logo_image(theme) {
            let [width, height] = logo.resolution();
            // The logo over the background, as blue, green, red rows.
            let pixels: Vec<u8> = logo
                .pixels()
                .iter()
                .flat_map(|pixel| {
                    let keep = 255 - u32::from(pixel.a());
                    let over = |front: u8, back: u8| {
                        (u32::from(front) + (u32::from(back) * keep + 127) / 255).min(255) as u8
                    };
                    [
                        over(pixel.b(), background.b()),
                        over(pixel.g(), background.g()),
                        over(pixel.r(), background.r()),
                        255,
                    ]
                })
                .collect();
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    // Negative: rows run from the top.
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let side = (LOGO * scale).round() as i32;
            let left = (client.right - side) / 2;
            let top = (client.bottom - side) / 2;
            SetStretchBltMode(dc, HALFTONE);
            StretchDIBits(
                dc,
                left,
                top,
                side,
                side,
                0,
                0,
                width as i32,
                height as i32,
                Some(pixels.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
        let _ = GdiFlush();
        ReleaseDC(Some(hwnd), dc);
    }
}
