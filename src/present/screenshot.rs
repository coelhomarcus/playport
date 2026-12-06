//! Screenshots: the picture is drawn again without the overlay into its own
//! texture, read back, and saved as a PNG on a worker thread.

use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};

use anyhow::{Context, Result, bail};
use wgpu::*;
use winit::event_loop::EventLoopProxy;

use crate::Event;

/// A screenshot waiting for its pixels to come back from the GPU.
pub struct PendingShot {
    buffer: Buffer,
    width: u32,
    height: u32,
    stride: u32,
    bgra: bool,
    mapped: mpsc::Receiver<Result<(), BufferAsyncError>>,
}

/// Whether screenshots can read a target of this format.
pub fn readable(format: TextureFormat) -> bool {
    matches!(
        format,
        TextureFormat::Bgra8Unorm
            | TextureFormat::Bgra8UnormSrgb
            | TextureFormat::Rgba8Unorm
            | TextureFormat::Rgba8UnormSrgb
    )
}

/// A texture to draw the screenshot into, with a copy-out size.
pub fn target(device: &Device, format: TextureFormat, width: u32, height: u32) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some("screenshot"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

impl PendingShot {
    /// Copies `texture` out after the commands already in `encoder`, submits
    /// them and starts mapping the result.
    pub fn submit(
        device: &Device,
        queue: &Queue,
        mut encoder: CommandEncoder,
        texture: &Texture,
    ) -> Self {
        let width = texture.width();
        let height = texture.height();
        let stride = (width * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("screenshot readback"),
            size: u64::from(stride) * u64::from(height),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        queue.submit([encoder.finish()]);
        let (send, mapped) = mpsc::sync_channel(1);
        buffer.map_async(MapMode::Read, .., move |result| {
            let _ = send.try_send(result);
        });
        Self {
            buffer,
            width,
            height,
            stride,
            bgra: matches!(
                texture.format(),
                TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb
            ),
            mapped,
        }
    }

    /// Once the pixels are back, hands them to a thread that saves the file
    /// and reports through `proxy`. Returns the shot while it is still on
    /// the GPU.
    pub fn finish(self, proxy: &EventLoopProxy<Event>) -> Option<Self> {
        let result = match self.mapped.try_recv() {
            Ok(result) => result.context("read the screenshot back"),
            Err(mpsc::TryRecvError::Empty) => return Some(self),
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("screenshot was lost")),
        };
        let pixels = result.and_then(|()| {
            let bytes = self.buffer.get_mapped_range(..)?;
            Ok(rgb(&bytes, self.width, self.height, self.stride, self.bgra))
        });
        self.buffer.unmap();
        let proxy = proxy.clone();
        let (width, height) = (self.width, self.height);
        std::thread::Builder::new()
            .name("PlayPort screenshot".into())
            .spawn(move || {
                let saved = pixels
                    .and_then(|pixels| save(&pixels, width, height))
                    .map_err(|error| format!("{error:#}"));
                let _ = proxy.send_event(Event::ScreenshotSaved(saved));
            })
            .ok();
        None
    }
}

/// Packed RGB rows from padded BGRA or RGBA rows.
fn rgb(bytes: &[u8], width: u32, height: u32, stride: u32, bgra: bool) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for row in bytes.chunks(stride as usize).take(height as usize) {
        for pixel in row[..width as usize * 4].as_chunks::<4>().0 {
            if bgra {
                pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            } else {
                pixels.extend_from_slice(&pixel[..3]);
            }
        }
    }
    pixels
}

fn save(pixels: &[u8], width: u32, height: u32) -> Result<PathBuf> {
    let folder = folder().context("find the Pictures folder")?;
    std::fs::create_dir_all(&folder).with_context(|| format!("create {}", folder.display()))?;
    let path = free_name(&folder, &file_stem());
    let file =
        std::fs::File::create(&path).with_context(|| format!("create {}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(path)
}

/// PlayPort inside the user's Pictures folder, wherever Windows keeps it: the
/// folder can be moved or synced by OneDrive away from %USERPROFILE%\Pictures.
fn folder() -> Result<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };

    // SAFETY: the returned string is allocated by the shell, read once and
    // freed with CoTaskMemFree.
    let pictures = unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        path?
    };
    Ok(Path::new(&pictures).join("PlayPort"))
}

fn file_stem() -> String {
    match crate::clock::now() {
        Some(now) => format!(
            "PlayPort {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
            now.year, now.month, now.day, now.hour, now.minute, now.second
        ),
        None => {
            let seconds = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs());
            format!("PlayPort {seconds}")
        }
    }
}

/// `stem.png`, or `stem (2).png` and so on when it is taken.
fn free_name(folder: &Path, stem: &str) -> PathBuf {
    let mut path = folder.join(format!("{stem}.png"));
    let mut index = 2;
    while path.exists() {
        path = folder.join(format!("{stem} ({index}).png"));
        index += 1;
    }
    path
}

/// The screenshot size for the picture without the simulation: the visible
/// source lines, at the displayed shape.
pub fn plain_size(lines: u32, shape: [f32; 2]) -> Result<(u32, u32)> {
    if lines == 0 || shape[1] <= 0.0 {
        bail!("there is no picture to save");
    }
    let width = (lines as f32 * shape[0] / shape[1]).round().max(1.0) as u32;
    Ok((width, lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_lose_padding_and_alpha() {
        let bytes = [
            1, 2, 3, 255, 4, 5, 6, 255, 0, 0, 0, 0, //
            7, 8, 9, 255, 10, 11, 12, 255, 0, 0, 0, 0,
        ];
        assert_eq!(
            rgb(&bytes, 2, 2, 12, true),
            [3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10]
        );
        assert_eq!(
            rgb(&bytes, 2, 2, 12, false),
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
        );
    }

    #[test]
    fn names_never_overwrite() {
        let folder = tempfile::tempdir().unwrap();
        let first = free_name(folder.path(), "shot");
        assert_eq!(first.file_name().unwrap(), "shot.png");
        std::fs::write(&first, b"").unwrap();
        assert_eq!(
            free_name(folder.path(), "shot").file_name().unwrap(),
            "shot (2).png"
        );
    }

    #[test]
    fn plain_size_keeps_lines_and_shape() {
        assert_eq!(plain_size(480, [4.0, 3.0]).unwrap(), (640, 480));
        assert_eq!(plain_size(224, [256.0, 224.0]).unwrap(), (256, 224));
    }
}
