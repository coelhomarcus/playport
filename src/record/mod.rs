//! Instant replay and recording: the captured frames and the game audio,
//! encoded off the presentation path into MP4. `docs/research/recording.md`
//! explains the design.
//!
//! The capture callback copies each frame into the `VideoTap` after the
//! preview has it. A video thread converts and encodes the frames; an audio
//! thread mixes the game audio and the microphone and encodes them. Both
//! hand packets to the replay ring and to the file being recorded.

mod convert;
pub mod encode;
mod mixer;
mod mp4;
pub mod page;
mod ring;
pub mod trim;

use std::{
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use crossbeam_queue::ArrayQueue;
use serde::{Deserialize, Serialize};
use winit::event_loop::EventLoopProxy;

pub use mixer::GAME_AUDIO;

use crate::{Event, video::Mode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Track {
    Video,
    Audio,
}

/// One encoded picture (length-prefixed H.264) or AAC frame, with its
/// times in the track's units on the session clock.
#[derive(Clone)]
pub struct Packet {
    pub track: Track,
    pub pts: i64,
    pub dts: i64,
    pub keyframe: bool,
    pub data: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoFormat {
    pub width: u32,
    pub height: u32,
    pub timescale: u32,
    pub frame_duration: u32,
    pub codec: Codec,
    /// The decoder configuration record: `avcC` or `hvcC`.
    pub config: Vec<u8>,
    /// H.264 primaries, transfer and matrix codes.
    pub color: (u16, u16, u16),
    pub full_range: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioFormat {
    pub rate: u32,
    pub channels: u16,
    /// The AudioSpecificConfig.
    pub config: Vec<u8>,
    pub bitrate: u32,
    pub frame_samples: u32,
}

impl AudioFormat {
    /// AAC-LC, 48 kHz stereo.
    pub fn aac(bitrate: u32) -> Self {
        Self {
            rate: mixer::RATE,
            channels: 2,
            config: vec![0x11, 0x90],
            bitrate,
            frame_samples: 1024,
        }
    }
}

const AUDIO_BITRATE: u32 = 192_000;

/// A quarter of the installed memory, or 4 GiB when it cannot be read.
fn memory_budget() -> usize {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a valid MEMORYSTATUSEX with its length set.
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => usize::try_from(status.ullTotalPhys / 4).unwrap_or(usize::MAX),
        Err(_) => 4 << 30,
    }
}

/// The shortest and longest short replay, in seconds.
pub const SHORT_REPLAY_MIN_SECONDS: u32 = 5;
pub const SHORT_REPLAY_MAX_SECONDS: u32 = 60;

/// The shortest and longest replay, in seconds.
pub const REPLAY_MIN_SECONDS: u32 = 30;
pub const REPLAY_MAX_SECONDS: u32 = 20 * 60;

/// About how much memory the replay buffer takes for `seconds` at this
/// quality, for a 1080p60 picture: the buffer keeps the encoded video and
/// sound in memory.
pub fn replay_memory(quality: Quality, codec: Codec, seconds: u32) -> u64 {
    let bitrate =
        u64::from(codec.bitrate(quality.bitrate(1920, 1080, 60.0))) + u64::from(AUDIO_BITRATE);
    // Two seconds more are kept so the clip can start on a keyframe.
    (u64::from(seconds) + 2) * bitrate / 8
}

/// How much the encoder spends on the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Low,
    Medium,
    #[default]
    High,
    Highest,
}

impl Quality {
    pub const ALL: [Self; 4] = [Self::Low, Self::Medium, Self::High, Self::Highest];

    /// The average bitrate for a picture size and rate: about 6, 12, 20 and
    /// 36 Mbit/s at 1080p60.
    pub fn bitrate(self, width: u32, height: u32, fps: f64) -> u32 {
        let bits_per_pixel = match self {
            Self::Low => 0.05,
            Self::Medium => 0.1,
            Self::High => 0.16,
            Self::Highest => 0.29,
        };
        let bitrate = f64::from(width) * f64::from(height) * fps.max(1.0) * bits_per_pixel;
        bitrate.clamp(1.0e6, 120.0e6) as u32
    }
}

/// The video codec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    /// H.264, which plays everywhere.
    #[default]
    H264,
    /// HEVC (H.265): about the same picture in two thirds of the bits, on a
    /// graphics card that encodes it. Windows plays it with its HEVC Video
    /// Extensions.
    Hevc,
}

impl Codec {
    pub const ALL: [Self; 2] = [Self::H264, Self::Hevc];

    /// The bitrate for a quality's H.264 bitrate.
    pub fn bitrate(self, h264: u32) -> u32 {
        match self {
            Self::H264 => h264,
            Self::Hevc => (u64::from(h264) * 2 / 3) as u32,
        }
    }
}

/// The recording's frame rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    #[default]
    Source,
    Sixty,
    Thirty,
}

impl FrameRate {
    pub const ALL: [Self; 3] = [Self::Source, Self::Sixty, Self::Thirty];

    /// The rate to encode a source of `numerator / denominator` at: the
    /// source's own, or a whole fraction of it near the target.
    pub fn apply(self, numerator: u32, denominator: u32) -> (u32, u32) {
        let target = match self {
            Self::Source => return (numerator, denominator),
            Self::Sixty => 60.0,
            Self::Thirty => 30.0,
        };
        let source = f64::from(numerator) / f64::from(denominator.max(1));
        let factor = (source / target).round();
        if factor >= 2.0 {
            (numerator, denominator * factor as u32)
        } else {
            (numerator, denominator)
        }
    }
}

/// The recording settings, saved next to the interface language.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Keeps the last seconds of the game, ready to save.
    pub replay: bool,
    /// How long a saved replay is, from 30 seconds to 20 minutes.
    pub replay_seconds: u32,
    /// How long a short replay is, from its own shortcut: 5 to 60 seconds,
    /// at most the replay's length.
    pub short_replay_seconds: u32,
    pub quality: Quality,
    pub codec: Codec,
    pub frame_rate: FrameRate,
    /// Where replays go; PlayPort in the Videos folder when unset.
    pub replay_folder: Option<PathBuf>,
    /// Where recordings go; PlayPort in the Videos folder when unset.
    #[serde(alias = "folder")]
    pub recording_folder: Option<PathBuf>,
    /// Where screenshots go; PlayPort in the Pictures folder when unset.
    pub screenshot_folder: Option<PathBuf>,
    /// Puts each new screenshot on the clipboard too.
    pub copy_screenshots: bool,
    /// Records the picture as the window shows it, with the filters, at
    /// 1080 lines or more, instead of the captured frames.
    pub as_shown: bool,
    pub game_audio: bool,
    pub game_volume: u8,
    pub microphone: bool,
    pub microphone_volume: u8,
    /// The microphone's device ID; the system default when unset.
    pub microphone_device: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            replay: false,
            replay_seconds: 30,
            short_replay_seconds: 15,
            quality: Quality::default(),
            codec: Codec::default(),
            frame_rate: FrameRate::default(),
            replay_folder: None,
            recording_folder: None,
            screenshot_folder: None,
            copy_screenshots: false,
            as_shown: false,
            game_audio: true,
            game_volume: 100,
            microphone: false,
            microphone_volume: 100,
            microphone_device: None,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn replay_length(&self) -> Duration {
        Duration::from_secs(u64::from(
            self.replay_seconds
                .clamp(REPLAY_MIN_SECONDS, REPLAY_MAX_SECONDS),
        ))
    }

    /// How long a short replay is.
    pub fn short_replay_length(&self) -> Duration {
        Duration::from_secs(u64::from(
            self.short_replay_seconds
                .clamp(SHORT_REPLAY_MIN_SECONDS, SHORT_REPLAY_MAX_SECONDS),
        ))
        .min(self.replay_length())
    }

    /// Where files of this kind are saved.
    pub fn folder(&self, kind: Folder) -> Result<PathBuf> {
        match self.chosen(kind) {
            Some(folder) => Ok(folder.clone()),
            None => default_folder(kind),
        }
    }

    /// The folder picked for this kind, if any.
    pub fn chosen(&self, kind: Folder) -> &Option<PathBuf> {
        match kind {
            Folder::Replay => &self.replay_folder,
            Folder::Recording => &self.recording_folder,
            Folder::Screenshot => &self.screenshot_folder,
        }
    }

    pub fn chosen_mut(&mut self, kind: Folder) -> &mut Option<PathBuf> {
        match kind {
            Folder::Replay => &mut self.replay_folder,
            Folder::Recording => &mut self.recording_folder,
            Folder::Screenshot => &mut self.screenshot_folder,
        }
    }

    /// What restarts the encoders when it changes.
    fn session(&self) -> SessionConfig {
        SessionConfig {
            quality: self.quality,
            codec: self.codec,
            frame_rate: self.frame_rate,
            as_shown: self.as_shown,
            game_audio: self.game_audio,
            microphone: self.microphone.then(|| self.microphone_device.clone()),
        }
    }
}

/// The kinds of file PlayPort saves, each with its own folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Replay,
    Recording,
    Screenshot,
}

impl Folder {
    pub const ALL: [Self; 3] = [Self::Replay, Self::Recording, Self::Screenshot];
}

/// PlayPort inside the user's Videos folder, or Pictures for screenshots,
/// wherever Windows keeps it: OneDrive can move either away from the
/// user's profile.
pub fn default_folder(kind: Folder) -> Result<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };
    let id = if kind == Folder::Screenshot {
        &FOLDERID_Pictures
    } else {
        &FOLDERID_Videos
    };
    // SAFETY: the returned string is allocated by the shell, read once and
    // freed with CoTaskMemFree.
    let known = unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        path?
    };
    Ok(Path::new(&known).join("PlayPort"))
}

/// What happened to a file, for a notice over the preview.
#[derive(Debug)]
pub enum Notice {
    ReplaySaved(Result<PathBuf, String>),
    RecordingSaved(Result<PathBuf, String>),
    /// The encoders stopped or a recording had to end.
    Problem(String),
}

/// Command-line requests for one run, never saved.
#[derive(Clone, Debug, Default)]
pub struct Cli {
    /// Records from the first picture until PlayPort closes.
    pub record: bool,
    /// Keeps a replay and saves it when PlayPort closes.
    pub save_replay: bool,
    pub folder: Option<PathBuf>,
    /// Records the picture as the window shows it.
    pub as_shown: bool,
}

/// A replay or recording action asked for from the pause overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    SaveReplay,
    /// Saves only the last few seconds of the replay.
    SaveShortReplay,
    ToggleRecording,
}

/// Why a request could not be carried out, for the notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    ReplayOff,
    NoPicture,
    Hdr,
    NotReady,
}

/// A captured frame on its way to the encoder.
pub struct RawFrame {
    pub mode: Arc<Mode>,
    pub arrival: Instant,
    /// The planes back to back at their tight row sizes, or the JPEG.
    pub data: Vec<u8>,
}

const TAP_FRAMES: usize = 4;

/// Where the capture callback leaves frames for the encoder. Idle, it costs
/// one atomic load per frame.
pub struct VideoTap {
    active: AtomicBool,
    /// Whether the recording takes the picture as the window draws it,
    /// instead of the captured frames.
    rendered: AtomicBool,
    frames: ArrayQueue<RawFrame>,
    pool: ArrayQueue<Vec<u8>>,
    waker: Mutex<Option<thread::Thread>>,
    /// Frames the encoder had no room for.
    pub dropped: AtomicU64,
}

impl Default for VideoTap {
    fn default() -> Self {
        Self {
            active: AtomicBool::new(false),
            rendered: AtomicBool::new(false),
            frames: ArrayQueue::new(TAP_FRAMES),
            pool: ArrayQueue::new(TAP_FRAMES),
            waker: Mutex::new(None),
            dropped: AtomicU64::new(0),
        }
    }
}

impl VideoTap {
    pub fn active(&self) -> bool {
        self.active.load(Relaxed)
    }

    /// Whether the recording takes the drawn picture.
    pub fn rendered(&self) -> bool {
        self.rendered.load(Relaxed)
    }

    /// Queues a copy of a captured frame that `fill` writes. Called from the
    /// capture callback after the preview has its frame; never waits.
    pub fn send(&self, mode: &Arc<Mode>, arrival: Instant, fill: impl FnOnce(&mut Vec<u8>)) {
        if !self.rendered() {
            self.push(mode, arrival, fill);
        }
    }

    /// Queues a picture as the window drew it, read back from the GPU.
    pub fn send_rendered(
        &self,
        mode: &Arc<Mode>,
        arrival: Instant,
        fill: impl FnOnce(&mut Vec<u8>),
    ) {
        if self.rendered() {
            self.push(mode, arrival, fill);
        }
    }

    fn push(&self, mode: &Arc<Mode>, arrival: Instant, fill: impl FnOnce(&mut Vec<u8>)) {
        if !self.active() {
            return;
        }
        let mut data = self.pool.pop().unwrap_or_default();
        fill(&mut data);
        if let Err(frame) = self.frames.push(RawFrame {
            mode: mode.clone(),
            arrival,
            data,
        }) {
            self.dropped.fetch_add(1, Relaxed);
            let _ = self.pool.push(frame.data);
            return;
        }
        if let Ok(waker) = self.waker.try_lock()
            && let Some(thread) = &*waker
        {
            thread.unpark();
        }
    }

    fn recycle(&self, data: Vec<u8>) {
        let _ = self.pool.push(data);
    }

    fn clear(&self) {
        while self.frames.pop().is_some() {}
    }
}

#[derive(Clone, Debug, PartialEq)]
struct SessionConfig {
    quality: Quality,
    codec: Codec,
    frame_rate: FrameRate,
    as_shown: bool,
    game_audio: bool,
    microphone: Option<Option<String>>,
}

enum FileMessage {
    Format(VideoFormat),
    Packet(Packet),
    Finish,
}

/// The file being recorded, written on its own thread.
struct FileOutput {
    sender: mpsc::SyncSender<FileMessage>,
    sent_format: bool,
    started: Instant,
    /// Set once a packet could not be queued: the disk is too slow.
    overflowed: bool,
}

impl FileOutput {
    fn send(&mut self, message: FileMessage) {
        if self.sender.try_send(message).is_err() {
            self.overflowed = true;
        }
    }
}

struct Outputs {
    video: Option<VideoFormat>,
    audio: Option<AudioFormat>,
    ring: Option<ring::Ring>,
    replay_length: Duration,
    file: Option<FileOutput>,
}

impl Outputs {
    fn packet(&mut self, packet: Packet) {
        let at = match packet.track {
            Track::Video => {
                let Some(video) = &self.video else {
                    return;
                };
                rescale(packet.pts, video.timescale, 1_000_000)
            }
            Track::Audio => rescale(packet.pts, mixer::RATE, 1_000_000),
        };
        if let Some(file) = &mut self.file {
            if !file.sent_format
                && let Some(video) = &self.video
            {
                file.sent_format = true;
                file.send(FileMessage::Format(video.clone()));
            }
            file.send(FileMessage::Packet(packet.clone()));
        }
        if let Some(ring) = &mut self.ring {
            ring.push(packet, at);
        }
    }

    /// Sets whether the replay ring runs and how much it keeps.
    fn set_replay(&mut self, length: Option<Duration>) {
        let Some(length) = length else {
            self.ring = None;
            return;
        };
        if self.ring.is_some() && self.replay_length == length {
            return;
        }
        self.replay_length = length;
        // One extra group of pictures and a little more, so a clip of the
        // full length can start on a keyframe.
        let keep = length + Duration::from_secs(2);
        // Twice what the highest quality takes at 4K60, at most, and never
        // more than a quarter of the computer's memory: a long replay at a
        // high bitrate is cut short instead of exhausting it.
        let max_bytes = ((keep.as_secs() as usize) * 2 * (120_000_000 / 8)).min(memory_budget());
        match &mut self.ring {
            Some(ring) => ring.set_limits(keep.as_micros() as i64, max_bytes),
            None => self.ring = Some(ring::Ring::new(keep.as_micros() as i64, max_bytes)),
        }
    }
}

/// What the session's threads share with the recorder.
struct Shared {
    epoch: Instant,
    stop: AtomicBool,
    outputs: Mutex<Outputs>,
    keyframe: AtomicBool,
    game_volume: Arc<AtomicU8>,
    microphone_volume: Arc<AtomicU8>,
    proxy: EventLoopProxy<Event>,
    /// The encoder in use and whether it is the GPU's, for the settings
    /// page.
    encoder: Mutex<Option<(String, bool)>>,
}

impl Shared {
    fn outputs(&self) -> std::sync::MutexGuard<'_, Outputs> {
        self.outputs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn notify(&self, notice: Notice) {
        let _ = self.proxy.send_event(Event::Record(notice));
    }

    /// A new video format: the file in progress ends and the replay starts
    /// over.
    fn reset_video(&self, reason: Option<&str>) {
        let mut outputs = self.outputs();
        outputs.video = None;
        if let Some(ring) = &mut outputs.ring {
            ring.clear();
        }
        if let Some(mut file) = outputs.file.take() {
            file.send(FileMessage::Finish);
            drop(outputs);
            if let Some(reason) = reason {
                self.notify(Notice::Problem(reason.into()));
            }
        }
    }
}

struct Session {
    shared: Arc<Shared>,
    config: SessionConfig,
    video: JoinHandle<u64>,
    audio: Option<JoinHandle<()>>,
}

impl Session {
    /// Starts the encoders. With the capture's `mode`, the video encoder is
    /// made ready before the first frame is taken.
    fn start(
        settings: &Settings,
        mode: Option<&Mode>,
        tap: &Arc<VideoTap>,
        proxy: &EventLoopProxy<Event>,
    ) -> Result<Self> {
        let mode = mode.map(|mode| Arc::new(mode.clone()));
        let config = settings.session();
        let audio = (config.game_audio || config.microphone.is_some())
            .then(|| AudioFormat::aac(AUDIO_BITRATE));
        let shared = Arc::new(Shared {
            epoch: Instant::now(),
            stop: AtomicBool::new(false),
            outputs: Mutex::new(Outputs {
                video: None,
                audio: audio.clone(),
                ring: None,
                replay_length: Duration::ZERO,
                file: None,
            }),
            keyframe: AtomicBool::new(false),
            game_volume: Arc::new(AtomicU8::new(settings.game_volume)),
            microphone_volume: Arc::new(AtomicU8::new(settings.microphone_volume)),
            proxy: proxy.clone(),
            encoder: Mutex::new(None),
        });
        tap.clear();
        let video = {
            let shared = shared.clone();
            let tap = tap.clone();
            let config = config.clone();
            thread::Builder::new()
                .name("PlayPort video encoder".into())
                .spawn(move || video_thread(&shared, &tap, &config, mode))?
        };
        let audio = match audio {
            Some(_) => {
                let shared = shared.clone();
                let config = config.clone();
                Some(
                    thread::Builder::new()
                        .name("PlayPort audio encoder".into())
                        .spawn(move || audio_thread(&shared, &config))?,
                )
            }
            None => None,
        };
        Ok(Self {
            shared,
            config,
            video,
            audio,
        })
    }

    /// Stops the encoders; a file in progress is finished. Returns the
    /// frames the video encoder dropped.
    fn stop(self, tap: &VideoTap) -> u64 {
        tap.active.store(false, Relaxed);
        self.shared.stop.store(true, Relaxed);
        self.video.thread().unpark();
        let dropped = self.video.join().unwrap_or_default();
        if let Some(audio) = self.audio {
            let _ = audio.join();
        }
        tap.clear();
        if let Some(mut file) = self.shared.outputs().file.take() {
            file.send(FileMessage::Finish);
        }
        dropped
    }
}

/// Instant replay and recording, owned by the app.
pub struct Recorder {
    pub settings: Settings,
    path: Option<PathBuf>,
    saved: Settings,
    save_at: Option<Instant>,
    tap: Arc<VideoTap>,
    session: Option<Session>,
    proxy: EventLoopProxy<Event>,
    /// Files still being written, waited for on exit.
    writers: Vec<JoinHandle<()>>,
    picture: bool,
    hdr: bool,
    /// Whether the window shows HDR on an HDR surface, which cannot be
    /// drawn for a recording; an SDR window tone maps it.
    pub hdr_output: bool,
    /// The running capture's mode.
    mode: Option<Mode>,
    cli: Cli,
    /// Saved files and failures, for the diagnostic report.
    log: Arc<Mutex<Vec<String>>>,
    /// Frames dropped by encoders that were stopped.
    encoder_dropped: Arc<AtomicU64>,
}

impl Recorder {
    pub fn new(path: Option<PathBuf>, proxy: EventLoopProxy<Event>, cli: Cli) -> Self {
        let settings = path.as_deref().map(Settings::load).unwrap_or_default();
        Self {
            cli,
            log: Arc::default(),
            encoder_dropped: Arc::default(),
            saved: settings.clone(),
            save_at: None,
            settings,
            path,
            tap: Arc::default(),
            session: None,
            proxy,
            writers: Vec::new(),
            picture: false,
            hdr: false,
            hdr_output: false,
            mode: None,
        }
    }

    /// The settings with this run's command-line requests.
    fn effective(&self) -> Settings {
        let mut settings = self.settings.clone();
        settings.replay |= self.cli.save_replay;
        settings.as_shown |= self.cli.as_shown;
        if let Some(folder) = &self.cli.folder {
            settings.replay_folder = Some(folder.clone());
            settings.recording_folder = Some(folder.clone());
        }
        settings
    }

    /// Lines for the diagnostic report.
    pub fn report(&self) -> String {
        let mut report = format!(
            "record_tap_dropped_frames={}\nrecord_encoder_dropped_frames={}\n",
            self.tap.dropped.load(Relaxed),
            self.encoder_dropped.load(Relaxed)
        );
        for line in self.log.lock().iter().flat_map(|log| log.iter()) {
            report.push_str(line);
            report.push('\n');
        }
        report
    }

    /// The tap the window draws the picture into, while a recording or the
    /// replay takes the picture as shown, and whether it is drawn with the
    /// filters: an HDR input is tone mapped without them unless asked.
    pub fn rendered_tap(&self) -> Option<(Arc<VideoTap>, bool)> {
        let session = self.session.as_ref()?;
        (self.tap.active() && self.tap.rendered())
            .then(|| (self.tap.clone(), session.config.as_shown))
    }

    /// The tap each capture generation writes frames into.
    pub fn tap(&self) -> Arc<VideoTap> {
        self.tap.clone()
    }

    /// Starts or stops the encoders as the settings and the picture ask.
    /// `mode` is the running capture's, while there is one.
    pub fn update(&mut self, mode: Option<&Mode>) {
        self.picture = mode.is_some();
        self.mode = mode.cloned();
        self.hdr = mode.is_some_and(|mode| mode.color.hdr_transfer().is_some());
        self.writers.retain(|writer| !writer.is_finished());
        // Changes are written a moment later, so dragging a slider does not
        // write on every frame.
        if self.settings != self.saved {
            let now = Instant::now();
            let due = *self.save_at.get_or_insert(now + Duration::from_secs(1));
            if now >= due {
                self.save_settings();
            }
        }
        let settings = self.effective();
        let recordable = self.picture && !(self.hdr && self.hdr_output);
        let recording = self.recording().is_some();
        let wanted = recording || (settings.replay && recordable);
        // New settings apply once nothing is being recorded.
        if let Some(session) = &self.session
            && (!wanted || (session.config != settings.session() && !recording))
        {
            let session = self.session.take().expect("a running session");
            self.stop_session(session);
        }
        // An HDR input is recorded as the window draws it, tone mapped. A
        // running recording keeps the source it started with.
        let rendered = self
            .session
            .as_ref()
            .map_or(settings.as_shown, |session| session.config.as_shown)
            || self.hdr;
        self.tap.rendered.store(rendered, Relaxed);
        if wanted && self.session.is_none() {
            // The drawn picture has a format of its own, known at its first
            // frame.
            let mode = mode.filter(|_| !rendered);
            match Session::start(&settings, mode, &self.tap, &self.proxy) {
                Ok(session) => self.session = Some(session),
                Err(error) => {
                    let _ = self
                        .proxy
                        .send_event(Event::Record(Notice::Problem(format!("{error:#}"))));
                }
            }
        }
        if let Some(session) = &self.session {
            session
                .shared
                .game_volume
                .store(settings.game_volume, Relaxed);
            session
                .shared
                .microphone_volume
                .store(settings.microphone_volume, Relaxed);
            let length = settings.replay.then(|| settings.replay_length());
            session.shared.outputs().set_replay(length);
        }
        if self.cli.record && recordable && self.recording().is_none() {
            self.cli.record = false;
            let _ = self.toggle_recording();
        }
    }

    /// When the settings are due to be written.
    pub fn wake_at(&self) -> Option<Instant> {
        self.save_at
    }

    fn save_settings(&mut self) {
        self.save_at = None;
        self.saved = self.settings.clone();
        if let Some(path) = &self.path
            && let Err(error) = crate::setup::save_json(path, &self.settings)
        {
            eprintln!("Could not save the recording settings: {error:#}");
        }
    }

    fn stop_session(&self, session: Session) {
        let dropped = session.stop(&self.tap);
        self.encoder_dropped.fetch_add(dropped, Relaxed);
    }

    /// When the recording in progress started.
    pub fn recording(&self) -> Option<Instant> {
        let session = self.session.as_ref()?;
        session
            .shared
            .outputs()
            .file
            .as_ref()
            .map(|file| file.started)
    }

    /// How much replay is held and ready to save.
    pub fn replay_held(&self) -> Option<Duration> {
        let session = self.session.as_ref()?;
        let outputs = session.shared.outputs();
        let ring = outputs.ring.as_ref()?;
        Some(Duration::from_micros(ring.span().max(0) as u64))
    }

    /// The encoder in use and whether it is the GPU's, once one runs.
    pub fn encoder(&self) -> Option<(String, bool)> {
        let session = self.session.as_ref()?;
        session.shared.encoder.lock().ok()?.clone()
    }

    fn refuse_without_picture(&self) -> Result<(), Refusal> {
        if self.hdr && self.hdr_output {
            Err(Refusal::Hdr)
        } else if !self.picture {
            Err(Refusal::NoPicture)
        } else {
            Ok(())
        }
    }

    /// Saves the last stretch of the game, as long as the replay length.
    /// The file is written on its own
    /// thread, which reports through a notice.
    pub fn save_replay(&mut self, short: bool) -> Result<(), Refusal> {
        self.refuse_without_picture()?;
        let settings = self.effective();
        if !settings.replay {
            return Err(Refusal::ReplayOff);
        }
        let session = self.session.as_ref().ok_or(Refusal::NotReady)?;
        let length = if short {
            settings.short_replay_length()
        } else {
            settings.replay_length()
        };
        let (video, audio, packets) = {
            let outputs = session.shared.outputs();
            let video = outputs.video.clone().ok_or(Refusal::NotReady)?;
            let ring = outputs.ring.as_ref().ok_or(Refusal::NotReady)?;
            (
                video,
                outputs.audio.clone(),
                ring.clip(length.as_micros() as i64),
            )
        };
        if packets.is_empty() {
            return Err(Refusal::NotReady);
        }
        let folder = settings.folder(Folder::Replay);
        let proxy = self.proxy.clone();
        let log = self.log.clone();
        let writer = thread::Builder::new()
            .name("PlayPort replay".into())
            .spawn(move || {
                let saved = folder
                    .and_then(|folder| save_clip(&folder, video, audio, &packets))
                    .map_err(|error| format!("{error:#}"));
                remember(&log, "replay", &saved);
                let _ = proxy.send_event(Event::Record(Notice::ReplaySaved(saved)));
            });
        if let Ok(writer) = writer {
            self.writers.push(writer);
        }
        Ok(())
    }

    /// Starts a recording, or stops the one in progress. Returns whether a
    /// recording is now running.
    pub fn toggle_recording(&mut self) -> Result<bool, Refusal> {
        if let Some(session) = &self.session
            && let Some(mut file) = session.shared.outputs().file.take()
        {
            file.send(FileMessage::Finish);
            return Ok(false);
        }
        self.refuse_without_picture()?;
        if self.session.is_none() {
            self.session = Some(
                Session::start(
                    &self.effective(),
                    self.mode.as_ref().filter(|_| !self.tap.rendered()),
                    &self.tap,
                    &self.proxy,
                )
                .map_err(|_| Refusal::NotReady)?,
            );
        }
        let session = self.session.as_ref().expect("a running session");
        let folder = self
            .effective()
            .folder(Folder::Recording)
            .map_err(|_| Refusal::NotReady)?;
        let (sender, receiver) = mpsc::sync_channel(4096);
        let audio = session.shared.outputs().audio.clone();
        let proxy = self.proxy.clone();
        let log = self.log.clone();
        let writer = thread::Builder::new()
            .name("PlayPort recording".into())
            .spawn(move || {
                let saved = write_recording(&folder, audio, &receiver)
                    .map_err(|error| format!("{error:#}"));
                remember(&log, "recording", &saved);
                let _ = proxy.send_event(Event::Record(Notice::RecordingSaved(saved)));
            })
            .map_err(|_| Refusal::NotReady)?;
        self.writers.push(writer);
        session.shared.outputs().file = Some(FileOutput {
            sender,
            sent_format: false,
            started: Instant::now(),
            overflowed: false,
        });
        session.shared.keyframe.store(true, Relaxed);
        Ok(true)
    }

    /// Stops everything and waits for files to be written, on exit.
    pub fn shutdown(&mut self) {
        if self.settings != self.saved {
            self.save_settings();
        }
        if self.cli.save_replay
            && let Err(refusal) = self.save_replay(false)
        {
            remember(&self.log, "replay", &Err(format!("{refusal:?}")));
        }
        if let Some(session) = self.session.take() {
            self.stop_session(session);
        }
        for writer in self.writers.drain(..) {
            let _ = writer.join();
        }
    }
}

fn remember(log: &Mutex<Vec<String>>, kind: &str, saved: &Result<PathBuf, String>) {
    if let Ok(mut log) = log.lock() {
        log.push(match saved {
            Ok(path) => format!("record_{kind}_saved={}", path.display()),
            Err(error) => format!("record_{kind}_failed={error}"),
        });
    }
}

/// `value` counted in `1 / from` seconds, in `1 / to` seconds, rounded to
/// the nearest.
fn rescale(value: i64, from: u32, to: u32) -> i64 {
    let from = i128::from(from.max(1));
    ((i128::from(value) * i128::from(to) * 2 + from).div_euclid(from * 2)) as i64
}

/// "PlayPort 2026-12-06 17-30-00.mp4", or with "(2)" and so on when taken.
fn file_path(folder: &Path, kind: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(folder).with_context(|| format!("create {}", folder.display()))?;
    let stamp = match crate::clock::now() {
        Some(now) => format!(
            "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
            now.year, now.month, now.day, now.hour, now.minute, now.second
        ),
        None => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs())
            .to_string(),
    };
    let stem = format!("PlayPort {kind}{stamp}");
    let mut path = folder.join(format!("{stem}.mp4"));
    let mut index = 2;
    while path.exists() {
        path = folder.join(format!("{stem} ({index}).mp4"));
        index += 1;
    }
    Ok(path)
}

fn save_clip(
    folder: &Path,
    video: VideoFormat,
    audio: Option<AudioFormat>,
    packets: &[Packet],
) -> Result<PathBuf> {
    let path = file_path(folder, "Replay ")?;
    let result = (|| {
        let file = File::create(&path).with_context(|| format!("create {}", path.display()))?;
        let mut writer = mp4::Writer::new(BufWriter::new(file), video, audio)?;
        for packet in packets {
            writer.write(packet)?;
        }
        writer.finish()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    result.map(|()| path)
}

fn write_recording(
    folder: &Path,
    audio: Option<AudioFormat>,
    receiver: &mpsc::Receiver<FileMessage>,
) -> Result<PathBuf> {
    let mut writer = None;
    let mut path = None;
    let mut failure = None;
    for message in receiver {
        match message {
            FileMessage::Format(video) => {
                if writer.is_some() || failure.is_some() {
                    continue;
                }
                let opened = file_path(folder, "").and_then(|target| {
                    let file = File::create(&target)
                        .with_context(|| format!("create {}", target.display()))?;
                    path = Some(target);
                    // Written in fragments, so a crash leaves a file that plays.
                    mp4::Writer::crash_safe(BufWriter::new(file), video, audio.clone())
                });
                match opened {
                    Ok(opened) => writer = Some(opened),
                    Err(error) => failure = Some(error),
                }
            }
            FileMessage::Packet(packet) => {
                if let Some(open) = &mut writer
                    && failure.is_none()
                    && let Err(error) = open.write(&packet)
                {
                    failure = Some(error);
                }
            }
            FileMessage::Finish => break,
        }
    }
    let finished = match (writer, failure) {
        (_, Some(error)) => Err(error),
        (Some(writer), None) if writer.started() => writer.finish().map(drop),
        _ => Err(anyhow::anyhow!("no picture was recorded")),
    };
    match (finished, path) {
        (Ok(()), Some(path)) => Ok(path),
        (Ok(()), None) => bail!("no picture was recorded"),
        (Err(error), path) => {
            if let Some(path) = path {
                let _ = std::fs::remove_file(path);
            }
            Err(error)
        }
    }
}

/// The encoder for one capture mode and the session clock's frame grid.
struct VideoState {
    mode: Arc<Mode>,
    encoder: encode::VideoEncoder,
    rate: (u32, u32),
    timescale: u32,
    frame_duration: u32,
    last_slot: Option<i64>,
    sets: mp4::ParameterSets,
    nv12: Vec<u8>,
    color: ((u16, u16, u16), bool),
    size: (u32, u32),
}

impl VideoState {
    fn new(mode: Arc<Mode>, config: &SessionConfig) -> Result<Self> {
        let rate = config
            .frame_rate
            .apply(mode.rate.numerator, mode.rate.denominator);
        let multiplier = 90_000u32.div_ceil(rate.0).max(1);
        let size = convert::size(&mode);
        let color = convert::color(&mode);
        let fps = f64::from(rate.0) / f64::from(rate.1);
        let encoder = encode::VideoEncoder::new(&encode::VideoSettings {
            width: size.0,
            height: size.1,
            rate,
            bitrate: config
                .codec
                .bitrate(config.quality.bitrate(size.0, size.1, fps)),
            codec: config.codec,
            color,
            software: std::env::var_os("PLAYPORT_SOFTWARE_ENCODER").is_some(),
        })?;
        let mut state = Self {
            mode,
            encoder,
            rate,
            timescale: rate.0 * multiplier,
            frame_duration: rate.1 * multiplier,
            last_slot: None,
            sets: mp4::ParameterSets::default(),
            nv12: Vec::new(),
            color,
            size,
        };
        state.warm_up()?;
        Ok(state)
    }

    /// Encodes one black picture and waits for it, so an encoder that sets
    /// itself up on its first pictures does so before frames are taken. The
    /// next picture is asked to be a keyframe.
    fn warm_up(&mut self) -> Result<()> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let mut black = vec![16u8; width * height * 3 / 2];
        black[width * height..].fill(128);
        let duration = rescale(i64::from(self.frame_duration), self.timescale, 10_000_000);
        let mut done = false;
        let sample = encode::sample(&black, 0, duration)?;
        self.encoder.mft.push(sample, &mut |_| done = true)?;
        // A synchronous encoder has done its work when the call returns.
        let deadline = Instant::now() + Duration::from_secs(1);
        while !done && self.encoder.mft.is_async() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
            self.encoder.mft.poll(&mut |_| done = true)?;
        }
        // Real frames come after the black one.
        self.last_slot = Some(0);
        self.encoder.force_keyframe();
        Ok(())
    }

    /// Converts, times and encodes one frame.
    fn encode(&mut self, frame: &RawFrame, shared: &Shared) -> Result<()> {
        let elapsed = frame.arrival.saturating_duration_since(shared.epoch);
        // The frame's slot on the output grid; a taken slot drops it.
        let slot = (elapsed.as_secs_f64() * f64::from(self.rate.0) / f64::from(self.rate.1)).round()
            as i64;
        if self.last_slot.is_some_and(|last| slot <= last) {
            return Ok(());
        }
        self.last_slot = Some(slot);
        convert::to_nv12(&self.mode, &frame.data, &mut self.nv12)?;
        let time = rescale(
            slot * i64::from(self.frame_duration),
            self.timescale,
            10_000_000,
        );
        let duration = rescale(i64::from(self.frame_duration), self.timescale, 10_000_000);
        let sample = encode::sample(&self.nv12, time, duration)?;
        if shared.keyframe.swap(false, Relaxed) {
            self.encoder.force_keyframe();
        }
        let mut outputs = Vec::new();
        self.encoder
            .mft
            .push(sample, &mut |output| outputs.push(output))?;
        self.deliver(outputs, shared);
        Ok(())
    }

    fn poll(&mut self, shared: &Shared) -> Result<()> {
        let mut outputs = Vec::new();
        self.encoder.mft.poll(&mut |output| outputs.push(output))?;
        self.deliver(outputs, shared);
        Ok(())
    }

    fn finish(mut self, shared: &Shared) {
        let mut outputs = Vec::new();
        let _ = self.encoder.mft.finish(&mut |output| outputs.push(output));
        self.deliver(outputs, shared);
    }

    fn deliver(&mut self, outputs: Vec<encode::Output>, shared: &Shared) {
        for output in outputs {
            let codec = self.encoder.codec;
            let (data, keyframe) = mp4::length_prefixed(&output.data, &mut self.sets, codec);
            // The warm-up picture, at time zero, is not part of the video.
            if data.is_empty() || output.time <= 0 {
                continue;
            }
            let pts = rescale(output.time, 10_000_000, self.timescale);
            let mut outputs = shared.outputs();
            if outputs.video.is_none() {
                let Some(config) = self.sets.record(codec) else {
                    continue;
                };
                outputs.video = Some(VideoFormat {
                    width: self.size.0,
                    height: self.size.1,
                    timescale: self.timescale,
                    frame_duration: self.frame_duration,
                    codec,
                    config,
                    color: self.color.0,
                    full_range: self.color.1,
                });
            }
            outputs.packet(Packet {
                track: Track::Video,
                pts,
                dts: pts,
                keyframe,
                data: Arc::from(data),
            });
        }
    }
}

fn same_format(a: &Mode, b: &Mode) -> bool {
    a.width == b.width && a.height == b.height && a.packing == b.packing && a.rate == b.rate
}

/// Encodes frames until the session stops. Returns the frames the encoder
/// had no room for.
fn video_thread(
    shared: &Shared,
    tap: &VideoTap,
    config: &SessionConfig,
    initial: Option<Arc<Mode>>,
) -> u64 {
    let _media = match encode::MediaFoundation::start() {
        Ok(media) => media,
        Err(error) => {
            shared.notify(Notice::Problem(format!("{error:#}")));
            return 0;
        }
    };
    let mut dropped = 0;
    *tap.waker.lock().unwrap_or_else(|error| error.into_inner()) = Some(thread::current());
    let mut state: Option<VideoState> = None;
    // A mode the encoder refused, so it is not retried on every frame.
    let mut refused: Option<Arc<Mode>> = None;
    if let Some(mode) = initial.filter(|mode| mode.color.hdr_transfer().is_none()) {
        match start_encoder(&mode, config, shared) {
            Some(created) => state = Some(created),
            None => refused = Some(mode),
        }
    }
    // Frames are taken once the encoder is ready, so its start-up does not
    // drop them.
    tap.clear();
    tap.active.store(true, Relaxed);
    while !shared.stop.load(Relaxed) {
        let Some(frame) = tap.frames.pop() else {
            if let Some(current) = &mut state
                && let Err(error) = current.poll(shared)
            {
                shared.notify(Notice::Problem(format!("{error:#}")));
                state = None;
            }
            thread::park_timeout(Duration::from_millis(5));
            continue;
        };
        if state
            .as_ref()
            .is_some_and(|current| !same_format(&current.mode, &frame.mode))
        {
            if let Some(previous) = state.take() {
                dropped += previous.encoder.mft.dropped;
                previous.finish(shared);
            }
            shared.reset_video(Some("The video format changed"));
        }
        let usable = frame.mode.color.hdr_transfer().is_none()
            && refused
                .as_ref()
                .is_none_or(|mode| !same_format(mode, &frame.mode));
        if usable && state.is_none() {
            state = start_encoder(&frame.mode, config, shared);
            if state.is_none() {
                refused = Some(frame.mode.clone());
            }
        }
        if let Some(current) = &mut state
            && let Err(error) = current.encode(&frame, shared)
        {
            crate::diagnostics::event("record", format_args!("Video encoding failed: {error:#}"));
            shared.notify(Notice::Problem(format!("{error:#}")));
            refused = Some(frame.mode.clone());
            if let Some(failed) = state.take() {
                dropped += failed.encoder.mft.dropped;
            }
            shared.reset_video(None);
        }
        tap.recycle(frame.data);
    }
    if let Some(current) = state {
        dropped += current.encoder.mft.dropped;
        current.finish(shared);
    }
    dropped
}

/// An encoder for `mode`, or a notice saying why there is none.
fn start_encoder(mode: &Arc<Mode>, config: &SessionConfig, shared: &Shared) -> Option<VideoState> {
    match VideoState::new(mode.clone(), config) {
        Ok(created) => {
            if let Ok(mut name) = shared.encoder.lock() {
                let mft = &created.encoder.mft;
                *name = Some((mft.name.clone(), mft.hardware));
            }
            crate::diagnostics::event(
                "record",
                format_args!(
                    "Encoder {} ({:?}) for {}×{} at {}/{} fps",
                    created.encoder.mft.name,
                    created.encoder.codec,
                    created.size.0,
                    created.size.1,
                    created.rate.0,
                    created.rate.1
                ),
            );
            Some(created)
        }
        Err(error) => {
            shared.notify(Notice::Problem(format!("{error:#}")));
            None
        }
    }
}

fn audio_thread(shared: &Shared, config: &SessionConfig) {
    let _media = match encode::MediaFoundation::start() {
        Ok(media) => media,
        Err(error) => {
            shared.notify(Notice::Problem(format!("{error:#}")));
            return;
        }
    };
    let mut encoder = match encode::aac(AUDIO_BITRATE) {
        Ok(encoder) => encoder,
        Err(error) => {
            shared.notify(Notice::Problem(format!("{error:#}")));
            shared.outputs().audio = None;
            return;
        }
    };
    let mut mixer = mixer::Mixer::default();
    if config.game_audio {
        mixer.sources.push(mixer::Source::new(
            GAME_AUDIO.clone(),
            shared.game_volume.clone(),
        ));
    }
    let mut _microphone = None;
    if let Some(device) = &config.microphone {
        let feed = Arc::new(mixer::Feed::new());
        match open_microphone(device.as_deref(), feed.clone()) {
            Ok(stream) => {
                mixer
                    .sources
                    .push(mixer::Source::new(feed, shared.microphone_volume.clone()));
                _microphone = Some(stream);
            }
            Err(error) => shared.notify(Notice::Problem(format!("Microphone: {error:#}"))),
        }
    }
    let start = Instant::now();
    // Sample 0 of the mix is the sound captured a jitter buffer before the
    // mixer started.
    let base = (start.saturating_duration_since(shared.epoch).as_secs_f64()
        * f64::from(mixer::RATE)) as i64
        - mixer::JITTER as i64;
    let frame = 1024usize;
    let mut mixed = 0u64;
    let mut fed = 0i64;
    let mut encoded = 0i64;
    let mut pcm = Vec::new();
    let mut bytes = Vec::new();
    let mut deliver = |output: encode::Output| {
        let pts = base + encoded * frame as i64;
        encoded += 1;
        shared.outputs().packet(Packet {
            track: Track::Audio,
            pts,
            dts: pts,
            keyframe: true,
            data: Arc::from(output.data),
        });
    };
    while !shared.stop.load(Relaxed) {
        thread::sleep(Duration::from_millis(10));
        let due = (start.elapsed().as_secs_f64() * f64::from(mixer::RATE)) as u64 - mixed;
        mixer.pull(due as usize, &mut pcm);
        mixed += due;
        while pcm.len() >= frame * 2 {
            bytes.clear();
            bytes.extend(pcm.drain(..frame * 2).flat_map(i16::to_le_bytes));
            let time = rescale(base + fed, mixer::RATE, 10_000_000);
            let duration = rescale(frame as i64, mixer::RATE, 10_000_000);
            fed += frame as i64;
            let result = encode::sample(&bytes, time, duration)
                .and_then(|sample| encoder.push(sample, &mut deliver));
            if let Err(error) = result {
                shared.notify(Notice::Problem(format!("Audio encoding failed: {error:#}")));
                return;
            }
        }
    }
    let _ = encoder.finish(&mut deliver);
    for source in &mixer.sources {
        crate::diagnostics::event(
            "record",
            format_args!(
                "Audio source underruns={} trimmed_frames={}",
                source.underruns, source.trimmed
            ),
        );
    }
}

fn open_microphone(device: Option<&str>, feed: Arc<mixer::Feed>) -> Result<cpal::Stream> {
    use cpal::traits::{DeviceTrait, StreamTrait};
    let endpoint = match device {
        Some(id) => crate::audio::Endpoint::parse(id)?,
        None => crate::audio::Endpoint::Default,
    };
    let device = endpoint.resolve(true)?;
    let supported = device.default_input_config()?;
    let config = supported.config();
    let rate = config.sample_rate;
    let channels = config.channels;
    macro_rules! build {
        ($kind:ty) => {
            device.build_input_stream(
                config.clone(),
                move |samples: &[$kind], _| feed.push(samples, rate, channels),
                |_| {},
                None,
            )?
        };
    }
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::F64 => build!(f64),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::I24 => build!(cpal::I24),
        other => bail!("unsupported microphone format {other:?}"),
    };
    stream.play()?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes two seconds of a moving bar and a tone, writes them as MP4
    /// and reads the file back through Windows' own decoders.
    fn round_trip(software: bool, codec: Codec) -> Result<String> {
        let _media = encode::MediaFoundation::start()?;
        let (width, height) = (640u32, 360u32);
        let mut video = encode::VideoEncoder::new(&encode::VideoSettings {
            width,
            height,
            rate: (60, 1),
            bitrate: 4_000_000,
            color: ((1, 1, 1), false),
            codec,
            software,
        })?;
        let name = video.mft.name.clone();
        let mut outputs = Vec::new();
        let mut frame = vec![128u8; (width * height * 3 / 2) as usize];
        for index in 0..120i64 {
            for (row, line) in frame[..(width * height) as usize]
                .chunks_exact_mut(width as usize)
                .enumerate()
            {
                for (column, pixel) in line.iter_mut().enumerate() {
                    let bar = (column + row / 4).abs_diff(index as usize * 5 % width as usize) < 40;
                    *pixel = if bar { 235 } else { 16 };
                }
            }
            let sample = encode::sample(&frame, index * 166_667, 166_667)?;
            video.mft.push(sample, &mut |output| outputs.push(output))?;
            for _ in 0..200 {
                if video.mft.pending() == 0 {
                    break;
                }
                thread::sleep(Duration::from_millis(1));
                video.mft.poll(&mut |output| outputs.push(output))?;
            }
        }
        video.mft.finish(&mut |output| outputs.push(output))?;
        assert_eq!(video.mft.dropped, 0);

        let mut sets = mp4::ParameterSets::default();
        let mut packets = Vec::new();
        for output in outputs {
            let (data, keyframe) = mp4::length_prefixed(&output.data, &mut sets, video.codec);
            let pts = rescale(output.time, 10_000_000, 90_000);
            packets.push(Packet {
                track: Track::Video,
                pts,
                dts: pts,
                keyframe,
                data: Arc::from(data),
            });
        }
        assert!(packets[0].keyframe, "{name} starts without a keyframe");

        let mut aac = encode::aac(AUDIO_BITRATE)?;
        let mut audio = Vec::new();
        for block in 0..94i64 {
            let pcm: Vec<u8> = (0..1024)
                .flat_map(|index| {
                    let t = (block * 1024 + index) as f32 / 48_000.0;
                    let value = ((t * 440.0 * std::f32::consts::TAU).sin() * 8000.0) as i16;
                    [value, value]
                })
                .flat_map(i16::to_le_bytes)
                .collect();
            let time = rescale(block * 1024, 48_000, 10_000_000);
            let sample = encode::sample(&pcm, time, 213_333)?;
            aac.push(sample, &mut |output| audio.push(output))?;
        }
        aac.finish(&mut |output| audio.push(output))?;
        for (index, output) in audio.into_iter().enumerate() {
            let pts = index as i64 * 1024;
            packets.push(Packet {
                track: Track::Audio,
                pts,
                dts: pts,
                keyframe: true,
                data: Arc::from(output.data),
            });
        }

        let folder = tempfile::tempdir()?;
        let format = VideoFormat {
            width,
            height,
            timescale: 90_000,
            frame_duration: 1500,
            codec: video.codec,
            config: sets.record(video.codec).context("no parameter sets")?,
            color: (1, 1, 1),
            full_range: false,
        };
        // A recording receives the two tracks interleaved in time. Cut off
        // before it is finished, as by a crash, it keeps every fragment
        // written: the first second, closed by the second keyframe.
        let mut ordered = packets.clone();
        ordered.sort_by_key(|packet| match packet.track {
            Track::Video => rescale(packet.dts, 90_000, 48_000),
            Track::Audio => packet.dts,
        });
        let crashed = folder.path().join("crashed.mp4");
        let finished = folder.path().join("finished.mp4");
        for (path, finish) in [(&crashed, false), (&finished, true)] {
            let file = File::create(path)?;
            let mut writer = mp4::Writer::crash_safe(
                BufWriter::new(file),
                format.clone(),
                Some(AudioFormat::aac(AUDIO_BITRATE)),
            )?;
            for packet in &ordered {
                writer.write(packet)?;
            }
            if finish {
                writer.finish()?;
            }
        }
        let (pictures, sounds, _) = encode::decode_counts(&crashed)?;
        assert!(
            (55..=65).contains(&pictures),
            "{name}: {pictures} pictures decoded after a crash"
        );
        assert!(sounds >= 20, "{name}: {sounds} audio samples after a crash");
        let reader = crate::gallery::media::Reader::open(&crashed, false, None)?;
        let seconds = reader.duration.as_secs_f64();
        assert!(
            (0.9..=1.1).contains(&seconds),
            "{name}: a crashed recording lasts {seconds} s"
        );
        let (pictures, sounds, _) = encode::decode_counts(&finished)?;
        assert!(pictures >= 115, "{name}: {pictures} pictures recorded");
        assert!(sounds >= 40, "{name}: {sounds} audio samples recorded");
        crate::gallery::media::check_clip(&finished)?;
        crate::gallery::player::check_playback(&finished)?;
        // A cut from the keyframe at 1 s plays as its own file.
        let cut = trim::trim(&finished, 1.2, 1.8)?;
        let (pictures, sounds, _) = encode::decode_counts(&cut)?;
        assert!(
            (45..=50).contains(&pictures),
            "{name}: {pictures} pictures in the cut"
        );
        assert!(sounds >= 15, "{name}: {sounds} audio samples in the cut");
        let seconds = crate::gallery::media::Reader::open(&cut, false, None)?
            .duration
            .as_secs_f64();
        assert!(
            (0.75..=0.9).contains(&seconds),
            "{name}: the cut lasts {seconds} s"
        );

        let path = save_clip(
            folder.path(),
            format,
            Some(AudioFormat::aac(AUDIO_BITRATE)),
            &packets,
        )?;
        let (pictures, sounds, last_audio) = encode::decode_counts(&path)?;
        assert!(pictures >= 115, "{name}: {pictures} pictures decoded");
        assert!(sounds >= 40, "{name}: {sounds} audio samples decoded");
        assert!(
            (17_000_000..=21_000_000).contains(&last_audio),
            "{name}: audio ends at {last_audio}"
        );
        // The gallery plays it back.
        crate::gallery::media::check_clip(&path)?;
        crate::gallery::player::check_playback(&path)?;
        Ok(name)
    }

    #[test]
    fn the_preferred_encoder_makes_a_playable_mp4() -> Result<()> {
        let name = round_trip(false, Codec::H264)?;
        eprintln!("encoder: {name}");
        Ok(())
    }

    #[test]
    fn the_software_encoder_makes_a_playable_mp4() -> Result<()> {
        round_trip(true, Codec::H264).map(drop)
    }

    #[test]
    #[ignore = "requires a GPU HEVC encoder and Windows' HEVC Video Extensions"]
    fn the_gpu_hevc_encoder_makes_a_playable_mp4() -> Result<()> {
        let name = round_trip(false, Codec::Hevc)?;
        eprintln!("encoder: {name}");
        Ok(())
    }

    #[test]
    fn frame_rates_halve_fast_sources() {
        assert_eq!(FrameRate::Source.apply(60, 1), (60, 1));
        assert_eq!(FrameRate::Thirty.apply(60, 1), (60, 2));
        assert_eq!(FrameRate::Thirty.apply(60_000, 1001), (60_000, 2002));
        assert_eq!(FrameRate::Sixty.apply(120, 1), (120, 2));
        assert_eq!(FrameRate::Sixty.apply(50, 1), (50, 1));
        assert_eq!(FrameRate::Thirty.apply(25, 1), (25, 1));
    }

    #[test]
    fn settings_default_and_survive_a_round_trip() -> Result<()> {
        let settings = Settings::default();
        assert!(!settings.replay && settings.game_audio && !settings.microphone);
        assert_eq!(settings.replay_length(), Duration::from_secs(30));
        let changed = Settings {
            replay: true,
            replay_seconds: 60,
            quality: Quality::Low,
            microphone: true,
            microphone_device: Some("mic".into()),
            ..settings
        };
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("recording.json");
        crate::setup::save_json(&path, &changed)?;
        assert_eq!(Settings::load(&path), changed);
        std::fs::write(&path, br#"{"replay": true}"#)?;
        assert_eq!(Settings::load(&path).replay_seconds, 30);
        // Lengths outside 30 seconds to 20 minutes are brought into range.
        for (seconds, length) in [(0, 30), (45, 45), (600, 600), (5000, 1200)] {
            let settings = Settings {
                replay_seconds: seconds,
                ..Settings::default()
            };
            assert_eq!(settings.replay_length(), Duration::from_secs(length));
        }
        // The single folder of the first version becomes the recordings'.
        std::fs::write(&path, br#"{"folder": "D:\\Clips"}"#)?;
        let loaded = Settings::load(&path);
        assert_eq!(loaded.recording_folder, Some(PathBuf::from("D:\\Clips")));
        assert_eq!(loaded.replay_folder, None);
        Ok(())
    }

    #[test]
    fn each_kind_has_its_own_folder() -> Result<()> {
        let mut settings = Settings::default();
        let videos = settings.folder(Folder::Replay)?;
        assert!(videos.ends_with("PlayPort"));
        assert_eq!(settings.folder(Folder::Recording)?, videos);
        let pictures = settings.folder(Folder::Screenshot)?;
        assert!(pictures.ends_with("PlayPort"));
        assert_ne!(pictures, videos);
        *settings.chosen_mut(Folder::Replay) = Some(PathBuf::from("D:\\Replays"));
        assert_eq!(
            settings.folder(Folder::Replay)?,
            PathBuf::from("D:\\Replays")
        );
        assert_eq!(settings.folder(Folder::Recording)?, videos);
        Ok(())
    }
}
