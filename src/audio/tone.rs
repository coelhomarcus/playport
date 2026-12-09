//! The tone of the monitored sound: a three-band equalizer and a night mode
//! that brings quiet sounds up and loud ones down, so a game can be heard at
//! a low volume.

/// The band gains run from -12 to +12 dB.
pub const BAND_DB: std::ops::RangeInclusive<i8> = -12..=12;

/// Where each band acts, in hertz: a low shelf, a peak and a high shelf.
const BASS_HZ: f64 = 120.0;
const MID_HZ: f64 = 1_000.0;
const TREBLE_HZ: f64 = 6_000.0;

/// Night mode: sound above the threshold is compressed at the ratio, and
/// everything is raised by the make-up gain.
const THRESHOLD_DB: f64 = -30.0;
const RATIO: f64 = 4.0;
const MAKEUP_DB: f64 = 12.0;
const ATTACK_S: f64 = 0.005;
const RELEASE_S: f64 = 0.2;
/// The limiter starts bending the sound here, below full scale.
const KNEE: f64 = 0.9;

/// What the tone is set to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub night: bool,
    pub bass: i8,
    pub mid: i8,
    pub treble: i8,
}

impl Settings {
    /// Whether the sound is left as it is.
    pub fn flat(self) -> bool {
        self == Self::default()
    }
}

/// A second-order filter in direct form I, with its coefficients
/// normalised so `a0` is 1.
#[derive(Clone, Copy, Debug, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    identity: bool,
}

#[derive(Clone, Copy, Default)]
struct History {
    x: [f64; 2],
    y: [f64; 2],
}

#[derive(Clone, Copy)]
enum Shape {
    LowShelf,
    Peak,
    HighShelf,
}

impl Biquad {
    /// The filters of the Audio EQ Cookbook.
    fn new(shape: Shape, rate: f64, hz: f64, db: i8) -> Self {
        if db == 0 {
            return Self {
                identity: true,
                ..Self::default()
            };
        }
        let a = 10f64.powf(f64::from(db) / 40.0);
        let w = std::f64::consts::TAU * hz.min(rate * 0.45) / rate;
        let (sin, cos) = w.sin_cos();
        let (b, den) = match shape {
            Shape::Peak => {
                let alpha = sin / (2.0 * 0.8);
                (
                    [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
                    [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
                )
            }
            Shape::LowShelf | Shape::HighShelf => {
                // A shelf slope of 1.
                let alpha = sin / 2.0 * std::f64::consts::SQRT_2;
                let root = 2.0 * a.sqrt() * alpha;
                let sign = if matches!(shape, Shape::LowShelf) {
                    1.0
                } else {
                    -1.0
                };
                (
                    [
                        a * ((a + 1.0) - sign * (a - 1.0) * cos + root),
                        sign * 2.0 * a * ((a - 1.0) - sign * (a + 1.0) * cos),
                        a * ((a + 1.0) - sign * (a - 1.0) * cos - root),
                    ],
                    [
                        (a + 1.0) + sign * (a - 1.0) * cos + root,
                        -sign * 2.0 * ((a - 1.0) + sign * (a + 1.0) * cos),
                        (a + 1.0) + sign * (a - 1.0) * cos - root,
                    ],
                )
            }
        };
        Self {
            b: [b[0] / den[0], b[1] / den[0], b[2] / den[0]],
            a: [den[1] / den[0], den[2] / den[0]],
            identity: false,
        }
    }

    fn run(&self, history: &mut History, x: f64) -> f64 {
        if self.identity {
            return x;
        }
        let y = self.b[0] * x + self.b[1] * history.x[0] + self.b[2] * history.x[1]
            - self.a[0] * history.y[0]
            - self.a[1] * history.y[1];
        history.x = [x, history.x[0]];
        history.y = [y, history.y[0]];
        y
    }
}

pub struct Processor {
    rate: f64,
    settings: Settings,
    bands: [Biquad; 3],
    history: [[History; 3]; 2],
    /// The night mode's gain reduction now, in dB.
    reduction: f64,
    attack: f64,
    release: f64,
}

impl Processor {
    pub fn new(rate: u32) -> Self {
        let rate = f64::from(rate.max(8_000));
        let coefficient = |seconds: f64| (-1.0 / (seconds * rate)).exp();
        Self {
            rate,
            settings: Settings::default(),
            bands: [Biquad {
                identity: true,
                ..Biquad::default()
            }; 3],
            history: Default::default(),
            reduction: 0.0,
            attack: coefficient(ATTACK_S),
            release: coefficient(RELEASE_S),
        }
    }

    /// Takes new settings; the filters change only when they do.
    pub fn set(&mut self, settings: Settings) {
        if settings == self.settings {
            return;
        }
        if settings.bass != self.settings.bass {
            self.bands[0] = Biquad::new(Shape::LowShelf, self.rate, BASS_HZ, settings.bass);
        }
        if settings.mid != self.settings.mid {
            self.bands[1] = Biquad::new(Shape::Peak, self.rate, MID_HZ, settings.mid);
        }
        if settings.treble != self.settings.treble {
            self.bands[2] = Biquad::new(Shape::HighShelf, self.rate, TREBLE_HZ, settings.treble);
        }
        if !settings.night {
            self.reduction = 0.0;
        }
        self.settings = settings;
    }

    /// One stereo frame through the equalizer and the night mode.
    pub fn process(&mut self, frame: [f64; 2]) -> [f64; 2] {
        if self.settings.flat() {
            return frame;
        }
        let mut out = frame;
        for (channel, value) in out.iter_mut().enumerate() {
            for (band, filter) in self.bands.iter().enumerate() {
                *value = filter.run(&mut self.history[channel][band], *value);
            }
        }
        if self.settings.night {
            let peak = out[0].abs().max(out[1].abs()).max(1e-9);
            let level = 20.0 * peak.log10();
            let wanted = (level - THRESHOLD_DB).max(0.0) * (1.0 - 1.0 / RATIO);
            let coefficient = if wanted > self.reduction {
                self.attack
            } else {
                self.release
            };
            self.reduction = wanted + (self.reduction - wanted) * coefficient;
            let gain = 10f64.powf((MAKEUP_DB - self.reduction) / 20.0);
            for value in &mut out {
                *value *= gain;
            }
        }
        out.map(limit)
    }
}

/// Bends what goes over the knee smoothly towards full scale, so a boosted
/// band or the night mode never clips.
fn limit(value: f64) -> f64 {
    let size = value.abs();
    if size <= KNEE {
        return value;
    }
    value.signum() * (KNEE + (1.0 - KNEE) * ((size - KNEE) / (1.0 - KNEE)).tanh())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The level of a sine at `hz` after the processor, in dB, once it has
    /// settled.
    fn response(settings: Settings, hz: f64, amplitude: f64) -> f64 {
        let rate = 48_000.0;
        let mut processor = Processor::new(48_000);
        processor.set(settings);
        let mut peak: f64 = 0.0;
        for index in 0..48_000 {
            let x = amplitude * (std::f64::consts::TAU * hz * f64::from(index) / rate).sin();
            let [y, _] = processor.process([x, x]);
            if index > 24_000 {
                peak = peak.max(y.abs());
            }
        }
        20.0 * (peak / amplitude).log10()
    }

    #[test]
    fn a_flat_tone_leaves_the_sound_alone() {
        let mut processor = Processor::new(48_000);
        assert_eq!(processor.process([0.25, -0.5]), [0.25, -0.5]);
    }

    #[test]
    fn each_band_lifts_or_cuts_its_own_range() {
        let bass = Settings {
            bass: 9,
            ..Settings::default()
        };
        assert!((response(bass, 40.0, 0.1) - 9.0).abs() < 1.0);
        assert!(response(bass, 5_000.0, 0.1).abs() < 0.5);
        let mid = Settings {
            mid: -9,
            ..Settings::default()
        };
        assert!((response(mid, 1_000.0, 0.1) + 9.0).abs() < 0.5);
        assert!(response(mid, 60.0, 0.1).abs() < 1.0);
        let treble = Settings {
            treble: 6,
            ..Settings::default()
        };
        assert!((response(treble, 15_000.0, 0.1) - 6.0).abs() < 1.0);
        assert!(response(treble, 100.0, 0.1).abs() < 0.5);
    }

    #[test]
    fn night_mode_brings_quiet_and_loud_closer() {
        let night = Settings {
            night: true,
            ..Settings::default()
        };
        let quiet = response(night, 440.0, 0.01) + 20.0 * 0.01f64.log10();
        let loud = response(night, 440.0, 0.8) + 20.0 * 0.8f64.log10();
        // From about 38 dB apart to well under half of it, and never over
        // full scale.
        assert!(quiet > -40.0 + 10.0, "quiet {quiet}");
        assert!(loud - quiet < 18.0, "quiet {quiet}, loud {loud}");
        assert!(loud <= 0.0, "loud {loud}");
    }

    #[test]
    fn the_limiter_never_goes_past_full_scale() {
        for value in [0.5, 0.95, 1.5, 10.0, -3.0] {
            let limited = limit(value);
            assert!(limited.abs() <= 1.0);
            assert_eq!(limited.signum(), value.signum());
        }
        assert_eq!(limit(0.5), 0.5);
    }
}
