#![allow(non_snake_case, non_upper_case_globals)]

use std::{
    ptr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicI32, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use windows::Win32::{
    Media::MediaFoundation::*,
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
};
use windows_core::{GUID, HRESULT, Interface, PWSTR, Ref, implement};

use super::{Context, DeviceModes, DeviceUnavailable, Selection, profile_mode_key};
use crate::diagnostics;
use crate::video::{
    Color, HdrTransfer, Matrix, Mode, Packing, Plane, Publisher, Range, Rate, Sample, SourceTime,
    check_p010_sdr,
};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;

struct Com;

impl Drop for Com {
    fn drop(&mut self) {
        // This guard is kept on the thread where COM was initialized.
        unsafe {
            CoUninitialize();
        }
    }
}

struct MediaFoundation {
    _com: Com,
}

impl MediaFoundation {
    fn initialize() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        let com = Com;
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        }
        Ok(Self { _com: com })
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // All readers on this worker have been released.
        unsafe {
            let _ = MFShutdown();
        }
    }
}

fn attributes(size: u32) -> Result<IMFAttributes> {
    let mut result = None;
    unsafe {
        MFCreateAttributes(&mut result, size)?;
    }
    result.context("Media Foundation returned no attribute store")
}

fn devices() -> Result<Vec<IMFActivate>> {
    let filter = attributes(1)?;
    let mut raw = ptr::null_mut();
    let mut count = 0;
    // MF owns the allocation until return; afterwards free the array and transfer each interface.
    unsafe {
        filter.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        MFEnumDeviceSources(&filter, &mut raw, &mut count)?;
        let devices = if !raw.is_null() {
            std::slice::from_raw_parts_mut(raw, count as usize)
                .iter_mut()
                .filter_map(Option::take)
                .collect()
        } else {
            Vec::new()
        };
        CoTaskMemFree(Some(raw.cast()));
        Ok(devices)
    }
}

fn name(activation: &IMFActivate) -> Result<String> {
    device_string(activation, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
}

fn device_id(activation: &IMFActivate) -> Result<String> {
    device_string(
        activation,
        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    )
}

fn device_string(activation: &IMFActivate, key: &GUID) -> Result<String> {
    let mut raw = PWSTR::null();
    let mut len = 0;
    unsafe {
        activation.GetAllocatedString(key, &mut raw, &mut len)?;
        let value = if raw.is_null() {
            String::new()
        } else {
            String::from_utf16_lossy(std::slice::from_raw_parts(raw.0, len as usize))
        };
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(value)
    }
}

fn native_types(reader: &IMFSourceReader) -> impl Iterator<Item = IMFMediaType> + '_ {
    (0..).map_while(|index| unsafe { reader.GetNativeMediaType(VIDEO, index) }.ok())
}

pub fn catalog(active: Option<&DeviceModes>) -> Result<Vec<DeviceModes>> {
    let _runtime = MediaFoundation::initialize()?;
    let devices = devices()?;
    Ok(devices
        .iter()
        .enumerate()
        .filter_map(|(index, device)| {
            // A device that cannot report its identity is left out instead of
            // hiding every other input with it.
            let identity = device_id(device).and_then(|id| Ok((id, name(device)?)));
            let (id, name) = match identity {
                Ok(identity) => identity,
                Err(error) => {
                    diagnostics::event(
                        "media-foundation",
                        format_args!("Skipped video input {index}: {error:#}"),
                    );
                    return None;
                }
            };
            if let Some(known) = active.filter(|known| known.id == id) {
                // Probing an already-open camera can fail with exclusive drivers.
                return Some(DeviceModes {
                    id,
                    name,
                    modes: known.modes.clone(),
                });
            }
            let modes = CaptureSource::activate(device)
                .and_then(|source| {
                    let reader = source.reader(None)?;
                    Ok(native_types(&reader)
                        .filter_map(|media| video_mode(&media).ok())
                        .collect())
                })
                .unwrap_or_else(|error| {
                    diagnostics::event(
                        "media-foundation",
                        format_args!("Could not probe video input {name:?}: {error:#}"),
                    );
                    Vec::new()
                });
            diagnostics::event(
                "media-foundation",
                format_args!("Video input {name:?} supported_modes={}", modes.len()),
            );
            Some(DeviceModes { id, name, modes })
        })
        .collect())
}

struct CaptureSource(IMFActivate, IMFMediaSource);

impl CaptureSource {
    fn activate(device: &IMFActivate) -> Result<Self> {
        let source = unsafe { device.ActivateObject::<IMFMediaSource>()? };
        Ok(Self(device.clone(), source))
    }

    fn reader(&self, callback: Option<&IMFSourceReaderCallback>) -> Result<IMFSourceReader> {
        let settings = attributes(6)?;
        unsafe {
            settings.SetUINT32(&MF_READWRITE_DISABLE_CONVERTERS, 1)?;
            settings.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 0)?;
            settings.SetUINT32(&MF_SOURCE_READER_DISABLE_DXVA, 1)?;
            settings.SetUINT32(&MF_SOURCE_READER_DISCONNECT_MEDIASOURCE_ON_SHUTDOWN, 1)?;
            settings.SetUINT32(&MF_LOW_LATENCY, 1)?;
            if let Some(callback) = callback {
                settings.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, callback)?;
            }
            Ok(MFCreateSourceReaderFromMediaSource(&self.1, &settings)?)
        }
    }
}

impl Drop for CaptureSource {
    fn drop(&mut self) {
        // The reader was released first and left shutdown to the activation object.
        unsafe {
            let _ = self.0.ShutdownObject();
        }
    }
}

fn tuple(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

fn media_scan(media: &IMFMediaType) -> MFVideoInterlaceMode {
    MFVideoInterlaceMode(
        unsafe { media.GetUINT32(&MF_MT_INTERLACE_MODE) }.unwrap_or_default() as i32,
    )
}

/// Whether every sample of this scan mode holds both fields woven into one
/// frame, as 480i and 576i capture usually arrives. The preview deinterlaces
/// woven frames; single fields would need line doubling it does not do.
fn woven(scan: MFVideoInterlaceMode) -> bool {
    scan == MFVideoInterlace_FieldInterleavedUpperFirst
        || scan == MFVideoInterlace_FieldInterleavedLowerFirst
        || scan == MFVideoInterlace_MixedInterlaceOrProgressive
}

fn video_mode(media: &IMFMediaType) -> Result<Mode> {
    unsafe {
        let packing = match media.GetGUID(&MF_MT_SUBTYPE)? {
            MFVideoFormat_NV12 => Packing::Nv12,
            MFVideoFormat_YUY2 => Packing::Yuy2,
            MFVideoFormat_UYVY => Packing::Uyvy,
            MFVideoFormat_MJPG => Packing::Mjpeg,
            MFVideoFormat_P010 => Packing::P010,
            subtype => bail!("unsupported native video format ({subtype:?})"),
        };
        let scan = media_scan(media);
        ensure!(
            scan == MFVideoInterlace_Unknown
                || scan == MFVideoInterlace_Progressive
                || woven(scan),
            "single-field interlaced scan mode"
        );
        let (width, height) = tuple(media.GetUINT64(&MF_MT_FRAME_SIZE)?);
        let (num, den) = tuple(media.GetUINT64(&MF_MT_FRAME_RATE)?);
        let value = |key: &GUID| media.GetUINT32(key).ok().filter(|value| *value != 0);
        let range = match value(&MF_MT_VIDEO_NOMINAL_RANGE) {
            Some(1) => Range::Full,
            Some(2) => Range::Limited,
            Some(value) => bail!("unsupported nominal range ({value})"),
            None => Range::Unknown,
        };
        let matrix = match value(&MF_MT_YUV_MATRIX) {
            Some(1) => Matrix::Bt709,
            Some(2) => Matrix::Bt601,
            Some(matrix)
                if matrix == MFVideoTransferMatrix_BT2020_10.0 as u32
                    || matrix == MFVideoTransferMatrix_BT2020_12.0 as u32 =>
            {
                Matrix::Bt2020Ncl
            }
            Some(_) => Matrix::Other,
            None => Matrix::Unknown,
        };
        let transfer = value(&MF_MT_TRANSFER_FUNCTION);
        let hdr = match transfer {
            Some(value) if value == MFVideoTransFunc_2084.0 as u32 => Some(HdrTransfer::Pq),
            Some(value) if value == MFVideoTransFunc_HLG.0 as u32 => Some(HdrTransfer::Hlg),
            _ => None,
        };
        let bt2020 = value(&MF_MT_VIDEO_PRIMARIES) == Some(MFVideoPrimaries_BT2020.0 as u32);
        let code = |key: &GUID| value(key).map(|value| format!("MF enum {value}"));
        let mode = Mode {
            width,
            height,
            packing,
            rate: Rate::new(num, den)?,
            pixel_aspect: media.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO).ok().map(tuple),
            color: Color {
                range,
                matrix,
                primaries: if bt2020 {
                    Some("BT.2020".into())
                } else {
                    code(&MF_MT_VIDEO_PRIMARIES)
                },
                transfer: hdr
                    .map(|hdr| hdr.label().into())
                    .or_else(|| code(&MF_MT_TRANSFER_FUNCTION)),
                chroma_location: code(&MF_MT_VIDEO_CHROMA_SITING),
                unsupported_transfer: hdr.is_none()
                    && transfer.is_some_and(|value| !matches!(value, 5 | 7)),
            },
        };
        if packing == Packing::P010 && hdr.is_none() {
            check_p010_sdr(
                &mode.color,
                value(&MF_MT_VIDEO_PRIMARIES) == Some(MFVideoPrimaries_BT709.0 as u32),
            )?;
        }
        mode.check()?;
        Ok(mode)
    }
}

fn confirm_video_mode(requested: &Mode, mut effective: Mode) -> Result<Mode> {
    let same_aspect = requested
        .pixel_aspect
        .zip(effective.pixel_aspect)
        .is_none_or(|((a, b), (c, d))| u64::from(a) * u64::from(d) == u64::from(b) * u64::from(c));
    ensure!(
        requested.width == effective.width
            && requested.height == effective.height
            && requested.packing == effective.packing
            && requested.rate == effective.rate
            && same_aspect,
        "Media Foundation negotiated a different mode: {requested:?} -> {effective:?}"
    );
    effective.pixel_aspect = requested.pixel_aspect.or(effective.pixel_aspect);
    if requested.packing == Packing::P010 {
        ensure!(
            requested.color == effective.color,
            "Media Foundation changed P010 color metadata: {:?} -> {:?}",
            requested.color,
            effective.color
        );
    } else {
        let native = &requested.color;
        let current = &mut effective.color;
        ensure!(
            (native.range == Range::Unknown
                || current.range == Range::Unknown
                || native.range == current.range)
                && (native.matrix == Matrix::Unknown
                    || current.matrix == Matrix::Unknown
                    || native.matrix == current.matrix)
                && compatible_attribute(&native.primaries, &current.primaries)
                && compatible_attribute(&native.transfer, &current.transfer)
                && compatible_attribute(&native.chroma_location, &current.chroma_location),
            "Media Foundation changed SDR color metadata: {native:?} -> {current:?}"
        );
        // The reader can omit optional SDR attributes advertised by the native type.
        if current.range == Range::Unknown {
            current.range = native.range;
        }
        if current.matrix == Matrix::Unknown {
            current.matrix = native.matrix;
        }
        current.primaries = current
            .primaries
            .take()
            .or_else(|| native.primaries.clone());
        current.transfer = current.transfer.take().or_else(|| native.transfer.clone());
        current.chroma_location = current
            .chroma_location
            .take()
            .or_else(|| native.chroma_location.clone());
    }
    Ok(effective)
}

fn compatible_attribute(native: &Option<String>, current: &Option<String>) -> bool {
    native
        .as_ref()
        .zip(current.as_ref())
        .is_none_or(|(native, current)| native == current)
}

fn declared_pitch(media: &IMFMediaType) -> Option<i32> {
    unsafe { media.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
        .ok()
        .map(|pitch| pitch as i32)
        .filter(|&pitch| pitch != 0)
}

fn native_pitch(media: &IMFMediaType, mode: &Mode) -> i32 {
    declared_pitch(media)
        .or_else(|| unsafe {
            let subtype = media.GetGUID(&MF_MT_SUBTYPE).ok()?;
            MFGetStrideForBitmapInfoHeader(subtype.data1, mode.width).ok()
        })
        .unwrap_or_default()
}

fn linear_layout(mode: &Mode, length: usize, default_pitch: i32) -> Result<(usize, i32)> {
    let sizes = mode.plane_sizes();
    let (row_bytes, rows) = sizes[0];
    let tight: usize = sizes.iter().map(|(row_bytes, rows)| row_bytes * rows).sum();
    let pitch = if length == tight {
        if default_pitch < 0 {
            -(row_bytes as i32)
        } else {
            row_bytes as i32
        }
    } else {
        ensure!(
            default_pitch != 0,
            "video buffer has {length} bytes, expected {tight} without a row pitch"
        );
        default_pitch
    };
    let scanline = if pitch < 0 {
        (rows - 1)
            .checked_mul(pitch.unsigned_abs() as usize)
            .context("video stride overflow")?
    } else {
        0
    };
    Ok((scanline, pitch))
}

fn raw_planes<'a>(
    mode: &Mode,
    bytes: &'a [u8],
    scanline: usize,
    pitch: i32,
) -> Result<[Option<Plane<'a>>; 2]> {
    ensure!(
        pitch != 0 && scanline < bytes.len(),
        "invalid video scanline or row pitch"
    );
    let stride = pitch.unsigned_abs() as usize;
    if pitch < 0 {
        ensure!(
            !mode.packing.is_biplanar(),
            "bottom-up bi-planar video is unsupported"
        );
        let row_offset = (mode.height as usize - 1)
            .checked_mul(stride)
            .context("video stride overflow")?;
        let base = scanline
            .checked_sub(row_offset)
            .context("bottom-up scanline is outside the video buffer")?;
        return Ok([Some(Plane::bottom_up(&bytes[base..], stride)), None]);
    }
    let bytes = &bytes[scanline..];
    if mode.packing.is_biplanar() {
        let boundary = stride
            .checked_mul(mode.height as usize)
            .context("video stride overflow")?;
        let (y, uv) = bytes
            .split_at_checked(boundary)
            .context("missing bi-planar chroma plane")?;
        Ok([Some(Plane::new(y, stride)), Some(Plane::new(uv, stride))])
    } else {
        Ok([Some(Plane::new(bytes, stride)), None])
    }
}

pub fn list() -> Result<()> {
    let _runtime = MediaFoundation::initialize()?;
    for (index, device) in devices()?.iter().enumerate() {
        println!("{index}  {}", name(device)?);
        let source = match CaptureSource::activate(device) {
            Ok(source) => source,
            Err(error) => {
                println!("  enumeration is unavailable ({error:#})");
                continue;
            }
        };
        let reader = match source.reader(None) {
            Ok(reader) => reader,
            Err(error) => {
                println!("  enumeration is unavailable ({error:#})");
                continue;
            }
        };
        for index in 0.. {
            match unsafe { reader.GetNativeMediaType(VIDEO, index) } {
                Ok(media) => match video_mode(&media) {
                    Ok(mode) => println!("  {index}  {mode}"),
                    Err(error) => {
                        let (width, height) = unsafe { media.GetUINT64(&MF_MT_FRAME_SIZE) }
                            .map(tuple)
                            .unwrap_or_default();
                        let rate = unsafe { media.GetUINT64(&MF_MT_FRAME_RATE) }
                            .map(tuple)
                            .unwrap_or_default();
                        println!(
                            "  {index}  {width}×{height} {}/{} fps · unavailable ({error})",
                            rate.0, rate.1
                        );
                    }
                },
                Err(error) if error.code() == MF_E_NO_MORE_TYPES => break,
                Err(error) => {
                    println!("  enumeration stopped ({error})");
                    break;
                }
            }
        }
    }
    Ok(())
}

struct Ingress {
    publisher: Publisher,
    default_pitch: AtomicI32,
    scan: AtomicI32,
}

fn check_sample_scan(sample: &IMFSample, scan: MFVideoInterlaceMode) -> Result<bool> {
    let flag = |attribute: &GUID| unsafe { sample.GetUINT32(attribute) }.unwrap_or(0) != 0;
    ensure!(
        !flag(&MFSampleExtension_SingleField),
        "single-field video sample"
    );
    if !flag(&MFSampleExtension_Interlaced) || woven(scan) {
        return Ok(false);
    }
    ensure!(
        scan == MFVideoInterlace_Progressive && !flag(&MFSampleExtension_RepeatFirstField),
        "interlaced sample"
    );
    // Some drivers flag complete frames as interlaced even in an explicitly progressive
    // stream. The raw plane or JPEG decoder still checks the full negotiated dimensions.
    Ok(true)
}

enum BufferLock<'a> {
    TwoDimensional(&'a IMF2DBuffer2),
    Linear(&'a IMFMediaBuffer),
}

impl Drop for BufferLock<'_> {
    fn drop(&mut self) {
        unsafe {
            match self {
                Self::TwoDimensional(buffer) => {
                    let _ = buffer.Unlock2D();
                }
                Self::Linear(buffer) => {
                    let _ = buffer.Unlock();
                }
            }
        }
    }
}

impl Ingress {
    fn trace_buffer(&self, callback: Option<u64>, details: std::fmt::Arguments<'_>) {
        if let Some(callback) = callback {
            diagnostics::event(
                "media-foundation",
                format_args!(
                    "generation={} callback={callback} {details}",
                    self.publisher.generation()
                ),
            );
        }
    }

    fn publish(
        &self,
        sample: &IMFSample,
        value: i64,
        arrival: Instant,
        trace: Option<u64>,
    ) -> Result<()> {
        if check_sample_scan(sample, MFVideoInterlaceMode(self.scan.load(Relaxed)))? {
            self.trace_buffer(trace, format_args!(
                "Sample marked interlaced in an explicitly progressive stream; validating full frame"
            ));
        }
        let timestamp = Some(SourceTime {
            value,
            timescale: 10_000_000,
            epoch: 0,
            domain: "MF Source Reader stream PTS",
        });
        // Validate the driver-owned sample before the source reader may recycle it.
        unsafe {
            if self.publisher.mode.packing == Packing::Mjpeg {
                let total = sample.GetTotalLength()? as usize;
                if !(1..=crate::video::MAX_JPEG_BYTES).contains(&total) {
                    self.publisher.publish_jpeg(&[], timestamp, arrival);
                    return Ok(());
                }
                let buffer = if sample.GetBufferCount()? == 1 {
                    sample.GetBufferByIndex(0)?
                } else {
                    let buffer = sample.ConvertToContiguousBuffer()?;
                    self.publisher
                        .metrics
                        .cpu_copy_bytes
                        .fetch_add(total as u64, Relaxed);
                    buffer
                };
                let mut start = ptr::null_mut();
                let mut length = 0;
                buffer
                    .Lock(&mut start, None, Some(&mut length))
                    .context("lock MJPEG buffer")?;
                let _lock = BufferLock::Linear(&buffer);
                self.trace_buffer(trace, format_args!("layout=MJPEG locked_bytes={length}"));
                let bytes = if !start.is_null()
                    && (1..=crate::video::MAX_JPEG_BYTES).contains(&(length as usize))
                {
                    std::slice::from_raw_parts(start, length as usize)
                } else {
                    &[]
                };
                self.publisher.publish_jpeg(bytes, timestamp, arrival);
                return Ok(());
            }
            let buffer = if sample.GetBufferCount()? == 1 {
                sample.GetBufferByIndex(0)?
            } else {
                let length = sample.GetTotalLength()?;
                ensure!(length > 0, "empty raw sample");
                let buffer = sample.ConvertToContiguousBuffer()?;
                self.publisher
                    .metrics
                    .cpu_copy_bytes
                    .fetch_add(u64::from(length), Relaxed);
                buffer
            };
            let two_dimensional = buffer.cast::<IMF2DBuffer2>().ok();
            let mut length = 0;
            let mut scanline = ptr::null_mut();
            let mut start = ptr::null_mut();
            let (scanline_offset, pitch, _lock) = if let Some(buffer) = &two_dimensional {
                let mut pitch = 0;
                buffer
                    .Lock2DSize(
                        MF2DBuffer_LockFlags_Read,
                        &mut scanline,
                        &mut pitch,
                        &mut start,
                        &mut length,
                    )
                    .context("lock IMF2DBuffer2")?;
                let lock = BufferLock::TwoDimensional(buffer);
                let offset = scanline.addr().checked_sub(start.addr());
                self.trace_buffer(trace, format_args!("layout=IMF2DBuffer2 locked_bytes={length} pitch={pitch} scanline_offset={offset:?}"));
                let offset = offset.with_context(|| {
                    format!("invalid IMF2DBuffer2 scanline offset (bytes={length}, pitch={pitch})")
                })?;
                (offset, pitch, lock)
            } else {
                buffer
                    .Lock(&mut start, None, Some(&mut length))
                    .context("lock linear raw buffer")?;
                let lock = BufferLock::Linear(&buffer);
                let default_pitch = self.default_pitch.load(Relaxed);
                let layout = linear_layout(&self.publisher.mode, length as usize, default_pitch);
                self.trace_buffer(trace, format_args!("layout=linear locked_bytes={length} default_pitch={default_pitch} resolved_offset_pitch={:?}", layout.as_ref().ok()));
                let (offset, pitch) = layout.with_context(|| {
                    format!("resolve linear layout (bytes={length}, default_pitch={default_pitch})")
                })?;
                (offset, pitch, lock)
            };

            ensure!(
                !start.is_null()
                    && scanline_offset < length as usize
                    && length as usize <= isize::MAX as usize,
                "invalid sample allocation bounds (bytes={length}, pitch={pitch}, offset={scanline_offset})"
            );
            let bytes = std::slice::from_raw_parts(start, length as usize);
            self.publisher.publish(Sample {
                planes: raw_planes(&self.publisher.mode, bytes, scanline_offset, pitch)
                    .with_context(|| format!("interpret raw planes (bytes={length}, pitch={pitch}, offset={scanline_offset})"))?,
                timestamp,
                color: None,
                arrival,
            })
        }
    }
}

#[implement(IMFSourceReaderCallback)]
struct ReaderCallback {
    ingress: Arc<OnceLock<Ingress>>,
    completed: mpsc::SyncSender<Result<ReadOutcome>>,
    generation: u64,
    reads: AtomicU64,
    events: AtomicU64,
}

enum ReadOutcome {
    Complete,
    CheckMediaType,
}

impl IMFSourceReaderCallback_Impl for ReaderCallback_Impl {
    fn OnReadSample(
        &self,
        status: HRESULT,
        stream: u32,
        flags: u32,
        timestamp: i64,
        sample: Ref<'_, IMFSample>,
    ) -> windows_core::Result<()> {
        let arrival = Instant::now();
        let read = self.reads.fetch_add(1, Relaxed) + 1;
        let terminal = MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0;
        let trace = diagnostics::enabled()
            && (read <= 8
                || read.is_power_of_two()
                || status.is_err()
                || flags & terminal as u32 != 0);
        if trace {
            diagnostics::event(
                "media-foundation",
                format_args!(
                    "generation={} callback={read} stream={stream} hresult={:#010x} flags={flags:#010x} timestamp_100ns={timestamp} has_sample={}",
                    self.generation,
                    status.0,
                    sample.as_ref().is_some(),
                ),
            );
            if let Some(sample) = sample.as_ref() {
                unsafe {
                    diagnostics::event(
                        "media-foundation",
                        format_args!(
                            "generation={} callback={read} buffers={:?} sample_bytes={:?} duration_100ns={:?} interlaced={:?} single_field={:?} repeat_first_field={:?} bottom_field_first={:?} discontinuity={:?}",
                            self.generation,
                            sample.GetBufferCount().ok(),
                            sample.GetTotalLength().ok(),
                            sample.GetSampleDuration().ok(),
                            sample.GetUINT32(&MFSampleExtension_Interlaced).ok(),
                            sample.GetUINT32(&MFSampleExtension_SingleField).ok(),
                            sample.GetUINT32(&MFSampleExtension_RepeatFirstField).ok(),
                            sample.GetUINT32(&MFSampleExtension_BottomFieldFirst).ok(),
                            sample.GetUINT32(&MFSampleExtension_Discontinuity).ok(),
                        ),
                    );
                }
            }
        }
        let result = (|| {
            status
                .ok()
                .context("Media Foundation asynchronous video read")?;
            let ingress = self
                .ingress
                .get()
                .context("sample arrived before mode confirmation")?;
            let has = |flag: MF_SOURCE_READER_FLAG| flags & flag.0 as u32 != 0;
            ensure!(
                !has(MF_SOURCE_READERF_ERROR) && !has(MF_SOURCE_READERF_ENDOFSTREAM),
                "Media Foundation stream stopped ({flags:#x})"
            );
            if has(MF_SOURCE_READERF_STREAMTICK) {
                ingress.publisher.metrics.native_drops.fetch_add(1, Relaxed);
            }
            if has(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED)
                || has(MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED)
            {
                // Let the reader worker confirm the format before interpreting another sample.
                if sample.as_ref().is_some() {
                    ingress.publisher.metrics.native_drops.fetch_add(1, Relaxed);
                }
                return Ok(ReadOutcome::CheckMediaType);
            }
            if let Some(sample) = sample.as_ref() {
                ingress.publisher.record_arrival(arrival);
                let result = ingress.publish(sample, timestamp, arrival, trace.then_some(read));
                ingress.publisher.record_callback(arrival);
                if let Err(error) = result {
                    ingress
                        .publisher
                        .metrics
                        .reject_video_frame(self.generation, &error);
                    if error.is::<windows_core::Error>() {
                        return Err(error).context("read Media Foundation video sample");
                    }
                }
            }
            Ok(ReadOutcome::Complete)
        })();
        let _ = self.completed.try_send(result);
        Ok(())
    }

    fn OnFlush(&self, stream: u32) -> windows_core::Result<()> {
        diagnostics::event(
            "media-foundation",
            format_args!("Flushed generation={} stream={stream}", self.generation),
        );
        Ok(())
    }

    fn OnEvent(&self, stream: u32, event: Ref<'_, IMFMediaEvent>) -> windows_core::Result<()> {
        if let Some(event) = event.as_ref() {
            // Error events can arrive even when no sample is available.
            let status = unsafe { event.GetStatus() }.and_then(|status| status.ok());
            let count = self.events.fetch_add(1, Relaxed) + 1;
            if diagnostics::enabled() && (count <= 8 || count.is_power_of_two() || status.is_err())
            {
                diagnostics::event(
                    "media-foundation",
                    format_args!(
                        "generation={} event={count} stream={stream} type={:?} status={status:?}",
                        self.generation,
                        unsafe { event.GetType() },
                    ),
                );
            }
            if let Err(error) = status {
                let _ = self.completed.try_send(Err(error.into()));
            }
        }
        Ok(())
    }
}

pub fn run(selection: Selection<'_>, context: &Context) -> Result<()> {
    run_capture(selection, context).map_err(|error| {
        use windows::Win32::Foundation::{ERROR_DEVICE_NOT_CONNECTED, ERROR_DEVICE_REMOVED};
        if error
            .downcast_ref::<windows_core::Error>()
            .is_some_and(|error| {
                let code = error.code();
                code == MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED
                    || code == ERROR_DEVICE_NOT_CONNECTED.to_hresult()
                    || code == ERROR_DEVICE_REMOVED.to_hresult()
            })
            || (matches!(selection, Selection::Profile { .. })
                && !error.is::<DeviceUnavailable>()
                && !context.stop.load(Relaxed)
                && MediaFoundation::initialize()
                    .is_ok_and(|_runtime| profile_disconnected(selection)))
        {
            error.context(DeviceUnavailable("video device disconnected"))
        } else {
            error
        }
    })
}

fn profile_disconnected(selection: Selection<'_>) -> bool {
    let Selection::Profile { device, .. } = selection else {
        return false;
    };
    devices().is_ok_and(|devices| {
        devices
            .iter()
            .all(|candidate| device_id(candidate).is_ok_and(|id| id != device))
    })
}

fn run_capture(selection: Selection<'_>, context: &Context) -> Result<()> {
    let _runtime = MediaFoundation::initialize().context("initialize Media Foundation")?;
    let available = devices().context("enumerate Media Foundation video devices")?;
    let device = match selection {
        Selection::Index(index, _) => available.into_iter().nth(index),
        Selection::Profile { device, .. } => available
            .into_iter()
            .find(|candidate| device_id(candidate).is_ok_and(|id| id == device)),
    }
    .ok_or(DeviceUnavailable("selected video input is unavailable"))?;
    let label = name(&device)?;
    diagnostics::event(
        "media-foundation",
        format_args!(
            "Activating generation={} input={label:?}",
            context.generation
        ),
    );
    let source =
        CaptureSource::activate(&device).with_context(|| format!("open video device {label:?}"))?;
    let (completed, notifications) = mpsc::sync_channel(1);
    let ingress = Arc::new(OnceLock::new());
    let callback: IMFSourceReaderCallback = ReaderCallback {
        completed,
        ingress: ingress.clone(),
        generation: context.generation,
        reads: AtomicU64::new(0),
        events: AtomicU64::new(0),
    }
    .into();
    let reader = source
        .reader(Some(&callback))
        .context("create Media Foundation video reader")?;
    let (requested, effective, pitch, fallback_pitch, scan) = unsafe {
        reader
            .SetStreamSelection(ALL, false)
            .context("clear selected Media Foundation streams")?;
        reader
            .SetStreamSelection(VIDEO, true)
            .context("select Media Foundation video stream")?;
        let native = match selection {
            Selection::Index(_, index) => {
                reader.GetNativeMediaType(VIDEO, u32::try_from(index)?)?
            }
            Selection::Profile { mode, .. } => native_types(&reader)
                .find(|media| {
                    video_mode(media).is_ok_and(|candidate| profile_mode_key(&candidate) == mode)
                })
                .context("saved video mode is unavailable")?,
        };
        let requested = video_mode(&native)?;
        log_media_type(context.generation, "Native", &native);
        context.check_native_mode(&requested)?;
        reader
            .SetCurrentMediaType(VIDEO, None, &native)
            .with_context(|| format!("select Media Foundation video mode {requested}"))?;
        let current = reader
            .GetCurrentMediaType(VIDEO)
            .context("query negotiated Media Foundation video mode")?;
        log_media_type(context.generation, "Negotiated", &current);
        let effective = confirm_video_mode(&requested, video_mode(&current)?)?;
        let fallback_pitch = native_pitch(&native, &requested);
        (
            requested,
            effective,
            declared_pitch(&current).unwrap_or(fallback_pitch),
            fallback_pitch,
            media_scan(&current),
        )
    };
    diagnostics::event(
        "media-foundation",
        format_args!(
            "generation={} default_pitch={pitch} native_fallback_pitch={fallback_pitch}; requesting asynchronous video reads",
            context.generation
        ),
    );
    let _ = ingress.set(Ingress {
        publisher: context.publisher(effective.clone())?,
        default_pitch: AtomicI32::new(pitch),
        scan: AtomicI32::new(scan.0),
    });
    let ingress = ingress
        .get()
        .context("video sample receiver was not initialized")?;
    context.configured(label, &requested, effective.clone());

    let result = (|| {
        while !context.stop.load(Relaxed) {
            unsafe {
                reader
                    .ReadSample(VIDEO, 0, None, None, None, None)
                    .context("request Media Foundation video sample")?;
            }
            let mut next_wait_log = Instant::now() + Duration::from_secs(2);
            let mut next_presence_check = Instant::now() + Duration::from_secs(2);
            while !context.stop.load(Relaxed) {
                match notifications.recv_timeout(Duration::from_millis(100)) {
                    Ok(result) => {
                        if matches!(result?, ReadOutcome::CheckMediaType) {
                            let current = unsafe { reader.GetCurrentMediaType(VIDEO) }.context(
                                "recheck Media Foundation video mode after driver notification",
                            )?;
                            log_media_type(context.generation, "Changed", &current);
                            let confirmed = confirm_video_mode(&effective, video_mode(&current)?)?;
                            ensure!(
                                confirmed.pixel_aspect == effective.pixel_aspect
                                    && confirmed.color == effective.color,
                                "Media Foundation changed video metadata during capture; select the mode again"
                            );
                            ingress
                                .default_pitch
                                .store(declared_pitch(&current).unwrap_or(fallback_pitch), Relaxed);
                            ingress.scan.store(media_scan(&current).0, Relaxed);
                        }
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let now = Instant::now();
                        if now >= next_wait_log {
                            diagnostics::event(
                                "media-foundation",
                                format_args!(
                                    "generation={} waiting for asynchronous video callback",
                                    context.generation
                                ),
                            );
                            next_wait_log = now + Duration::from_secs(5);
                        }
                        if now >= next_presence_check
                            && matches!(selection, Selection::Profile { .. })
                        {
                            next_presence_check = now + Duration::from_secs(1);
                            if profile_disconnected(selection) {
                                return Err(DeviceUnavailable(
                                    "device removed while waiting for a frame",
                                )
                                .into());
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        bail!("Media Foundation callback disconnected")
                    }
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = unsafe { reader.Flush(VIDEO) } {
        diagnostics::event(
            "media-foundation",
            format_args!(
                "Could not flush generation={}: {error:?}",
                context.generation
            ),
        );
    }
    result
}

fn log_media_type(generation: u64, stage: &str, media: &IMFMediaType) {
    if diagnostics::enabled() {
        unsafe {
            diagnostics::event(
                "media-foundation",
                format_args!(
                    "{stage} media type generation={generation} mode={:?} subtype={:?} declared_pitch={:?} sample_bytes={:?} fixed_size={:?} interlace_mode={:?}",
                    video_mode(media),
                    media.GetGUID(&MF_MT_SUBTYPE).ok(),
                    declared_pitch(media),
                    media.GetUINT32(&MF_MT_SAMPLE_SIZE).ok(),
                    media.GetUINT32(&MF_MT_FIXED_SIZE_SAMPLES).ok(),
                    media.GetUINT32(&MF_MT_INTERLACE_MODE).ok(),
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progressive_mode_can_validate_frames_with_a_conflicting_interlace_flag() -> Result<()> {
        let _platform = MediaFoundation::initialize()?;
        unsafe {
            let sample = MFCreateSample()?;
            let scan = MFVideoInterlace_Progressive;
            assert!(!check_sample_scan(&sample, scan)?);
            sample.SetUINT32(&MFSampleExtension_Interlaced, 0)?;
            assert!(!check_sample_scan(&sample, scan)?);
            sample.SetUINT32(&MFSampleExtension_Interlaced, 1)?;
            assert!(check_sample_scan(&sample, scan)?);
            assert!(check_sample_scan(&sample, MFVideoInterlace_Unknown).is_err());
            for woven in [
                MFVideoInterlace_FieldInterleavedUpperFirst,
                MFVideoInterlace_FieldInterleavedLowerFirst,
                MFVideoInterlace_MixedInterlaceOrProgressive,
            ] {
                assert!(!check_sample_scan(&sample, woven)?);
            }
            assert!(check_sample_scan(&sample, MFVideoInterlace_FieldSingleUpper).is_err());
            sample.SetUINT32(&MFSampleExtension_RepeatFirstField, 1)?;
            assert!(check_sample_scan(&sample, scan).is_err());
            sample.SetUINT32(&MFSampleExtension_RepeatFirstField, 0)?;
            sample.SetUINT32(&MFSampleExtension_SingleField, 1)?;
            assert!(check_sample_scan(&sample, scan).is_err());
            assert!(
                check_sample_scan(&sample, MFVideoInterlace_FieldInterleavedUpperFirst).is_err()
            );
            sample.SetUINT32(&MFSampleExtension_Interlaced, 0)?;
            assert!(check_sample_scan(&sample, scan).is_err());
        }
        Ok(())
    }

    #[test]
    fn yuy2_linear_samples_use_native_pitch_and_accept_bottom_up_rows() -> Result<()> {
        let _platform = MediaFoundation::initialize()?;
        unsafe {
            let media = MFCreateMediaType()?;
            media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_YUY2)?;
            media.SetUINT64(&MF_MT_FRAME_SIZE, (1920 << 32) | 1080)?;
            media.SetUINT64(&MF_MT_FRAME_RATE, (60 << 32) | 1)?;
            media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT601.0 as u32)?;
            let mode = video_mode(&media)?;
            assert_eq!(mode.packing, Packing::Yuy2);
            assert_eq!(declared_pitch(&media), None);
            assert_eq!(native_pitch(&media, &mode), 3840);
            assert_eq!(
                linear_layout(&mode, 3840 * 1080 + 32, native_pitch(&media, &mode))?,
                (0, 3840)
            );
            media.SetUINT32(&MF_MT_DEFAULT_STRIDE, (-4096_i32) as u32)?;
            assert_eq!(native_pitch(&media, &mode), -4096);
            let length = 4096 * 1080;
            let (first_row, pitch) = linear_layout(&mode, length, -4096)?;
            assert_eq!((first_row, pitch), (4096 * 1079, -4096));
            let bytes = vec![0; length];
            assert!(raw_planes(&mode, &bytes, first_row, pitch)?[0].is_some());
            assert!(raw_planes(&mode, &bytes, first_row - 1, pitch).is_err());
        }
        Ok(())
    }

    #[test]
    fn reader_can_omit_sdr_metadata_but_cannot_change_the_selected_mode() -> Result<()> {
        let _platform = MediaFoundation::initialize()?;
        unsafe {
            let media = MFCreateMediaType()?;
            media.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            media.SetUINT64(&MF_MT_FRAME_SIZE, (1280 << 32) | 720)?;
            media.SetUINT64(&MF_MT_FRAME_RATE, (60 << 32) | 1)?;
            media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
            media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            let requested = video_mode(&media)?;
            media.DeleteItem(&MF_MT_VIDEO_NOMINAL_RANGE)?;
            media.DeleteItem(&MF_MT_YUV_MATRIX)?;
            media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (2 << 32) | 2)?;
            let confirmed = confirm_video_mode(&requested, video_mode(&media)?)?;
            assert_eq!(confirmed.color, requested.color);
            assert_eq!(confirmed.pixel_aspect, requested.pixel_aspect);
            media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_0_255.0 as u32)?;
            assert!(confirm_video_mode(&requested, video_mode(&media)?).is_err());
            media.DeleteItem(&MF_MT_VIDEO_NOMINAL_RANGE)?;
            media.SetUINT64(&MF_MT_FRAME_RATE, (60000 << 32) | 1001)?;
            assert!(confirm_video_mode(&requested, video_mode(&media)?).is_err());
        }
        Ok(())
    }

    #[test]
    fn media_type_requires_complete_p010_hdr_attributes() -> Result<()> {
        let _platform = MediaFoundation::initialize()?;
        unsafe {
            let media = MFCreateMediaType()?;
            media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_P010)?;
            media.SetUINT64(&MF_MT_FRAME_SIZE, (1280 << 32) | 720)?;
            media.SetUINT64(&MF_MT_FRAME_RATE, (60 << 32) | 1)?;
            media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT2020_10.0 as u32)?;
            for (transfer, attribute) in [
                (HdrTransfer::Pq, MFVideoTransFunc_2084),
                (HdrTransfer::Hlg, MFVideoTransFunc_HLG),
            ] {
                media.SetUINT32(&MF_MT_TRANSFER_FUNCTION, attribute.0 as u32)?;
                media.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT2020.0 as u32)?;
                let mode = video_mode(&media)?;
                assert_eq!(mode.color.hdr_transfer(), Some(transfer));
                media.DeleteItem(&MF_MT_VIDEO_PRIMARIES)?;
                assert!(video_mode(&media).is_err());
            }
        }
        Ok(())
    }
}
