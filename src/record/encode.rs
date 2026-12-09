//! Media Foundation encoders: H.264 or HEVC on the GPU's encoder (NVENC,
//! AMF or Quick Sync, all behind the same transform interface) or Windows'
//! own software encoder, and AAC. Hardware transforms are asynchronous and ask
//! for input through events; software ones are driven call by call. `Mft`
//! hides the difference.

use std::{collections::VecDeque, mem::ManuallyDrop, ptr, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
            Variant::VARIANT,
        },
    },
    core::{GUID, Interface},
};

/// Keeps COM and Media Foundation started on the current thread.
pub struct MediaFoundation(());

impl MediaFoundation {
    pub fn start() -> Result<Self> {
        // SAFETY: balanced by Drop on this same thread.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
                CoUninitialize();
                return Err(error.into());
            }
        }
        Ok(Self(()))
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: every Media Foundation object of this thread is released.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

/// An encoded sample: its bytes and presentation time in 100 ns units.
pub struct Output {
    pub data: Vec<u8>,
    pub time: i64,
}

pub struct Mft {
    transform: IMFTransform,
    events: Option<IMFMediaEventGenerator>,
    /// Inputs an asynchronous transform asked for and has not had yet.
    wanted: u32,
    waiting: VecDeque<IMFSample>,
    provides_samples: bool,
    output_size: u32,
    drained: bool,
    /// Inputs dropped because the encoder fell behind.
    pub dropped: u64,
    pub name: String,
    pub hardware: bool,
}

impl Mft {
    fn activate(activate: &IMFActivate) -> Result<Self> {
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let name = string_attribute(activate, &MFT_FRIENDLY_NAME_Attribute)
                .unwrap_or_else(|| "Media Foundation encoder".into());
            let hardware = string_attribute(activate, &MFT_ENUM_HARDWARE_URL_Attribute).is_some();
            Self::new(transform, name, hardware)
        }
    }

    fn new(transform: IMFTransform, name: String, hardware: bool) -> Result<Self> {
        // SAFETY: as above.
        unsafe {
            let asynchronous = transform
                .GetAttributes()
                .ok()
                .and_then(|attributes| attributes.GetUINT32(&MF_TRANSFORM_ASYNC).ok())
                .is_some_and(|value| value != 0);
            let events = if asynchronous {
                transform
                    .GetAttributes()?
                    .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                Some(transform.cast::<IMFMediaEventGenerator>()?)
            } else {
                None
            };
            Ok(Self {
                transform,
                events,
                wanted: 0,
                waiting: VecDeque::new(),
                provides_samples: false,
                output_size: 0,
                drained: false,
                dropped: 0,
                name,
                hardware,
            })
        }
    }

    fn begin(&mut self) -> Result<()> {
        // SAFETY: as above.
        unsafe {
            self.read_stream_info()?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }
        Ok(())
    }

    fn read_stream_info(&mut self) -> Result<()> {
        // SAFETY: as above.
        let info = unsafe { self.transform.GetOutputStreamInfo(0)? };
        let flags = info.dwFlags;
        self.provides_samples = flags
            & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                as u32
            != 0;
        self.output_size = info.cbSize.max(1 << 16);
        Ok(())
    }

    /// Hands one input over, then collects whatever came out.
    pub fn push(&mut self, sample: IMFSample, out: &mut impl FnMut(Output)) -> Result<()> {
        if self.events.is_some() {
            // An encoder that stops asking is not fed without bound.
            if self.waiting.len() >= 4 {
                self.waiting.pop_front();
                self.dropped += 1;
            }
            self.waiting.push_back(sample);
            return self.poll(out);
        }
        // SAFETY: as above.
        unsafe {
            match self.transform.ProcessInput(0, &sample, 0) {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    while self.take_output(out)? {}
                    self.transform.ProcessInput(0, &sample, 0)?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        while self.take_output(out)? {}
        Ok(())
    }

    /// Whether the transform asks for input through events.
    pub fn is_async(&self) -> bool {
        self.events.is_some()
    }

    /// Inputs handed over and not yet taken by the transform.
    #[cfg(test)]
    pub fn pending(&self) -> usize {
        self.waiting.len()
    }

    /// Handles what an asynchronous transform asked for meanwhile.
    pub fn poll(&mut self, out: &mut impl FnMut(Output)) -> Result<()> {
        let Some(events) = self.events.clone() else {
            return Ok(());
        };
        loop {
            // Inputs it asked for earlier go in first.
            while self.wanted > 0
                && let Some(sample) = self.waiting.pop_front()
            {
                self.wanted -= 1;
                // SAFETY: as above.
                unsafe { self.transform.ProcessInput(0, &sample, 0)? };
            }
            // SAFETY: as above.
            let event = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                Err(error) => return Err(error.into()),
            };
            // SAFETY: as above.
            let kind = unsafe { event.GetType()? };
            let kind = MF_EVENT_TYPE(kind as i32);
            if kind == METransformNeedInput {
                self.wanted += 1;
            } else if kind == METransformHaveOutput {
                self.take_output(out)?;
            } else if kind == METransformDrainComplete {
                self.drained = true;
            }
        }
        Ok(())
    }

    /// Ends the stream and collects the last outputs.
    pub fn finish(&mut self, out: &mut impl FnMut(Output)) -> Result<()> {
        // SAFETY: as above.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        if self.events.is_none() {
            while self.take_output(out)? {}
            return Ok(());
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !self.drained && std::time::Instant::now() < deadline {
            self.poll(out)?;
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    /// Takes one output. Returns false when the transform needs more input.
    fn take_output(&mut self, out: &mut impl FnMut(Output)) -> Result<bool> {
        let sample = if self.provides_samples {
            None
        } else {
            Some(new_sample(self.output_size)?)
        };
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0;
        // SAFETY: the buffer owns its sample and events; both are released
        // below whatever the result.
        let result = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
        let [buffer] = &mut buffers;
        // SAFETY: taken once each.
        let sample = unsafe { ManuallyDrop::take(&mut buffer.pSample) };
        unsafe { ManuallyDrop::drop(&mut buffer.pEvents) };
        match result {
            Ok(()) => {
                if let Some(sample) = sample {
                    out(read_sample(&sample)?);
                }
                Ok(true)
            }
            Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(false),
            Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                // SAFETY: as above.
                unsafe {
                    let kind = self.transform.GetOutputAvailableType(0, 0)?;
                    self.transform.SetOutputType(0, &kind, 0)?;
                }
                self.read_stream_info()?;
                Ok(true)
            }
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for Mft {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Some(events) = &self.events
                && let Ok(shutdown) = events.cast::<IMFShutdown>()
            {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

fn string_attribute(activate: &IMFActivate, key: &GUID) -> Option<String> {
    let mut raw = windows::core::PWSTR::null();
    let mut length = 0;
    // SAFETY: the string is allocated by Media Foundation and freed here.
    unsafe {
        activate
            .GetAllocatedString(key, &mut raw, &mut length)
            .ok()?;
        let value = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        value
    }
}

fn new_sample(size: u32) -> Result<IMFSample> {
    // SAFETY: plain Media Foundation constructors.
    unsafe {
        let sample = MFCreateSample()?;
        let buffer = MFCreateMemoryBuffer(size)?;
        sample.AddBuffer(&buffer)?;
        Ok(sample)
    }
}

/// A sample holding a copy of `data`, at `time` for `duration`, both in
/// 100 ns units.
pub fn sample(data: &[u8], time: i64, duration: i64) -> Result<IMFSample> {
    // SAFETY: the buffer is locked for the length it was created with.
    unsafe {
        let buffer = MFCreateMemoryBuffer(data.len() as u32)?;
        let mut bytes = ptr::null_mut();
        buffer.Lock(&mut bytes, None, None)?;
        ptr::copy_nonoverlapping(data.as_ptr(), bytes, data.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(data.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time)?;
        sample.SetSampleDuration(duration)?;
        Ok(sample)
    }
}

fn read_sample(sample: &IMFSample) -> Result<Output> {
    // SAFETY: the buffer is read while locked.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut bytes = ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&mut bytes, None, Some(&mut length))?;
        let data = std::slice::from_raw_parts(bytes, length as usize).to_vec();
        buffer.Unlock()?;
        Ok(Output {
            data,
            time: sample.GetSampleTime().unwrap_or(0),
        })
    }
}

/// The encoder transforms that turn `input` into `output`, hardware or
/// software, best first.
fn candidates(
    category: GUID,
    input: GUID,
    output: GUID,
    hardware: bool,
) -> Result<Vec<IMFActivate>> {
    let major = if category == MFT_CATEGORY_AUDIO_ENCODER {
        MFMediaType_Audio
    } else {
        MFMediaType_Video
    };
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: major,
        guidSubtype: input,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: major,
        guidSubtype: output,
    };
    let flags = if hardware {
        MFT_ENUM_FLAG_HARDWARE
    } else {
        MFT_ENUM_FLAG_SYNCMFT
    } | MFT_ENUM_FLAG_SORTANDFILTER;
    let mut raw = ptr::null_mut();
    let mut count = 0;
    // SAFETY: Media Foundation allocates the array; each interface is moved
    // out once and the array is freed.
    unsafe {
        MFTEnumEx(
            category,
            flags,
            Some(&input),
            Some(&output),
            &mut raw,
            &mut count,
        )?;
        if raw.is_null() {
            return Ok(Vec::new());
        }
        let list = std::slice::from_raw_parts_mut(raw, count as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(raw.cast()));
        Ok(list)
    }
}

/// What the video encoder is asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoSettings {
    /// The codec wanted; HEVC falls back to H.264 when no encoder takes it.
    pub codec: super::Codec,
    pub width: u32,
    pub height: u32,
    /// Frames per second as a fraction.
    pub rate: (u32, u32),
    pub bitrate: u32,
    /// H.264 primaries, transfer and matrix codes, and full range.
    pub color: ((u16, u16, u16), bool),
    /// Only Windows' software encoder.
    pub software: bool,
}

pub struct VideoEncoder {
    pub mft: Mft,
    /// The codec it encodes, which may be H.264 when HEVC was asked for.
    pub codec: super::Codec,
    api: Option<ICodecAPI>,
}

impl VideoEncoder {
    /// The first encoder that accepts the settings: the GPU's, then the
    /// software one. HEVC that no encoder takes falls back to H.264, at
    /// H.264's bitrate.
    pub fn new(settings: &VideoSettings) -> Result<Self> {
        use super::Codec;
        let mut failures = Vec::new();
        let codecs: &[Codec] = match settings.codec {
            Codec::Hevc => &[Codec::Hevc, Codec::H264],
            Codec::H264 => &[Codec::H264],
        };
        for &codec in codecs {
            let mut settings = settings.clone();
            if codec != settings.codec {
                settings.bitrate = settings.bitrate / 2 * 3;
                settings.codec = codec;
            }
            let subtype = match codec {
                Codec::H264 => MFVideoFormat_H264,
                Codec::Hevc => MFVideoFormat_HEVC,
            };
            for hardware in [true, false] {
                if hardware && settings.software {
                    continue;
                }
                let list = candidates(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    MFVideoFormat_NV12,
                    subtype,
                    hardware,
                )?;
                for activate in list {
                    let result =
                        Mft::activate(&activate).and_then(|mft| Self::configure(mft, &settings));
                    // SAFETY: a failed transform is released before the next.
                    unsafe {
                        if result.is_err() {
                            let _ = activate.ShutdownObject();
                        }
                    }
                    match result {
                        Ok(encoder) => return Ok(encoder),
                        Err(error) => failures.push(format!("{error:#}")),
                    }
                }
            }
        }
        bail!(
            "no video encoder accepted the format ({})",
            failures.join("; ")
        )
    }

    fn configure(mut mft: Mft, settings: &VideoSettings) -> Result<Self> {
        let api = mft.transform.cast::<ICodecAPI>().ok();
        let fps = settings.rate.0.div_ceil(settings.rate.1.max(1)).max(1);
        if let Some(codec) = &api {
            // Best effort: each encoder supports its own subset.
            let set = |key: &GUID, value: VARIANT| {
                // SAFETY: a plain property write.
                let _ = unsafe { codec.SetValue(key, &value) };
            };
            set(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(2u32));
            set(
                &CODECAPI_AVEncCommonMeanBitRate,
                VARIANT::from(settings.bitrate),
            );
            set(
                &CODECAPI_AVEncCommonMaxBitRate,
                VARIANT::from(settings.bitrate / 2 * 3),
            );
            set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps));
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
            set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));
        }
        let ((primaries, transfer, matrix), full) = settings.color;
        // SAFETY: media types are built and handed to the transform.
        unsafe {
            let output = MFCreateMediaType()?;
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            let (subtype, profile) = match settings.codec {
                super::Codec::H264 => (MFVideoFormat_H264, eAVEncH264VProfile_High.0),
                super::Codec::Hevc => (MFVideoFormat_HEVC, eAVEncH265VProfile_Main_420_8.0),
            };
            output.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, settings.bitrate)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
            output.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, fps)?;
            video_type(&output, settings)?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            video_type(&input, settings)?;
            for kind in [&output, &input] {
                kind.SetUINT32(
                    &MF_MT_VIDEO_NOMINAL_RANGE,
                    if full {
                        MFNominalRange_0_255.0 as u32
                    } else {
                        MFNominalRange_16_235.0 as u32
                    },
                )?;
                let bt601 = matrix == 6;
                kind.SetUINT32(
                    &MF_MT_YUV_MATRIX,
                    if bt601 {
                        MFVideoTransferMatrix_BT601.0 as u32
                    } else {
                        MFVideoTransferMatrix_BT709.0 as u32
                    },
                )?;
                kind.SetUINT32(
                    &MF_MT_VIDEO_PRIMARIES,
                    if primaries == 6 {
                        MFVideoPrimaries_SMPTE170M.0 as u32
                    } else {
                        MFVideoPrimaries_BT709.0 as u32
                    },
                )?;
                // BT.601 and BT.709 share the transfer function.
                let _ = transfer;
                kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            }
            mft.transform
                .SetOutputType(0, &output, 0)
                .with_context(|| format!("{}: output type", mft.name))?;
            mft.transform
                .SetInputType(0, &input, 0)
                .with_context(|| format!("{}: input type", mft.name))?;
        }
        mft.begin()
            .with_context(|| format!("{}: start", mft.name))?;
        Ok(Self {
            mft,
            codec: settings.codec,
            api,
        })
    }

    /// Asks for the next picture to be a keyframe, if the encoder can.
    pub fn force_keyframe(&self) {
        if let Some(codec) = &self.api {
            // SAFETY: a plain property write.
            let _ =
                unsafe { codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)) };
        }
    }
}

fn video_type(kind: &IMFMediaType, settings: &VideoSettings) -> Result<()> {
    // SAFETY: attribute writes on a live media type.
    unsafe {
        kind.SetUINT64(
            &MF_MT_FRAME_SIZE,
            (u64::from(settings.width) << 32) | u64::from(settings.height),
        )?;
        kind.SetUINT64(
            &MF_MT_FRAME_RATE,
            (u64::from(settings.rate.0) << 32) | u64::from(settings.rate.1),
        )?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    }
    Ok(())
}

/// Windows' AAC encoder for 16-bit stereo PCM at 48 kHz.
pub fn aac(bitrate: u32) -> Result<Mft> {
    let list = candidates(
        MFT_CATEGORY_AUDIO_ENCODER,
        MFAudioFormat_PCM,
        MFAudioFormat_AAC,
        false,
    )?;
    let activate = list.first().context("no AAC encoder")?;
    let mut mft = Mft::activate(activate)?;
    // SAFETY: media types are built and handed to the transform.
    unsafe {
        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
        input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
        let output = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        output.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        output.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
        output.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bitrate / 8)?;
        output.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        output.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
        if mft.transform.SetInputType(0, &input, 0).is_ok() {
            mft.transform
                .SetOutputType(0, &output, 0)
                .context("AAC output type")?;
        } else {
            mft.transform
                .SetOutputType(0, &output, 0)
                .context("AAC output type")?;
            mft.transform
                .SetInputType(0, &input, 0)
                .context("AAC input type")?;
        }
    }
    mft.begin()?;
    ensure!(mft.events.is_none(), "the AAC encoder is not synchronous");
    Ok(mft)
}

/// Reads a file back through Media Foundation, as a player would: the
/// number of video and audio samples it decodes. Used by the tests.
#[cfg(test)]
pub fn decode_counts(path: &std::path::Path) -> Result<(usize, usize, i64)> {
    use windows::core::HSTRING;
    // SAFETY: plain Media Foundation calls.
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        let mut counts = [0usize; 2];
        let mut last_audio = 0;
        for (index, stream) in [
            MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
            MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
        ]
        .into_iter()
        .enumerate()
        {
            // Decoded output, so the decoders run too.
            let kind = MFCreateMediaType()?;
            if index == 0 {
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            } else {
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            }
            if reader.SetCurrentMediaType(stream, None, &kind).is_err() {
                continue;
            }
            loop {
                let mut flags = 0;
                let mut time = 0;
                let mut sample = None;
                reader.ReadSample(
                    stream,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )?;
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
                if sample.is_some() {
                    counts[index] += 1;
                    if index == 1 {
                        last_audio = time;
                    }
                }
            }
        }
        Ok((counts[0], counts[1], last_audio))
    }
}
