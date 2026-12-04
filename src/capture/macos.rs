use std::{
    ptr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use dispatch2::DispatchQueue;
use objc2::{
    AnyThread, DefinedClass, define_class,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, ProtocolObject},
};
use objc2_av_foundation::*;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMFormatDescription, CMGetAttachment, CMSampleBuffer, CMTime, CMTimeFlags,
    CMVideoFormatDescriptionGetDimensions, kCMFormatDescriptionExtension_ChromaLocationTopField,
    kCMFormatDescriptionExtension_ColorPrimaries, kCMFormatDescriptionExtension_FieldCount,
    kCMFormatDescriptionExtension_PixelAspectRatio, kCMFormatDescriptionExtension_TransferFunction,
    kCMFormatDescriptionExtension_YCbCrMatrix,
    kCMFormatDescriptionKey_PixelAspectRatioHorizontalSpacing,
    kCMFormatDescriptionKey_PixelAspectRatioVerticalSpacing,
    kCMSampleBufferAttachmentKey_DroppedFrameReason,
    kCMSampleBufferDroppedFrameReason_Discontinuity,
    kCMSampleBufferDroppedFrameReason_FrameWasLate, kCMSampleBufferDroppedFrameReason_OutOfBuffers,
};
use objc2_core_video::*;
use objc2_foundation::{NSArray, NSDictionary, NSObject, NSObjectProtocol, NSString};

use super::{Context, DeviceModes, DeviceUnavailable, Selection, profile_mode_key};
use crate::{
    Event,
    metal_video::CapturedNv12,
    video::{
        Color, HdrTransfer, MAX_JPEG_BYTES, Matrix, Mode, Packing, Plane, Publisher, Range, Rate,
        Sample, SourceTime, VideoPath, check_p010_sdr,
    },
};

const NV12_LIMITED: u32 = u32::from_be_bytes(*b"420v");
const NV12_FULL: u32 = u32::from_be_bytes(*b"420f");
const YUY2: u32 = u32::from_be_bytes(*b"yuvs");
const UYVY: u32 = u32::from_be_bytes(*b"2vuy");
const JPEG: u32 = u32::from_be_bytes(*b"jpeg");
const MJPG: u32 = u32::from_be_bytes(*b"mjpg");

fn devices() -> Retained<NSArray<AVCaptureDevice>> {
    // The discovery API includes external UVC devices on macOS 14 and later.
    unsafe {
        let kinds = NSArray::from_slice(&[
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVCaptureDeviceTypeExternal,
        ]);
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &kinds,
            AVMediaTypeVideo,
            AVCaptureDevicePosition::Unspecified,
        )
        .devices()
    }
}

struct NativeMode {
    format: Retained<AVCaptureDeviceFormat>,
    code: u32,
    duration: CMTime,
    description: Retained<CMFormatDescription>,
}

impl NativeMode {
    fn mode(&self) -> Result<Mode> {
        let (packing, range) = match self.code {
            NV12_LIMITED => (Packing::Nv12, Range::Limited),
            NV12_FULL => (Packing::Nv12, Range::Full),
            YUY2 => (Packing::Yuy2, Range::Limited),
            UYVY => (Packing::Uyvy, Range::Limited),
            JPEG | MJPG => (Packing::Mjpeg, Range::Full),
            code if code == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange => {
                (Packing::P010, Range::Limited)
            }
            code if code == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange => {
                (Packing::P010, Range::Full)
            }
            _ => bail!("unsupported native video format"),
        };
        // The description comes from a video capture device format.
        let size = unsafe { CMVideoFormatDescriptionGetDimensions(&self.description) };
        if let Some(count) = unsafe {
            self.description
                .extension(kCMFormatDescriptionExtension_FieldCount)
        } {
            ensure!(
                count.downcast_ref::<CFNumber>().and_then(|n| n.as_i32()) == Some(1),
                "interlaced or unknown field layout"
            );
        }
        let mode = Mode {
            width: u32::try_from(size.width)?,
            height: u32::try_from(size.height)?,
            packing,
            rate: rate(self.duration)?,
            color: if packing == Packing::P010 {
                ColorAttachments::from_format(&self.description).describe(range)
            } else {
                Color {
                    range,
                    ..Color::default()
                }
            },
            pixel_aspect: pixel_aspect(&self.description)?,
        };
        mode.check()?;
        Ok(mode)
    }
}

fn pixel_aspect(description: &CMFormatDescription) -> Result<Option<(u32, u32)>> {
    // Core Media specifies a CFDictionary of CFStrings and numeric spacings for this extension.
    unsafe {
        let Some(value) = description.extension(kCMFormatDescriptionExtension_PixelAspectRatio)
        else {
            return Ok(None);
        };
        let dict = value
            .downcast::<CFDictionary>()
            .map_err(|_| anyhow!("invalid pixel aspect dictionary"))?;
        let dict = dict.cast_unchecked::<CFString, CFType>();
        let spacing = |key: &CFString| {
            dict.get(key)
                .and_then(|value| value.downcast_ref::<CFNumber>()?.as_i32())
                .and_then(|value| u32::try_from(value).ok())
                .filter(|&value| value > 0)
                .context("invalid pixel aspect spacing")
        };
        Ok(Some((
            spacing(kCMFormatDescriptionKey_PixelAspectRatioHorizontalSpacing)?,
            spacing(kCMFormatDescriptionKey_PixelAspectRatioVerticalSpacing)?,
        )))
    }
}

fn rate(duration: CMTime) -> Result<Rate> {
    ensure!(
        duration.flags.contains(CMTimeFlags::Valid) && duration.epoch == 0,
        "invalid frame duration"
    );
    Rate::new(
        u32::try_from(duration.timescale)?,
        u32::try_from(duration.value)?,
    )
}

fn modes(device: &AVCaptureDevice) -> Vec<NativeMode> {
    let mut modes = Vec::new();
    // Each duration is an endpoint advertised by this particular format.
    unsafe {
        for format in device.formats().iter() {
            let description = format.formatDescription();
            let code = description.media_sub_type();
            let mut durations = Vec::new();
            for range in format.videoSupportedFrameRateRanges().iter() {
                for duration in [range.minFrameDuration(), range.maxFrameDuration()] {
                    if !durations.iter().any(|other| duration.compare(*other) == 0) {
                        durations.push(duration);
                    }
                }
            }
            for duration in durations {
                modes.push(NativeMode {
                    format: format.clone(),
                    code,
                    duration,
                    description: description.clone(),
                });
            }
        }
    }
    modes
}

pub fn list() -> Result<()> {
    autoreleasepool(|_| {
        for (index, device) in devices().iter().enumerate() {
            let name = unsafe { device.localizedName() };
            println!("{index}  {name}");
            for (index, native) in modes(&device).iter().enumerate() {
                let raw = native.code.to_be_bytes();
                let size = unsafe { CMVideoFormatDescriptionGetDimensions(&native.description) };
                match native.mode() {
                    Ok(mode) => println!("  {index}  {mode}"),
                    Err(error) => println!(
                        "  {index}  {}×{} {} {} · indisponível ({error})",
                        size.width,
                        size.height,
                        String::from_utf8_lossy(&raw),
                        rate(native.duration)
                            .map_or_else(|_| "? fps".into(), |rate| rate.to_string()),
                    ),
                }
            }
        }
        Ok(())
    })
}

pub fn catalog(_active: Option<&DeviceModes>) -> Result<Vec<DeviceModes>> {
    Ok(autoreleasepool(|_| {
        devices()
            .iter()
            .map(|device| DeviceModes {
                id: unsafe { device.uniqueID() }.to_string(),
                name: unsafe { device.localizedName() }.to_string(),
                modes: modes(&device)
                    .iter()
                    .filter_map(|native| native.mode().ok())
                    .collect(),
            })
            .collect()
    }))
}

struct DelegateState {
    publisher: Publisher,
    code: u32,
    video_path: VideoPath,
    proxy: winit::event_loop::EventLoopProxy<Event>,
    failed: AtomicBool,
    metadata: OnceLock<(ColorAttachments, Arc<Color>)>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = DelegateState]
    struct VideoDelegate;

    unsafe impl NSObjectProtocol for VideoDelegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for VideoDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn capture_output(
            &self,
            _output: &AVCaptureOutput,
            buffer: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let arrival = Instant::now();
            let state = self.ivars();
            if state.failed.load(Relaxed) {
                return;
            }
            state.publisher.record_arrival(arrival);
            let result = state.publish(buffer, arrival);
            state.publisher.record_callback(arrival);
            if let Err(error) = result {
                state.publisher.metrics.invalid.fetch_add(1, Relaxed);
                state.failed.store(true, Relaxed);
                let _ = state.proxy.send_event(Event::VideoFailed(
                    state.publisher.generation(),
                    error.context("AVFoundation sample"),
                ));
            }
        }

        #[unsafe(method(captureOutput:didDropSampleBuffer:fromConnection:))]
        fn capture_dropped(
            &self,
            _output: &AVCaptureOutput,
            buffer: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let metrics = &self.ivars().publisher.metrics;
            metrics.native_drops.fetch_add(1, Relaxed);
            // The drop reason is a Core Media attachment on the sample supplied to this callback.
            let reason = unsafe {
                CMGetAttachment(
                    buffer,
                    kCMSampleBufferAttachmentKey_DroppedFrameReason,
                    ptr::null_mut(),
                )
            };
            let reason = reason
                .as_deref()
                .and_then(|value| value.downcast_ref::<CFString>());
            let counter = unsafe {
                match reason {
                    Some(value) if value == kCMSampleBufferDroppedFrameReason_FrameWasLate => {
                        &metrics.avfoundation_late
                    }
                    Some(value) if value == kCMSampleBufferDroppedFrameReason_OutOfBuffers => {
                        &metrics.avfoundation_out_of_buffers
                    }
                    Some(value) if value == kCMSampleBufferDroppedFrameReason_Discontinuity => {
                        &metrics.avfoundation_discontinuities
                    }
                    _ => &metrics.avfoundation_unknown_drops,
                }
            };
            counter.fetch_add(1, Relaxed);
        }
    }
);

#[derive(PartialEq)]
struct ColorAttachments {
    matrix: Option<CFRetained<CFString>>,
    primaries: Option<CFRetained<CFString>>,
    transfer: Option<CFRetained<CFString>>,
    chroma_location: Option<CFRetained<CFString>>,
}

impl ColorAttachments {
    fn from_format(format: &CMFormatDescription) -> Self {
        let get = |key| {
            unsafe { format.extension(key) }.and_then(|value| value.downcast::<CFString>().ok())
        };
        unsafe {
            Self {
                matrix: get(kCMFormatDescriptionExtension_YCbCrMatrix),
                primaries: get(kCMFormatDescriptionExtension_ColorPrimaries),
                transfer: get(kCMFormatDescriptionExtension_TransferFunction),
                chroma_location: get(kCMFormatDescriptionExtension_ChromaLocationTopField),
            }
        }
    }

    fn read(buffer: &CVPixelBuffer) -> Self {
        let get = |key| {
            unsafe { buffer.attachment(key, ptr::null_mut()) }
                .and_then(|value| value.downcast::<CFString>().ok())
        };
        // The keys are constant Core Video CFStrings and the attachment copies are retained.
        unsafe {
            Self {
                matrix: get(kCVImageBufferYCbCrMatrixKey),
                primaries: get(kCVImageBufferColorPrimariesKey),
                transfer: get(kCVImageBufferTransferFunctionKey),
                chroma_location: get(kCVImageBufferChromaLocationTopFieldKey),
            }
        }
    }

    fn describe(&self, range: Range) -> Color {
        let stringify =
            |value: &Option<CFRetained<CFString>>| value.as_ref().map(ToString::to_string);
        // Constant Core Video attachment values; equality is CFString content equality.
        let (matrix, hdr, bt2020, unsupported_transfer) = unsafe {
            let matrix = match self.matrix.as_deref() {
                Some(m) if m == kCVImageBufferYCbCrMatrix_ITU_R_709_2 => Matrix::Bt709,
                Some(m) if m == kCVImageBufferYCbCrMatrix_ITU_R_601_4 => Matrix::Bt601,
                Some(m) if m == kCVImageBufferYCbCrMatrix_ITU_R_2020 => Matrix::Bt2020Ncl,
                None => Matrix::Unknown,
                Some(_) => Matrix::Other,
            };
            let hdr = match self.transfer.as_deref() {
                Some(value) if value == kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ => {
                    Some(HdrTransfer::Pq)
                }
                Some(value) if value == kCVImageBufferTransferFunction_ITU_R_2100_HLG => {
                    Some(HdrTransfer::Hlg)
                }
                _ => None,
            };
            let unsupported = hdr.is_none()
                && self.transfer.as_deref().is_some_and(|value| {
                    value != kCVImageBufferTransferFunction_ITU_R_709_2
                        && value != kCVImageBufferTransferFunction_sRGB
                });
            let bt2020 = self.primaries.as_deref() == Some(kCVImageBufferColorPrimaries_ITU_R_2020);
            (matrix, hdr, bt2020, unsupported)
        };
        Color {
            range,
            matrix,
            unsupported_transfer,
            primaries: if bt2020 {
                Some("BT.2020".into())
            } else {
                stringify(&self.primaries)
            },
            transfer: hdr
                .map(|hdr| hdr.label().into())
                .or_else(|| stringify(&self.transfer)),
            chroma_location: stringify(&self.chroma_location),
        }
    }
}

struct ReadLock<'a>(&'a CVPixelBuffer);

impl Drop for ReadLock<'_> {
    fn drop(&mut self) {
        // Matches the successful read-only lock in publish.
        unsafe {
            CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly);
        }
    }
}

impl DelegateState {
    fn publish(&self, sample: &CMSampleBuffer, arrival: Instant) -> Result<()> {
        let time = unsafe { sample.presentation_time_stamp() };
        let timestamp =
            (time.flags.contains(CMTimeFlags::Valid) && time.timescale > 0).then_some(SourceTime {
                value: time.value,
                timescale: time.timescale,
                epoch: time.epoch,
                domain: "AVFoundation sample PTS",
            });
        if self.publisher.mode.packing == Packing::Mjpeg {
            return self.publish_jpeg(sample, timestamp, arrival);
        }
        // Retain the image independently of the borrowed CMSampleBuffer.
        let buffer = unsafe { sample.image_buffer() }.context("missing CVPixelBuffer")?;
        let width = CVPixelBufferGetWidth(&buffer);
        let height = CVPixelBufferGetHeight(&buffer);
        let mode = &self.publisher.mode;
        ensure!(
            CVPixelBufferGetPixelFormatType(&buffer) == self.code
                && width == mode.width as usize
                && height == mode.height as usize,
            "sample layout changed to {width}×{height}, FourCC 0x{:08x}",
            CVPixelBufferGetPixelFormatType(&buffer)
        );
        if mode.packing.is_biplanar() {
            ensure!(
                CVPixelBufferGetPlaneCount(&buffer) == 2
                    && CVPixelBufferGetWidthOfPlane(&buffer, 0) == width
                    && CVPixelBufferGetWidthOfPlane(&buffer, 1) == width / 2
                    && CVPixelBufferGetHeightOfPlane(&buffer, 0) == height
                    && CVPixelBufferGetHeightOfPlane(&buffer, 1) == height / 2,
                "bi-planar 4:2:0 dimensions changed"
            );
        } else {
            ensure!(!CVPixelBufferIsPlanar(&buffer), "expected packed 4:2:2");
        }
        let attachments = ColorAttachments::read(&buffer);
        let color = if let Some((first, color)) = self.metadata.get() {
            ensure!(*first == attachments, "sample color attachments changed");
            color.clone()
        } else {
            let color = attachments.describe(mode.color.range);
            ensure!(
                color.hdr_transfer() == mode.color.hdr_transfer(),
                "sample HDR transfer differs from negotiated video mode"
            );
            if mode.packing == Packing::P010 && color.hdr_transfer().is_none() {
                let bt709 = unsafe {
                    attachments.primaries.as_deref()
                        == Some(kCVImageBufferColorPrimaries_ITU_R_709_2)
                };
                check_p010_sdr(&color, bt709)?;
            }
            Mode {
                color: color.clone(),
                ..mode.clone()
            }
            .check()?;
            let color = Arc::new(color);
            let _ = self.metadata.set((attachments, color.clone()));
            color
        };
        if matches!(self.video_path, VideoPath::Iosurface) {
            let strides = [
                CVPixelBufferGetBytesPerRowOfPlane(&buffer, 0),
                CVPixelBufferGetBytesPerRowOfPlane(&buffer, 1),
            ];
            ensure!(
                strides.iter().all(|&stride| stride >= width),
                "invalid NV12 plane strides"
            );
            let image = CapturedNv12::new(buffer, self.publisher.metrics.clone(), arrival)?;
            self.publisher
                .publish_iosurface(image, strides, timestamp, color, arrival);
            return Ok(());
        }

        // AVFoundation guarantees base addresses and row lengths while the read lock is held.
        let status =
            unsafe { CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly) };
        ensure!(status == 0, "Core Video read lock failed ({status})");
        let lock = ReadLock(&buffer);
        let plane = |index: Option<usize>| -> Result<Plane<'_>> {
            let (base, stride, rows) = match index {
                Some(index) => (
                    CVPixelBufferGetBaseAddressOfPlane(lock.0, index),
                    CVPixelBufferGetBytesPerRowOfPlane(lock.0, index),
                    CVPixelBufferGetHeightOfPlane(lock.0, index),
                ),
                None => (
                    CVPixelBufferGetBaseAddress(lock.0),
                    CVPixelBufferGetBytesPerRow(lock.0),
                    height,
                ),
            };
            let len = stride
                .checked_mul(rows)
                .context("pixel buffer stride overflow")?;
            ensure!(
                !base.is_null() && len <= isize::MAX as usize,
                "invalid pixel buffer plane"
            );
            let bytes = unsafe { std::slice::from_raw_parts(base.cast::<u8>(), len) };
            Ok(Plane { bytes, stride })
        };
        let planes = if mode.packing.is_biplanar() {
            [Some(plane(Some(0))?), Some(plane(Some(1))?)]
        } else {
            [Some(plane(None)?), None]
        };
        self.publisher.publish(Sample {
            planes,
            timestamp,
            color: Some(color),
            arrival,
        })
    }

    fn publish_jpeg(
        &self,
        sample: &CMSampleBuffer,
        timestamp: Option<SourceTime>,
        arrival: Instant,
    ) -> Result<()> {
        unsafe {
            let format = sample
                .format_description()
                .context("missing JPEG format description")?;
            ensure!(
                format.media_sub_type() == self.code,
                "JPEG sample subtype changed"
            );
            ensure!(
                sample.num_samples() == 1,
                "expected one JPEG image per sample"
            );
            let block = sample
                .data_buffer()
                .context("missing compressed Core Media buffer")?;
            let length = block.data_length();
            let mut span = 0;
            let mut data = ptr::null_mut();
            if !(1..=MAX_JPEG_BYTES).contains(&length) {
                self.publisher.publish_jpeg(&[], timestamp, arrival);
            } else if block.data_pointer(0, &mut span, ptr::null_mut(), &mut data) == 0
                && span >= length
                && !data.is_null()
            {
                self.publisher.publish_jpeg(
                    std::slice::from_raw_parts(data.cast::<u8>(), length),
                    timestamp,
                    arrival,
                );
            } else {
                let mut bytes = vec![0u8; length];
                let destination = ptr::NonNull::new(bytes.as_mut_ptr().cast()).unwrap();
                let status = block.copy_data_bytes(0, length, destination);
                ensure!(status == 0, "cannot read JPEG sample ({status})");
                self.publisher
                    .metrics
                    .cpu_copy_bytes
                    .fetch_add(length as u64, Relaxed);
                self.publisher.publish_jpeg(&bytes, timestamp, arrival);
            }
        }
        Ok(())
    }
}

struct ConfigurationLock<'a>(&'a AVCaptureDevice);

impl Drop for ConfigurationLock<'_> {
    fn drop(&mut self) {
        // The capture worker owns the device configuration lock.
        unsafe {
            self.0.unlockForConfiguration();
        }
    }
}

pub fn run(selection: Selection<'_>, context: &Context) -> Result<()> {
    autoreleasepool(|_| {
        start(selection, context).map_err(|error| {
            if !error.is::<DeviceUnavailable>()
                && !context.stop.load(Relaxed)
                && let Selection::Profile { device, .. } = selection
                && !devices()
                    .iter()
                    .any(|candidate| unsafe { candidate.uniqueID() }.to_string() == device)
            {
                error.context(DeviceUnavailable("dispositivo de vídeo desconectado"))
            } else {
                error
            }
        })
    })
}

fn start(selection: Selection<'_>, context: &Context) -> Result<()> {
    let available = devices();
    let (device, selected) = match selection {
        Selection::Index(device_index, mode_index) => {
            let device = available
                .iter()
                .nth(device_index)
                .context("video device index not found")?;
            let mode = modes(&device)
                .into_iter()
                .nth(mode_index)
                .context("video mode index not found")?;
            (device, mode)
        }
        Selection::Profile { device, mode } => {
            let device = available
                .iter()
                .find(|candidate| unsafe { candidate.uniqueID() }.to_string() == device)
                .ok_or(DeviceUnavailable("entrada de vídeo salva indisponível"))?;
            let mode = modes(&device)
                .into_iter()
                .find(|native| {
                    native
                        .mode()
                        .is_ok_and(|candidate| profile_mode_key(&candidate) == mode)
                })
                .context("saved video mode is unavailable")?;
            (device, mode)
        }
    };
    let requested = selected.mode()?;
    context.check_native_mode(&requested)?;
    ensure!(
        !matches!(context.video_path, VideoPath::Iosurface) || requested.packing == Packing::Nv12,
        "iosurface requires a native NV12 mode; selected {requested}"
    );
    if !crate::permission::authorize(unsafe { AVMediaTypeVideo }, "camera", || {
        context.stop.load(Relaxed)
    })? {
        return Ok(());
    }

    // The capture worker owns session configuration. Only the delegate is called on the serial queue.
    unsafe {
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
            .map_err(|error| anyhow!("create video input: {error}"))?;
        let session = AVCaptureSession::new();
        let output = AVCaptureVideoDataOutput::new();
        // An empty videoSettings dictionary requests device-native samples.
        let native_output = NSDictionary::<NSString, AnyObject>::new();
        output.setVideoSettings(Some(&native_output));
        output.setAlwaysDiscardsLateVideoFrames(true);
        ensure!(session.canAddInput(&input), "cannot attach video input");
        session.addInput(&input);
        ensure!(session.canAddOutput(&output), "cannot attach video output");
        session.addOutput(&output);
        // For resolutions with an exact preset, start the capture graph at that size.
        let preset = match (requested.width, requested.height) {
            (640, 480) => Some(AVCaptureSessionPreset640x480),
            (1280, 720) => Some(AVCaptureSessionPreset1280x720),
            (1920, 1080) => Some(AVCaptureSessionPreset1920x1080),
            (3840, 2160) => Some(AVCaptureSessionPreset3840x2160),
            _ => None,
        };
        if let Some(preset) = preset.filter(|preset| session.canSetSessionPreset(preset)) {
            session.setSessionPreset(preset);
        }
        let queue = DispatchQueue::new("playport.video", None);
        let delegate = VideoDelegate::alloc().set_ivars(DelegateState {
            publisher: context.publisher(requested.clone())?,
            code: selected.code,
            video_path: context.video_path,
            proxy: context.proxy.clone(),
            failed: AtomicBool::default(),
            metadata: OnceLock::new(),
        });
        let delegate: Retained<VideoDelegate> = objc2::msg_send![super(delegate), init];

        // No delegate can see samples until the effective mode is checked.
        session.startRunning();
        let result = (|| {
            ensure!(session.isRunning(), "AVFoundation session did not start");
            // Startup can apply a session preset. Apply the selected native mode
            // to the running session before connecting the delegate.
            device
                .lockForConfiguration()
                .map_err(|error| anyhow!("lock camera configuration: {error}"))?;
            let _configuration_lock = ConfigurationLock(&device);
            session.beginConfiguration();
            device.setActiveFormat(&selected.format);
            device.setActiveVideoMinFrameDuration(selected.duration);
            device.setActiveVideoMaxFrameDuration(selected.duration);
            session.commitConfiguration();

            let connection = output
                .connectionWithMediaType(
                    AVMediaTypeVideo.context("AVFoundation video media type is unavailable")?,
                )
                .context("no video connection")?;
            if connection.isVideoMirroringSupported() {
                connection.setAutomaticallyAdjustsVideoMirroring(false);
                connection.setVideoMirrored(false);
            }
            let active = device.activeFormat();
            let duration = device.activeVideoMinFrameDuration();
            let negotiated = NativeMode {
                code: active.formatDescription().media_sub_type(),
                description: active.formatDescription(),
                duration,
                format: active.clone(),
            };
            let effective = negotiated.mode()?;
            ensure!(
                active == selected.format
                    && effective.color == requested.color
                    && effective.rate == requested.rate
                    && rate(device.activeVideoMaxFrameDuration())? == requested.rate,
                "driver selected a different mode: {requested} -> {effective}"
            );
            context.configured(device.localizedName().to_string(), &requested, effective);
            output.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&queue),
            );
            while !context.stop.load(Relaxed) && !delegate.ivars().failed.load(Relaxed) {
                if !device.isConnected() || !session.isRunning() {
                    return Err(DeviceUnavailable(
                        "dispositivo desconectado ou sessão de captura interrompida",
                    )
                    .into());
                }
                thread::sleep(Duration::from_millis(100));
            }
            Ok(())
        })();
        output.setSampleBufferDelegate_queue(None, None);
        session.stopRunning();
        queue.exec_sync(|| {});
        result
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_media::{
        CMVideoFormatDescriptionCreate, kCMFormatDescriptionColorPrimaries_ITU_R_2020,
        kCMFormatDescriptionTransferFunction_ITU_R_2100_HLG,
        kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ,
        kCMFormatDescriptionYCbCrMatrix_ITU_R_2020,
    };

    use super::*;

    #[test]
    fn core_media_format_extensions_identify_both_hdr_transfers() -> Result<()> {
        unsafe {
            for (transfer, attachment) in [
                (
                    HdrTransfer::Pq,
                    kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ,
                ),
                (
                    HdrTransfer::Hlg,
                    kCMFormatDescriptionTransferFunction_ITU_R_2100_HLG,
                ),
            ] {
                let extensions = CFDictionary::from_slices(
                    &[
                        kCMFormatDescriptionExtension_YCbCrMatrix,
                        kCMFormatDescriptionExtension_ColorPrimaries,
                        kCMFormatDescriptionExtension_TransferFunction,
                    ],
                    &[
                        kCMFormatDescriptionYCbCrMatrix_ITU_R_2020,
                        kCMFormatDescriptionColorPrimaries_ITU_R_2020,
                        attachment,
                    ],
                );
                let mut raw = ptr::null();
                let status = CMVideoFormatDescriptionCreate(
                    None,
                    kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
                    1280,
                    720,
                    Some(extensions.as_opaque()),
                    ptr::NonNull::from(&mut raw),
                );
                ensure!(status == 0, "Core Media format creation failed ({status})");
                let format = CFRetained::from_raw(
                    ptr::NonNull::new(raw.cast_mut()).context("missing Core Media format")?,
                );
                let color = ColorAttachments::from_format(&format).describe(Range::Limited);
                assert_eq!(color.hdr_transfer(), Some(transfer));
                assert_eq!(color.matrix, Matrix::Bt2020Ncl);
                assert_eq!(color.primaries.as_deref(), Some("BT.2020"));
                assert!(!color.unsupported_transfer);
            }
        }
        Ok(())
    }
}
