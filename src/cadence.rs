//! How the frames of the source line up with the refreshes of the display.
//!
//! A 59.94 Hz console on a 60 Hz display shows one frame twice about every
//! 17 seconds; a 60 Hz one on a 144 Hz display alternates between two and
//! three refreshes per frame, which reads as a steady judder.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cadence {
    /// Each frame stays on screen for the same number of refreshes.
    Even { refreshes: u32 },
    /// Nearly even, but one frame repeats or drops every `seconds`.
    Slip { refreshes: u32, seconds: f64 },
    /// Frames alternate between `refreshes` and one more.
    Uneven { refreshes: f64 },
}

/// Mismatches smaller than this hold for longer than ten minutes, which
/// nobody sees.
const EVEN_PPM: f64 = 1.6;

/// The cadence of a source at `source_hz` on a display at `display_hz`.
pub fn cadence(source_hz: f64, display_hz: f64) -> Option<Cadence> {
    if !(source_hz > 1.0 && display_hz > 1.0) {
        return None;
    }
    let ratio = display_hz / source_hz;
    let whole = ratio.round();
    if whole < 1.0 {
        // More frames than refreshes: some never show.
        return Some(Cadence::Uneven { refreshes: ratio });
    }
    // How far the nearest whole cadence is off, as a share of the source
    // rate: a 1000 ppm slip at 60 Hz repeats a frame every 16.7 s.
    let error = (ratio / whole - 1.0).abs();
    if error * 1e6 < EVEN_PPM {
        return Some(Cadence::Even {
            refreshes: whole as u32,
        });
    }
    // Above about 1% the pattern repeats faster than every two seconds
    // and reads as judder rather than an occasional slip.
    if error < 0.01 {
        let seconds = 1.0 / (error * source_hz);
        return Some(Cadence::Slip {
            refreshes: whole as u32,
            seconds,
        });
    }
    Some(Cadence::Uneven { refreshes: ratio })
}

/// The display rates that would show the source evenly, from those the
/// display offers, in millihertz.
pub fn even_rates(source_hz: f64, offered_mhz: &[u32]) -> Vec<u32> {
    let mut rates: Vec<u32> = offered_mhz
        .iter()
        .copied()
        .filter(|&rate| {
            matches!(
                cadence(source_hz, f64::from(rate) / 1000.0),
                Some(Cadence::Even { .. })
            ) || matches!(
                cadence(source_hz, f64::from(rate) / 1000.0),
                Some(Cadence::Slip { seconds, .. }) if seconds > 600.0
            )
        })
        .collect();
    rates.sort_unstable();
    rates.dedup();
    rates
}

#[cfg(test)]
mod tests {
    use super::*;

    const NTSC: f64 = 60_000.0 / 1001.0;

    #[test]
    fn matching_rates_are_even() {
        assert_eq!(cadence(60.0, 60.0), Some(Cadence::Even { refreshes: 1 }));
        assert_eq!(cadence(60.0, 120.0), Some(Cadence::Even { refreshes: 2 }));
        assert_eq!(cadence(NTSC, 119.88), Some(Cadence::Even { refreshes: 2 }));
        assert_eq!(cadence(30.0, 60.0), Some(Cadence::Even { refreshes: 2 }));
    }

    #[test]
    fn a_ntsc_rate_on_60_hz_slips_every_17_seconds() {
        let Some(Cadence::Slip { refreshes, seconds }) = cadence(NTSC, 60.0) else {
            panic!("{:?}", cadence(NTSC, 60.0));
        };
        assert_eq!(refreshes, 1);
        assert!((seconds - 16.68).abs() < 0.05, "{seconds}");
    }

    #[test]
    fn far_rates_judder() {
        let Some(Cadence::Uneven { refreshes }) = cadence(60.0, 144.0) else {
            panic!();
        };
        assert!((refreshes - 2.4).abs() < 1e-9);
        assert!(matches!(cadence(50.0, 60.0), Some(Cadence::Uneven { .. })));
        assert!(matches!(cadence(120.0, 60.0), Some(Cadence::Uneven { .. })));
        assert_eq!(cadence(0.0, 60.0), None);
    }

    #[test]
    fn even_rates_come_from_what_the_display_offers() {
        let offered = [59_940, 60_000, 100_000, 119_880, 120_000, 144_000];
        assert_eq!(even_rates(NTSC, &offered), [59_940, 119_880]);
        assert_eq!(even_rates(50.0, &offered), [100_000]);
        assert_eq!(even_rates(60.0, &offered), [60_000, 120_000]);
    }
}
