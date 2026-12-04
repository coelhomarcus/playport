use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, bail, ensure};
use crossbeam_queue::ArrayQueue;
use winit::event_loop::EventLoopProxy;

use crate::{Event, metrics::Metrics};

#[derive(Clone, Copy)]
pub enum VideoPath {
    Upload,
    #[cfg(target_os = "macos")]
    Iosurface,
}

impl VideoPath {
    pub fn cpu_pool_capacity(self) -> usize {
        match self {
            Self::Upload => 3,
            #[cfg(target_os = "macos")]
            Self::Iosurface => 0,
        }
    }
}

impl fmt::Display for VideoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Upload => "upload",
            #[cfg(target_os = "macos")]
            Self::Iosurface => "iosurface",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Packing {
    Nv12,
    Yuy2,
    Uyvy,
    Mjpeg,
    P010,
}

impl Packing {
    pub fn is_biplanar(self) -> bool {
        matches!(self, Self::Nv12 | Self::P010)
    }
}

impl fmt::Display for Packing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Nv12 => "NV12",
            Self::Yuy2 => "YUY2",
            Self::Uyvy => "UYVY",
            Self::Mjpeg => "MJPEG",
            Self::P010 => "P010",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Range {
    Full,
    Limited,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Matrix {
    Bt601,
    Bt709,
    Bt2020Ncl,
    #[default]
    Unknown,
    Other,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Color {
    pub range: Range,
    pub matrix: Matrix,
    pub primaries: Option<String>,
    pub transfer: Option<String>,
    pub chroma_location: Option<String>,
    pub unsupported_transfer: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrTransfer {
    Pq,
    Hlg,
}

impl HdrTransfer {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pq => "SMPTE ST 2084 (PQ)",
            Self::Hlg => "ARIB STD-B67 (HLG)",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pq => "PQ",
            Self::Hlg => "HLG",
        }
    }
}

impl Color {
    pub fn hdr_transfer(&self) -> Option<HdrTransfer> {
        [HdrTransfer::Pq, HdrTransfer::Hlg]
            .into_iter()
            .find(|transfer| self.transfer.as_deref() == Some(transfer.label()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rate {
    pub numerator: u32,
    pub denominator: u32,
}

impl Rate {
    pub fn new(numerator: u32, denominator: u32) -> Result<Self> {
        ensure!(numerator > 0 && denominator > 0, "invalid frame rate");
        let (mut left, mut right) = (numerator, denominator);
        while right != 0 {
            (left, right) = (right, left % right);
        }
        Ok(Self {
            numerator: numerator / left,
            denominator: denominator / left,
        })
    }
}

impl fmt::Display for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{} fps", self.numerator, self.denominator)
    }
}

#[derive(Clone, Debug)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub packing: Packing,
    pub rate: Rate,
    pub color: Color,
    pub pixel_aspect: Option<(u32, u32)>,
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}×{} · {} · {} · {}-bit · {:?} · {:?}",
            self.width,
            self.height,
            self.rate,
            self.packing,
            if self.packing == Packing::P010 { 10 } else { 8 },
            self.color.range,
            self.color.matrix
        )?;
        if let Some(hdr) = self.color.hdr_transfer() {
            write!(f, " · HDR {}", hdr.name())?;
        }
        Ok(())
    }
}

impl Mode {
    pub fn plane_sizes(&self) -> [(usize, usize); 2] {
        let (width, height) = (self.width as usize, self.height as usize);
        match self.packing {
            Packing::Nv12 => [(width, height), (width, height / 2)],
            Packing::P010 => [(width * 2, height), (width * 2, height / 2)],
            Packing::Yuy2 | Packing::Uyvy => [(width * 2, height), (0, 0)],
            Packing::Mjpeg => [(width * 4, height), (0, 0)],
        }
    }

    pub fn check(&self) -> Result<()> {
        ensure!(
            self.width > 0
                && self.width <= 4096
                && self.height > 0
                && self.height <= 2160
                && (self.packing == Packing::Mjpeg || self.width.is_multiple_of(2))
                && (!self.packing.is_biplanar() || self.height.is_multiple_of(2)),
            "unsupported geometry for {}: {}×{}",
            self.packing,
            self.width,
            self.height
        );
        ensure!(
            self.pixel_aspect.is_none_or(|(x, y)| x > 0 && y > 0),
            "invalid pixel aspect ratio"
        );
        ensure!(
            !self.color.unsupported_transfer && self.color.matrix != Matrix::Other,
            "unsupported color transfer or matrix"
        );
        if self.color.hdr_transfer().is_some() || self.color.matrix == Matrix::Bt2020Ncl {
            ensure!(
                self.color.hdr_transfer().is_some()
                    && self.color.matrix == Matrix::Bt2020Ncl
                    && self.color.primaries.as_deref() == Some("BT.2020")
                    && self.color.range == Range::Limited
                    && self.packing == Packing::P010,
                "HDR preview requires limited-range P010 with BT.2020 primaries and NCL matrix"
            );
        }
        Ok(())
    }
}

pub fn check_p010_sdr(color: &Color, bt709_primaries: bool) -> Result<()> {
    ensure!(
        color.range != Range::Unknown
            && color.matrix == Matrix::Bt709
            && bt709_primaries
            && color.transfer.is_some()
            && color.hdr_transfer().is_none()
            && !color.unsupported_transfer,
        "P010 preview requires explicit BT.709 primaries and matrix, SDR transfer and range"
    );
    Ok(())
}

pub const MAX_JPEG_BYTES: usize = 16 * 1024 * 1024;

pub fn decode_jpeg(mode: &Mode, bytes: &[u8], output: &mut [u8]) -> Result<()> {
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
    };
    ensure!(
        (1..=MAX_JPEG_BYTES).contains(&bytes.len()),
        "invalid JPEG packet size"
    );
    let options = DecoderOptions::default()
        .set_max_width(mode.width as usize)
        .set_max_height(mode.height as usize)
        .set_strict_mode(true)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder
        .decode_headers()
        .map_err(|err| anyhow::anyhow!("{err:?}"))?;
    let info = decoder
        .info()
        .ok_or_else(|| anyhow::anyhow!("missing JPEG frame header"))?;
    ensure!(
        matches!(
            decoder.input_colorspace(),
            Some(ColorSpace::Luma | ColorSpace::RGB | ColorSpace::YCbCr)
        ),
        "JPEG input color space is outside the SDR preview"
    );
    ensure!(
        u32::from(info.width) == mode.width && u32::from(info.height) == mode.height,
        "JPEG dimensions differ from the negotiated mode"
    );
    ensure!(
        decoder.output_colorspace() == Some(ColorSpace::RGBA)
            && decoder.output_buffer_size() == Some(output.len()),
        "JPEG cannot produce the negotiated RGBA frame"
    );
    decoder
        .decode_into(output)
        .map_err(|err| anyhow::anyhow!("{err:?}"))
}

#[derive(Clone, Copy, Debug)]
pub struct SourceTime {
    pub value: i64,
    pub timescale: i32,
    pub epoch: i64,
    pub domain: &'static str,
}

impl fmt::Display for SourceTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}/{}s, epoch {}, {}",
            self.value, self.timescale, self.epoch, self.domain
        )
    }
}

pub struct Plane<'a> {
    bytes: &'a [u8],
    stride: usize,
    bottom_up: bool,
}

impl<'a> Plane<'a> {
    pub const fn new(bytes: &'a [u8], stride: usize) -> Self {
        Self {
            bytes,
            stride,
            bottom_up: false,
        }
    }

    #[cfg(target_os = "windows")]
    pub const fn bottom_up(bytes: &'a [u8], stride: usize) -> Self {
        Self {
            bytes,
            stride,
            bottom_up: true,
        }
    }

    fn check(&self, row_bytes: usize, rows: usize) -> Result<()> {
        let required = (rows - 1)
            .checked_mul(self.stride)
            .and_then(|offset| offset.checked_add(row_bytes));
        ensure!(
            self.stride >= row_bytes && required.is_some_and(|len| len <= self.bytes.len()),
            "sample plane has {} bytes and stride {}, expected {rows} rows of {row_bytes} bytes",
            self.bytes.len(),
            self.stride
        );
        Ok(())
    }

    fn copy_to(&self, buffer: &mut [u8], row_bytes: usize, rows: usize) {
        if self.stride == row_bytes && !self.bottom_up {
            buffer.copy_from_slice(&self.bytes[..row_bytes * rows]);
        } else {
            for (row, target) in buffer.chunks_exact_mut(row_bytes).enumerate() {
                let source_row = if self.bottom_up { rows - 1 - row } else { row };
                let offset = source_row * self.stride;
                target.copy_from_slice(&self.bytes[offset..offset + row_bytes]);
            }
        }
    }
}

pub struct Sample<'a> {
    pub planes: [Option<Plane<'a>>; 2],
    pub timestamp: Option<SourceTime>,
    pub color: Option<Arc<Color>>,
    pub arrival: Instant,
}

pub struct Frame {
    // The GUI holds the negotiated mode for this capture generation.
    pub sequence: u64,
    pub generation: u64,
    pub timestamp: Option<SourceTime>,
    pub color: Option<Arc<Color>>,
    pub arrival: Instant,
    pub source_strides: [usize; 2],
    pub pixels: FramePixels,
}

pub enum FramePixels {
    Cpu(CpuFrame),
    #[cfg(target_os = "macos")]
    Iosurface(crate::metal_video::CapturedNv12),
}

pub struct CpuFrame {
    pub planes: [Vec<u8>; 2],
    pool: Arc<ArrayQueue<[Vec<u8>; 2]>>,
}

impl Drop for CpuFrame {
    fn drop(&mut self) {
        let _ = self.pool.push(std::mem::take(&mut self.planes));
    }
}

pub struct Publisher {
    pub mode: Mode,
    pub metrics: Arc<Metrics>,
    proxy: EventLoopProxy<Event>,
    generation: u64,
    sequence: AtomicU64,
    pool: Option<Arc<ArrayQueue<[Vec<u8>; 2]>>>,
    mailbox: Arc<ArrayQueue<Frame>>,
}

impl Publisher {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn new(
        mode: Mode,
        metrics: Arc<Metrics>,
        proxy: EventLoopProxy<Event>,
        generation: u64,
        mailbox: Arc<ArrayQueue<Frame>>,
        video_path: VideoPath,
    ) -> Result<Self> {
        mode.check()?;
        let capacity = video_path.cpu_pool_capacity();
        let pool = (capacity > 0).then(|| {
            let pool = Arc::new(ArrayQueue::new(capacity));
            for _ in 0..capacity {
                let _ = pool.push(
                    mode.plane_sizes()
                        .map(|(row_bytes, rows)| vec![0; row_bytes * rows]),
                );
            }
            pool
        });
        Ok(Self {
            mode,
            metrics,
            proxy,
            generation,
            sequence: AtomicU64::new(0),
            pool,
            mailbox,
        })
    }

    pub fn publish(&self, sample: Sample<'_>) -> Result<()> {
        let sequence = self.sequence.fetch_add(1, Relaxed) + 1;
        let Some(pool) = &self.pool else {
            bail!("CPU sample delivered to the IOSurface path");
        };
        let sizes = self.mode.plane_sizes();
        for (plane, (row_bytes, rows)) in sample.planes.iter().zip(sizes) {
            match (plane, rows) {
                (Some(plane), rows) if rows > 0 => plane.check(row_bytes, rows)?,
                (None, 0) => (),
                _ => bail!("unexpected number of sample planes"),
            }
        }
        let Some(mut buffers) = pool.pop() else {
            self.metrics.pool_drops.fetch_add(1, Relaxed);
            return Ok(());
        };
        let mut source_strides = [0; 2];
        let copy_start = Instant::now();
        for (index, ((plane, buffer), (row_bytes, rows))) in sample
            .planes
            .into_iter()
            .zip(&mut buffers)
            .zip(sizes)
            .enumerate()
        {
            if let Some(plane) = plane {
                source_strides[index] = plane.stride;
                plane.copy_to(buffer, row_bytes, rows);
                self.metrics
                    .cpu_copy_bytes
                    .fetch_add(buffer.len() as u64, Relaxed);
            }
        }
        self.metrics.copy.record(copy_start.elapsed());
        self.enqueue(Frame {
            sequence,
            generation: self.generation,
            timestamp: sample.timestamp,
            color: sample.color,
            arrival: sample.arrival,
            source_strides,
            pixels: FramePixels::Cpu(CpuFrame {
                planes: buffers,
                pool: Arc::clone(pool),
            }),
        });
        Ok(())
    }

    pub fn publish_jpeg(&self, bytes: &[u8], timestamp: Option<SourceTime>, arrival: Instant) {
        let sequence = self.sequence.fetch_add(1, Relaxed) + 1;
        let pool = self.pool.as_ref().expect("MJPEG requires upload");
        let Some(planes) = pool.pop() else {
            self.metrics.pool_drops.fetch_add(1, Relaxed);
            return;
        };
        let mut frame = CpuFrame {
            planes,
            pool: Arc::clone(pool),
        };
        let start = Instant::now();
        let decoded = decode_jpeg(&self.mode, bytes, &mut frame.planes[0]);
        self.metrics.decode.record(start.elapsed());
        if let Err(error) = decoded {
            self.metrics.reject_video_frame(self.generation, &error);
            self.metrics.jpeg_decode_errors.fetch_add(1, Relaxed);
            return;
        }
        self.metrics.jpeg_decoded.fetch_add(1, Relaxed);
        self.enqueue(Frame {
            sequence,
            generation: self.generation,
            timestamp,
            arrival,
            color: None,
            source_strides: [0; 2],
            pixels: FramePixels::Cpu(frame),
        });
    }

    #[cfg(target_os = "macos")]
    pub fn publish_iosurface(
        &self,
        image: crate::metal_video::CapturedNv12,
        source_strides: [usize; 2],
        timestamp: Option<SourceTime>,
        color: Arc<Color>,
        arrival: Instant,
    ) {
        self.enqueue(Frame {
            sequence: self.sequence.fetch_add(1, Relaxed) + 1,
            generation: self.generation,
            timestamp,
            color: Some(color),
            arrival,
            source_strides,
            pixels: FramePixels::Iosurface(image),
        });
    }

    fn enqueue(&self, frame: Frame) {
        let arrival = frame.arrival;
        let started = Instant::now();
        let fingerprint = match &frame.pixels {
            FramePixels::Cpu(cpu) => Some(crate::signal::fingerprint(
                &cpu.planes,
                self.mode.plane_sizes(),
            )),
            #[cfg(target_os = "macos")]
            FramePixels::Iosurface(_) => None,
        };
        self.metrics
            .signal
            .validated(arrival, frame.timestamp, fingerprint);
        self.metrics.signal_check.record(started.elapsed());
        if self.metrics.queued.fetch_add(1, Relaxed) == 0 {
            crate::diagnostics::event(
                "video",
                format_args!(
                    "generation={} first frame ready for presentation sequence={} source_pts={:?} strides={:?}",
                    self.generation, frame.sequence, frame.timestamp, frame.source_strides,
                ),
            );
        }
        if let Some(replaced) = self.mailbox.force_push(frame) {
            self.metrics.replaced.fetch_add(1, Relaxed);
            self.metrics
                .replaced_arrival_intervals
                .record(arrival.saturating_duration_since(replaced.arrival));
        } else {
            let _ = self.proxy.send_event(Event::FrameReady);
        }
    }

    pub fn record_arrival(&self, arrival: Instant) {
        self.metrics.received.fetch_add(1, Relaxed);
        if let Some(interval) = self.metrics.signal.arrived(arrival) {
            self.metrics.arrival_intervals.record(interval);
        }
    }

    pub fn record_callback(&self, arrival: Instant) {
        self.metrics.callbacks.record(arrival.elapsed());
    }
}

pub fn period(rate: Rate) -> Duration {
    Duration::from_secs_f64(f64::from(rate.denominator) / f64::from(rate.numerator))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p010_requires_even_geometry_and_explicit_sdr_metadata() -> Result<()> {
        let color = Color {
            range: Range::Limited,
            matrix: Matrix::Bt709,
            transfer: Some("BT.709".into()),
            ..Default::default()
        };
        let mut mode = Mode {
            width: 1920,
            height: 1080,
            packing: Packing::P010,
            rate: Rate::new(60, 1)?,
            color,
            pixel_aspect: None,
        };
        mode.check()?;
        assert_eq!(mode.plane_sizes(), [(3840, 1080), (3840, 540)]);
        mode.height -= 1;
        assert!(mode.check().is_err());
        assert!(check_p010_sdr(&mode.color, true).is_ok());
        assert!(check_p010_sdr(&mode.color, false).is_err());
        mode.color.transfer = None;
        assert!(check_p010_sdr(&mode.color, true).is_err());
        mode.color.transfer = Some("PQ".into());
        mode.color.unsupported_transfer = true;
        assert!(check_p010_sdr(&mode.color, true).is_err());
        Ok(())
    }

    #[test]
    fn jpeg_pattern_preserves_sdr_bars_and_rejects_mismatched_or_invalid_frames() -> Result<()> {
        let mut mode = Mode {
            width: 1280,
            height: 720,
            packing: Packing::Mjpeg,
            rate: Rate::new(60, 1)?,
            color: Color::default(),
            pixel_aspect: None,
        };
        let bytes = crate::capture::JPEG_PATTERN;
        let mut rgba = vec![0; 1280 * 720 * 4];
        decode_jpeg(&mode, bytes, &mut rgba)?;
        for (bar, expected) in [
            [255, 255, 255],
            [255, 255, 0],
            [0, 255, 255],
            [0, 255, 0],
            [255, 0, 255],
            [255, 0, 0],
            [0, 0, 255],
            [0, 0, 0],
        ]
        .into_iter()
        .enumerate()
        {
            let start = (1280 * 250 + bar * 160 + 80) * 4;
            assert!(
                rgba[start..start + 3]
                    .iter()
                    .zip(expected)
                    .all(|(&actual, expected)| actual.abs_diff(expected) <= 3)
            );
            assert_eq!(rgba[start + 3], 255);
        }
        assert!(decode_jpeg(&mode, &bytes[..64], &mut rgba).is_err());
        mode.width += 1;
        assert!(decode_jpeg(&mode, bytes, &mut rgba).is_err());
        Ok(())
    }

    #[test]
    fn keeps_exact_frame_rates() {
        assert_eq!(
            Rate::new(120_000, 2002).unwrap(),
            Rate::new(60_000, 1001).unwrap()
        );
        assert_ne!(Rate::new(60_000, 1001).unwrap(), Rate::new(60, 1).unwrap());
    }

    #[test]
    fn accepts_row_padding_but_rejects_missing_pixels() {
        let data = [0; 24];
        assert!(Plane::new(&data, 16).check(8, 2).is_ok());
        assert!(Plane::new(&data[..23], 16).check(8, 2).is_err());
        assert!(Plane::new(&data, 7).check(8, 2).is_err());
    }

    #[test]
    fn copies_packed_bottom_up_rows_into_display_order() {
        let mut output = [0; 8];
        let plane = Plane {
            bytes: &[5, 6, 7, 8, 0, 0, 1, 2, 3, 4],
            stride: 6,
            bottom_up: true,
        };
        plane.check(4, 2).unwrap();
        plane.copy_to(&mut output, 4, 2);
        assert_eq!(output, [1, 2, 3, 4, 5, 6, 7, 8]);
    }
}
