use std::{
    fmt::Write,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

const BUCKETS: usize = 1025;
const STEP_US: u128 = 125;

pub struct Histogram([AtomicU64; BUCKETS]);

impl Default for Histogram {
    fn default() -> Self {
        Self(std::array::from_fn(|_| AtomicU64::new(0)))
    }
}

impl Histogram {
    pub fn record(&self, duration: Duration) {
        let index = (duration.as_micros() / STEP_US).min((BUCKETS - 1) as u128) as usize;
        self.0[index].fetch_add(1, Relaxed);
    }

    pub(crate) fn summarize(&self) -> String {
        let counts = self.0.each_ref().map(|count| count.load(Relaxed));
        let total: u64 = counts.iter().sum();
        if total == 0 {
            return "unobserved".into();
        }
        let percentile = |percent: u64| {
            let threshold = (total * percent).div_ceil(100);
            let mut cumulative = 0;
            for (index, count) in counts.iter().enumerate() {
                cumulative += count;
                if cumulative >= threshold {
                    let upper = (index + 1) as f64 * STEP_US as f64 / 1000.0;
                    return if index == BUCKETS - 1 {
                        "≥128".into()
                    } else {
                        format!("<{upper:.3}")
                    };
                }
            }
            unreachable!()
        };
        format!(
            "n={total} p50={} p95={} p99={}",
            percentile(50u64),
            percentile(95),
            percentile(99)
        )
    }
}

#[derive(Default)]
pub struct Metrics {
    pub signal: crate::signal::Signal,
    pub received: AtomicU64,
    pub invalid: AtomicU64,
    pub first_invalid_reason: OnceLock<String>,
    pub native_drops: AtomicU64,
    pub avfoundation_late: AtomicU64,
    pub avfoundation_out_of_buffers: AtomicU64,
    pub avfoundation_discontinuities: AtomicU64,
    pub avfoundation_unknown_drops: AtomicU64,
    pub pool_drops: AtomicU64,
    pub queued: AtomicU64,
    pub replaced: AtomicU64,
    pub submitted: AtomicU64,
    pub gpu_completed: AtomicU64,
    pub surface_presents: AtomicU64,
    pub surface_misses: AtomicU64,
    pub cpu_copy_bytes: AtomicU64,
    pub upload_bytes: AtomicU64,
    pub iosurface_imports: AtomicU64,
    pub iosurface_retained: AtomicU64,
    pub iosurface_peak_retained: AtomicU64,
    pub callbacks: Histogram,
    pub signal_check: Histogram,
    pub decode: Histogram,
    pub jpeg_decoded: AtomicU64,
    pub jpeg_decode_errors: AtomicU64,
    pub arrival_intervals: Histogram,
    pub replaced_arrival_intervals: Histogram,
    pub copy: Histogram,
    pub upload: Histogram,
    pub iosurface_import: Histogram,
    pub iosurface_retention: Histogram,
    pub acquire: Histogram,
    pub submit_age: Histogram,
    pub submit_intervals: Histogram,
    pub max_submit_interval_us: AtomicU64,
    pub completion_age: Histogram,
    pub submit_to_completion: Histogram,
}

impl Metrics {
    pub fn reject_video_frame(&self, generation: u64, error: &anyhow::Error) {
        let count = self.invalid.fetch_add(1, Relaxed) + 1;
        if count == 1 {
            self.first_invalid_reason
                .get_or_init(|| format!("{error:#}"));
        }
        if count <= 8 || count.is_power_of_two() {
            crate::diagnostics::event(
                "video",
                format_args!("Rejected sample generation={generation} count={count}: {error:#}"),
            );
        }
    }

    pub fn report(&self, elapsed: Duration) -> String {
        let elapsed = elapsed.as_secs_f64();
        let fps = |count| count as f64 / elapsed.max(0.001);
        let mut report = format!("elapsed_seconds={elapsed:.3}\n");
        for (label, counter) in [
            ("received", &self.received),
            ("jpeg_decoded", &self.jpeg_decoded),
            ("jpeg_decode_errors", &self.jpeg_decode_errors),
            ("invalid", &self.invalid),
            ("native_drops_observed", &self.native_drops),
            ("avfoundation_late", &self.avfoundation_late),
            (
                "avfoundation_out_of_buffers",
                &self.avfoundation_out_of_buffers,
            ),
            (
                "avfoundation_discontinuities",
                &self.avfoundation_discontinuities,
            ),
            (
                "avfoundation_unknown_drops",
                &self.avfoundation_unknown_drops,
            ),
            ("pool_drops", &self.pool_drops),
            ("video_queued", &self.queued),
            ("mailbox_replaced", &self.replaced),
            ("video_submitted", &self.submitted),
            ("video_gpu_completed_observed", &self.gpu_completed),
            ("surface_present_calls_including_ui", &self.surface_presents),
            ("surface_misses", &self.surface_misses),
            ("cpu_copy_bytes", &self.cpu_copy_bytes),
            ("upload_bytes", &self.upload_bytes),
            ("iosurface_imports", &self.iosurface_imports),
            ("iosurface_retained_at_report", &self.iosurface_retained),
            ("iosurface_peak_retained", &self.iosurface_peak_retained),
        ] {
            let count = counter.load(Relaxed);
            let _ = writeln!(report, "{label}={count}");
        }
        if let Some(reason) = self.first_invalid_reason.get() {
            let _ = writeln!(report, "first_invalid_frame={reason}");
        }
        let _ = writeln!(
            report,
            "received_fps={:.2}",
            fps(self.received.load(Relaxed))
        );
        let _ = writeln!(
            report,
            "submitted_fps={:.2}",
            fps(self.submitted.load(Relaxed))
        );
        for (label, histogram) in [
            ("callback_observed", &self.callbacks),
            ("signal_observation", &self.signal_check),
            ("jpeg_decode", &self.decode),
            ("sample_arrival_interval", &self.arrival_intervals),
            (
                "mailbox_replaced_arrival_interval",
                &self.replaced_arrival_intervals,
            ),
            ("cpu_plane_copy", &self.copy),
            ("texture_upload_api", &self.upload),
            ("iosurface_import", &self.iosurface_import),
            ("iosurface_retention", &self.iosurface_retention),
            ("surface_acquire", &self.acquire),
            ("arrival_to_submit", &self.submit_age),
            ("video_submit_interval", &self.submit_intervals),
            ("arrival_to_gpu_completion_observed", &self.completion_age),
            (
                "submit_to_gpu_completion_observed",
                &self.submit_to_completion,
            ),
        ] {
            let _ = writeln!(report, "{label}_ms {}", histogram.summarize());
        }
        let _ = writeln!(
            report,
            "video_max_submit_interval_us={}",
            self.max_submit_interval_us.load(Relaxed)
        );
        report.push_str("physical_display_time=unobserved\n");
        report
    }
}
