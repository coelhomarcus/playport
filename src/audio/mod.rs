mod clock;
mod pcm;
mod resample;
pub mod tone;

use std::{
    collections::VecDeque,
    fmt::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use cpal::{
    Device, DeviceId, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use winit::event_loop::EventLoopProxy;

use crate::Event;
use clock::{Anchor, Controller};
use pcm::{Input, Output, Stats};
use resample::Adaptive;

const OPEN_TIMEOUT: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(1);
const HISTORY: usize = 16;
pub const MAX_DELAY_MS: u32 = 200;

#[derive(Clone, Default)]
pub enum Endpoint {
    #[default]
    Default,
    Id(DeviceId),
}

impl Endpoint {
    pub fn parse(name: &str) -> Result<Self> {
        if name == "default" {
            Ok(Self::Default)
        } else {
            Ok(Self::Id(name.parse()?))
        }
    }

    pub(crate) fn resolve(&self, input: bool) -> Result<Device> {
        let host = cpal::default_host();
        match self {
            Self::Default if input => host.default_input_device(),
            Self::Default => host.default_output_device(),
            Self::Id(id) if input => host
                .input_devices()?
                .find(|device| device.id().is_ok_and(|actual| actual == *id)),
            Self::Id(id) => host
                .output_devices()?
                .find(|device| device.id().is_ok_and(|actual| actual == *id)),
        }
        .with_context(|| {
            format!(
                "selected audio {} unavailable",
                if input { "input" } else { "output" }
            )
        })
    }
}

pub fn list() -> Result<()> {
    for (direction, input) in [("Input", true), ("Output", false)] {
        outln!("{direction}");
        for (id, name) in catalog(input)? {
            outln!("  {id}  {name}");
        }
    }
    Ok(())
}

pub fn catalog(input: bool) -> Result<Vec<(String, String)>> {
    let host = cpal::default_host();
    let devices: Vec<_> = if input {
        host.input_devices()?.collect()
    } else {
        host.output_devices()?.collect()
    };
    devices
        .into_iter()
        .map(|device| {
            Ok((
                device.id()?.to_string(),
                device.description()?.name().to_owned(),
            ))
        })
        .collect()
}

#[derive(Clone)]
pub struct Options {
    pub input: Endpoint,
    pub output: Endpoint,
    pub alternate: Option<Endpoint>,
    pub mix: Mix,
    pub exercise: bool,
    pub bypass: bool,
    pub delay_ms: u32,
    /// Plays on the system default while a chosen output is not connected,
    /// and returns to it once it is. Profiles use it; the command line
    /// waits for the output it names.
    pub fallback_output: bool,
}

/// How often a monitor playing on the system default looks for the output
/// it was given.
const FALLBACK_CHECK: Duration = Duration::from_secs(2);
/// The status detail while the chosen output is missing.
pub const FALLBACK_NOTE: &str = "saved output missing, playing on the system default";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Mix {
    pub volume: u8,
    pub muted: bool,
    /// Brings quiet sounds up and loud ones down.
    pub night: bool,
    /// The equalizer's bands, from -12 to +12 dB.
    pub bass: i8,
    pub mid: i8,
    pub treble: i8,
}

impl Default for Mix {
    fn default() -> Self {
        Self {
            volume: 100,
            muted: false,
            night: false,
            bass: 0,
            mid: 0,
            treble: 0,
        }
    }
}

impl Mix {
    pub fn tone(self) -> tone::Settings {
        let band = |db: i8| db.clamp(*tone::BAND_DB.start(), *tone::BAND_DB.end());
        tone::Settings {
            night: self.night,
            bass: band(self.bass),
            mid: band(self.mid),
            treble: band(self.treble),
        }
    }
}

struct OutputLevel {
    value: AtomicU64,
    updates: AtomicU64,
    /// The loudest sample of each channel since the meter last read it, as
    /// the bits of a positive `f32`, which order as the numbers do.
    peaks: [AtomicU32; 2],
}

impl OutputLevel {
    fn new(mix: Mix) -> Self {
        Self {
            value: AtomicU64::new(Self::encode(mix)),
            updates: AtomicU64::new(0),
            peaks: Default::default(),
        }
    }

    fn encode(mix: Mix) -> u64 {
        let tone = mix.tone();
        u64::from(mix.volume.min(100))
            | (u64::from(mix.muted) << 8)
            | (u64::from(tone.night) << 9)
            | (u64::from(tone.bass as u8) << 16)
            | (u64::from(tone.mid as u8) << 24)
            | (u64::from(tone.treble as u8) << 32)
    }

    fn get(&self) -> Mix {
        let value = self.value.load(Relaxed);
        Mix {
            volume: (value & 255) as u8,
            muted: value & 256 != 0,
            night: value & 512 != 0,
            bass: (value >> 16) as u8 as i8,
            mid: (value >> 24) as u8 as i8,
            treble: (value >> 32) as u8 as i8,
        }
    }

    fn set(&self, mix: Mix) {
        let value = Self::encode(mix);
        if self.value.swap(value, Relaxed) != value {
            self.updates.fetch_add(1, Relaxed);
        }
    }

    fn peak(&self, channel: usize, value: f32) {
        self.peaks[channel].fetch_max(value.abs().to_bits(), Relaxed);
    }

    /// The loudest sample of each channel since the last call, 0 to 1.
    fn take_peaks(&self) -> [f32; 2] {
        self.peaks
            .each_ref()
            .map(|peak| f32::from_bits(peak.swap(0, Relaxed)).min(1.0))
    }
}

#[derive(Clone, Copy)]
struct Request {
    enabled: bool,
    alternate: bool,
    revision: u64,
}

pub struct Monitor {
    request: Arc<Mutex<Request>>,
    level: Arc<OutputLevel>,
    has_alternate: bool,
    worker: JoinHandle<String>,
}

impl Monitor {
    pub fn start(
        options: Options,
        stop: Arc<AtomicBool>,
        proxy: EventLoopProxy<Event>,
        revision: u64,
    ) -> Result<Self> {
        let request = Arc::new(Mutex::new(Request {
            enabled: !options.exercise,
            alternate: false,
            revision: 0,
        }));
        let control = request.clone();
        let level = Arc::new(OutputLevel::new(options.mix));
        let worker_level = level.clone();
        let has_alternate = options.alternate.is_some();
        let worker = thread::Builder::new()
            .name("audio monitor".into())
            .spawn(move || run(options, control, worker_level, stop, proxy, revision))?;
        Ok(Self {
            request,
            level,
            has_alternate,
            worker,
        })
    }

    pub fn mix(&self) -> Mix {
        self.level.get()
    }

    pub fn set_mix(&self, mix: Mix) {
        self.level.set(mix);
    }

    /// The loudest sound of each channel since the last call, 0 to 1,
    /// after the volume and the tone.
    pub fn take_peaks(&self) -> [f32; 2] {
        self.level.take_peaks()
    }

    pub fn has_alternate(&self) -> bool {
        self.has_alternate
    }

    pub fn switch_output(&self) {
        if self.has_alternate {
            self.change(|request| request.alternate = !request.alternate);
        }
    }

    fn change(&self, change: impl FnOnce(&mut Request)) {
        let mut request = self.request.lock().expect("audio request lock");
        change(&mut request);
        request.revision += 1;
        self.worker.thread().unpark();
    }

    pub fn finish(self) -> String {
        self.worker.thread().unpark();
        self.worker
            .join()
            .unwrap_or_else(|_| "audio_failure=audio worker panicked\n".into())
    }

    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
}

struct Running {
    input: Stream,
    output: Stream,
    stats: Arc<Stats>,
    format: String,
    rate: u32,
    output_rate: u32,
    capacity: usize,
    generation: u64,
    observed_frames: (u64, u64),
    observed_at: (Instant, Instant),
    clock_epoch: Instant,
    clock: Controller,
    queue_target: usize,
    queue_deadband: usize,
    prefill: usize,
    filter_delay: Option<usize>,
    last_clock_poll: Instant,
    checkpoints: VecDeque<(u64, usize)>,
}

fn run(
    options: Options,
    control: Arc<Mutex<Request>>,
    level: Arc<OutputLevel>,
    stop: Arc<AtomicBool>,
    proxy: EventLoopProxy<Event>,
    revision_id: u64,
) -> String {
    let start = Instant::now();
    let mut timeline = VecDeque::new();
    let mut reports = VecDeque::new();
    let mut running = None::<Running>;
    let mut revision = u64::MAX;
    let mut generation = 0;
    let mut step = 0;
    let mut retry_at = start;
    // Playing on the system default while the chosen output is missing.
    let mut on_fallback = false;
    let mut fallback_check = start;
    let mut last_status = String::new();
    let mut status = |message: &str| {
        if message != last_status {
            last_status = message.into();
            let elapsed = start.elapsed().as_secs_f64();
            remember(
                &mut timeline,
                format!("audio_event_s={elapsed:.3} {message}"),
            );
            let _ = proxy.send_event(Event::AudioStatus(revision_id, message.into()));
        }
    };

    while !stop.load(Relaxed) {
        let now = Instant::now();
        if options.exercise
            && [2, 6, 10, 14, 17]
                .get(step)
                .is_some_and(|&second| start.elapsed().as_secs() >= second)
        {
            let mut request = control.lock().expect("audio request lock");
            match step {
                0 | 4 => request.enabled = true,
                1 => request.alternate = options.alternate.is_some(),
                2 => {
                    if let Some(active) = &running {
                        active.stats.fault.store(4, Release);
                    }
                }
                3 => request.enabled = false,
                _ => unreachable!(),
            }
            if step != 2 {
                request.revision += 1;
            }
            step += 1;
        }

        let request = *control.lock().expect("audio request lock");
        if request.revision != revision {
            revision = request.revision;
            if let Some(active) = running.take() {
                remember(&mut reports, active.finish());
            }
            retry_at = now;
            if request.enabled {
                status("Opening audio");
            } else {
                status("Audio disabled");
            }
        }
        if let Some(active) = &mut running
            && let Some(reason) = active.problem(now)
        {
            let active = running.take().expect("active audio session");
            remember(&mut reports, active.finish());
            status(reason);
            retry_at = Instant::now() + RETRY;
        }
        let output = if request.alternate {
            options.alternate.as_ref().unwrap_or(&options.output)
        } else {
            &options.output
        };
        // Back to the chosen output as soon as it is connected again.
        if on_fallback && running.is_some() && now >= fallback_check {
            fallback_check = now + FALLBACK_CHECK;
            if output.resolve(false).is_ok()
                && let Some(active) = running.take()
            {
                remember(&mut reports, active.finish());
                on_fallback = false;
                retry_at = now;
                status("Opening audio");
            }
        }
        if request.enabled && running.is_none() && now >= retry_at {
            // A profile's output that is not connected plays on the system
            // default meanwhile.
            let fallback = options.fallback_output
                && matches!(output, Endpoint::Id(_))
                && output.resolve(false).is_err();
            let system_default = Endpoint::Default;
            let target = if fallback { &system_default } else { output };
            let cancelled = || {
                stop.load(Relaxed)
                    || control.lock().expect("audio request lock").revision != request.revision
            };
            let result = open(&options, target, &level, &cancelled, generation + 1);
            if cancelled() {
                continue;
            }
            match result {
                Ok(active) => {
                    generation += 1;
                    if fallback {
                        status(&format!(
                            "Audio active · {} · {FALLBACK_NOTE}",
                            active.format
                        ));
                    } else {
                        status(&format!("Audio active · {}", active.format));
                    }
                    on_fallback = fallback;
                    fallback_check = now + FALLBACK_CHECK;
                    running = Some(active);
                }
                Err(error) => {
                    status(&format!("Audio waiting · {error:#}"));
                    retry_at = Instant::now() + RETRY;
                }
            }
        }
        thread::park_timeout(Duration::from_millis(100));
    }
    if let Some(active) = running.take() {
        remember(&mut reports, active.finish());
    }

    let final_mix = level.get();
    let mut report = format!(
        "audio_worker_revision={revision_id}\naudio_sessions={generation}\naudio_muted={}\naudio_volume_percent={}\naudio_initial_muted={}\naudio_initial_volume_percent={}\naudio_mix_updates={}\naudio_exercise={}\naudio_bypass={}\naudio_added_delay_ms={}\n",
        final_mix.muted,
        final_mix.volume,
        options.mix.muted,
        options.mix.volume.min(100),
        level.updates.load(Relaxed),
        options.exercise,
        options.bypass,
        options.delay_ms
    );
    for line in timeline.into_iter().chain(reports) {
        let _ = writeln!(report, "{line}");
    }
    report
}

fn remember(history: &mut VecDeque<String>, entry: String) {
    if history.len() == HISTORY {
        history.pop_front();
    }
    history.push_back(entry);
}

fn open(
    options: &Options,
    output: &Endpoint,
    level: &Arc<OutputLevel>,
    cancelled: &impl Fn() -> bool,
    generation: u64,
) -> Result<Running> {
    let input = options.input.resolve(true)?;
    let output = output.resolve(false)?;
    let source = input
        .default_input_config()
        .context("audio input native format")?;
    let sink = output
        .default_output_config()
        .context("audio output native format")?;
    let channels = usize::from(source.channels());
    let output_channels = usize::from(sink.channels());
    let rate = source.sample_rate();
    let output_rate = sink.sample_rate();
    ensure!(
        !options.bypass || rate == output_rate,
        "audio bypass requires matching sample rates ({rate} vs {output_rate} Hz)"
    );
    ensure!(
        (1..=2).contains(&channels)
            && (channels == output_channels || (channels == 1 && output_channels == 2)),
        "audio channel layouts differ ({} to {})",
        channels,
        output_channels
    );
    ensure!(
        (8_000..=192_000).contains(&rate) && (8_000..=192_000).contains(&output_rate),
        "unsupported audio sample rates ({rate} vs {output_rate} Hz)"
    );

    ensure!(!cancelled(), "audio opening cancelled");

    let clock_epoch = Instant::now();
    let capacity = rate as usize / 2;
    let adaptive = if options.bypass {
        None
    } else {
        Some(Adaptive::new(rate, output_rate, channels).context("initialize audio resampler")?)
    };
    let filter_delay = adaptive.as_ref().map(Adaptive::output_delay);
    let filter_reserve = adaptive.as_ref().map_or(0, Adaptive::input_frames_max);
    let (producer, consumer) = pcm::pair(
        capacity,
        channels,
        output_channels,
        level.clone(),
        output_rate,
        adaptive,
    );
    let stats = producer.stats.clone();
    let input_name = input.description()?.name().to_owned();
    let output_name = output.description()?.name().to_owned();
    let input_stream = dispatch_input(&input, &source, producer).context("open audio input")?;
    let output_stream = dispatch_output(&output, &sink, consumer).context("open audio output")?;
    let input_buffer = input_stream
        .buffer_size()
        .context("audio input buffer size")?;
    let output_buffer = output_stream
        .buffer_size()
        .context("audio output buffer size")?;
    let output_in_source_frames =
        (u64::from(output_buffer) * u64::from(rate)).div_ceil(u64::from(output_rate)) as usize;
    let largest_buffer = (input_buffer as usize).max(output_in_source_frames);
    let delay = (u64::from(options.delay_ms) * u64::from(rate)).div_ceil(1000) as usize;
    let reserve = (largest_buffer * 2).max(output_in_source_frames + filter_reserve);
    let prefill = reserve + delay;
    let limit = prefill + largest_buffer * 2;
    ensure!(
        input_buffer > 0 && output_buffer > 0 && limit <= capacity,
        "audio device buffers and configured delay exceed the monitoring capacity"
    );
    stats.set_buffer_frames(prefill, limit);
    ensure!(!cancelled(), "audio opening cancelled");

    output_stream.play().context("start audio output")?;
    input_stream.play().context("start audio input")?;
    let conversion = if channels != output_channels {
        "mono→stereo"
    } else {
        "channels preserved"
    };
    let format = format!(
        "{input_name:?} → {output_name:?}, {rate}→{output_rate} Hz, {channels} {:?} → {output_channels} {:?}, {conversion}, buffers={input_buffer}/{output_buffer} frames",
        source.sample_format(),
        sink.sample_format()
    );
    let now = Instant::now();
    Ok(Running {
        input: input_stream,
        output: output_stream,
        stats,
        format,
        rate,
        output_rate,
        capacity,
        generation,
        observed_frames: (0, 0),
        observed_at: (now, now),
        clock_epoch,
        clock: Controller::new(rate, output_rate),
        queue_target: prefill - output_in_source_frames,
        queue_deadband: largest_buffer / 2,
        prefill,
        filter_delay,
        last_clock_poll: now,
        checkpoints: VecDeque::new(),
    })
}

impl Running {
    fn problem(&mut self, now: Instant) -> Option<&'static str> {
        let reason = match self.stats.fault.load(Acquire) {
            1 => Some("Audio disconnected · retrying"),
            2 => Some("Audio route or configuration changed · retrying"),
            3 => Some("Audio stream error · retrying"),
            4 => Some("Simulated audio disconnection · retrying"),
            _ => None,
        };
        if reason.is_some() {
            return reason;
        }
        let input = self.stats.input_frames.load(Relaxed);
        let output = self.stats.output_frames.load(Relaxed);
        if input != self.observed_frames.0 {
            self.observed_at.0 = now;
        }
        if output != self.observed_frames.1 {
            self.observed_at.1 = now;
        }
        self.observed_frames = (input, output);
        self.poll_clocks(now);
        (now.duration_since(self.observed_at.0.min(self.observed_at.1)) > OPEN_TIMEOUT)
            .then_some("Audio callbacks stopped · retrying")
    }

    fn poll_clocks(&mut self, now: Instant) {
        let epoch = self.stats.reset_epoch.load(Acquire);
        if epoch != self.clock.reset_epoch {
            self.clock.reset(epoch);
        }
        let input = self
            .stats
            .input_clock
            .latest()
            .map(|point| (point, Anchor::measure(self.clock_epoch, &self.input)));
        let output = self
            .stats
            .output_clock
            .latest()
            .map(|point| (point, Anchor::measure(self.clock_epoch, &self.output)));
        let dt = now.saturating_duration_since(self.last_clock_poll);
        self.last_clock_poll = now;
        if self.clock.observe(input, output) {
            self.stats.discontinuity();
            self.clock.reset(self.stats.reset_epoch.load(Acquire));
            return;
        }

        let occupied = self.stats.occupancy.load(Relaxed);
        let primed = self.stats.primed.load(Relaxed);
        if self.filter_delay.is_some() {
            let correction = self.clock.correction(
                dt,
                primed.then_some(occupied),
                self.queue_target,
                self.queue_deadband,
            );
            self.stats.correction_ppm.store(correction, Relaxed);
        }
        let seconds = now.saturating_duration_since(self.clock_epoch).as_secs();
        if primed
            && self
                .checkpoints
                .back()
                .is_none_or(|&(previous, _)| seconds >= previous + 60)
        {
            if self.checkpoints.len() == 61 {
                self.checkpoints.pop_front();
            }
            self.checkpoints.push_back((seconds, occupied));
        }
    }

    fn finish(self) -> String {
        self.stats.closing.store(true, Release);
        drop(self.output);
        drop(self.input);
        let mut report = format!("audio_generation={} {}\n", self.generation, self.format);
        for (label, value) in [
            ("input_frames", &self.stats.input_frames),
            ("output_frames", &self.stats.output_frames),
            ("monitored_frames", &self.stats.played_frames),
            ("silence_frames", &self.stats.silent_frames),
            ("muted_frames", &self.stats.muted_frames),
            ("underruns", &self.stats.underruns),
            ("overflows", &self.stats.overflows),
            ("discarded_frames", &self.stats.discarded_frames),
            ("backend_xruns", &self.stats.xruns),
        ] {
            let _ = writeln!(report, "audio_{label}={}", value.load(Relaxed));
        }
        if self.stats.overflows.load(Relaxed) > 0 {
            let frame = self.stats.last_overflow_input_frame.load(Relaxed);
            let _ = writeln!(
                report,
                "audio_last_overflow_input_frame={frame} nominal_s={:.3}",
                frame as f64 / f64::from(self.rate)
            );
        }
        for (label, value) in [
            ("ring_capacity", self.capacity),
            ("ring_limit", self.stats.limit()),
            (
                "ring_occupancy_last_output",
                self.stats.occupancy.load(Relaxed),
            ),
            (
                "ring_occupancy_peak",
                self.stats.occupancy_peak.load(Relaxed),
            ),
            (
                "input_callback_max",
                self.stats.input_callback_max.load(Relaxed),
            ),
            ("ring_prefill", self.prefill),
            ("ring_target_after_output", self.queue_target),
        ] {
            let _ = writeln!(
                report,
                "audio_{label}_frames={value} ms={:.3}",
                1000.0 * value as f64 / f64::from(self.rate)
            );
        }
        let output_max = self.stats.output_callback_max.load(Relaxed);
        let _ = writeln!(
            report,
            "audio_output_callback_max_frames={output_max} ms={:.3}",
            1000.0 * output_max as f64 / f64::from(self.output_rate)
        );
        if let Some(delay) = self.filter_delay {
            let _ = writeln!(
                report,
                "audio_resampler=sinc delay_output_frames={delay} ms={:.3}",
                1000.0 * delay as f64 / f64::from(self.output_rate)
            );
        } else {
            let _ = writeln!(report, "audio_resampler=bypass");
        }
        self.clock.report(&mut report);
        for (seconds, frames) in self.checkpoints {
            let _ = writeln!(
                report,
                "audio_queue_after_output_at_s={seconds} input_frames={frames}"
            );
        }
        let _ = writeln!(
            report,
            "audio_capture_to_callback_ms {}",
            self.stats.input_clock_age.summarize()
        );
        let _ = writeln!(
            report,
            "audio_callback_to_predicted_playback_ms {}",
            self.stats.output_clock_lead.summarize()
        );
        report
    }
}

fn on_error(stats: Arc<Stats>) -> impl FnMut(cpal::Error) + Send + 'static {
    move |error| {
        if stats.closing.load(Acquire) {
            return;
        }
        let code = match error.kind() {
            ErrorKind::Xrun => {
                stats.xrun();
                return;
            }
            ErrorKind::RealtimeDenied => return,
            ErrorKind::DeviceNotAvailable => 1,
            ErrorKind::DeviceChanged | ErrorKind::StreamInvalidated => 2,
            _ => 3,
        };
        let _ = stats.fault.compare_exchange(0, code, Release, Relaxed);
    }
}

macro_rules! dispatch_pcm {
    ($format:expr, $build:ident ($($arg:expr),+)) => {
        match $format {
            SampleFormat::F32 => $build::<f32>($($arg),+),
            SampleFormat::F64 => $build::<f64>($($arg),+),
            SampleFormat::I16 => $build::<i16>($($arg),+),
            SampleFormat::I24 => $build::<cpal::I24>($($arg),+),
            SampleFormat::I32 => $build::<i32>($($arg),+),
            other => bail!("unsupported audio sample format {other:?}"),
        }
    };
}

fn dispatch_input(device: &Device, config: &SupportedStreamConfig, input: Input) -> Result<Stream> {
    dispatch_pcm!(
        config.sample_format(),
        build_input(device, config.config(), input)
    )
}

fn dispatch_output(
    device: &Device,
    config: &SupportedStreamConfig,
    output: Output,
) -> Result<Stream> {
    dispatch_pcm!(
        config.sample_format(),
        build_output(device, config.config(), output)
    )
}

fn build_input<T: SizedSample>(
    device: &Device,
    config: StreamConfig,
    mut input: Input,
) -> Result<Stream>
where
    f64: FromSample<T>,
{
    let errors = on_error(input.stats.clone());
    let (rate, channels) = (config.sample_rate, config.channels);
    Ok(device.build_input_stream(
        config,
        move |samples: &[T], info| {
            if input.stats.closing.load(Acquire) {
                return;
            }
            let time = info.timestamp();
            input
                .stats
                .input_clock
                .publish(input.stats.input_frames.load(Relaxed), time.capture);
            input
                .stats
                .input_clock_age
                .record(time.callback.saturating_duration_since(time.capture));
            input.capture(samples);
            // Recordings take the game audio too, whatever the volume.
            crate::record::GAME_AUDIO.push(samples, rate, channels);
        },
        errors,
        Some(OPEN_TIMEOUT),
    )?)
}

fn build_output<T: SizedSample + FromSample<f64>>(
    device: &Device,
    config: StreamConfig,
    mut output: Output,
) -> Result<Stream> {
    let errors = on_error(output.stats.clone());
    Ok(device.build_output_stream(
        config,
        move |samples: &mut [T], info| {
            if output.stats.closing.load(Acquire) {
                samples.fill(T::EQUILIBRIUM);
                return;
            }
            let time = info.timestamp();
            output
                .stats
                .output_clock
                .publish(output.stats.output_frames.load(Relaxed), time.playback);
            output
                .stats
                .output_clock_lead
                .record(time.playback.saturating_duration_since(time.callback));
            output.render(samples);
        },
        errors,
        Some(OPEN_TIMEOUT),
    )?)
}
