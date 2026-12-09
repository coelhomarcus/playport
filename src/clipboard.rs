//! Puts a picture on the Windows clipboard, for pasting into a chat or an
//! image editor.

use std::path::Path;

use anyhow::{Context, Result};
use windows::Win32::{
    Foundation::{GlobalFree, HANDLE, HGLOBAL},
    Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        Ole::CF_DIB,
    },
};

/// A device-independent bitmap of the picture: a 32-bit header-led copy,
/// bottom row first, as `CF_DIB` holds it.
fn dib(width: usize, height: usize, rgba: &[[u8; 4]]) -> Vec<u8> {
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: height as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: (width * height * 4) as u32,
        ..Default::default()
    };
    let mut data = Vec::with_capacity(header.biSize as usize + width * height * 4);
    // SAFETY: the header is plain data of its own size.
    data.extend_from_slice(unsafe {
        std::slice::from_raw_parts(
            (&raw const header).cast::<u8>(),
            std::mem::size_of::<BITMAPINFOHEADER>(),
        )
    });
    for row in rgba.chunks_exact(width.max(1)).rev() {
        for [r, g, b, _] in row {
            data.extend_from_slice(&[*b, *g, *r, 0]);
        }
    }
    data
}

/// Copies a picture of `width` × `height` pixels, top row first.
pub fn copy_picture(width: usize, height: usize, rgba: &[[u8; 4]]) -> Result<()> {
    let data = dib(width, height, rgba);
    // SAFETY: the memory is allocated, filled while locked and handed to
    // the clipboard, which owns it once SetClipboardData succeeds; it is
    // freed here otherwise. The clipboard is closed on every path.
    unsafe {
        let memory =
            GlobalAlloc(GMEM_MOVEABLE, data.len()).context("allocate the clipboard data")?;
        let target = GlobalLock(memory);
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            anyhow::bail!("lock the clipboard data");
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), target.cast::<u8>(), data.len());
        let _ = GlobalUnlock(memory);
        if let Err(error) = OpenClipboard(None) {
            let _ = GlobalFree(Some(memory));
            return Err(error).context("open the clipboard");
        }
        let result = EmptyClipboard()
            .and_then(|()| SetClipboardData(u32::from(CF_DIB.0), Some(HANDLE(memory.0))));
        let _ = CloseClipboard();
        if let Err(error) = result {
            let _ = GlobalFree(Some(HGLOBAL(memory.0)));
            return Err(error).context("put the picture on the clipboard");
        }
    }
    Ok(())
}

/// Copies a PNG file's picture.
pub fn copy_png(path: &Path) -> Result<()> {
    let picture = crate::gallery::media::read_png(path)?;
    let rgba: Vec<[u8; 4]> = picture
        .pixels
        .iter()
        .map(|pixel| pixel.to_array())
        .collect();
    copy_picture(picture.width, picture.height, &rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmaps_are_bottom_up_and_blue_first() {
        let data = dib(
            2,
            2,
            &[
                [1, 2, 3, 255],
                [4, 5, 6, 255],
                [7, 8, 9, 255],
                [10, 11, 12, 255],
            ],
        );
        let header = std::mem::size_of::<BITMAPINFOHEADER>();
        assert_eq!(header, 40);
        assert_eq!(&data[4..8], &2i32.to_le_bytes());
        assert_eq!(
            &data[header..],
            &[9, 8, 7, 0, 12, 11, 10, 0, 3, 2, 1, 0, 6, 5, 4, 0]
        );
    }

    #[test]
    #[ignore = "replaces what the clipboard holds"]
    fn a_picture_reaches_the_clipboard() -> Result<()> {
        use windows::Win32::System::DataExchange::{GetClipboardData, IsClipboardFormatAvailable};
        copy_picture(3, 2, &[[255, 0, 0, 255]; 6])?;
        // SAFETY: read only while the clipboard is open.
        unsafe {
            IsClipboardFormatAvailable(u32::from(CF_DIB.0))?;
            OpenClipboard(None)?;
            let data = GetClipboardData(u32::from(CF_DIB.0));
            let _ = CloseClipboard();
            data?;
        }
        Ok(())
    }
}
