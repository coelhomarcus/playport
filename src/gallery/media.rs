//! Reads the gallery's files: PNG screenshots with the `png` crate, and the
//! MP4 recordings and replays through Media Foundation's source reader,
//! which decodes H.264 on the GPU when it can and AAC to float samples.

use std::{collections::VecDeque, path::Path, ptr, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use egui::{Color32, ColorImage};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
            },
            Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
        },
        Media::MediaFoundation::*,
        System::{Com::StructuredStorage::PROPVARIANT, Variant::VT_I8},
    },
    core::{GUID, HSTRING, Interface},
};

pub const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
pub const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

/// The largest side a texture may have; bigger pictures are scaled down.
const MAX_SIDE: usize = 8192;
/// Decoded pictures held back before their pixels are read.
const VIDEO_AHEAD: usize = 2;

/// Seconds as Media Foundation's 100 ns units.
pub fn ticks(seconds: f64) -> i64 {
    (seconds * 10_000_000.0).round() as i64
}

pub fn seconds(ticks: i64) -> f64 {
    ticks as f64 / 10_000_000.0
}

/// A decoded picture, top row first.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<Color32>,
}

impl Picture {
    pub fn into_image(self) -> ColorImage {
        ColorImage::new([self.width, self.height], self.pixels)
    }

    /// The picture scaled down to fit `width` × `height`, averaging the
    /// pixels each new one covers. Never scales up.
    pub fn fit(&self, width: usize, height: usize) -> Self {
        let scale = (width as f64 / self.width as f64)
            .min(height as f64 / self.height as f64)
            .min(1.0);
        let out_w = ((self.width as f64 * scale).round() as usize).max(1);
        let out_h = ((self.height as f64 * scale).round() as usize).max(1);
        if out_w == self.width && out_h == self.height {
            return Self {
                width: out_w,
                height: out_h,
                pixels: self.pixels.clone(),
            };
        }
        let mut pixels = Vec::with_capacity(out_w * out_h);
        for y in 0..out_h {
            let y0 = y * self.height / out_h;
            let y1 = ((y + 1) * self.height / out_h).max(y0 + 1);
            for x in 0..out_w {
                let x0 = x * self.width / out_w;
                let x1 = ((x + 1) * self.width / out_w).max(x0 + 1);
                let mut sum = [0u32; 3];
                for row in y0..y1 {
                    for pixel in &self.pixels[row * self.width + x0..row * self.width + x1] {
                        sum[0] += u32::from(pixel.r());
                        sum[1] += u32::from(pixel.g());
                        sum[2] += u32::from(pixel.b());
                    }
                }
                let count = ((y1 - y0) * (x1 - x0)) as u32;
                pixels.push(Color32::from_rgb(
                    (sum[0] / count) as u8,
                    (sum[1] / count) as u8,
                    (sum[2] / count) as u8,
                ));
            }
        }
        Self {
            width: out_w,
            height: out_h,
            pixels,
        }
    }

    /// The picture, scaled down if a side is longer than a texture allows.
    pub fn for_texture(self) -> Self {
        if self.width <= MAX_SIDE && self.height <= MAX_SIDE {
            self
        } else {
            self.fit(MAX_SIDE, MAX_SIDE)
        }
    }
}

/// Decodes a PNG of any color type to opaque pixels.
pub fn read_png(path: &Path) -> Result<Picture> {
    let file = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().context("read the PNG header")?;
    let mut buffer = vec![
        0;
        reader
            .output_buffer_size()
            .context("the PNG is too large")?
    ];
    let info = reader.next_frame(&mut buffer).context("decode the PNG")?;
    let (width, height) = (info.width as usize, info.height as usize);
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => bail!("unexpected indexed PNG after expansion"),
    };
    let mut pixels = Vec::with_capacity(width * height);
    for row in 0..height {
        let line = &buffer[row * info.line_size..][..width * channels];
        for pixel in line.chunks_exact(channels) {
            pixels.push(match channels {
                1 | 2 => Color32::from_gray(pixel[0]),
                _ => Color32::from_rgb(pixel[0], pixel[1], pixel[2]),
            });
        }
    }
    Ok(Picture {
        width,
        height,
        pixels,
    })
}

/// A Direct3D 11 device for Media Foundation's hardware decoders.
fn device_manager() -> Result<(IMFDXGIDeviceManager, ID3D11Device)> {
    // SAFETY: plain Direct3D and Media Foundation calls with live out
    // pointers.
    unsafe {
        let mut device = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let device = device.context("Direct3D 11 returned no device")?;
        // The decoder and the reader use the device from several threads.
        let _ = device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.context("Media Foundation returned no device manager")?;
        manager.ResetDevice(&device, token)?;
        Ok((manager, device))
    }
}

/// An open MP4 file.
pub struct Reader {
    reader: IMFSourceReader,
    /// The picture's visible size.
    pub width: usize,
    pub height: usize,
    pub duration: Duration,
    /// The sample rate of the decoded sound, in stereo float, if the file
    /// has sound.
    pub audio_rate: Option<u32>,
    /// Decoded pictures whose pixels are not read yet, oldest first, with
    /// the staging texture each was copied to on the GPU.
    ahead: VecDeque<(i64, IMFSample, Option<usize>)>,
    /// Pictures that end before this time, in 100 ns units, are dropped
    /// without reading their pixels: the player is behind.
    pub drop_before: i64,
    /// Where GPU pictures are copied for the CPU to read.
    staging: Option<Staging>,
    /// Whether the video stream reported its end.
    video_ended: bool,
    /// Kept alive while the reader decodes on its device.
    _manager: Option<IMFDXGIDeviceManager>,
}

/// One thing the reader decoded.
pub enum Sample {
    Video {
        time: i64,
        picture: Picture,
    },
    /// Interleaved stereo.
    Audio {
        time: i64,
        samples: Vec<f32>,
    },
    /// The stream has no more.
    End,
    /// Nothing this time, such as a gap; read again.
    Skip,
}

fn attributes(size: u32) -> Result<IMFAttributes> {
    let mut result = None;
    // SAFETY: a plain Media Foundation call with a live out pointer.
    unsafe { MFCreateAttributes(&mut result, size)? };
    result.context("Media Foundation returned no attribute store")
}

fn frame_size(kind: &IMFMediaType) -> Result<(usize, usize)> {
    // SAFETY: a plain attribute read.
    let packed = unsafe { kind.GetUINT64(&MF_MT_FRAME_SIZE)? };
    Ok(((packed >> 32) as usize, (packed & 0xFFFF_FFFF) as usize))
}

/// The visible part of the coded picture, which an encoder pads to whole
/// macroblocks: 1080 of 1088 lines, say.
fn aperture(kind: &IMFMediaType) -> Option<(usize, usize)> {
    let mut area = MFVideoArea::default();
    // SAFETY: the blob is read into a value of its own size.
    unsafe {
        kind.GetBlob(
            &MF_MT_MINIMUM_DISPLAY_APERTURE,
            std::slice::from_raw_parts_mut(
                ptr::from_mut(&mut area).cast::<u8>(),
                size_of::<MFVideoArea>(),
            ),
            None,
        )
        .ok()?;
    }
    let (width, height) = (area.Area.cx as usize, area.Area.cy as usize);
    (width > 0 && height > 0).then_some((width, height))
}

impl Reader {
    /// Opens `path`, decoding on the GPU when `hardware` is set and it
    /// works, with sound when `audio` is set and the file has it. The
    /// sound comes at `audio_rate`, or the file's own rate.
    pub fn open(path: &Path, hardware: bool, audio: Option<u32>) -> Result<Self> {
        if hardware {
            match Self::open_with(path, device_manager().ok().unzip(), audio) {
                Ok(reader) => return Ok(reader),
                Err(error) => crate::diagnostics::event(
                    "gallery",
                    format_args!("Hardware decoding unavailable: {error:#}"),
                ),
            }
        }
        Self::open_with(path, (None, None), audio)
    }

    fn open_with(
        path: &Path,
        (manager, device): (Option<IMFDXGIDeviceManager>, Option<ID3D11Device>),
        audio: Option<u32>,
    ) -> Result<Self> {
        // SAFETY: plain Media Foundation calls on live interfaces.
        unsafe {
            let settings = attributes(4)?;
            if let Some(manager) = &manager {
                settings.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, manager)?;
                settings.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                settings.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            } else {
                settings.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            }
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &settings)
                .with_context(|| format!("open {}", path.display()))?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;

            let native = reader
                .GetNativeMediaType(VIDEO, 0)
                .context("the file has no video")?;
            let coded = frame_size(&native)?;
            let (width, height) = aperture(&native).unwrap_or(coded);
            // The decoder's own NV12 is turned into RGB here, on all the
            // processor's cores: much quicker than the video processor's
            // RGB, which is twice as much to copy off the GPU.
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            let nv12 = reader.SetCurrentMediaType(VIDEO, None, &kind).is_ok();
            if !nv12 {
                kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                if manager.is_some() {
                    // The GPU's video processor crops the padding away.
                    kind.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
                }
                reader
                    .SetCurrentMediaType(VIDEO, None, &kind)
                    .context("decode the video to RGB")?;
            }

            let mut audio_rate = None;
            if let Some(wanted) = audio
                && reader.GetNativeMediaType(AUDIO, 0).is_ok()
            {
                reader.SetStreamSelection(AUDIO, true)?;
                let set = |rate: Option<u32>| -> Result<u32> {
                    let kind = MFCreateMediaType()?;
                    kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                    kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
                    if let Some(rate) = rate {
                        kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
                        kind.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 8)?;
                        kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * 8)?;
                    }
                    reader.SetCurrentMediaType(AUDIO, None, &kind)?;
                    let current = reader.GetCurrentMediaType(AUDIO)?;
                    ensure!(
                        current.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? == 2,
                        "the sound is not stereo"
                    );
                    Ok(current.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?)
                };
                match set(Some(wanted)).or_else(|_| set(None)) {
                    Ok(rate) => audio_rate = Some(rate),
                    Err(error) => {
                        crate::diagnostics::event(
                            "gallery",
                            format_args!("Playing without sound: {error:#}"),
                        );
                        reader.SetStreamSelection(AUDIO, false)?;
                    }
                }
            }

            let duration = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .map(|value| value.Anonymous.Anonymous.Anonymous.uhVal)
                .unwrap_or(0);
            let staging = match device {
                Some(device) if nv12 => {
                    let matrix = Matrix::of(&reader.GetCurrentMediaType(VIDEO)?);
                    Staging::new(device, matrix).ok()
                }
                _ => None,
            };
            Ok(Self {
                reader,
                width,
                height,
                duration: Duration::from_nanos(duration.saturating_mul(100)),
                audio_rate,
                ahead: VecDeque::new(),
                drop_before: i64::MIN,
                staging,
                video_ended: false,
                _manager: manager,
            })
        }
    }

    /// Moves to `time` in 100 ns units. Decoding resumes at the key frame
    /// at or before it.
    pub fn seek(&mut self, time: i64) -> Result<()> {
        self.ahead.clear();
        self.video_ended = false;
        let mut position = PROPVARIANT::default();
        // SAFETY: the variant is set as a 64-bit integer, which needs no
        // clearing, and read by the call only.
        unsafe {
            let value = &mut *position.Anonymous.Anonymous;
            value.vt = VT_I8;
            value.Anonymous.hVal = time.max(0);
            self.reader.SetCurrentPosition(&GUID::zeroed(), &position)?;
        }
        Ok(())
    }

    /// Decodes the next sample of `stream`.
    pub fn read(&mut self, stream: u32) -> Result<Sample> {
        if stream != VIDEO {
            return self.read_now(stream);
        }
        // On the GPU, reading a picture's pixels waits for its decoding to
        // finish. Holding a few decoded pictures back lets the GPU work on
        // the next ones while the pixels of an older one are read.
        loop {
            if self.ahead.len() > VIDEO_AHEAD || (self.video_ended && !self.ahead.is_empty()) {
                let (time, sample, slot) = self.ahead.pop_front().expect("a picture is held");
                // SAFETY: a plain attribute read.
                let length = unsafe { sample.GetSampleDuration() }.unwrap_or(0);
                if time + length < self.drop_before {
                    return Ok(Sample::Skip);
                }
                let picture = match (slot, &self.staging) {
                    (Some(slot), Some(staging)) => {
                        staging.picture(slot, self.width, self.height)?
                    }
                    _ => self.picture(&sample)?,
                };
                return Ok(Sample::Video { time, picture });
            }
            if self.video_ended {
                return Ok(Sample::End);
            }
            match self.read_raw(VIDEO)? {
                (time, Some(sample), _) => {
                    let slot = self
                        .staging
                        .as_mut()
                        .and_then(|staging| staging.copy(&sample).ok());
                    self.ahead.push_back((time, sample, slot));
                }
                (_, None, true) => self.video_ended = true,
                (_, None, false) => return Ok(Sample::Skip),
            }
        }
    }

    fn read_now(&mut self, stream: u32) -> Result<Sample> {
        Ok(match self.read_raw(stream)? {
            (time, Some(sample), _) => Sample::Audio {
                time,
                samples: samples(&sample)?,
            },
            (_, None, true) => Sample::End,
            (_, None, false) => Sample::Skip,
        })
    }

    /// Reads the next sample of `stream` from the decoder, and whether the
    /// stream ended.
    fn read_raw(&mut self, stream: u32) -> Result<(i64, Option<IMFSample>, bool)> {
        let mut flags = 0;
        let mut time = 0;
        let mut sample = None;
        // SAFETY: plain Media Foundation calls with live out pointers.
        unsafe {
            self.reader.ReadSample(
                stream,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )?;
        }
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            bail!("the decoder stopped with an error");
        }
        let ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
        Ok((time, sample, ended))
    }

    /// Copies a decoded frame out, as opaque pixels cropped to the visible
    /// size.
    fn picture(&self, sample: &IMFSample) -> Result<Picture> {
        // SAFETY: the buffer stays locked while its rows are read, inside
        // the size and pitch it reports.
        unsafe {
            let current = self.reader.GetCurrentMediaType(VIDEO)?;
            let (coded_w, coded_h) = frame_size(&current)?;
            let width = self.width.min(coded_w);
            let height = self.height.min(coded_h);
            let nv12 = current.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12;
            let matrix = Matrix::of(&current);
            let buffer = sample.GetBufferByIndex(0)?;
            let mut pixels = Vec::new();
            let mut fill = |scan0: *const u8, pitch: isize, rows: usize| {
                pixels = if nv12 {
                    from_nv12(matrix, width, height, scan0, pitch as usize, rows)
                } else {
                    from_bgra(width, height, scan0, pitch)
                };
            };
            if let Ok(planar) = buffer.cast::<IMF2DBuffer>() {
                let mut scan0 = ptr::null_mut();
                let mut pitch = 0;
                planar.Lock2D(&mut scan0, &mut pitch)?;
                if nv12 && pitch <= 0 {
                    planar.Unlock2D()?;
                    bail!("the decoded frame is upside down");
                }
                fill(scan0, pitch as isize, coded_h);
                planar.Unlock2D()?;
            } else {
                let mut data = ptr::null_mut();
                let mut length = 0;
                buffer.Lock(&mut data, None, Some(&mut length))?;
                let bytes = if nv12 {
                    coded_w * coded_h * 3 / 2
                } else {
                    coded_w * coded_h * 4
                };
                if (length as usize) < bytes {
                    buffer.Unlock()?;
                    bail!("the decoded frame is too small");
                }
                if nv12 {
                    fill(data, coded_w as isize, coded_h);
                } else {
                    // RGB32 without a 2D buffer is stored bottom row first
                    // unless the type says otherwise.
                    let stride = current
                        .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                        .map_or(-(coded_w as isize * 4), |stride| stride as i32 as isize);
                    let scan0 = if stride < 0 {
                        data.offset((coded_h as isize - 1) * -stride)
                    } else {
                        data
                    };
                    fill(scan0, stride, coded_h);
                }
                buffer.Unlock()?;
            }
            Ok(Picture {
                width,
                height,
                pixels,
            })
        }
    }
}

/// Copies of the decoder's GPU pictures that the CPU can read. A picture
/// is copied as soon as it is decoded and read a few pictures later, by
/// when the GPU has long finished, so reading it never waits.
struct Staging {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    textures: Vec<ID3D11Texture2D>,
    next: usize,
    matrix: Matrix,
}

/// More than the pictures held back, so none is overwritten unread.
const STAGING: usize = VIDEO_AHEAD + 2;

impl Staging {
    fn new(device: ID3D11Device, matrix: Matrix) -> Result<Self> {
        // SAFETY: a plain Direct3D call.
        let context = unsafe { device.GetImmediateContext()? };
        Ok(Self {
            device,
            context,
            textures: Vec::new(),
            next: 0,
            matrix,
        })
    }

    /// Copies the sample's picture to the next texture, and says which.
    fn copy(&mut self, sample: &IMFSample) -> Result<usize> {
        // SAFETY: Direct3D calls on live resources; the source stays alive
        // with the sample, held until the copy is read.
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>()?;
            let mut source: Option<ID3D11Texture2D> = None;
            buffer.GetResource(&ID3D11Texture2D::IID, ptr::from_mut(&mut source).cast())?;
            let source = source.context("the decoded picture has no texture")?;
            let index = buffer.GetSubresourceIndex()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut desc);
            ensure!(
                desc.Format == DXGI_FORMAT_NV12,
                "the decoded picture is not NV12"
            );
            let fits = |texture: &ID3D11Texture2D| {
                let mut have = D3D11_TEXTURE2D_DESC::default();
                texture.GetDesc(&mut have);
                have.Width == desc.Width && have.Height == desc.Height
            };
            if self.textures.len() < STAGING || !fits(&self.textures[self.next]) {
                let staging = D3D11_TEXTURE2D_DESC {
                    MipLevels: 1,
                    ArraySize: 1,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                    ..desc
                };
                let mut texture = None;
                self.device
                    .CreateTexture2D(&staging, None, Some(&mut texture))?;
                let texture = texture.context("Direct3D returned no texture")?;
                if self.textures.len() < STAGING {
                    self.next = self.textures.len();
                    self.textures.push(texture);
                } else {
                    self.textures[self.next] = texture;
                }
            }
            let slot = self.next;
            self.context.CopySubresourceRegion(
                &self.textures[slot],
                0,
                0,
                0,
                0,
                &source,
                index,
                None,
            );
            self.next = (slot + 1) % STAGING;
            Ok(slot)
        }
    }

    /// The pixels of the picture copied to `slot`.
    fn picture(&self, slot: usize, width: usize, height: usize) -> Result<Picture> {
        let texture = &self.textures[slot];
        // SAFETY: the texture stays mapped while its rows are read, inside
        // the size and pitch it reports.
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let (width, height) = (
                width.min(desc.Width as usize),
                height.min(desc.Height as usize),
            );
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pixels = from_nv12(
                self.matrix,
                width,
                height,
                mapped.pData.cast(),
                mapped.RowPitch as usize,
                desc.Height as usize,
            );
            self.context.Unmap(texture, 0);
            Ok(Picture {
                width,
                height,
                pixels,
            })
        }
    }
}

/// Opaque pixels from NV12: `rows` rows of luma, `pitch` bytes apart from
/// `scan0`, then the chroma at half the height.
///
/// # Safety
/// The planes must be readable for `width` × `height`.
unsafe fn from_nv12(
    matrix: Matrix,
    width: usize,
    height: usize,
    scan0: *const u8,
    pitch: usize,
    rows: usize,
) -> Vec<Color32> {
    let (luma, chroma) = (scan0 as usize, scan0 as usize + pitch * rows);
    by_rows(width, height, |row, line| {
        // SAFETY: a row of each plane, as the caller promises.
        let (luma, chroma) = unsafe {
            (
                std::slice::from_raw_parts((luma + row * pitch) as *const u8, width),
                std::slice::from_raw_parts(
                    (chroma + row / 2 * pitch) as *const u8,
                    width.next_multiple_of(2),
                ),
            )
        };
        for (x, pixel) in line.iter_mut().enumerate() {
            let c = x & !1;
            *pixel = matrix.rgb(luma[x], chroma[c], chroma[c + 1]);
        }
    })
}

/// Opaque pixels from BGRA rows `pitch` bytes apart from `scan0`.
///
/// # Safety
/// The rows must be readable for `width` × `height`.
unsafe fn from_bgra(width: usize, height: usize, scan0: *const u8, pitch: isize) -> Vec<Color32> {
    let scan0 = scan0 as isize;
    by_rows(width, height, |row, line| {
        // SAFETY: a row of the picture, as the caller promises.
        let bgra = unsafe {
            std::slice::from_raw_parts((scan0 + row as isize * pitch) as *const u8, width * 4)
        };
        for (pixel, bgra) in line.iter_mut().zip(bgra.as_chunks::<4>().0) {
            *pixel = Color32::from_rgb(bgra[2], bgra[1], bgra[0]);
        }
    })
}

/// `width` × `height` pixels, a band of rows filled on each of a few
/// threads.
fn by_rows(
    width: usize,
    height: usize,
    row: impl Fn(usize, &mut [Color32]) + Sync,
) -> Vec<Color32> {
    // Zeroed memory comes from the system untouched, so the threads that
    // fill it share the cost of mapping it.
    let mut pixels = vec![Color32::TRANSPARENT; width * height];
    let rows = height;
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4);
    let band = rows.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (index, chunk) in pixels.chunks_mut(band * width).enumerate() {
            let row = &row;
            scope.spawn(move || {
                for (offset, line) in chunk.chunks_exact_mut(width).enumerate() {
                    row(index * band + offset, line);
                }
            });
        }
    });
    pixels
}

/// Turns a video's YUV into RGB, in 16-bit fixed point.
#[derive(Clone, Copy)]
struct Matrix {
    luma: i32,
    black: i32,
    red_v: i32,
    green_u: i32,
    green_v: i32,
    blue_u: i32,
}

impl Matrix {
    /// BT.709 unless the type says BT.601, in video range unless it says
    /// full range.
    fn of(kind: &IMFMediaType) -> Self {
        // SAFETY: plain attribute reads.
        let (bt601, full) = unsafe {
            (
                kind.GetUINT32(&MF_MT_YUV_MATRIX)
                    .is_ok_and(|matrix| matrix == MFVideoTransferMatrix_BT601.0 as u32),
                kind.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE)
                    .is_ok_and(|range| range == MFNominalRange_0_255.0 as u32),
            )
        };
        let (kr, kb) = if bt601 {
            (0.299, 0.114)
        } else {
            (0.2126, 0.0722)
        };
        let kg = 1.0 - kr - kb;
        let (luma, chroma, black) = if full {
            (1.0, 1.0, 0)
        } else {
            (255.0 / 219.0, 255.0 / 224.0, 16)
        };
        let fixed = |value: f64| (value * 65536.0).round() as i32;
        Self {
            luma: fixed(luma),
            black,
            red_v: fixed(2.0 * (1.0 - kr) * chroma),
            green_u: fixed(2.0 * kb * (1.0 - kb) / kg * chroma),
            green_v: fixed(2.0 * kr * (1.0 - kr) / kg * chroma),
            blue_u: fixed(2.0 * (1.0 - kb) * chroma),
        }
    }

    fn rgb(self, y: u8, u: u8, v: u8) -> Color32 {
        let y = (i32::from(y) - self.black) * self.luma + 32768;
        let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
        let channel = |value: i32| (value >> 16).clamp(0, 255) as u8;
        Color32::from_rgb(
            channel(y + self.red_v * v),
            channel(y - self.green_u * u - self.green_v * v),
            channel(y + self.blue_u * u),
        )
    }
}

fn samples(sample: &IMFSample) -> Result<Vec<f32>> {
    // SAFETY: the buffer stays locked while its bytes are copied.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let count = length as usize / 4;
        let mut samples = vec![0.0f32; count];
        ptr::copy_nonoverlapping(data, samples.as_mut_ptr().cast::<u8>(), count * 4);
        buffer.Unlock()?;
        Ok(samples)
    }
}

/// A still for the gallery, from a moment into the video, scaled to fit
/// `width` × `height`, and the video's length.
pub fn video_thumbnail(path: &Path, width: usize, height: usize) -> Result<(Picture, Duration)> {
    let mut reader = Reader::open(path, false, None)?;
    let duration = reader.duration;
    // A second in, or the middle of a shorter clip.
    let at = duration.as_secs_f64().min(2.0) / 2.0;
    if at > 0.0 {
        reader.seek(ticks(at))?;
    }
    for _ in 0..600 {
        match reader.read(VIDEO)? {
            Sample::Video { picture, .. } => return Ok((picture.fit(width, height), duration)),
            Sample::End => break,
            _ => {}
        }
    }
    bail!("the video has no pictures")
}

/// Checks a 640 × 360, two-second clip with sound, as the recording tests
/// write it: both decoding paths, the sound at another rate, a seek and a
/// thumbnail.
#[cfg(test)]
pub fn check_clip(path: &Path) -> Result<()> {
    for hardware in [true, false] {
        let mut reader = Reader::open(path, hardware, Some(44_100))?;
        ensure!(
            (reader.width, reader.height) == (640, 360),
            "size {}x{}",
            reader.width,
            reader.height
        );
        let seconds = reader.duration.as_secs_f64();
        ensure!((1.9..=2.2).contains(&seconds), "duration {seconds}");
        let rate = reader.audio_rate.context("no sound")?;
        let (mut pictures, mut frames) = (0, 0);
        loop {
            match reader.read(VIDEO)? {
                Sample::Video { picture, .. } => {
                    ensure!(picture.pixels.len() == 640 * 360);
                    // The test's picture is a bright bar on black.
                    let bright = picture.pixels.iter().filter(|p| p.r() > 200).count();
                    ensure!(
                        bright > 1000 && bright < 640 * 360 / 2,
                        "{bright} bright pixels"
                    );
                    pictures += 1;
                }
                Sample::End => break,
                _ => {}
            }
        }
        loop {
            match reader.read(AUDIO)? {
                Sample::Audio { samples, .. } => frames += samples.len() / 2,
                Sample::End => break,
                _ => {}
            }
        }
        ensure!(pictures >= 115, "hardware {hardware}: {pictures} pictures");
        let sound = frames as f64 / f64::from(rate);
        ensure!(
            (1.8..=2.2).contains(&sound),
            "hardware {hardware}: {sound} s of sound at {rate} Hz"
        );

        reader.seek(ticks(1.0))?;
        let time = loop {
            if let Sample::Video { time, .. } = reader.read(VIDEO)? {
                break time;
            }
        };
        ensure!(
            seconds_ok(time),
            "hardware {hardware}: seek landed at {time}"
        );
    }
    let (picture, duration) = video_thumbnail(path, 384, 216)?;
    ensure!((picture.width, picture.height) == (384, 216));
    ensure!(duration.as_secs_f64() > 1.9);
    Ok(())
}

/// A seek to one second lands on the key frame at or before it.
#[cfg(test)]
fn seconds_ok(time: i64) -> bool {
    (0..=ticks(1.0)).contains(&time)
}
