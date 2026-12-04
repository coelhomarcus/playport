use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::atomic::{AtomicU64, Ordering::*},
    time::{Duration, Instant},
};

use crate::video::SourceTime;

const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Waiting,
    Live,
    NoSignal,
    NoValidFrame,
    StillImage,
    RepeatedTimestamp,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Aguardando imagem",
            Self::Live => "",
            Self::NoSignal => "Sem sinal de vídeo",
            Self::NoValidFrame => "Sem quadros válidos recentes",
            Self::StillImage => "Imagem sem alterações detectadas",
            Self::RepeatedTimestamp => "Timestamp da fonte repetido",
        }
    }
}

pub struct Signal {
    epoch: Instant,
    last_arrival: AtomicU64,
    last_valid: AtomicU64,
    timestamp: Observation,
    content: Observation,
}

#[derive(Default)]
struct Observation {
    value: AtomicU64,
    changed: AtomicU64,
}

impl Observation {
    fn record(&self, value: Option<u64>, at: u64, reset: bool) {
        if let Some(value) = value {
            let previous = self.value.swap(value, Relaxed);
            if reset || previous != value || self.changed.load(Relaxed) == 0 {
                self.changed.store(at, Relaxed);
            }
        } else {
            self.changed.store(0, Relaxed);
        }
    }
}

impl Default for Signal {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            last_arrival: AtomicU64::new(0),
            last_valid: AtomicU64::new(0),
            timestamp: Observation::default(),
            content: Observation::default(),
        }
    }
}

impl Signal {
    pub fn arrived(&self, at: Instant) -> Option<Duration> {
        let now = self.time(at);
        let previous = self.last_arrival.swap(now, Relaxed);
        (previous != 0).then(|| Duration::from_nanos(now.saturating_sub(previous)))
    }

    pub fn validated(&self, at: Instant, timestamp: Option<SourceTime>, fingerprint: Option<u64>) {
        let now = self.time(at);
        let previous = self.last_valid.load(Relaxed);
        let reset = past_timeout(now, previous);
        self.timestamp
            .record(timestamp.and_then(timestamp_key), now, reset);
        self.content.record(fingerprint, now, reset);
        self.last_valid.store(now, Release);
    }

    pub fn state(&self, now: Instant, started: Instant) -> State {
        let now = self.time(now);
        let valid = self.last_valid.load(Acquire);
        let arrival = self.last_arrival.load(Relaxed);
        let start = self.time(started);
        if past_timeout(now, arrival.max(start)) {
            return State::NoSignal;
        }
        if past_timeout(now, valid.max(start)) {
            return State::NoValidFrame;
        }
        if valid == 0 {
            return State::Waiting;
        }
        let timestamp_changed = self.timestamp.changed.load(Relaxed);
        if timestamp_changed != 0 && past_timeout(valid, timestamp_changed) {
            return State::RepeatedTimestamp;
        }
        let content_changed = self.content.changed.load(Relaxed);
        if content_changed != 0 && past_timeout(valid, content_changed) {
            return State::StillImage;
        }
        State::Live
    }

    fn time(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.epoch).as_nanos() as u64 + 1
    }
}

fn past_timeout(now: u64, then: u64) -> bool {
    now.saturating_sub(then) >= TIMEOUT.as_nanos() as u64
}

fn timestamp_key(time: SourceTime) -> Option<u64> {
    if time.timescale <= 0 {
        return None;
    }
    let mut hash = DefaultHasher::new();
    time.epoch.hash(&mut hash);
    time.domain.hash(&mut hash);
    (i128::from(time.value) * 1_000_000_000 / i128::from(time.timescale)).hash(&mut hash);
    Some(hash.finish())
}

pub fn fingerprint(planes: &[Vec<u8>; 2], sizes: [(usize, usize); 2]) -> u64 {
    let mut hash = DefaultHasher::new();
    for (bytes, (stride, rows)) in planes.iter().zip(sizes) {
        let lines = rows.min(16);
        let sample = stride.min(8);
        let columns = stride.div_ceil(8).min(32);
        for y in 0..lines {
            let row = (2 * y + 1) * rows / (2 * lines) * stride;
            for x in 0..columns {
                let offset = row + (stride - sample) * x / (columns - 1).max(1);
                hash.write(&bytes[offset..offset + sample]);
            }
        }
    }
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_repeated_content_missing_samples_and_recovery() {
        let signal = Signal::default();
        let start = signal.epoch;
        let at = |ms| start + Duration::from_millis(ms);
        let timestamp = |value| {
            Some(SourceTime {
                value,
                timescale: 1000,
                epoch: 0,
                domain: "test",
            })
        };
        assert_eq!(signal.state(at(1), start), State::Waiting);
        for ms in [100, 1000, 2050, 2150] {
            signal.arrived(at(ms));
            signal.validated(at(ms), timestamp(ms as i64), Some(1));
        }
        assert_eq!(signal.state(at(2150), start), State::StillImage);
        signal.arrived(at(4200));
        assert_eq!(signal.state(at(4200), start), State::NoValidFrame);
        assert_eq!(signal.state(at(6200), start), State::NoSignal);
        signal.arrived(at(6250));
        signal.validated(at(6250), timestamp(6250), Some(1));
        assert_eq!(signal.state(at(6250), start), State::Live);
    }

    #[test]
    fn detects_repeated_timestamps_without_cpu_pixels() {
        let signal = Signal::default();
        let start = signal.epoch;
        for (index, scale) in [60, 120, 240].into_iter().enumerate() {
            let at = start + Duration::from_millis(1050 * index as u64);
            signal.arrived(at);
            signal.validated(
                at,
                Some(SourceTime {
                    value: scale.into(),
                    timescale: scale,
                    epoch: 1,
                    domain: "test",
                }),
                None,
            );
        }
        let now = start + Duration::from_millis(2100);
        assert_eq!(signal.state(now, start), State::RepeatedTimestamp);
        signal.validated(now, None, None);
        assert_eq!(signal.state(now, start), State::Live);
    }

    #[test]
    fn absence_of_frames_does_not_count_toward_an_unchanged_image() {
        let signal = Signal::default();
        let start = signal.epoch;
        for ms in [0, 900] {
            let at = start + Duration::from_millis(ms);
            signal.arrived(at);
            signal.validated(at, None, Some(1));
        }
        assert_eq!(
            signal.state(start + Duration::from_millis(2100), start),
            State::Live
        );
        assert_eq!(
            signal.state(start + Duration::from_millis(2900), start),
            State::NoSignal
        );
    }

    #[test]
    fn samples_both_planes_and_accepts_small_dimensions() {
        let mut planes = [vec![0; 16], vec![0; 8]];
        let sizes = [(4, 4), (4, 2)];
        let previous = fingerprint(&planes, sizes);
        planes[1][7] = 1;
        assert_ne!(fingerprint(&planes, sizes), previous);
        assert_ne!(
            fingerprint(&[vec![0; 1], vec![]], [(1, 1), (0, 0)]),
            previous
        );
    }
}
