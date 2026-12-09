use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering::*},
};

use cpal::{FromSample, Sample};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::metrics::Histogram;

use super::{Mix, OutputLevel, clock::Mailbox, resample::Adaptive, tone::Processor};

#[derive(Default)]
pub struct Stats {
    pub input_frames: AtomicU64,
    pub output_frames: AtomicU64,
    pub played_frames: AtomicU64,
    pub silent_frames: AtomicU64,
    pub muted_frames: AtomicU64,
    pub underruns: AtomicU64,
    pub overflows: AtomicU64,
    pub last_overflow_input_frame: AtomicU64,
    pub discarded_frames: AtomicU64,
    pub xruns: AtomicU64,
    pub input_callback_max: AtomicUsize,
    pub output_callback_max: AtomicUsize,
    pub occupancy: AtomicUsize,
    pub occupancy_peak: AtomicUsize,
    pub input_clock_age: Histogram,
    pub output_clock_lead: Histogram,
    pub fault: AtomicUsize,
    pub closing: AtomicBool,
    pub input_clock: Mailbox,
    pub output_clock: Mailbox,
    pub correction_ppm: AtomicI32,
    pub reset_epoch: AtomicU64,
    pub primed: AtomicBool,
    limit: AtomicUsize,
    prefill: AtomicUsize,
}

impl Stats {
    pub fn set_buffer_frames(&self, prefill: usize, limit: usize) {
        self.prefill.store(prefill, Relaxed);
        self.limit.store(limit, Relaxed);
    }

    pub fn limit(&self) -> usize {
        self.limit.load(Relaxed)
    }

    pub fn xrun(&self) {
        self.xruns.fetch_add(1, Relaxed);
        self.discontinuity();
    }

    pub fn discontinuity(&self) {
        self.correction_ppm.store(0, Relaxed);
        self.reset_epoch.fetch_add(1, Release);
    }
}

pub struct Input {
    ring: Producer<f64>,
    pub stats: Arc<Stats>,
    channels: usize,
    capacity: usize,
}

pub struct Output {
    ring: Consumer<f64>,
    pub stats: Arc<Stats>,
    channels: usize,
    output_channels: usize,
    level: Arc<OutputLevel>,
    tone: Processor,
    gain: f64,
    gain_step: f64,
    primed: bool,
    last_reset: u64,
    adaptive: Option<Adaptive>,
}

pub fn pair(
    capacity: usize,
    channels: usize,
    output_channels: usize,
    level: Arc<OutputLevel>,
    output_rate: u32,
    adaptive: Option<Adaptive>,
) -> (Input, Output) {
    let (write, read) = RingBuffer::new(capacity * channels);
    let stats = Arc::new(Stats::default());
    let Mix { volume, muted, .. } = level.get();
    (
        Input {
            ring: write,
            stats: stats.clone(),
            channels,
            capacity,
        },
        Output {
            ring: read,
            stats,
            channels,
            output_channels,
            level,
            tone: Processor::new(output_rate),
            gain: if muted {
                0.0
            } else {
                f64::from(volume) / 100.0
            },
            gain_step: 1.0 / (f64::from(output_rate) * 0.005),
            primed: false,
            last_reset: 0,
            adaptive,
        },
    )
}

impl Input {
    pub fn capture<T: Sample>(&mut self, samples: &[T])
    where
        f64: FromSample<T>,
    {
        let frames = samples.len() / self.channels;
        let start = self.stats.input_frames.fetch_add(frames as u64, Relaxed);
        self.stats.input_callback_max.fetch_max(frames, Relaxed);
        let occupied = self.capacity - self.ring.slots() / self.channels;
        if occupied + frames > self.stats.limit() {
            self.stats
                .discarded_frames
                .fetch_add(frames as u64, Relaxed);
            self.stats.overflows.fetch_add(1, Relaxed);
            self.stats.last_overflow_input_frame.store(start, Relaxed);
            self.stats.discontinuity();
            return;
        }
        let count = frames * self.channels;
        let chunk = self
            .ring
            .write_chunk_uninit(count)
            .expect("only the input uses the reserved ring capacity");
        chunk.fill_from_iter(
            samples[..count]
                .iter()
                .map(|&sample| sample.to_sample::<f64>()),
        );
        self.stats
            .occupancy_peak
            .fetch_max(occupied + frames, Relaxed);
    }
}

impl Output {
    pub fn render<T: Sample + FromSample<f64>>(&mut self, samples: &mut [T]) {
        let frames = samples.len() / self.output_channels;
        self.stats.output_frames.fetch_add(frames as u64, Relaxed);
        self.stats.output_callback_max.fetch_max(frames, Relaxed);
        let reset = self.stats.reset_epoch.load(Acquire);
        if reset != self.last_reset {
            self.last_reset = reset;
            let available = self.ring.slots();
            if let Ok(chunk) = self.ring.read_chunk(available) {
                chunk.commit_all();
                self.stats
                    .discarded_frames
                    .fetch_add((available / self.channels) as u64, Relaxed);
            }
            self.primed = false;
            if let Some(adaptive) = &mut self.adaptive {
                adaptive.reset();
            }
        }
        let available = self.ring.slots() / self.channels;
        let prefill = self.stats.prefill.load(Relaxed);
        if !self.primed && prefill > 0 && available >= prefill {
            self.primed = true;
        }
        if !self.primed {
            samples.fill(T::EQUILIBRIUM);
            self.stats.silent_frames.fetch_add(frames as u64, Relaxed);
            self.stats.occupancy.store(available, Relaxed);
            self.stats.primed.store(false, Relaxed);
            return;
        }
        let mut played = 0;
        let correction = self.stats.correction_ppm.load(Relaxed);
        let mix = self.level.get();
        let Mix { volume, muted, .. } = mix;
        self.tone.set(mix.tone());
        let target_gain = f64::from(volume) / 100.0;
        let mut peaks = [0f32; 2];
        if muted {
            self.gain = 0.0;
        }
        let mut direct = [0.0; 2];
        for frame in samples.chunks_exact_mut(self.output_channels) {
            let values = if let Some(adaptive) = &mut self.adaptive {
                match adaptive.frame(&mut self.ring, correction) {
                    Ok(Some(values)) => values,
                    Ok(None) => break,
                    Err(()) => {
                        let _ = self.stats.fault.compare_exchange(0, 3, Release, Relaxed);
                        break;
                    }
                }
            } else {
                let Ok(first) = self.ring.pop() else {
                    break;
                };
                direct[0] = first;
                if self.channels == 2 {
                    direct[1] = self.ring.pop().expect("queued stereo frames are complete");
                }
                &direct[..self.channels]
            };
            if muted {
                frame.fill(T::EQUILIBRIUM);
            } else {
                self.gain += (target_gain - self.gain).clamp(-self.gain_step, self.gain_step);
                let stereo = [values[0], values[self.channels - 1]];
                let [left, right] = self.tone.process(stereo).map(|value| value * self.gain);
                peaks[0] = peaks[0].max(left.abs() as f32);
                peaks[1] = peaks[1].max(right.abs() as f32);
                if self.gain == 0.0 {
                    frame.fill(T::EQUILIBRIUM);
                } else if self.channels == 1 {
                    frame.fill(left.to_sample::<T>());
                } else {
                    frame[0] = left.to_sample::<T>();
                    frame[1] = right.to_sample::<T>();
                }
            }
            played += 1;
        }
        samples[played * self.output_channels..].fill(T::EQUILIBRIUM);
        for (channel, peak) in peaks.into_iter().enumerate() {
            self.level.peak(channel, peak);
        }
        self.stats.played_frames.fetch_add(played as u64, Relaxed);
        if muted {
            self.stats.muted_frames.fetch_add(played as u64, Relaxed);
        }
        self.stats
            .silent_frames
            .fetch_add((frames - played) as u64, Relaxed);
        if played < frames {
            self.stats.underruns.fetch_add(1, Relaxed);
            if let Some(adaptive) = &mut self.adaptive {
                adaptive.reset();
            }
            self.primed = false;
        }
        self.stats
            .occupancy
            .store(self.ring.slots() / self.channels, Relaxed);
        self.stats.primed.store(self.primed, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level() -> Arc<OutputLevel> {
        Arc::new(OutputLevel::new(Mix::default()))
    }

    #[test]
    fn level_changes_apply_to_live_pcm_and_survive_a_new_stream() {
        let level = level();
        let (mut input, mut output) = pair(1024, 2, 2, level.clone(), 48_000, None);
        input.stats.set_buffer_frames(128, 1024);
        let source = [0.5_f64, -0.25].repeat(512);
        input.capture(&source);
        let mut stereo = [0.0_f64; 256];
        output.render(&mut stereo);
        assert_eq!(stereo[..2], [0.5, -0.25]);

        level.set(Mix {
            volume: 50,
            muted: false,
            ..Mix::default()
        });
        output.render(&mut stereo);
        assert!(stereo[0] < 0.5 && stereo[0] > 0.25);
        assert_eq!(stereo[254..], [0.25, -0.125]);

        level.set(Mix {
            volume: 50,
            muted: true,
            ..Mix::default()
        });
        output.render(&mut stereo);
        assert_eq!(stereo, [0.0; 256]);
        assert_eq!(input.stats.played_frames.load(Relaxed), 384);
        assert_eq!(input.stats.muted_frames.load(Relaxed), 128);
        assert_eq!(input.stats.occupancy.load(Relaxed), 128);
        assert_eq!(input.stats.underruns.load(Relaxed), 0);

        level.set(Mix {
            volume: 50,
            muted: false,
            ..Mix::default()
        });
        output.render(&mut stereo);
        assert!(stereo[0] > 0.0 && stereo[0] < 0.25);
        assert_eq!(stereo[254..], [0.25, -0.125]);
        assert_eq!(input.stats.reset_epoch.load(Relaxed), 0);

        let (mut input, mut output) = pair(1024, 2, 2, level, 44_100, None);
        input.stats.set_buffer_frames(128, 1024);
        input.capture(&source);
        output.render(&mut stereo);
        assert_eq!(stereo[..2], [0.25, -0.125]);
    }

    #[test]
    fn starts_silent_then_duplicates_mono_and_recovers_after_underrun() {
        let (mut input, mut output) = pair(16, 1, 2, level(), 48_000, None);
        input.stats.set_buffer_frames(4, 8);
        let mut stereo = [1.0f32; 4];
        input.capture(&[0.25f32, -0.5]);
        output.render(&mut stereo);
        assert_eq!(stereo, [0.0; 4]);
        input.capture(&[0.75f32, 0.5]);
        output.render(&mut stereo);
        assert_eq!(stereo, [0.25, 0.25, -0.5, -0.5]);
        output.render(&mut stereo);
        output.render(&mut stereo);
        assert_eq!(input.stats.underruns.load(Relaxed), 1);
        assert_eq!(stereo, [0.0; 4]);
        input.capture(&[-0.25f32; 4]);
        output.render(&mut stereo);
        assert_eq!(stereo, [-0.25; 4]);
    }

    #[test]
    fn overflow_flushes_old_samples_before_repriming() {
        let (mut input, mut output) = pair(16, 2, 2, level(), 48_000, None);
        input.stats.set_buffer_frames(4, 8);
        input.capture(&[0.5f32; 16]);
        input.capture(&[0.25f32; 4]);
        let mut stereo = [1.0f32; 4];
        output.render(&mut stereo);
        assert_eq!(stereo, [0.0; 4]);
        assert_eq!(input.stats.discarded_frames.load(Relaxed), 10);
        input.capture(&[-0.25f32; 8]);
        output.render(&mut stereo);
        assert_eq!(stereo, [-0.25; 4]);
    }

    #[test]
    fn resamples_48_to_44_1_khz_across_uneven_callbacks_and_clears_history_on_xrun() {
        use std::f64::consts::TAU;

        let adaptive = Adaptive::new(48_000, 44_100, 1).unwrap();
        let (mut input, mut output) = pair(50_000, 1, 2, level(), 44_100, Some(adaptive));
        input.stats.set_buffer_frames(512, 50_000);
        input.stats.correction_ppm.store(300, Relaxed);
        let source: Vec<f64> = (0..48_512)
            .map(|frame| (TAU * f64::from(frame) / 48.0).sin() * 0.5)
            .collect();
        input.capture(&source);
        let mut stereo = vec![0.0_f64; 88_200];
        let mut offset = 0;
        for count in [37, 119, 243, 512].into_iter().cycle() {
            let end = (offset + count * 2).min(stereo.len());
            output.render(&mut stereo[offset..end]);
            offset = end;
            if offset == stereo.len() {
                break;
            }
        }
        assert_eq!(input.stats.underruns.load(Relaxed), 0);
        assert_eq!(input.stats.played_frames.load(Relaxed), 44_100);
        assert!(
            stereo
                .as_chunks::<2>()
                .0
                .iter()
                .all(|frame| frame[0] == frame[1])
        );
        let mono: Vec<f64> = stereo.iter().skip(400).step_by(2).copied().collect();
        let crossings = mono
            .windows(2)
            .filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0)
            .count();
        let rms = (mono.iter().map(|value| value * value).sum::<f64>() / mono.len() as f64).sqrt();
        assert!((993..=998).contains(&crossings), "{crossings}");
        assert!((0.351..=0.356).contains(&rms), "{rms}");

        input.stats.xrun();
        let mut silence = [1.0_f64; 128];
        output.render(&mut silence);
        assert_eq!(silence, [0.0; 128]);
        input.capture(&[0.0_f64; 512]);
        output.render(&mut silence);
        assert_eq!(silence, [0.0; 128]);
        assert_eq!(input.stats.underruns.load(Relaxed), 0);
    }
}
