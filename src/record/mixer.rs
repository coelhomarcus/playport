//! Audio for recordings: the game audio the monitor captures and an
//! optional microphone, each resampled to 48 kHz stereo and mixed at its
//! own volume on a clock-paced tick.
//!
//! Each source drains through a small jitter buffer. The mixer takes
//! exactly the samples the clock says are due, so a source that runs fast
//! or slow against the clock is trimmed or padded at the buffer's edges and
//! audio stays in step with video over long recordings.

use std::{
    collections::VecDeque,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed},
    },
};

use anyhow::Result;
use cpal::{FromSample, Sample};
use rtrb::{Consumer, Producer, RingBuffer};
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction, audioadapter_buffers::direct::InterleavedSlice, calculate_cutoff,
};

pub const RATE: u32 = 48_000;
/// How much each source keeps before it plays, to absorb callback jitter.
pub const JITTER: usize = RATE as usize * 60 / 1000;
/// More than this waiting in a source is trimmed back to `JITTER`.
const MOST: usize = RATE as usize / 5;
/// Samples a feed holds before the mixer reads them: one second at most.
const FEED_CAPACITY: usize = 192_000 * 2;

/// A path for one source's PCM, from its audio callback to the mixer. The
/// callback never blocks: it skips a write when the mixer is attaching.
pub struct Feed {
    active: AtomicBool,
    /// The source's rate and channels, as `rate << 8 | channels`.
    format: AtomicU64,
    producer: Mutex<Option<Producer<f32>>>,
}

/// The game audio, written by the monitor's input callback.
pub static GAME_AUDIO: LazyLock<Arc<Feed>> = LazyLock::new(|| Arc::new(Feed::new()));

impl Feed {
    pub fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            format: AtomicU64::new(0),
            producer: Mutex::new(None),
        }
    }

    /// Copies interleaved samples in, as many whole frames as fit.
    pub fn push<T: Sample>(&self, samples: &[T], rate: u32, channels: u16)
    where
        f64: FromSample<T>,
    {
        if !self.active.load(Relaxed) || channels == 0 {
            return;
        }
        let Ok(mut slot) = self.producer.try_lock() else {
            return;
        };
        let Some(ring) = slot.as_mut() else {
            return;
        };
        self.format
            .store((u64::from(rate) << 8) | u64::from(channels), Relaxed);
        let channels = usize::from(channels);
        let count = samples.len().min(ring.slots()) / channels * channels;
        if let Ok(chunk) = ring.write_chunk_uninit(count) {
            chunk.fill_from_iter(
                samples[..count]
                    .iter()
                    .map(|&sample| sample.to_sample::<f64>() as f32),
            );
        }
    }

    /// Starts taking samples, for one reader.
    pub fn attach(&self) -> Consumer<f32> {
        let (producer, consumer) = RingBuffer::new(FEED_CAPACITY);
        *self.producer.lock().expect("feed lock") = Some(producer);
        self.active.store(true, Relaxed);
        consumer
    }

    pub fn detach(&self) {
        self.active.store(false, Relaxed);
        *self.producer.lock().expect("feed lock") = None;
    }

    fn format(&self) -> Option<(u32, usize)> {
        let value = self.format.load(Relaxed);
        let channels = (value & 255) as usize;
        (channels > 0).then_some(((value >> 8) as u32, channels))
    }
}

impl Default for Feed {
    fn default() -> Self {
        Self::new()
    }
}

/// One source's resampler to 48 kHz stereo.
struct Convert {
    rate: u32,
    filter: Option<Async<f32>>,
    pending: Vec<f32>,
    output: Vec<f32>,
}

impl Convert {
    fn new(rate: u32) -> Result<Self> {
        let filter = if rate == RATE {
            None
        } else {
            let sinc_len = 64;
            let window = WindowFunction::BlackmanHarris2;
            Some(Async::new_sinc(
                f64::from(RATE) / f64::from(rate),
                1.0,
                &SincInterpolationParameters {
                    sinc_len,
                    f_cutoff: Some(calculate_cutoff::<f32>(sinc_len, window)),
                    oversampling_factor: 64,
                    interpolation: SincInterpolationType::Linear,
                    window,
                },
                256,
                2,
                FixedAsync::Input,
            )?)
        };
        let output = vec![0.0; filter.as_ref().map_or(0, |f| f.output_frames_max() * 2)];
        Ok(Self {
            rate,
            filter,
            pending: Vec::new(),
            output,
        })
    }

    /// Adds stereo frames at the source rate; resampled frames go to `queue`.
    fn add(&mut self, stereo: &[f32], queue: &mut VecDeque<[f32; 2]>) {
        let Some(filter) = &mut self.filter else {
            queue.extend(stereo.as_chunks::<2>().0);
            return;
        };
        self.pending.extend_from_slice(stereo);
        loop {
            let need = filter.input_frames_next();
            if self.pending.len() < need * 2 {
                break;
            }
            let Ok(source) = InterleavedSlice::new(&self.pending[..need * 2], 2, need) else {
                break;
            };
            let capacity = self.output.len() / 2;
            let Ok(mut sink) = InterleavedSlice::new_mut(&mut self.output, 2, capacity) else {
                break;
            };
            let Ok((used, written)) = filter.process_into_buffer(&source, &mut sink, None) else {
                self.pending.clear();
                break;
            };
            queue.extend(self.output[..written * 2].as_chunks::<2>().0);
            self.pending.drain(..used * 2);
        }
    }
}

pub struct Source {
    feed: Arc<Feed>,
    consumer: Consumer<f32>,
    volume: Arc<AtomicU8>,
    convert: Option<Convert>,
    channels: usize,
    queue: VecDeque<[f32; 2]>,
    primed: bool,
    scratch: Vec<f32>,
    pub underruns: u64,
    pub trimmed: u64,
}

impl Source {
    pub fn new(feed: Arc<Feed>, volume: Arc<AtomicU8>) -> Self {
        let consumer = feed.attach();
        Self {
            feed,
            consumer,
            volume,
            convert: None,
            channels: 0,
            queue: VecDeque::new(),
            primed: false,
            scratch: Vec::new(),
            underruns: 0,
            trimmed: 0,
        }
    }

    /// Moves what the callback wrote into the 48 kHz queue.
    fn collect(&mut self) {
        let available = self.consumer.slots();
        let Some((rate, channels)) = self.feed.format() else {
            return;
        };
        if self
            .convert
            .as_ref()
            .is_none_or(|convert| convert.rate != rate)
            || self.channels != channels
        {
            match Convert::new(rate) {
                Ok(convert) => self.convert = Some(convert),
                Err(_) => {
                    if let Ok(chunk) = self.consumer.read_chunk(available) {
                        chunk.commit_all();
                    }
                    return;
                }
            }
            self.channels = channels;
        }
        let frames = available / channels;
        let Ok(chunk) = self.consumer.read_chunk(frames * channels) else {
            return;
        };
        let (first, second) = chunk.as_slices();
        self.scratch.clear();
        let mut frame = Vec::with_capacity(channels);
        for &sample in first.iter().chain(second) {
            frame.push(sample);
            if frame.len() == channels {
                // Mono plays on both sides; beyond stereo, the first two.
                let (left, right) = if channels == 1 {
                    (frame[0], frame[0])
                } else {
                    (frame[0], frame[1])
                };
                self.scratch.extend_from_slice(&[left, right]);
                frame.clear();
            }
        }
        chunk.commit_all();
        if let Some(convert) = &mut self.convert {
            convert.add(&self.scratch, &mut self.queue);
        }
    }

    /// Adds this source's next `due` frames into `mix`.
    fn mix_into(&mut self, mix: &mut [[f32; 2]]) {
        let due = mix.len();
        if !self.primed {
            if self.queue.len() < JITTER + due {
                return;
            }
            self.primed = true;
        }
        if self.queue.len() > MOST + due {
            let extra = self.queue.len() - JITTER - due;
            self.queue.drain(..extra);
            self.trimmed += extra as u64;
        }
        let gain = f32::from(self.volume.load(Relaxed).min(100)) / 100.0;
        let taken = due.min(self.queue.len());
        for (target, [left, right]) in mix.iter_mut().zip(self.queue.drain(..taken)) {
            target[0] += left * gain;
            target[1] += right * gain;
        }
        if taken < due {
            // Ran dry: play silence and fill the jitter buffer again.
            self.primed = false;
            self.underruns += 1;
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.feed.detach();
    }
}

#[derive(Default)]
pub struct Mixer {
    pub sources: Vec<Source>,
    mix: Vec<[f32; 2]>,
}

impl Mixer {
    /// The next `due` frames of the mix, as interleaved 16-bit stereo.
    pub fn pull(&mut self, due: usize, out: &mut Vec<i16>) {
        self.mix.clear();
        self.mix.resize(due, [0.0; 2]);
        for source in &mut self.sources {
            source.collect();
            source.mix_into(&mut self.mix);
        }
        out.extend(
            self.mix
                .iter()
                .flatten()
                .map(|&sample| (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(volume: u8) -> (Arc<Feed>, Source) {
        let feed = Arc::new(Feed::new());
        let source = Source::new(feed.clone(), Arc::new(AtomicU8::new(volume)));
        (feed, source)
    }

    #[test]
    fn waits_for_the_jitter_buffer_then_mixes_at_volume() {
        let (feed, game) = source(50);
        let (mic, voice) = source(100);
        let mut mixer = Mixer {
            sources: vec![game, voice],
            ..Default::default()
        };
        feed.push(&[0.5f32; 2 * 1000], RATE, 2);
        let mut out = Vec::new();
        mixer.pull(480, &mut out);
        assert!(out.iter().all(|&s| s == 0), "not primed yet");
        feed.push(&[0.5f32; 2 * 4000], RATE, 2);
        // Mono microphone on both sides.
        mic.push(&[0.25f32; 6000], RATE, 1);
        out.clear();
        mixer.pull(480, &mut out);
        let expected = ((0.25 + 0.25) * 32767.0f32).round() as i16;
        assert!(out.iter().all(|&s| s == expected), "{:?}", &out[..4]);
    }

    #[test]
    fn trims_a_source_that_runs_ahead() {
        let (feed, game) = source(100);
        let mut mixer = Mixer {
            sources: vec![game],
            ..Default::default()
        };
        feed.push(&vec![0.1f32; 2 * RATE as usize / 2], RATE, 2);
        let mut out = Vec::new();
        mixer.pull(480, &mut out);
        let source = &mixer.sources[0];
        assert!(source.trimmed > 0);
        assert_eq!(source.queue.len(), JITTER);
    }

    #[test]
    fn resamples_44100_to_48000() {
        let (feed, game) = source(100);
        let mut mixer = Mixer {
            sources: vec![game],
            ..Default::default()
        };
        feed.push(&vec![0.0f32; 2 * 44_100 / 10], 44_100, 2);
        let mut out = Vec::new();
        mixer.pull(0, &mut out);
        let queued = mixer.sources[0].queue.len();
        // About 100 ms at 48 kHz, less the filter's latency and last block.
        assert!((4000..=4800).contains(&queued), "{queued}");
    }
}
