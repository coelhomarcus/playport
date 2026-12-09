//! Live frame timing for the performance window.

use std::{
    collections::VecDeque,
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

use crate::metrics::Metrics;

/// Frames kept for the summary: a few seconds of video.
const KEEP: usize = 600;
/// Frame intervals drawn in the graph.
pub const GRAPH: usize = 120;
/// How far back the frame rate and timing averages look.
const WINDOW: Duration = Duration::from_secs(1);
/// How far back the recent lost frames count.
const RECENT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Performance {
    samples: VecDeque<Sample>,
    last: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Sample {
    at: Instant,
    /// Time since the previous shown frame.
    interval: Option<Duration>,
    /// From the frame's arrival to its submission to the GPU.
    latency: Duration,
    /// Lost frames so far.
    lost: u64,
}

#[derive(Debug, Default)]
pub struct Summary {
    /// Frames shown per second.
    pub fps: f32,
    /// The latest frame intervals in milliseconds, oldest first.
    pub intervals: Vec<f32>,
    pub average_ms: Option<f32>,
    pub worst_ms: Option<f32>,
    pub latency_ms: Option<f32>,
    pub lost_recent: u64,
    pub lost_total: u64,
    /// The refresh rates the display offers at its current size, in
    /// millihertz.
    pub offered_rates: Vec<u32>,
    /// Frames go to the display as they arrive instead of on its refresh.
    pub as_they_arrive: bool,
}

/// Frames that never reached the screen: dropped by the capture API or the
/// frame pool, or replaced by a newer frame before they were drawn.
fn lost(metrics: &Metrics) -> u64 {
    metrics.native_drops.load(Relaxed)
        + metrics.pool_drops.load(Relaxed)
        + metrics.replaced.load(Relaxed)
}

impl Performance {
    pub fn record(&mut self, submitted: Instant, arrival: Instant, metrics: &Metrics) {
        let interval = self
            .last
            .replace(submitted)
            .map(|last| submitted.saturating_duration_since(last))
            // A pause in the video is not a slow frame.
            .filter(|interval| *interval < Duration::from_secs(1));
        if self.samples.len() == KEEP {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            at: submitted,
            interval,
            latency: submitted.saturating_duration_since(arrival),
            lost: lost(metrics),
        });
    }

    pub fn summary(&self, now: Instant, metrics: &Metrics) -> Summary {
        let lost_total = lost(metrics);
        let recent: Vec<_> = self
            .samples
            .iter()
            .filter(|sample| now.saturating_duration_since(sample.at) <= WINDOW)
            .collect();
        let fps = match (recent.first(), recent.last()) {
            (Some(first), Some(last)) if recent.len() > 1 => {
                let span = last.at.duration_since(first.at).as_secs_f32();
                // The rate falls off once frames stop arriving.
                let span = span.max(now.duration_since(last.at).as_secs_f32());
                (recent.len() - 1) as f32 / span.max(0.001)
            }
            _ => 0.0,
        };
        let ms = |duration: Duration| duration.as_secs_f32() * 1000.0;
        let intervals: Vec<f32> = recent.iter().filter_map(|s| s.interval).map(ms).collect();
        let average = |values: &[f32]| {
            (!values.is_empty()).then(|| values.iter().sum::<f32>() / values.len() as f32)
        };
        let latencies: Vec<f32> = recent.iter().map(|s| ms(s.latency)).collect();
        let lost_before = self
            .samples
            .iter()
            .find(|sample| now.saturating_duration_since(sample.at) <= RECENT)
            .map_or(lost_total, |sample| sample.lost);
        let skip = self.samples.len().saturating_sub(GRAPH);
        Summary {
            fps,
            intervals: self
                .samples
                .iter()
                .skip(skip)
                .map(|s| s.interval.map_or(0.0, ms))
                .collect(),
            average_ms: average(&intervals),
            worst_ms: intervals.iter().copied().reduce(f32::max),
            latency_ms: average(&latencies),
            lost_recent: lost_total.saturating_sub(lost_before),
            lost_total,
            offered_rates: Vec::new(),
            as_they_arrive: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reports_rate_timing_and_losses() {
        let metrics = Metrics::default();
        let mut performance = Performance::default();
        let start = Instant::now();
        for frame in 0..61 {
            let submitted = start + Duration::from_micros(16_667 * frame);
            if frame == 30 {
                metrics.replaced.fetch_add(2, Relaxed);
            }
            performance.record(submitted, submitted - Duration::from_millis(3), &metrics);
        }
        let now = start + Duration::from_millis(1000);
        let summary = performance.summary(now, &metrics);
        assert!((summary.fps - 60.0).abs() < 0.5, "{summary:?}");
        assert!((summary.average_ms.unwrap() - 16.667).abs() < 0.01);
        assert!((summary.latency_ms.unwrap() - 3.0).abs() < 0.01);
        assert_eq!((summary.lost_recent, summary.lost_total), (2, 2));
        assert_eq!(summary.intervals.len(), 61);

        // Without new frames the rate falls instead of freezing.
        let later = performance.summary(start + Duration::from_millis(1900), &metrics);
        assert!(later.fps < 10.0, "{later:?}");
    }
}
