//! The harmonics Tone and Tame loud parts can add by themselves (their `Character`).

use super::filter::Biquad;
use super::math::coef;
use super::params::Character;
use super::FRAME;

/// What is bent: how much of the sound itself and of its lows (under LOWS_HZ), and how much of
/// the result's square (2nd harmonic) and cube (3rd) is added.
fn recipe(c: Character) -> [f32; 4] {
    match c {
        Character::Clean => [0.0; 4],
        // A transformer: its core fills up with the lows, evenly to both sides.
        Character::Subtle => [0.0, 1.0, 0.015, -0.5],
        // A tube: lopsided over the whole range, more in the lows.
        Character::Warm => [1.0, 0.5, 0.085, 0.0],
    }
}

const LOWS_HZ: f32 = 200.0;

/// One effect's running state.
#[derive(Clone)]
pub struct ColorState {
    /// The recipe now: a new one comes in over a frame.
    now: [f32; 4],
    lows: Biquad,
    dc: Biquad,
}

impl Default for ColorState {
    fn default() -> Self {
        let keep = coef(1000.0 / (std::f32::consts::TAU * LOWS_HZ));
        Self {
            now: [0.0; 4],
            lows: Biquad { b: [1.0 - keep, 0.0, 0.0], a: [-keep, 0.0], z: [0.0; 2] },
            dc: Biquad { b: [1.0, -1.0, 0.0], a: [-0.9987, 0.0], z: [0.0; 2] },
        }
    }
}

impl ColorState {
    /// Adds the harmonics of `c` to a frame. Clean leaves the sound untouched.
    pub fn run(&mut self, c: Character, x: &mut [f32]) {
        let to = recipe(c);
        if self.now == [0.0; 4] {
            if c == Character::Clean {
                return;
            }
            (self.lows.z, self.dc.z) = ([0.0; 2], [0.0; 2]);
        }
        let mut h = [0.0; FRAME];
        let h = &mut h[..x.len()];
        h.copy_from_slice(x);
        self.lows.run_slice(h);
        // Levels off on loud sounds, so they keep their level.
        let bend = |k: [f32; 4], x: f32, lows: f32| {
            let s = k[0] * x + k[1] * lows;
            s * s * (k[2] + k[3] * s) / (1.0 + 2.0 * s * s)
        };
        let (was, step) = (self.now, 1.0 / x.len() as f32);
        if was == to {
            h.iter_mut().zip(x.iter()).for_each(|(h, x)| *h = bend(to, *x, *h));
        } else {
            for (i, (h, x)) in h.iter_mut().zip(x.iter()).enumerate() {
                *h = bend(std::array::from_fn(|j| was[j] + (to[j] - was[j]) * (i + 1) as f32 * step), *x, *h);
            }
        }
        self.dc.run_slice(h);
        x.iter_mut().zip(h).for_each(|(x, h)| *x += *h);
        self.now = to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::deess::checks::*;

    const ALL: [Character; 3] = [Character::Clean, Character::Subtle, Character::Warm];

    #[test]
    fn colours_by_as_much_as_it_should() {
        // The 2nd and 3rd harmonic of a tone at -18 dBFS, and what became of the tone.
        let of = |c: Character, hz: f32| {
            let (mut st, x) = (ColorState::default(), (0..48_000).map(sine(hz, 0.178)).collect::<Vec<_>>());
            let y = through(&x, |_, x| st.run(c, x));
            assert!(c != Character::Clean || x == y);
            [level(&y, 2.0 * hz) - level(&y, hz), level(&y, 3.0 * hz) - level(&y, hz), level(&y, hz) - level(&x, hz)]
        };
        let ([low2, low3, low], [mid2, mid3, mid]) = (of(Character::Subtle, 100.0), of(Character::Subtle, 1000.0));
        assert!((-55.0..-48.0).contains(&low3) && low2 < low3 && mid2 < -75.0 && mid3 < -75.0, "Subtle: {low2} {low3}, {mid2} {mid3}");
        assert!(low.abs() < 0.1 && mid.abs() < 0.01);
        let ([low2, low3, low], [mid2, mid3, mid]) = (of(Character::Warm, 100.0), of(Character::Warm, 1000.0));
        assert!((-39.0..-35.0).contains(&low2) && (-45.0..-40.0).contains(&mid2) && low3 < -90.0 && mid3 < -90.0, "Warm: {low2} {low3}, {mid2} {mid3}");
        assert!(low.abs() < 0.01 && mid.abs() < 0.01);
        of(Character::Clean, 1000.0);
    }

    #[test]
    fn takes_any_abuse() {
        let make = || {
            let mut st = ColorState::default();
            move |c: &Character, x: &mut [f32]| st.run(*c, x)
        };
        for c in ALL {
            abuse(c, &ALL, &[], make, |d| d.pick(&ALL));
        }
    }
}
