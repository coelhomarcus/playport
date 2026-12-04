use std::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering::*},
    time::{Duration, Instant},
};

use cpal::{StreamInstant, traits::StreamTrait};

pub const MAX_CORRECTION_PPM: f64 = 2_500.0;
const ESTIMATE_NS: u64 = 2_000_000_000;
const PPM: f64 = 1_000_000.0;

#[derive(Clone, Copy)]
pub struct Observation {
    frame: u64,
    device_ns: u64,
}

#[derive(Default)]
pub struct Mailbox {
    revision: AtomicU64,
    frame: AtomicU64,
    device_ns: AtomicU64,
    read_revision: AtomicU64,
}

impl Mailbox {
    pub fn publish(&self, frame: u64, stream_time: StreamInstant) {
        // There is one writer per stream. An odd revision marks a write in
        // progress, so neither side has to wait for a preempted peer.
        self.revision.fetch_add(1, SeqCst);
        self.frame.store(frame, SeqCst);
        self.device_ns.store(stream_time.as_nanos() as u64, SeqCst);
        self.revision.fetch_add(1, SeqCst);
    }

    pub fn latest(&self) -> Option<Observation> {
        let revision = self.revision.load(SeqCst);
        if revision & 1 != 0 || revision == self.read_revision.load(Relaxed) {
            return None;
        }
        let observation = Observation {
            frame: self.frame.load(SeqCst),
            device_ns: self.device_ns.load(SeqCst),
        };
        if revision != self.revision.load(SeqCst) {
            return None;
        }
        self.read_revision.store(revision, Relaxed);
        Some(observation)
    }
}

pub struct Anchor {
    offset_ns: i128,
    uncertainty_ns: u64,
}

impl Anchor {
    pub fn measure(epoch: Instant, stream: &impl StreamTrait) -> Self {
        let start = epoch.elapsed().as_nanos();
        let device = stream.now().as_nanos();
        let end = epoch.elapsed().as_nanos();
        Self {
            offset_ns: start.midpoint(end) as i128 - device as i128,
            uncertainty_ns: (end - start).div_ceil(2) as u64,
        }
    }

    fn map(&self, observation: Observation) -> i128 {
        self.offset_ns + i128::from(observation.device_ns)
    }
}

struct Clock {
    nominal: f64,
    previous: Option<Observation>,
    baseline: Option<Observation>,
    estimate: Option<f64>,
    updates: u64,
    mapped_ns: Option<i128>,
    anchor_uncertainty_ns: u64,
}

impl Clock {
    fn new(rate: u32) -> Self {
        Self {
            nominal: f64::from(rate),
            previous: None,
            baseline: None,
            estimate: None,
            updates: 0,
            mapped_ns: None,
            anchor_uncertainty_ns: 0,
        }
    }

    fn reset(&mut self) {
        self.previous = None;
        self.baseline = None;
        self.estimate = None;
        self.mapped_ns = None;
    }

    fn observe(&mut self, observation: Observation, anchor: Anchor) -> bool {
        // Use each stream's own deltas for rate estimation. Mapping jitter
        // from the host-side anchor cannot appear as a device rate change.
        let discontinuity = self.previous.replace(observation).is_some_and(|previous| {
            let elapsed = observation.device_ns.saturating_sub(previous.device_ns);
            let expected =
                observation.frame.saturating_sub(previous.frame) as f64 * 1e9 / self.nominal;
            observation.frame <= previous.frame
                || elapsed == 0
                || (elapsed as f64 - expected).abs() > 8_000_000.0_f64.max(expected * 0.006)
        });
        if discontinuity {
            self.reset();
            return true;
        }
        self.mapped_ns = Some(anchor.map(observation));
        self.anchor_uncertainty_ns = anchor.uncertainty_ns;
        let start = self.baseline.get_or_insert(observation);
        let elapsed = observation.device_ns - start.device_ns;
        if elapsed >= ESTIMATE_NS {
            let rate = (observation.frame - start.frame) as f64 * 1e9 / elapsed as f64;
            let ppm = (rate / self.nominal - 1.0) * PPM;
            if ppm.abs() <= 5_000.0 {
                self.estimate = Some(self.estimate.map_or(ppm, |old| old + 0.2 * (ppm - old)));
                self.updates += 1;
                *start = observation;
            } else {
                self.reset();
                return true;
            }
        }
        false
    }
}

pub struct Controller {
    input: Clock,
    output: Clock,
    queue_frames: Option<f64>,
    correction: f64,
    correction_peak: f64,
    discontinuities: u64,
    pub reset_epoch: u64,
}

impl Controller {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        Self {
            input: Clock::new(input_rate),
            output: Clock::new(output_rate),
            queue_frames: None,
            correction: 0.0,
            correction_peak: 0.0,
            discontinuities: 0,
            reset_epoch: 0,
        }
    }

    pub fn reset(&mut self, epoch: u64) {
        self.input.reset();
        self.output.reset();
        self.queue_frames = None;
        self.correction = 0.0;
        self.reset_epoch = epoch;
    }

    pub fn observe(
        &mut self,
        input: Option<(Observation, Anchor)>,
        output: Option<(Observation, Anchor)>,
    ) -> bool {
        let input_jump = input.is_some_and(|(point, anchor)| self.input.observe(point, anchor));
        let output_jump = output.is_some_and(|(point, anchor)| self.output.observe(point, anchor));
        let jump = input_jump || output_jump;
        self.discontinuities += u64::from(jump);
        jump
    }

    fn drift(&self) -> Option<f64> {
        let input = 1.0 + self.input.estimate? / PPM;
        let output = 1.0 + self.output.estimate? / PPM;
        Some((input / output - 1.0) * PPM)
    }

    pub fn correction(
        &mut self,
        dt: Duration,
        queue: Option<usize>,
        target: usize,
        deadband: usize,
    ) -> i32 {
        let dt = dt.as_secs_f64().min(0.5);
        let queue_ppm = if let Some(frames) = queue {
            let frames = frames as f64;
            let queue = self.queue_frames.get_or_insert(frames);
            *queue += (frames - *queue) * (dt / (2.0 + dt));
            let error = *queue - target as f64;
            let excess = (error.abs() - deadband as f64).max(0.0).copysign(error);
            excess / self.input.nominal / 8.0 * PPM
        } else {
            self.queue_frames = None;
            0.0
        };
        let desired = (self.drift().unwrap_or_default() + queue_ppm)
            .clamp(-MAX_CORRECTION_PPM, MAX_CORRECTION_PPM);
        let max_step = 200.0 * dt;
        self.correction += (desired - self.correction).clamp(-max_step, max_step);
        self.correction_peak = self.correction_peak.max(self.correction.abs());
        self.correction.round() as i32
    }

    pub fn report(&self, report: &mut String) {
        for (side, clock) in [("input", &self.input), ("output", &self.output)] {
            let ppm = value(clock.estimate);
            let mapped = value(clock.mapped_ns.map(|ns| ns as f64 / 1e6));
            let uncertainty = clock.anchor_uncertainty_ns as f64 / 1e3;
            let _ = writeln!(
                report,
                "audio_clock_{side}_ppm={ppm} estimates={} last_media_host_ms={mapped} anchor_bracket_half_us={uncertainty:.3}",
                clock.updates
            );
        }
        let _ = writeln!(
            report,
            "audio_drift_ppm={} correction_ppm={:.3} peak_abs_correction_ppm={:.3} discontinuities={}",
            value(self.drift()),
            self.correction,
            self.correction_peak,
            self.discontinuities
        );
    }
}

fn value(value: Option<f64>) -> String {
    value.map_or_else(|| "unavailable".into(), |value| format!("{value:.3}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(frame: u64, device_ns: u64, start_ns: u64) -> (Observation, Anchor) {
        (
            Observation { frame, device_ns },
            Anchor {
                offset_ns: -i128::from(start_ns),
                uncertainty_ns: 125,
            },
        )
    }

    #[test]
    fn mailbox_returns_latest_complete_observation_once() {
        let mailbox = Mailbox::default();
        assert!(mailbox.latest().is_none());
        mailbox.publish(128, StreamInstant::new(64, 0));
        mailbox.publish(256, StreamInstant::new(65, 0));
        let latest = mailbox.latest().unwrap();
        assert_eq!(latest.frame, 256);
        assert_eq!(latest.device_ns, 65_000_000_000);
        assert!(mailbox.latest().is_none());
        mailbox.revision.fetch_add(1, SeqCst);
        assert!(mailbox.latest().is_none());
    }

    #[test]
    fn tracks_hour_of_drift_in_each_direction_with_timestamp_and_queue_jitter() {
        const STEP: Duration = Duration::from_millis(100);
        const TARGET: usize = 512;
        const DEADBAND: usize = 96;
        let input_origin = 17_000_000_000;
        let output_origin = 31_000_000_000;
        for input_ppm in [-420.0, 370.0] {
            let output_ppm = -130.0;
            let input_speed = 48_000.0 * (1.0 + input_ppm / PPM);
            let output_speed = 44_100.0 * (1.0 + output_ppm / PPM);
            let nominal_ratio = 48_000.0 / 44_100.0;
            let expected_ppm = (input_speed / output_speed / nominal_ratio - 1.0) * PPM;
            let mut controller = Controller::new(48_000, 44_100);
            let mut correction = 0.0;
            let mut buffered = TARGET as f64;
            let mut min = buffered;
            let mut max = buffered;
            for tick in 1..=36_000 {
                let now_ns = tick * 100_000_000;
                let input_jitter = tick * 137_421 % 800_000;
                let output_jitter = tick * 237_149 % 600_000;
                let now = now_ns as f64 / 1e9;
                let input = point(
                    (now * input_speed).round() as u64,
                    input_origin + now_ns + input_jitter,
                    input_origin,
                );
                let output = point(
                    (now * output_speed).round() as u64,
                    output_origin + now_ns + output_jitter,
                    output_origin,
                );
                assert!(!controller.observe(Some(input), Some(output)));
                buffered += (input_speed - output_speed * nominal_ratio * (1.0 + correction / PPM))
                    * STEP.as_secs_f64();
                let queue_jitter = (tick * 89 % 193) as f64 - 96.0;
                let measured = (buffered + queue_jitter).round() as usize;
                let next = controller.correction(STEP, Some(measured), TARGET, DEADBAND);
                assert!((f64::from(next) - correction).abs() <= 21.0);
                correction = f64::from(next);
                min = min.min(buffered);
                max = max.max(buffered);
            }
            assert!((controller.drift().unwrap() - expected_ppm).abs() < 45.0);
            assert!(
                min >= 375.0 && max <= 655.0,
                "{input_ppm} ppm, queue range {min}..{max}"
            );
            assert!((buffered - TARGET as f64).abs() < 135.0);
        }
    }

    #[test]
    fn maps_separate_origins_and_relocks_after_a_timestamp_jump() {
        let mut controller = Controller::new(48_000, 48_000);
        let input_origin = 12_000_000_000;
        let output_origin = 31_000_000_000;
        let input = point(0, input_origin + 5_000_000, input_origin);
        let output = point(0, output_origin + 15_000_000, output_origin);
        assert!(!controller.observe(Some(input), Some(output)));
        assert_eq!(controller.input.mapped_ns, Some(5_000_000));
        assert_eq!(controller.output.mapped_ns, Some(15_000_000));

        let jump = point(4_800, input_origin + 200_000_000, input_origin);
        assert!(controller.observe(Some(jump), None));
        assert_eq!(controller.discontinuities, 1);
        controller.reset(1);
        assert!(controller.drift().is_none());
        for tick in 0..=25 {
            let input = point(
                tick * 4_800,
                input_origin + tick * 100_000_000,
                input_origin,
            );
            let output = point(
                tick * 4_800,
                output_origin + tick * 100_000_000,
                output_origin,
            );
            assert!(!controller.observe(Some(input), Some(output)));
        }
        assert_eq!(controller.drift(), Some(0.0));
        assert_eq!(controller.reset_epoch, 1);
    }
}
