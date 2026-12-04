#![allow(non_snake_case, non_upper_case_globals)]

use std::{
    ptr,
    sync::{Arc, OnceLock, atomic::Ordering::Relaxed, mpsc},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use windows::Win32::{
    Media::MediaFoundation::*,
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
};
use windows_core::{GUID, HRESULT, Interface, PWSTR, Ref, implement};

use super::{Context, DeviceModes, DeviceUnavailable, Selection, profile_mode_key};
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
    devices()?
        .iter()
        .map(|device| {
            let id = device_id(device)?;
            let name = name(device)?;
            if let Some(known) = active.filter(|known| known.id == id) {
                // Probing an already-open camera can fail with exclusive drivers.
                return Ok(DeviceModes {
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
                .unwrap_or_default();
            Ok(DeviceModes { id, name, modes })
        })
        .collect()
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
        let scan = media.GetUINT32(&MF_MT_INTERLACE_MODE).unwrap_or_default();
        ensure!(
            scan == 0 || scan == MFVideoInterlace_Progressive.0 as u32,
            "interlaced or mixed scan mode"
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

pub fn list() -> Result<()> {
    let _runtime = MediaFoundation::initialize()?;
    for (index, device) in devices()?.iter().enumerate() {
        println!("{index}  {}", name(device)?);
        let source = match CaptureSource::activate(device) {
            Ok(source) => source,
            Err(error) => {
                println!("  enumeração indisponível ({error:#})");
                continue;
            }
        };
        let reader = match source.reader(None) {
            Ok(reader) => reader,
            Err(error) => {
                println!("  enumeração indisponível ({error:#})");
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
                            "  {index}  {width}×{height} {}/{} fps · indisponível ({error})",
                            rate.0, rate.1
                        );
                    }
                },
                Err(error) if error.code() == MF_E_NO_MORE_TYPES => break,
                Err(error) => {
                    println!("  enumeração interrompida ({error})");
                    break;
                }
            }
        }
    }
    Ok(())
}

struct Ingress {
    publisher: Publisher,
    default_stride: Option<usize>,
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
    fn publish(&self, sample: &IMFSample, value: i64, arrival: Instant) -> Result<()> {
        let timestamp = Some(SourceTime {
            value,
            timescale: 10_000_000,
            epoch: 0,
            domain: "MF Source Reader stream PTS",
        });
        // Validate the driver-owned sample before the source reader may recycle it.
        unsafe {
            ensure!(
                sample.GetUINT32(&MFSampleExtension_Interlaced).unwrap_or(0) == 0,
                "interlaced sample"
            );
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
                buffer.Lock(&mut start, None, Some(&mut length))?;
                let _lock = BufferLock::Linear(&buffer);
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
            ensure!(
                sample.GetBufferCount()? == 1,
                "expected one contiguous raw sample buffer"
            );
            let buffer = sample.GetBufferByIndex(0)?;
            let two_dimensional = buffer.cast::<IMF2DBuffer2>().ok();
            let mut length = 0;
            let mut scanline = ptr::null_mut();
            let mut start = ptr::null_mut();
            let (stride, _lock) = if let Some(buffer) = &two_dimensional {
                let mut pitch = 0;
                buffer.Lock2DSize(
                    MF2DBuffer_LockFlags_Read,
                    &mut scanline,
                    &mut pitch,
                    &mut start,
                    &mut length,
                )?;
                let lock = BufferLock::TwoDimensional(buffer);
                ensure!(pitch > 0, "unsupported negative or zero YUV pitch");
                (pitch as usize, lock)
            } else {
                buffer.Lock(&mut start, None, Some(&mut length))?;
                let lock = BufferLock::Linear(&buffer);
                scanline = start;
                let sizes = self.publisher.mode.plane_sizes();
                let tight: usize = sizes.iter().map(|(row, rows)| row * rows).sum();
                let stride = if length as usize == tight {
                    sizes[0].0
                } else {
                    self.default_stride
                        .context("non-tight sample without a declared pitch")?
                };
                (stride, lock)
            };

            let offset = scanline
                .addr()
                .checked_sub(start.addr())
                .context("invalid scanline offset")?;
            ensure!(
                !start.is_null()
                    && offset < length as usize
                    && length as usize <= isize::MAX as usize,
                "invalid sample allocation bounds"
            );
            let bytes = std::slice::from_raw_parts(start, length as usize);
            let bytes = &bytes[offset..];
            let planes = if self.publisher.mode.packing.is_biplanar() {
                let boundary = stride
                    .checked_mul(self.publisher.mode.height as usize)
                    .context("stride overflow")?;
                let (y, uv) = bytes
                    .split_at_checked(boundary)
                    .context("missing bi-planar chroma plane")?;
                [
                    Some(Plane { bytes: y, stride }),
                    Some(Plane { bytes: uv, stride }),
                ]
            } else {
                [Some(Plane { bytes, stride }), None]
            };
            self.publisher.publish(Sample {
                planes,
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
    completed: mpsc::SyncSender<Result<()>>,
}

impl IMFSourceReaderCallback_Impl for ReaderCallback_Impl {
    fn OnReadSample(
        &self,
        status: HRESULT,
        _stream: u32,
        flags: u32,
        timestamp: i64,
        sample: Ref<'_, IMFSample>,
    ) -> windows_core::Result<()> {
        let arrival = Instant::now();
        let result = (|| {
            status.ok()?;
            let ingress = self
                .ingress
                .get()
                .context("sample arrived before mode confirmation")?;
            let has = |flag: MF_SOURCE_READER_FLAG| flags & flag.0 as u32 != 0;
            ensure!(
                !has(MF_SOURCE_READERF_ERROR) && !has(MF_SOURCE_READERF_ENDOFSTREAM),
                "Media Foundation stream stopped ({flags:#x})"
            );
            ensure!(
                !has(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED)
                    && !has(MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED),
                "Media Foundation reported a change of video mode ({flags:#x}); enumerate the device again"
            );
            if has(MF_SOURCE_READERF_STREAMTICK) {
                ingress.publisher.metrics.native_drops.fetch_add(1, Relaxed);
            }
            if let Some(sample) = sample.as_ref() {
                ingress.publisher.record_arrival(arrival);
                let result = ingress.publish(sample, timestamp, arrival);
                ingress.publisher.record_callback(arrival);
                if result.is_err() {
                    ingress.publisher.metrics.invalid.fetch_add(1, Relaxed);
                }
                result?;
            }
            Ok(())
        })();
        let _ = self.completed.try_send(result);
        Ok(())
    }

    fn OnFlush(&self, _: u32) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnEvent(&self, _: u32, event: Ref<'_, IMFMediaEvent>) -> windows_core::Result<()> {
        if let Some(event) = event.as_ref() {
            // Error events can arrive even when no sample is available.
            if let Err(error) = unsafe { event.GetStatus() }.and_then(|status| status.ok()) {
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
            error.context(DeviceUnavailable("dispositivo de vídeo desconectado"))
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
    let _runtime = MediaFoundation::initialize()?;
    let available = devices()?;
    let device = match selection {
        Selection::Index(index, _) => available.into_iter().nth(index),
        Selection::Profile { device, .. } => available
            .into_iter()
            .find(|candidate| device_id(candidate).is_ok_and(|id| id == device)),
    }
    .ok_or(DeviceUnavailable(
        "entrada de vídeo selecionada indisponível",
    ))?;
    let label = name(&device)?;
    let source = CaptureSource::activate(&device)?;
    let (completed, notifications) = mpsc::sync_channel(1);
    let ingress = Arc::new(OnceLock::new());
    let callback: IMFSourceReaderCallback = ReaderCallback {
        completed,
        ingress: ingress.clone(),
    }
    .into();
    let reader = source.reader(Some(&callback))?;
    let (requested, effective, stride) = unsafe {
        reader.SetStreamSelection(ALL, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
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
        context.check_native_mode(&requested)?;
        reader.SetCurrentMediaType(VIDEO, None, &native)?;
        let current = reader.GetCurrentMediaType(VIDEO)?;
        let effective = video_mode(&current)?;
        ensure!(
            requested.width == effective.width
                && requested.height == effective.height
                && requested.packing == effective.packing
                && requested.rate == effective.rate
                && requested.pixel_aspect == effective.pixel_aspect
                && requested.color == effective.color,
            "Media Foundation negotiated a different mode: {requested} -> {effective}"
        );
        let stride = current
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .ok()
            .and_then(|value| usize::try_from(value as i32).ok())
            .filter(|stride| *stride != 0);
        (requested, effective, stride)
    };
    let _ = ingress.set(Ingress {
        publisher: context.publisher(effective.clone())?,
        default_stride: stride,
    });
    context.configured(label, &requested, effective);

    let result = (|| {
        while !context.stop.load(Relaxed) {
            unsafe {
                reader.ReadSample(VIDEO, 0, None, None, None, None)?;
            }
            let mut next_presence_check = Instant::now() + Duration::from_secs(2);
            while !context.stop.load(Relaxed) {
                match notifications.recv_timeout(Duration::from_millis(100)) {
                    Ok(result) => {
                        result?;
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let now = Instant::now();
                        if now >= next_presence_check
                            && matches!(selection, Selection::Profile { .. })
                        {
                            next_presence_check = now + Duration::from_secs(1);
                            if profile_disconnected(selection) {
                                return Err(DeviceUnavailable(
                                    "dispositivo removido durante a espera por um quadro",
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
    unsafe {
        let _ = reader.Flush(VIDEO);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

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
