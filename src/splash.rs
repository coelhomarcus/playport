//! What the window shows before the GPU is ready. Starting the renderer
//! takes most of a second, during which the window thread answers no
//! messages, so Windows would show a white window with no icon in the
//! taskbar. Instead the window gets the theme's icons on its class, which
//! the shell reads without asking the window, and is painted with the
//! theme's background and logo through GDI before it first appears, with a
//! bar under the logo that fills as each stage of the start finishes.

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
                CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
                DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, FillRect, GdiFlush, GetDC,
                HALFTONE, HDC, OUT_DEFAULT_PRECIS, ReleaseDC, SRCCOPY, SelectObject, SetBkMode,
                SetStretchBltMode, SetTextColor, StretchDIBits, TRANSPARENT,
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

use crate::{i18n::Language, theme::Theme};

/// The logo's width in points.
const LOGO: f32 = 112.0;
/// The progress bar's width in points.
const BAR: f32 = 160.0;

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

/// What the window shows while the renderer starts: the logo, a progress
/// bar and a label saying it is loading.
pub struct Splash {
    hwnd: Option<HWND>,
    theme: Theme,
    scale: f32,
}

/// Where the splash's parts go, in the window's pixels.
struct Layout {
    logo: RECT,
    bar: RECT,
    label: RECT,
}

impl Splash {
    /// Shows a window created hidden, already painted with the theme's
    /// background, logo and an empty progress bar. The window stays cloaked
    /// while it is painted, so it never appears blank.
    pub fn show(window: &Window, theme: Theme, lang: Language) -> Self {
        let scale = window.scale_factor() as f32;
        let Some(hwnd) = hwnd(window) else {
            window.set_visible(true);
            return Self {
                hwnd: None,
                theme,
                scale,
            };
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
        paint(hwnd, theme, scale, lang.text("Loading…", "Carregando…"));
        if cloaked {
            let _ = cloak(false);
        }
        Self {
            hwnd: Some(hwnd),
            theme,
            scale,
        }
    }

    /// Fills the bar to `fraction`, from 0 to 1. The window thread is busy
    /// meanwhile, so this paints straight onto the window.
    pub fn progress(&self, fraction: f32) {
        let Some(hwnd) = self.hwnd else {
            return;
        };
        let palette = self.theme.palette();
        // SAFETY: as in `paint`: this thread's live window, its device
        // context released before returning.
        unsafe {
            let mut client = RECT::default();
            if GetClientRect(hwnd, &mut client).is_err() {
                return;
            }
            let dc = GetDC(Some(hwnd));
            if dc.is_invalid() {
                return;
            }
            let bar = layout(&client, self.scale).bar;
            let filled =
                bar.left + ((bar.right - bar.left) as f32 * fraction.clamp(0.0, 1.0)) as i32;
            let stops: &[egui::Color32] = if palette.accent_fill.is_empty() {
                std::slice::from_ref(&palette.accent)
            } else {
                palette.accent_fill
            };
            // The fill shows the theme's gradient across the whole bar.
            let mut x = bar.left;
            while x < filled {
                let t = (x - bar.left) as f32 / (bar.right - bar.left).max(1) as f32;
                let slice = RECT {
                    left: x,
                    right: (x + 2).min(filled),
                    ..bar
                };
                fill(dc, &slice, crate::theme::sample(stops, t));
                x += 2;
            }
            let _ = GdiFlush();
            ReleaseDC(Some(hwnd), dc);
        }
    }
}

fn layout(client: &RECT, scale: f32) -> Layout {
    let px = |value: f32| (value * scale).round() as i32;
    let center_x = (client.left + client.right) / 2;
    let center_y = (client.top + client.bottom) / 2;
    let side = px(LOGO);
    // The logo sits a little above the middle, so the group is centered.
    let logo_top = center_y - side / 2 - px(24.0);
    let logo = RECT {
        left: center_x - side / 2,
        top: logo_top,
        right: center_x - side / 2 + side,
        bottom: logo_top + side,
    };
    let bar_width = px(BAR);
    let bar_top = logo.bottom + px(32.0);
    let bar = RECT {
        left: center_x - bar_width / 2,
        top: bar_top,
        right: center_x - bar_width / 2 + bar_width,
        bottom: bar_top + px(4.0).max(2),
    };
    let label = RECT {
        left: client.left,
        top: bar.bottom + px(10.0),
        right: client.right,
        bottom: bar.bottom + px(34.0),
    };
    Layout { logo, bar, label }
}

fn colorref(color: egui::Color32) -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF(
        u32::from(color.r()) | u32::from(color.g()) << 8 | u32::from(color.b()) << 16,
    )
}

/// Fills `rect` with a solid color.
///
/// # Safety
/// `dc` must be a live device context of this thread.
unsafe fn fill(dc: HDC, rect: &RECT, color: egui::Color32) {
    // SAFETY: the brush is made, used and deleted here.
    unsafe {
        let brush = CreateSolidBrush(colorref(color));
        FillRect(dc, rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn paint(hwnd: HWND, theme: Theme, scale: f32, label: &str) {
    let palette = theme.palette();
    let background = palette.bg;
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
        let layout = layout(&client, scale);
        fill(dc, &client, background);
        fill(dc, &layout.bar, palette.button);
        // The label in the system's UI font: the app's own font is not
        // loaded yet.
        let font = CreateFontW(
            -((13.0 * scale).round() as i32),
            0,
            0,
            0,
            500,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            windows::core::w!("Segoe UI"),
        );
        let previous = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, colorref(palette.label));
        let mut text: Vec<u16> = label.encode_utf16().collect();
        let mut label_rect = layout.label;
        DrawTextW(
            dc,
            &mut text,
            &mut label_rect,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
        SelectObject(dc, previous);
        let _ = DeleteObject(font.into());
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
            let side = layout.logo.right - layout.logo.left;
            let left = layout.logo.left;
            let top = layout.logo.top;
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
