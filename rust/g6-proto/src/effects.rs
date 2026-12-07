//! Lighting effects. The G6 stores none: like SBC, the host streams one colour group per frame, and these functions
//! say what each frame shows.

use crate::numtext::{float_text, quoted};
use crate::wire::{ProtoError, refuse};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    Pulsate,
    Cycle,
    Music,
}

impl Effect {
    pub const ALL: [Effect; 3] = [Effect::Pulsate, Effect::Cycle, Effect::Music];

    pub fn name(self) -> &'static str {
        match self {
            Effect::Pulsate => "pulsate",
            Effect::Cycle => "cycle",
            Effect::Music => "music",
        }
    }

    pub fn from_name(s: &str) -> Result<Effect, ProtoError> {
        match Self::ALL.into_iter().find(|e| e.name() == s) {
            Some(e) => Ok(e),
            None => refuse(format!(
                "unknown effect {}, expected one of ('pulsate', 'cycle', 'music')",
                quoted(s)
            )),
        }
    }

    /// Seconds per round: one dark-bright-dark breath, one turn of the colour wheel, or music's colour turn.
    pub fn default_period(self) -> f64 {
        match self {
            Effect::Pulsate => 2.0,
            Effect::Cycle => 6.0,
            Effect::Music => 12.0,
        }
    }
}

/// Time between frames: 30 a second.
pub const FRAME_INTERVAL_S: f64 = 1.0 / 30.0;
/// Peaks below this many dBFS leave the light dark.
pub const MUSIC_FLOOR_DB: f64 = -45.0;
/// The time a peak takes to fade to 1/e.
pub const MUSIC_DECAY_S: f64 = 0.25;

pub type Rgb = (u8, u8, u8);

/// The colour wheel, in the order SBC's cycle runs: red, blue, green.
const WHEEL: [Rgb; 3] = [(255, 0, 0), (0, 0, 255), (0, 255, 0)];

// `lesser` and `greater` keep `a` unless `b` compares strictly below (above) it. That fixes what a NaN turns into,
// which f64::min and f64::max would decide differently; the vectors in tests/vectors/effects.json depend on it.
fn lesser(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

fn greater(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

fn clamp01(x: f64) -> f64 {
    greater(0.0, lesser(1.0, x))
}

/// 0..=255 to a byte, rounding ties to even.
fn to_byte(x: f64) -> u8 {
    x.round_ties_even() as u8
}

fn blend(a: Rgb, b: Rgb, f: f64) -> Rgb {
    let one = |x: u8, y: u8| {
        let (x, y) = (f64::from(x), f64::from(y));
        to_byte(x + (y - x) * f)
    };
    (one(a.0, b.0), one(a.1, b.1), one(a.2, b.2))
}

/// The wheel's colour at `phase` in [0, 1).
fn wheel(phase: f64) -> Rgb {
    let at = phase * WHEEL.len() as f64;
    let i = at as usize;
    blend(WHEEL[i], WHEEL[(i + 1) % WHEEL.len()], at - i as f64)
}

/// A peak (0..1, linear) as a light level 0..1, on a dB scale from `floor_db` up to 0 dBFS.
pub fn level_to_brightness(peak: f64, floor_db: f64) -> f64 {
    if peak <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * lesser(peak, 1.0).log10();
    clamp01((db - floor_db) / -floor_db)
}

/// Follows a level up at once and lets it fall off exponentially, so the light doesn't flicker between beats.
#[derive(Clone, Debug)]
pub struct LevelFollower {
    pub decay_s: f64,
    pub value: f64,
}

impl Default for LevelFollower {
    fn default() -> Self {
        LevelFollower {
            decay_s: MUSIC_DECAY_S,
            value: 0.0,
        }
    }
}

impl LevelFollower {
    pub fn update(&mut self, level: f64, dt: f64) -> f64 {
        let faded = self.value * (-greater(dt, 0.0) / self.decay_s).exp();
        self.value = greater(level, faded);
        self.value
    }
}

/// The (red, green, blue, brightness) `effect` shows at `t` seconds. `rgb` is the chosen colour (pulsate uses red
/// without one, music the wheel); `level` is music's light level 0..1.
pub fn effect_frame(
    effect: Effect,
    t: f64,
    period: f64,
    rgb: Option<Rgb>,
    level: Option<f64>,
) -> Result<(u8, u8, u8, u8), ProtoError> {
    // NaN is refused too
    if period.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        return refuse(format!("period must be > 0, got {}", float_text(period)));
    }
    let phase = (t / period).rem_euclid(1.0);
    Ok(match effect {
        Effect::Pulsate => {
            let (r, g, b) = rgb.unwrap_or(WHEEL[0]);
            let rise_fall = 1.0 - (2.0 * phase - 1.0).abs();
            (r, g, b, to_byte(255.0 * rise_fall))
        }
        Effect::Cycle => {
            let (r, g, b) = wheel(phase);
            (r, g, b, 255)
        }
        Effect::Music => {
            let (r, g, b) = rgb.unwrap_or_else(|| wheel(phase));
            // no level and a level of 0 are both dark
            let l = level.filter(|l| *l != 0.0).unwrap_or(0.0);
            (r, g, b, to_byte(255.0 * clamp01(l)))
        }
    })
}
