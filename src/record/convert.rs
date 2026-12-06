//! Captured pixels to the NV12 the encoders take: 8-bit 4:2:0, the luma
//! plane followed by interleaved chroma, both at the picture's width. Runs
//! on the encoder thread, never in the capture callback.

use anyhow::{Result, ensure};

use crate::video::{Mode, Packing, Range};

/// The encoded size: H.264 4:2:0 needs even dimensions, so an odd last
/// column or row is dropped.
pub fn size(mode: &Mode) -> (u32, u32) {
    (mode.width & !1, mode.height & !1)
}

/// The H.264 color description of the recording: primaries, transfer and
/// matrix codes, and whether it is full range.
pub fn color(mode: &Mode) -> ((u16, u16, u16), bool) {
    use crate::video::Matrix;
    let bt601 = match mode.color.matrix {
        Matrix::Bt601 => true,
        Matrix::Bt709 => false,
        _ => mode.packing == Packing::Mjpeg || mode.height < 720,
    };
    let codes = if bt601 { (6, 6, 6) } else { (1, 1, 1) };
    let full = mode.packing != Packing::Mjpeg && mode.color.range == Range::Full;
    (codes, full)
}

/// Converts one captured frame. `data` holds the planes back to back at
/// their tight row sizes, or the JPEG for MJPEG.
pub fn to_nv12(mode: &Mode, data: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let (width, height) = size(mode);
    let (w, h) = (width as usize, height as usize);
    out.resize(w * h * 3 / 2, 0);
    let (luma, chroma) = out.split_at_mut(w * h);
    if mode.packing == Packing::Mjpeg {
        return jpeg(mode, data, luma, chroma);
    }
    let [(row0, rows0), (row1, rows1)] = mode.plane_sizes();
    ensure!(
        data.len() >= row0 * rows0 + row1 * rows1,
        "recording frame is too short"
    );
    let (first, second) = data.split_at(row0 * rows0);
    match mode.packing {
        Packing::Nv12 => {
            for (target, source) in luma.chunks_exact_mut(w).zip(first.chunks_exact(row0)) {
                target.copy_from_slice(&source[..w]);
            }
            for (target, source) in chroma.chunks_exact_mut(w).zip(second.chunks_exact(row1)) {
                target.copy_from_slice(&source[..w]);
            }
        }
        Packing::P010 => {
            let narrow = |word: &[u8; 2]| {
                let value = u16::from_le_bytes(*word) >> 6;
                ((value + 2) >> 2).min(255) as u8
            };
            for (target, source) in luma.chunks_exact_mut(w).zip(first.chunks_exact(row0)) {
                for (pixel, word) in target.iter_mut().zip(source.as_chunks::<2>().0) {
                    *pixel = narrow(word);
                }
            }
            for (target, source) in chroma.chunks_exact_mut(w).zip(second.chunks_exact(row1)) {
                for (pixel, word) in target.iter_mut().zip(source.as_chunks::<2>().0) {
                    *pixel = narrow(word);
                }
            }
        }
        Packing::Yuy2 | Packing::Uyvy => {
            let (y, u, v) = if mode.packing == Packing::Yuy2 {
                (0, 1, 3)
            } else {
                (1, 0, 2)
            };
            for (target, source) in luma.chunks_exact_mut(w).zip(first.chunks_exact(row0)) {
                for (pair, quad) in target
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(source.as_chunks::<4>().0)
                {
                    *pair = [quad[y], quad[y + 2]];
                }
            }
            // 4:2:2 to 4:2:0: each chroma row is the mean of two lines.
            for (target, lines) in chroma.chunks_exact_mut(w).zip(first.chunks_exact(row0 * 2)) {
                let (top, bottom) = lines.split_at(row0);
                for ((pair, upper), lower) in target
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(top.as_chunks::<4>().0)
                    .zip(bottom.as_chunks::<4>().0)
                {
                    let mean = |a: u8, b: u8| (u16::from(a) + u16::from(b)).div_ceil(2) as u8;
                    *pair = [mean(upper[u], lower[u]), mean(upper[v], lower[v])];
                }
            }
        }
        Packing::Mjpeg => unreachable!(),
    }
    Ok(())
}

/// Decodes a JPEG to full-range RGB and converts it to limited-range
/// BT.601 Y′CbCr, the JPEG's own matrix, with the usual 8-bit integer
/// coefficients.
fn jpeg(mode: &Mode, data: &[u8], luma: &mut [u8], chroma: &mut [u8]) -> Result<()> {
    thread_local! {
        static RGBA: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    RGBA.with_borrow_mut(|rgba| {
        rgba.resize(mode.width as usize * mode.height as usize * 4, 0);
        crate::video::decode_jpeg(mode, data, rgba)?;
        let (width, height) = size(mode);
        let (w, h) = (width as usize, height as usize);
        let stride = mode.width as usize * 4;
        let rgb = |offset: usize| [rgba[offset], rgba[offset + 1], rgba[offset + 2]].map(i32::from);
        for row in (0..h).step_by(2) {
            for column in (0..w).step_by(2) {
                let mut sum = [0; 3];
                for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                    let [r, g, b] = rgb((row + dy) * stride + (column + dx) * 4);
                    luma[(row + dy) * w + column + dx] =
                        (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
                    sum = [sum[0] + r, sum[1] + g, sum[2] + b];
                }
                let [r, g, b] = sum;
                let at = row / 2 * w + column;
                chroma[at] = (((-38 * r - 74 * g + 112 * b + 512) >> 10) + 128) as u8;
                chroma[at + 1] = (((112 * r - 94 * g - 18 * b + 512) >> 10) + 128) as u8;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::{Color, Rate};

    fn mode(packing: Packing, width: u32, height: u32) -> Mode {
        Mode {
            width,
            height,
            packing,
            rate: Rate::new(60, 1).unwrap(),
            color: Color::default(),
            pixel_aspect: None,
        }
    }

    #[test]
    fn packed_422_averages_chroma_lines() -> Result<()> {
        let mode = mode(Packing::Yuy2, 2, 2);
        let data = [10, 100, 20, 200, 30, 110, 40, 210];
        let mut out = Vec::new();
        to_nv12(&mode, &data, &mut out)?;
        assert_eq!(out, [10, 20, 30, 40, 105, 205]);
        let mode = Mode {
            packing: Packing::Uyvy,
            ..mode
        };
        let data = [100, 10, 200, 20, 110, 30, 210, 40];
        to_nv12(&mode, &data, &mut out)?;
        assert_eq!(out, [10, 20, 30, 40, 105, 205]);
        Ok(())
    }

    #[test]
    fn p010_rounds_to_eight_bits() -> Result<()> {
        let mode = mode(Packing::P010, 2, 2);
        let word = |code: u16| (code << 6).to_le_bytes();
        let mut data = Vec::new();
        for code in [64, 940, 1023, 0, 512, 514] {
            data.extend_from_slice(&word(code));
        }
        let mut out = Vec::new();
        to_nv12(&mode, &data, &mut out)?;
        assert_eq!(out, [16, 235, 255, 0, 128, 129]);
        Ok(())
    }

    #[test]
    fn odd_sizes_drop_the_last_column_and_row() -> Result<()> {
        let mode = mode(Packing::Nv12, 4, 4);
        assert_eq!(
            size(&Mode {
                width: 5,
                height: 3,
                ..mode.clone()
            }),
            (4, 2)
        );
        let data: Vec<u8> = (0..24).collect();
        let mut out = Vec::new();
        to_nv12(&mode, &data, &mut out)?;
        assert_eq!(out, data);
        Ok(())
    }

    #[test]
    fn jpeg_bars_become_limited_range_bt601() -> Result<()> {
        let mut mode = mode(Packing::Mjpeg, 1280, 720);
        mode.color.range = Range::Full;
        let mut out = Vec::new();
        to_nv12(&mode, crate::capture::JPEG_PATTERN, &mut out)?;
        // The first bar is white and the last black.
        let row = 250 * 1280;
        assert!(out[row + 80].abs_diff(235) <= 3);
        assert!(out[row + 7 * 160 + 80].abs_diff(16) <= 3);
        let chroma = 1280 * 720 + 125 * 1280 + 80;
        assert!(out[chroma].abs_diff(128) <= 3 && out[chroma + 1].abs_diff(128) <= 3);
        assert_eq!(color(&mode), ((6, 6, 6), false));
        Ok(())
    }
}
