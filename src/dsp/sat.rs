//! Warmth and Air: the effects that add harmonics.

use super::eq::BandKind;
use super::filter::Biquad;
use super::math::{coef, db2lin};
use super::params::{Air, Warmth};
use super::{FRAME, FxMeter, Part};

/// Air's high shelf at full Amount.
pub const AIR_MAX_DB: f32 = 8.0;

/// Air: a high shelf (9 kHz) for an open top end, plus a gentle exciter that makes harmonics
/// from the 2.5..6 kHz range and adds only what lands above 6 kHz, so a dull mic gets a top end
/// too. Both back off while S sounds dominate (the 5 kHz+ share of the sound is high), so it
/// never makes them harsher.
pub struct AirState {
    /// The S detector (5 kHz+) and the whole sound's level, both envelopes.
    det: Biquad,
    s_env: f32,
    all_env: f32,
    shelf: Biquad,
    /// The exciter's source band and the high-pass its harmonics go through.
    src_hp: Biquad,
    src_lp: Biquad,
    out_hp: Biquad,
    /// The shelf's gain now, dB.
    lift_db: f32,
    n: u32,
}

impl Default for AirState {
    fn default() -> Self {
        Self {
            det: Biquad::new(BandKind::LowCut, 5000.0, 0.707, 0.0),
            s_env: 0.0,
            all_env: 0.0,
            shelf: Biquad::new(BandKind::HighShelf, 9000.0, 0.707, 0.0),
            src_hp: Biquad::new(BandKind::LowCut, 2500.0, 0.707, 0.0),
            src_lp: Biquad::new(BandKind::HighCut, 6000.0, 0.707, 0.0),
            out_hp: Biquad::new(BandKind::LowCut, 6000.0, 0.707, 0.0),
            lift_db: 0.0,
            n: 0,
        }
    }
}

impl AirState {
    pub fn run(&mut self, p: &Air, _listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        let mut lift = 0.0f32;
        for s in x.iter_mut() {
            *s = self.step(*s, p.amount);
            lift = lift.max(self.lift_db);
        }
        m.change_db = lift;
    }

    fn step(&mut self, x: f32, amount: f32) -> f32 {
        let follow = |env: &mut f32, v: f32| *env = v + if v > *env { coef(1.0) } else { coef(80.0) } * (*env - v);
        follow(&mut self.s_env, self.det.run(x).abs());
        follow(&mut self.all_env, x.abs());
        // S sounds put over a quarter of the level above 5 kHz (-12 dB); vowels well under a
        // tenth. Full lift under -20 dB, none over -8.
        let s_share = 20.0 * (self.s_env.max(1e-9) / self.all_env.max(1e-9)).log10();
        let open = ((-8.0 - s_share) / 12.0).clamp(0.0, 1.0);
        let lift = AIR_MAX_DB * amount * open;
        // Coefficients every 32 samples (0.7 ms): smooth enough and cheap.
        self.n = self.n.wrapping_add(1);
        if self.n % 32 == 0 && (lift - self.lift_db).abs() > 0.05 {
            self.lift_db = lift;
            self.shelf.set(BandKind::HighShelf, 9000.0, 0.707, lift);
        }
        let src = self.src_lp.run(self.src_hp.run(x));
        // Driven 24 dB (a voice's presence band sits around -35 dBFS here), the curve scaled
        // back to slope 1: what's left is the harmonics.
        let harm = (src * 16.0).tanh() / 16.0 - src;
        self.shelf.run(x) - self.out_hp.run(harm) * 2.0 * amount * open
    }
}

/// How hard Warmth drives at full Amount, and how lopsided its curve is (even harmonics, as
/// tube gear makes, next to tape's odd ones).
const WARMTH_DRIVE_DB: f32 = 18.0;
const WARMTH_BIAS: f32 = 0.3;

/// Warmth: soft saturation run on the voice under 6 kHz, added on top as just the harmonics it
/// makes. The voice itself keeps its level and timing, and the harmonics that matter (up to
/// the 3rd of 6 kHz) stay under the 24 kHz limit instead of folding back down as grit.
// ponytail: no oversampling, the drive is gentle and a 12 dB/octave low-pass feeds it.
// Oversample if high Amounts ever sound gritty.
pub struct WarmthState {
    lp: Biquad,
    dc_x: f32,
    dc_y: f32,
}

impl Default for WarmthState {
    fn default() -> Self {
        Self { lp: Biquad::new(BandKind::HighCut, 6000.0, 0.707, 0.0), dc_x: 0.0, dc_y: 0.0 }
    }
}

impl WarmthState {
    pub fn run(&mut self, p: &Warmth, _listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        let (mut e_x, mut e_h) = (1e-12f32, 1e-12f32);
        for s in x.iter_mut() {
            let h = self.step(*s, p.amount);
            (e_x, e_h) = (e_x + *s * *s, e_h + h * h);
            *s += h;
        }
        // Harmonics against the voice. With nothing coming in (between words, the gate
        // shut) there are none: not the 0 dB two equal floors would make, which drew
        // as a full red bar.
        m.level_db = if e_x > FRAME as f32 * 1e-9 { 10.0 * (e_h / e_x).log10() } else { -90.0 };
    }

    /// The harmonics to add to `x` at `amount` (0..1).
    fn step(&mut self, x: f32, amount: f32) -> f32 {
        let l = self.lp.run(x);
        let drive = db2lin(WARMTH_DRIVE_DB * amount);
        let t = WARMTH_BIAS.tanh();
        // The curve scaled to slope 1 at rest, minus the input: what's left is the harmonics.
        let h = ((l * drive + WARMTH_BIAS).tanh() - t) / (drive * (1.0 - t * t)) - l;
        // The lopsided curve leaves a little DC: a 10 Hz high-pass takes it out.
        let y = h - self.dc_x + 0.9987 * self.dc_y;
        (self.dc_x, self.dc_y) = (h, y);
        // Even undriven the curve makes some (2.6% on a voice-level tone): it fades in over the
        // first quarter of Amount, so 0 is clean.
        y * (4.0 * amount).min(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::SR;

    #[test]
    fn air_lifts_the_top_end_but_not_s_sounds() {
        let tau = std::f32::consts::TAU;
        let tone = |f: f32, a: f32| move |i: usize| (tau * f * i as f32 / SR).sin() * a;
        // Level (dB) of frequency `f` in the last half second of `y`.
        let level = |y: &[f32], f: f32| {
            let tail = &y[y.len() - 24_000..];
            let (s, c) = tail.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, v)| {
                let ph = tau * f * (y.len() - 24_000 + i) as f32 / SR;
                (s + v * ph.sin(), c + v * ph.cos())
            });
            20.0 * (2.0 * (s * s + c * c).sqrt() / 24_000.0).max(1e-9).log10()
        };
        let run = |x: &dyn Fn(usize) -> f32, amount: f32| {
            let mut air = AirState::default();
            let y: Vec<f32> = (0..SR as usize).map(|i| air.step(x(i), amount)).collect();
            (y, air.lift_db)
        };
        // A vowel: a loud 200 Hz with a faint 10 kHz overtone. Half Amount lifts the overtone
        // about 4 dB (half of 8 at the shelf's top) and leaves the rest alone.
        let (lo, hi) = (tone(200.0, 0.2), tone(10_000.0, 0.005));
        let vowel = move |i| lo(i) + hi(i);
        let (y, lift) = run(&vowel, 0.5);
        let x: Vec<f32> = (0..SR as usize).map(vowel).collect();
        assert!((3.0..5.0).contains(&lift), "lift {lift} dB");
        assert!((2.0..5.0).contains(&(level(&y, 10_000.0) - level(&x, 10_000.0))), "overtone {} dB", level(&y, 10_000.0) - level(&x, 10_000.0));
        assert!((level(&y, 200.0) - level(&x, 200.0)).abs() < 0.3);
        // An S: most of the sound is at 7 kHz, so it backs right off.
        let (s, under) = (tone(7_000.0, 0.2), tone(200.0, 0.02));
        let (_, lift) = run(&move |i| s(i) + under(i), 1.0);
        assert!(lift < 0.5, "lift on an S: {lift} dB");
        // The exciter: a voice's 3.5 kHz presence gets its 3rd harmonic (10.5 kHz) added. (A
        // 3.5 kHz tone alone would count as an S.)
        let (lo, mid) = (tone(200.0, 0.2), tone(3_500.0, 0.05));
        let (y, _) = run(&move |i| lo(i) + mid(i), 1.0);
        assert!(level(&y, 10_500.0) - level(&y, 3_500.0) > -35.0, "harmonic {} dB under", level(&y, 3_500.0) - level(&y, 10_500.0));
        // Amount 0 sends the sound as it was.
        let (y, _) = run(&vowel, 0.0);
        assert!(y.iter().zip(&x).all(|(a, b)| (a - b).abs() < 1e-4));
    }

    #[test]
    fn warmth_adds_harmonics_and_keeps_the_voice_level() {
        // A 200 Hz tone at -18 dBFS RMS, a voice's level after auto level and a little EQ.
        let tone = |i: usize| (std::f32::consts::TAU * 200.0 * i as f32 / SR).sin() * 0.178;
        // Distortion (harmonics against the fundamental, %) and the fundamental's change (dB).
        let measure = |amount: f32| {
            let mut w = WarmthState::default();
            let (mut s, mut c, mut all, mut n) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            let mut out = Vec::new();
            for i in 0..SR as usize {
                let y = tone(i) + w.step(tone(i), amount);
                if i >= 9600 {
                    let ph = std::f64::consts::TAU * 200.0 * i as f64 / SR as f64;
                    (s, c, all, n) = (s + y as f64 * ph.sin(), c + y as f64 * ph.cos(), all + (y as f64).powi(2), n + 1.0);
                    out.push(y);
                }
            }
            let fund = 4.0 * (s * s + c * c) / (n * n); // amplitude squared
            let harm = all / n - fund / 2.0;
            ((harm / (fund / 2.0)).max(0.0).sqrt() * 100.0, 10.0 * (fund / (0.178f64 * 0.178)).log10())
        };
        let thd: Vec<(f32, f64, f64)> = [0.0, 0.1, 0.3, 0.6, 1.0].into_iter().map(|a| (a, measure(a).0, measure(a).1)).collect();
        assert!(thd[0].1 < 0.05, "Amount 0 adds nothing: {thd:?}");
        assert!(thd.windows(2).all(|w| w[1].1 > w[0].1), "more Amount, more harmonics: {thd:?}");
        assert!((2.0..8.0).contains(&thd[2].1), "the default (30%) is a gentle few %: {thd:?}");
        assert!(thd[4].1 > 10.0 && thd[4].1 < 20.0, "full Amount is plainly saturated: {thd:?}");
        assert!(thd[..4].iter().all(|t| t.2 > -1.0), "the voice keeps its level: {thd:?}");
    }
}
