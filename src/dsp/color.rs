//! The harmonics Tone and Tame loud parts can add by themselves (their `Character`).

use super::filter::Biquad;
use super::math::{coef, fade_over};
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
    now: Character,
    lows: Biquad,
    dc: Biquad,
}

impl Default for ColorState {
    fn default() -> Self {
        let keep = coef(1000.0 / (std::f32::consts::TAU * LOWS_HZ));
        Self {
            now: Character::Clean,
            lows: Biquad { b: [1.0 - keep, 0.0, 0.0], a: [-keep, 0.0], z: [0.0; 2] },
            dc: Biquad { b: [1.0, -1.0, 0.0], a: [-0.9987, 0.0], z: [0.0; 2] },
        }
    }
}

impl ColorState {
    /// Adds the harmonics of `c` to a frame. Clean leaves the sound untouched.
    pub fn run(&mut self, c: Character, x: &mut [f32]) {
        if self.now == c {
            return self.frame(x);
        }
        let mut old = self.clone();
        self.now = c;
        if old.now == Character::Clean {
            (self.lows.z, self.dc.z) = ([0.0; 2], [0.0; 2]);
        }
        fade_over(x, |x| old.frame(x), |x| self.frame(x));
    }

    fn frame(&mut self, x: &mut [f32]) {
        if self.now == Character::Clean {
            return;
        }
        let [all, low, square, cube] = recipe(self.now);
        let mut h = [0.0; FRAME];
        let h = &mut h[..x.len()];
        h.copy_from_slice(x);
        self.lows.run_slice(h);
        for (h, x) in h.iter_mut().zip(x.iter()) {
            // Levels off on loud sounds, so they keep their level.
            let s = all * x + low * *h;
            *h = s * s * (square + cube * s) / (1.0 + 2.0 * s * s);
        }
        self.dc.run_slice(h);
        x.iter_mut().zip(h).for_each(|(x, h)| *x += *h);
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
