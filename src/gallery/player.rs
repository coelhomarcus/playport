//! The gallery's video player. A thread decodes the file a little ahead
//! through Media Foundation and plays the sound through cpal; the sound
//! keeps the time, and the page shows each picture when its time comes.
//! Without sound, or once it ends, the system clock keeps the time.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, StreamTrait},
};

use super::media::{self, AUDIO, Picture, Reader, Sample, VIDEO};

/// Pictures decoded ahead of the one on screen.
const FRAMES_AHEAD: usize = 6;
/// Seconds of sound decoded ahead.
const SOUND_AHEAD: f64 = 1.0;
/// Below this many seconds of sound, sound is decoded before pictures, so
/// a slow picture never leaves the output without it.
const SOUND_LOW: f64 = 0.3;

/// What the decoder knows once the file is open.
#[derive(Clone, Copy)]
pub struct Info {
    pub width: usize,
    pub height: usize,
    pub duration: Duration,
    /// The output's sample rate, when the file plays with sound.
    pub audio_rate: Option<u32>,
}

/// What the decoder and the sound share with the page, behind one lock.
#[derive(Default)]
struct Queues {
    /// Bumped by each seek; decoded samples of an older one are dropped.
    generation: u64,
    /// Where the last seek went, in 100 ns units.
    base: i64,
    /// Sound frames played since the last seek.
    played: u64,
    frames: VecDeque<(i64, Picture)>,
    /// Interleaved stereo at the output's rate, from `base` on.
    sound: VecDeque<f32>,
    video_done: bool,
    sound_done: bool,
    info: Option<Info>,
    error: Option<String>,
    /// The time on screen when the page last looked, in 100 ns units.
    shown: i64,
}

struct Shared {
    queues: Mutex<Queues>,
    paused: AtomicBool,
    /// The volume from 0 to 1, as `f32` bits.
    volume: AtomicU32,
    muted: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queues> {
        self.queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

enum Command {
    Seek { generation: u64, time: i64 },
    Stop,
}

pub struct Player {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
    playing: bool,
    /// Whether the system clock keeps the time, and from where.
    wall: Option<(Instant, f64)>,
    /// The time while paused or waiting, in seconds.
    held: f64,
    /// Show the next picture whatever its time, after a seek.
    show_next: bool,
    ended: bool,
    texture: Option<egui::TextureHandle>,
}

impl Player {
    /// Opens `path` and starts playing it, with its sound on `output`.
    pub fn open(path: PathBuf, output: crate::audio::Endpoint, volume: f32, muted: bool) -> Self {
        let shared = Arc::new(Shared {
            queues: Mutex::default(),
            paused: AtomicBool::new(false),
            volume: AtomicU32::new(volume.to_bits()),
            muted: AtomicBool::new(muted),
        });
        let (commands, receiver) = mpsc::channel();
        let thread = {
            let shared = shared.clone();
            let path = path.clone();
            std::thread::Builder::new()
                .name("gallery player".into())
                .spawn(move || {
                    if let Err(error) = decode(&path, &output, &shared, &receiver) {
                        let mut queues = shared.lock();
                        queues.error = Some(format!("{error:#}"));
                        queues.video_done = true;
                        queues.sound_done = true;
                    }
                })
                .ok()
        };
        Self {
            shared,
            commands,
            thread,
            playing: true,
            wall: None,
            held: 0.0,
            show_next: true,
            ended: false,
            texture: None,
        }
    }

    pub fn info(&self) -> Option<Info> {
        self.shared.lock().info
    }

    pub fn error(&self) -> Option<String> {
        self.shared.lock().error.clone()
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn texture(&self) -> Option<&egui::TextureHandle> {
        self.texture.as_ref()
    }

    pub fn set_volume(&self, volume: f32, muted: bool) {
        self.shared.volume.store(volume.to_bits(), Relaxed);
        self.shared.muted.store(muted, Relaxed);
    }

    fn duration(&self) -> f64 {
        self.info().map_or(0.0, |info| info.duration.as_secs_f64())
    }

    /// The time on screen, in seconds.
    pub fn position(&mut self) -> f64 {
        let (rate, sound_clock, sound_time, duration) = {
            let queues = self.shared.lock();
            let rate = queues.info.and_then(|info| info.audio_rate);
            let sound_time = rate
                .map(|rate| media::seconds(queues.base) + queues.played as f64 / f64::from(rate));
            let sound_clock = rate.is_some() && !(queues.sound_done && queues.sound.is_empty());
            let duration = queues.info.map_or(0.0, |info| info.duration.as_secs_f64());
            (rate, sound_clock, sound_time, duration)
        };
        let position = match sound_time {
            Some(time) if sound_clock && rate.is_some() => {
                self.wall = None;
                time
            }
            _ if !self.playing => {
                self.wall = None;
                self.held
            }
            _ => {
                let (since, from) = *self
                    .wall
                    .get_or_insert((Instant::now(), sound_time.unwrap_or(self.held)));
                from + since.elapsed().as_secs_f64()
            }
        };
        let position = position.min(duration.max(0.0));
        self.held = position;
        position
    }

    pub fn toggle(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn play(&mut self) {
        if self.ended {
            self.seek(0.0);
        }
        self.playing = true;
        self.shared.paused.store(false, Relaxed);
    }

    pub fn pause(&mut self) {
        self.position();
        self.playing = false;
        self.wall = None;
        self.shared.paused.store(true, Relaxed);
    }

    /// Moves to `seconds`; the picture there shows once it is decoded.
    pub fn seek(&mut self, seconds: f64) {
        let seconds = seconds.clamp(0.0, self.duration().max(0.0));
        let time = media::ticks(seconds);
        let generation = {
            let mut queues = self.shared.lock();
            queues.generation += 1;
            queues.base = time;
            queues.played = 0;
            queues.shown = time;
            queues.frames.clear();
            queues.sound.clear();
            queues.video_done = false;
            queues.sound_done = false;
            queues.generation
        };
        self.held = seconds;
        self.wall = None;
        self.show_next = true;
        self.ended = false;
        let _ = self.commands.send(Command::Seek { generation, time });
    }

    /// Shows the picture due now and says when to look again.
    pub fn update(&mut self, ctx: &egui::Context) -> Option<Duration> {
        let position = self.position();
        let now = media::ticks(position);
        let mut due = None;
        let (next, done) = {
            let mut queues = self.shared.lock();
            queues.shown = now;
            while let Some((time, _)) = queues.frames.front() {
                if *time > now && !self.show_next {
                    break;
                }
                due = queues.frames.pop_front().map(|(_, picture)| picture);
                if self.show_next {
                    self.show_next = false;
                    break;
                }
            }
            let done = queues.video_done
                && queues.frames.is_empty()
                && (queues.sound_done || queues.info.is_some_and(|info| info.audio_rate.is_none()))
                && queues.sound.is_empty();
            (queues.frames.front().map(|(time, _)| *time), done)
        };
        if let Some(picture) = due {
            let image = picture.into_image();
            match &mut self.texture {
                Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ctx.load_texture(
                        "gallery video",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }
        if done && self.playing {
            self.playing = false;
            self.ended = true;
            self.held = self.duration();
            self.shared.paused.store(true, Relaxed);
        }
        if self.show_next {
            return Some(Duration::from_millis(5));
        }
        if !self.playing {
            return None;
        }
        Some(match next {
            Some(time) => {
                Duration::from_secs_f64(media::seconds(time - now).clamp(0.002, 1.0 / 60.0))
            }
            None => Duration::from_millis(5),
        })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The output's stream and how it is laid out.
struct Output {
    _stream: Stream,
    rate: u32,
}

fn open_output(endpoint: &crate::audio::Endpoint, shared: &Arc<Shared>) -> Result<Output> {
    let device = endpoint
        .resolve(false)
        .or_else(|_| crate::audio::Endpoint::Default.resolve(false))?;
    let config = device
        .default_output_config()
        .context("audio output format")?;
    let rate = config.sample_rate();
    let channels = usize::from(config.channels());
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config.config(), channels, shared),
        SampleFormat::F64 => build::<f64>(&device, config.config(), channels, shared),
        SampleFormat::I16 => build::<i16>(&device, config.config(), channels, shared),
        SampleFormat::I32 => build::<i32>(&device, config.config(), channels, shared),
        other => bail!("unsupported audio sample format {other:?}"),
    }?;
    stream.play()?;
    Ok(Output {
        _stream: stream,
        rate,
    })
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    shared: &Arc<Shared>,
) -> Result<Stream> {
    let shared = shared.clone();
    Ok(device.build_output_stream(
        config,
        move |out: &mut [T], _| {
            out.fill(T::EQUILIBRIUM);
            if shared.paused.load(Relaxed) {
                return;
            }
            let volume = f32::from_bits(shared.volume.load(Relaxed));
            let gain = if shared.muted.load(Relaxed) {
                0.0
            } else {
                volume * volume
            };
            let mut queues = shared.lock();
            let mut played = 0;
            for frame in out.chunks_exact_mut(channels) {
                let (Some(left), Some(right)) =
                    (queues.sound.pop_front(), queues.sound.pop_front())
                else {
                    break;
                };
                played += 1;
                if channels == 1 {
                    frame[0] = T::from_sample((left + right) * 0.5 * gain);
                } else {
                    frame[0] = T::from_sample(left * gain);
                    frame[1] = T::from_sample(right * gain);
                }
            }
            queues.played += played;
        },
        |error| {
            crate::diagnostics::event("gallery", format_args!("Audio output: {error}"));
        },
        None,
    )?)
}

/// Linear resampling of interleaved stereo, kept across chunks.
struct Resampler {
    step: f64,
    /// Where the next output falls, from the previous chunk's last frame.
    phase: f64,
    last: [f32; 2],
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self {
            step: f64::from(from) / f64::from(to),
            phase: 0.0,
            last: [0.0; 2],
        }
    }

    fn reset(&mut self) {
        self.phase = 0.0;
        self.last = [0.0; 2];
    }

    fn process(&mut self, input: &[f32]) -> Vec<f32> {
        let frames = input.len() / 2;
        let mut output = Vec::with_capacity((frames as f64 / self.step) as usize * 2 + 4);
        let at = |index: isize| -> [f32; 2] {
            if index < 0 {
                self.last
            } else {
                let index = index as usize * 2;
                [input[index], input[index + 1]]
            }
        };
        // `phase` counts from the previous chunk's last frame, index -1.
        while self.phase < frames as f64 {
            let base = self.phase.floor();
            let fraction = (self.phase - base) as f32;
            let (a, b) = (at(base as isize - 1), at(base as isize));
            output.push(a[0] + (b[0] - a[0]) * fraction);
            output.push(a[1] + (b[1] - a[1]) * fraction);
            self.phase += self.step;
        }
        self.phase -= frames as f64;
        if frames > 0 {
            self.last = at(frames as isize - 1);
        }
        output
    }
}

fn decode(
    path: &std::path::Path,
    endpoint: &crate::audio::Endpoint,
    shared: &Arc<Shared>,
    commands: &Receiver<Command>,
) -> Result<()> {
    let _media = crate::record::encode::MediaFoundation::start()?;
    let output = match open_output(endpoint, shared) {
        Ok(output) => Some(output),
        Err(error) => {
            crate::diagnostics::event("gallery", format_args!("No audio output: {error:#}"));
            None
        }
    };
    let mut reader = Reader::open(path, true, output.as_ref().map(|output| output.rate))?;
    let sound = reader
        .audio_rate
        .zip(output.as_ref().map(|output| output.rate));
    let mut resampler = sound
        .filter(|(from, to)| from != to)
        .map(|(from, to)| Resampler::new(from, to));
    let rate = sound.map(|(_, to)| to);
    {
        let mut queues = shared.lock();
        queues.info = Some(Info {
            width: reader.width,
            height: reader.height,
            duration: reader.duration,
            audio_rate: rate,
        });
        queues.sound_done = rate.is_none();
    }

    let mut generation = 0;
    let mut target = 0i64;
    let (mut video_done, mut sound_done) = (false, rate.is_none());
    let (mut last_video, mut last_sound) = (0i64, 0i64);
    // Whether the sound since the seek has not started yet.
    let mut sound_start = true;
    loop {
        let mut seek = None;
        loop {
            match commands.try_recv() {
                Ok(Command::Seek { generation, time }) => seek = Some((generation, time)),
                Ok(Command::Stop) | Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if let Some((next, time)) = seek {
            reader.seek(time)?;
            generation = next;
            target = time;
            video_done = false;
            sound_done = rate.is_none();
            last_video = time;
            last_sound = time;
            sound_start = true;
            if let Some(resampler) = &mut resampler {
                resampler.reset();
            }
        }

        let (video_room, sound_room, sound_low) = {
            let queues = shared.lock();
            if queues.generation != generation {
                // A seek is on its way.
                (false, false, false)
            } else {
                // Pictures already late are dropped undecoded, so a slow
                // decoder skips pictures instead of falling behind.
                reader.drop_before = queues.shown;
                let samples =
                    |seconds: f64| rate.map_or(0.0, |rate| f64::from(rate) * 2.0 * seconds);
                let queued = queues.sound.len() as f64;
                (
                    queues.frames.len() < FRAMES_AHEAD,
                    queued < samples(SOUND_AHEAD),
                    queued < samples(SOUND_LOW),
                )
            }
        };
        let want_video = !video_done && video_room;
        let want_sound = !sound_done && sound_room;
        let stream = match (want_video, want_sound) {
            (true, true) if sound_low || last_sound < last_video => AUDIO,
            (true, _) => VIDEO,
            (false, true) => AUDIO,
            (false, false) => {
                match commands.recv_timeout(Duration::from_millis(4)) {
                    Ok(Command::Seek {
                        generation: next,
                        time,
                    }) => {
                        reader.seek(time)?;
                        generation = next;
                        target = time;
                        video_done = false;
                        sound_done = rate.is_none();
                        last_video = time;
                        last_sound = time;
                        sound_start = true;
                        if let Some(resampler) = &mut resampler {
                            resampler.reset();
                        }
                    }
                    Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                    Err(RecvTimeoutError::Timeout) => {}
                }
                continue;
            }
        };

        let sample = reader.read(stream)?;
        let mut queues = shared.lock();
        let current = queues.generation == generation;
        match sample {
            Sample::Video { time, picture } => {
                last_video = time;
                // Pictures before the seek's target are decoded only to
                // reach it.
                if current && time + media::ticks(0.008) >= target {
                    queues.frames.push_back((time, picture));
                }
            }
            Sample::Audio { time, samples } => {
                let Some(rate) = rate else { continue };
                let frames = samples.len() / 2;
                let source_rate = reader.audio_rate.unwrap_or(rate);
                last_sound = time + media::ticks(frames as f64 / f64::from(source_rate));
                if !current {
                    continue;
                }
                let mut samples = samples;
                if sound_start {
                    // The sound starts exactly at the target: cut what
                    // comes before, or fill the gap with silence.
                    let offset = media::seconds(target - time) * f64::from(source_rate);
                    if offset >= 0.0 {
                        let skip = (offset.round() as usize).min(frames) * 2;
                        samples.drain(..skip);
                    } else {
                        let pad = (-offset).round() as usize * 2;
                        samples.splice(0..0, std::iter::repeat_n(0.0, pad));
                    }
                    if samples.is_empty() {
                        continue;
                    }
                    sound_start = false;
                }
                let samples = match &mut resampler {
                    Some(resampler) => resampler.process(&samples),
                    None => samples,
                };
                queues.sound.extend(samples);
            }
            Sample::End => {
                if stream == VIDEO {
                    video_done = true;
                    if current {
                        queues.video_done = true;
                    }
                } else {
                    sound_done = true;
                    if current {
                        queues.sound_done = true;
                    }
                }
            }
            Sample::Skip => {}
        }
    }
}

/// Plays a clip the recording tests wrote: it opens, shows pictures, keeps
/// time and reaches its end.
#[cfg(test)]
pub fn check_playback(path: &std::path::Path) -> Result<()> {
    let ctx = egui::Context::default();
    let mut player = Player::open(path.to_owned(), crate::audio::Endpoint::Default, 0.0, true);
    let started = Instant::now();
    let info = loop {
        if let Some(error) = player.error() {
            bail!("{error}");
        }
        if let Some(info) = player.info() {
            break info;
        }
        anyhow::ensure!(
            started.elapsed() < Duration::from_secs(10),
            "the player never opened"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    while player.texture().is_none() {
        anyhow::ensure!(
            started.elapsed() < Duration::from_secs(10),
            "no picture showed"
        );
        player.update(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    // Most of the way through, then the rest plays to the end.
    player.seek(info.duration.as_secs_f64() - 0.5);
    let seeked = Instant::now();
    while player.playing() {
        anyhow::ensure!(
            seeked.elapsed() < Duration::from_secs(10),
            "the clip never ended"
        );
        player.update(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    let position = player.position();
    anyhow::ensure!(
        (position - info.duration.as_secs_f64()).abs() < 0.1,
        "ended at {position}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Resampler;

    #[test]
    fn resampling_keeps_the_length_and_the_level() {
        let mut resampler = Resampler::new(48_000, 44_100);
        let input = vec![0.5f32; 48_000 * 2];
        let mut output = Vec::new();
        for chunk in input.chunks(1024 * 2) {
            output.extend(resampler.process(chunk));
        }
        let frames = output.len() / 2;
        assert!((44_099..=44_101).contains(&frames), "{frames} frames");
        // After the first frame, which ramps from silence, the level holds.
        assert!(output[4..].iter().all(|sample| (sample - 0.5).abs() < 1e-6));
    }
}
