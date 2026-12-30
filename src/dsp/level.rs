//! Auto level, and the clip guard at the end of the chain.

use super::filter::Biquad;
use super::math::{coef, db2lin, exp2, log2};
use super::params::{Limiter, Params};
use super::{FRAME, SR};

/// A frame's mean square: eight sums side by side, so it vectorises.
pub fn mean_sq(x: &[f32; FRAME]) -> f32 {
    let mut sum = [0.0f32; 8];
    for c in x.as_chunks::<8>().0 {
        sum.iter_mut().zip(c).for_each(|(s, v)| *s += v * v);
    }
    sum.iter().sum::<f32>() / FRAME as f32
}

/// The highest sample, compared as whole numbers: that vectorises, and NaN and infinity come
/// out on top instead of getting lost.
pub fn peak(x: &[f32]) -> f32 {
    f32::from_bits(x.iter().fold(0i32, |m, s| m.max((s.to_bits() & 0x7fff_ffff) as i32)) as u32)
}

/// Turns a frame up or down, in a straight line from gain `a` to `b`.
fn fade(x: &mut [f32], a: f32, b: f32) {
    if a != b {
        let step = (b - a) / x.len() as f32;
        x.iter_mut().enumerate().for_each(|(i, s)| *s *= a + step * i as i32 as f32);
    } else if b != 1.0 {
        x.iter_mut().for_each(|s| *s *= b);
    }
}

/// A resting filter: its tail to 0 before it gets so small that the CPU slows down over it, and
/// NaN and infinity out.
pub fn rest(b: &mut Biquad) {
    b.z.iter_mut().filter(|z| !(1e-15..1e6).contains(&z.abs())).for_each(|z| *z = 0.0);
}

/// K-weighting at 48 kHz, ITU-R BS.1770-4 tables 1 and 2: a shelf for what the head does to
/// the highs, then a low cut.
const K_WEIGHT: [Biquad; 2] = [
    Biquad { b: [1.535_124_9, -2.691_696_2, 1.198_392_8], a: [-1.690_659_3, 0.732_480_8], z: [0.0; 2] },
    Biquad { b: [1.0, -2.0, 1.0], a: [-1.990_047_5, 0.990_072_25], z: [0.0; 2] },
];

fn lufs(mean_sq: f32) -> f32 {
    -0.691 + 10.0 * mean_sq.log10()
}

/// Loudness is of the last 3 s ("short-term"). When the last 0.15 s is over 8 dB from the
/// rest, you moved or a new phrase began: it goes by that alone and starts over, so it's steady in
/// a phrase and still quick between them.
const SHORT_TERM: usize = 300;
const JUMP: usize = 15;
const JUMP_RATIO: f32 = 6.31;
/// Over the target by this much in the last three frames, it comes down this many times faster.
const CATCH_DB: f32 = 6.0;
const CATCH_FASTER: f32 = 5.0;

/// Auto level: own leveler rather than sonora's AGC2, because that one sits before the
/// denoiser and would pump the noise up.
pub struct Leveler {
    pub gain_db: f32,
    /// What it judged your voice at in the last frame, before its gain. None: that wasn't voice.
    pub voice_db: Option<f32>,
    /// The gain the last frame ended on. 0 = there was no last frame.
    gain: f32,
    k: [Biquad; 2],
    /// K-weighted mean squares of the last 3 s of voice, where the next goes, and how many count.
    loud: [f32; SHORT_TERM],
    at: usize,
    heard: usize,
}

impl Default for Leveler {
    fn default() -> Self {
        Self { gain_db: 0.0, voice_db: None, gain: 0.0, k: K_WEIGHT, loud: [0.0; SHORT_TERM], at: 0, heard: 0 }
    }
}

impl Leveler {
    /// Where the last chain was (audio restarted), so it picks up there.
    pub fn set(&mut self, db: f32) {
        self.gain_db = if db.is_finite() { db.clamp(-30.0, 30.0) } else { 0.0 };
    }

    /// Adapts only on frames that are your voice: `voice` is its RMS level before this. Off (or
    /// `bypass`), it fades to doing nothing.
    pub fn run(&mut self, p: &Params, voice: Option<f32>, x: &mut [f32]) {
        let x: &mut [f32; FRAME] = x.try_into().expect("a whole frame");
        if self.gain == 0.0 {
            self.gain = if p.agc { db2lin(self.gain_db) } else { 1.0 };
        }
        let heard = if !p.agc { None } else if p.agc_loudness { self.loudness(voice.is_some(), x) } else { voice.map(|v| (v, v)) };
        self.voice_db = heard.map(|h| h.0);
        if let Some((level, now)) = heard {
            let err = p.agc_target_db - (level + self.gain_db);
            let err = err.signum() * (err.abs() - p.agc_tolerance_db).max(0.0);
            // Slower over the last 5 dB, so it settles instead of following every word.
            let most = p.agc_speed_db_s * FRAME as f32 / SR;
            let mut step = (err * 0.2 * most).max(-most).min(most);
            // A loud word right after quiet ones: down faster, before the loudness knows.
            let over = now + self.gain_db - p.agc_target_db - p.agc_tolerance_db - CATCH_DB;
            if p.agc_loudness && over > 0.0 {
                step = step.min(-over.min(CATCH_FASTER * most));
            }
            if step.is_finite() {
                self.gain_db = (self.gain_db + step).max(-p.agc_max_cut_db).min(p.agc_max_gain_db);
            }
        }
        self.glide(if p.agc { db2lin(self.gain_db) } else { 1.0 }, x);
    }

    pub fn bypass(&mut self, x: &mut [f32]) {
        self.glide(1.0, x);
    }

    fn glide(&mut self, to: f32, x: &mut [f32]) {
        fade(x, if self.gain == 0.0 { to } else { self.gain }, to);
        self.gain = to;
    }

    /// Short-term loudness (LUFS) as BS.1770 has it, but of the voice alone: over pauses it
    /// stays where it was. And that of the last three frames.
    fn loudness(&mut self, voice: bool, x: &[f32; FRAME]) -> Option<(f32, f32)> {
        let mut k = *x;
        let [shelf, cut] = &mut self.k;
        k.iter_mut().for_each(|s| *s = cut.run(shelf.run(*s)));
        self.k.iter_mut().for_each(rest);
        let ms = mean_sq(&k);
        if !voice || !ms.is_finite() {
            return None;
        }
        // No sound is over 4: a broken sample would drown the rest for 3 s.
        self.loud[self.at] = ms.min(4.0);
        self.at = (self.at + 1) % SHORT_TERM;
        self.heard = (self.heard + 1).min(SHORT_TERM);
        // The last n: the start of them may be at the end of the ring.
        let sum = |n: usize| -> f32 {
            let (a, b) = (&self.loud[self.at.saturating_sub(n)..self.at], &self.loud[SHORT_TERM - n.saturating_sub(self.at)..]);
            a.iter().chain(b).sum::<f32>() + 1e-12 * n as f32
        };
        let (mut n, mut all) = (self.heard, sum(self.heard));
        if n > JUMP {
            let new = sum(JUMP);
            let ratio = new / JUMP as f32 * (n - JUMP) as f32 / (all - new).max(1e-12);
            if !(1.0 / JUMP_RATIO..=JUMP_RATIO).contains(&ratio) {
                (n, all) = (JUMP, new);
            }
        }
        let now = sum(n.min(3)) / n.min(3) as f32;
        self.heard = n;
        Some((lufs(all / n as f32), lufs(now)))
    }
}

/// 4x interpolation for true peaks, the way of ITU-R BS.1770-4 annex 2 but twice as long: its 12
/// taps miss up to 0.4 dB of a sound with much above 16 kHz. The points a quarter and a half
/// after the middle sample (three quarters is the quarter backwards), a sinc under a Kaiser
/// window (beta 7).
const TAPS: usize = 24;
const QUARTER: [f32; TAPS] = [
    -0.000_371_839_2, 0.001_081_714, -0.002_434_414, 0.004_749_339, -0.008_437_438, 0.014_046_9, -0.022_384_56, 0.034_844_33, -0.054_388, 0.089_192_25, -0.173_844_2, 0.899_130_5,
    0.296_354_7, -0.120_024_1, 0.068_904_37, -0.043_424_63, 0.027_970_97, -0.017_807_72, 0.010_959_94, -0.006_391_57, 0.003_448_386, -0.001_659_617, 0.000_663_372_2, -0.000_178_692_1,
];
const HALF: [f32; TAPS] = [
    -0.000_374_183_1, 0.001_208_829, -0.002_856_619, 0.005_741_52, -0.010_408_56, 0.017_574_37, -0.028_261_72, 0.044_159_72, -0.068_663_34, 0.110_479, -0.201_719_2, 0.633_120_2,
    0.633_120_2, -0.201_719_2, 0.110_479, -0.068_663_34, 0.044_159_72, -0.028_261_72, 0.017_574_37, -0.010_408_56, 0.005_741_52, -0.002_856_619, 0.001_208_829, -0.000_374_183_1,
];
/// How many samples later it knows a true peak, and the furthest one can be over the samples
/// around it (all of HALF at its worst, and a quarter more for the parabola).
const TP_LAG: usize = TAPS / 2;
const TP_MOST: f32 = 2.82;
/// With true peaks the gain takes at least this many samples to move: a step in it makes peaks
/// of its own, 0.2 dB over.
const TP_RAMP: usize = 4;

/// Samples kept from before the frame: the furthest a gain reaches back (twice the longest
/// lookahead: a window over a window) and a little for true peaks.
const PAST: usize = 2 * 240 + TAPS;

/// `soft` at 1 starts rounding this far under the ceiling, and is flat this far over it.
const KNEE_DB: f32 = 6.0;

/// Auto release: how long it stays down before it lets go (over half a period of the lowest
/// voice, so it doesn't follow the waveform), and the slow stage: how fast it learns that it's
/// steadily loud, how many times slower it lets go then, and where that ends.
const AUTO_HOLD: u32 = 576;
const AUTO_LEARN_MS: f32 = 200.0;
const AUTO_SLOWER: f32 = 6.0;
const AUTO_SLOWEST_MS: f32 = 600.0;

impl Limiter {
    /// The delay it adds, in samples.
    pub fn delay(&self) -> usize {
        let n = (self.lookahead_ms * 0.001 * SR).round() as usize;
        if self.true_peak { n.max(TP_LAG + TP_RAMP) } else { n }.min(240)
    }
}

/// The clip guard's running state.
pub struct LimitState {
    /// The output gain of last frame, and the ceiling of the last two. 0 = there was none.
    gain: f32,
    ceil: [f32; 2],
    /// The sound over the ceiling (1 = at it), falling back by the release, and auto release's
    /// slow stage.
    env: f32,
    slow: f32,
    hold: u32,
    /// Frames in a row with nothing to do.
    idle: u32,
    /// Whether `past` and `over` are kept: only for a delay.
    kept: bool,
    /// Last frame's delay, and whether that included true peaks.
    seen: (usize, bool),
    past: [f32; PAST],
    over: [f32; PAST],
}

impl Default for LimitState {
    fn default() -> Self {
        Self { gain: 0.0, ceil: [0.0; 2], env: 0.0, slow: 0.0, hold: 0, idle: 0, kept: true, seen: (0, false), past: [0.0; PAST], over: [0.0; PAST] }
    }
}

impl LimitState {
    /// Output gain, then the limiter: output never exceeds the ceiling. Without lookahead it
    /// turns down at once, with it over the time before the peak arrives.
    /// Returns the most it took off, dB.
    pub fn run(&mut self, l: &Limiter, gain_db: f32, x: &mut [f32]) -> f32 {
        let x: &mut [f32; FRAME] = x.try_into().expect("a whole frame");
        let (gain, ceil) = (db2lin(gain_db), db2lin(l.ceiling_db));
        // Without a delay nothing is kept, so the first frame that asks for one only keeps.
        let want = (l.delay(), l.true_peak);
        let now = if self.kept { want } else { (0, false) };
        self.kept = want.0 > 0;
        if self.gain == 0.0 {
            (self.gain, self.ceil, self.seen) = (gain, [ceil; 2], now);
        }
        fade(x, self.gain, gain);
        self.gain = gain;
        let [before, from] = self.ceil;
        self.ceil = [from, ceil];
        if !(self.env + self.slow).is_finite() {
            // A setting was broken last frame.
            (self.env, self.slow) = (0.0, 0.0);
        }
        let mut top = peak(x);
        if top.is_nan() || top >= 1e3 {
            x.iter_mut().for_each(|s| *s = if s.is_finite() { s.clamp(-1e3, 1e3) } else { 0.0 });
            top = peak(x);
        }
        // A frame that comes nowhere near the ceiling costs no more than this look at it.
        if now.1 {
            top = TP_MOST * top.max(peak(&self.past[PAST - TAPS..]));
        }
        let rest = self.env <= 1.0 && self.slow <= 1.0;
        let mut quiet = rest && top <= ceil.min(from) * db2lin(-KNEE_DB * l.soft);
        let late = self.kept || now.0 > 0 || self.seen.0 > 0;
        if quiet && !late {
            return 0.0;
        }
        let mut new = [0.0; FRAME];
        if !quiet {
            if now.1 {
                let mut near = [0.0; TAPS + FRAME];
                near[..TAPS].copy_from_slice(&self.past[PAST - TAPS..]);
                near[TAPS..].copy_from_slice(x);
                true_peaks(&near, &mut new);
            } else {
                new.iter_mut().zip(&*x).for_each(|(o, s)| *o = s.abs());
            }
            fade(&mut new, 1.0 / from, 1.0 / ceil);
            if l.soft > 0.0 {
                round_off(&mut new, KNEE_DB * l.soft);
            }
            quiet = rest && peak(&new) <= 1.0;
        }
        if !late {
            self.release(l, &mut new);
            return turn_down(x, &new.map(gain_for), [from, ceil]);
        }
        self.idle = if quiet { self.idle.saturating_add(1) } else { 0 };
        // With a delay, what it did up to two frames ago still counts.
        let still = self.idle > 2;
        if still && now == self.seen {
            let dry = *x;
            if now.0 > 0 {
                let (old, new) = x.split_at_mut(now.0);
                old.copy_from_slice(&self.past[PAST - now.0..]);
                new.copy_from_slice(&dry[..FRAME - now.0]);
            }
            self.past.copy_within(FRAME.., 0);
            self.past[PAST - FRAME..].copy_from_slice(&dry);
            return 0.0;
        }
        if still {
            self.over = [0.0; PAST];
        }
        self.release(l, &mut new);

        // This frame with what came before it.
        let mut all = [0.0; PAST + FRAME];
        all[..PAST].copy_from_slice(&self.past);
        all[PAST..].copy_from_slice(x);
        let mut over = [0.0; PAST + FRAME];
        over[..PAST].copy_from_slice(&self.over);
        over[PAST..].copy_from_slice(&new);
        let turned_down = |(n, true_peak): (usize, bool), y: &mut [f32; FRAME]| {
            y.copy_from_slice(&all[PAST - n..PAST - n + FRAME]);
            // A true peak is known TP_LAG later, which leaves less time to turn it down.
            let ahead = if true_peak { n - TP_LAG } else { n };
            let gains = gains(&over, ahead, n);
            // The ceiling moves as late as the sound does: its gain is for the one it came in under.
            let part = ahead as f32 / FRAME as f32;
            let (a, b) = y.split_at_mut(ahead);
            turn_down(a, &gains[..ahead], [from + (before - from) * part, from]).max(turn_down(b, &gains[ahead..], [from, ceil + (from - ceil) * part]))
        };
        let mut most = turned_down(now, x);
        if now != self.seen {
            // The delay changed: out of the old one, into the new.
            let mut old = [0.0; FRAME];
            most = most.max(turned_down(self.seen, &mut old));
            for (i, (y, o)) in x.iter_mut().zip(old).enumerate() {
                *y = o + (*y - o) * (i as i32 as f32 / FRAME as f32);
            }
            self.seen = now;
        }
        self.past.copy_from_slice(&all[FRAME..]);
        self.over.copy_from_slice(&over[FRAME..]);
        most
    }

    /// Lets each peak fall away slowly.
    fn release(&mut self, l: &Limiter, over: &mut [f32; FRAME]) {
        let rel = coef(l.release_ms);
        if !l.auto_release {
            // From where auto release left it.
            (self.env, self.slow) = (self.env.max(self.slow), 0.0);
            for o in over {
                let fall = self.env * rel;
                self.env = if fall > *o { fall } else { *o };
                *o = self.env;
            }
            return;
        }
        // Two stages: the quick one goes with every peak, but no lower than the slow one, which
        // only climbs while it's loud for long.
        let (learn, slow_rel) = (1.0 - coef(AUTO_LEARN_MS), coef((l.release_ms * AUTO_SLOWER).min(AUTO_SLOWEST_MS).max(l.release_ms)));
        for o in over {
            if *o > self.env * 0.98 {
                (self.env, self.hold) = (self.env.max(*o), AUTO_HOLD);
            } else if self.hold > 0 {
                self.hold -= 1;
            } else {
                self.env *= rel;
            }
            self.slow = if self.env > self.slow { self.slow + (self.env - self.slow) * learn } else { self.slow * slow_rel };
            *o = self.env.max(self.slow);
        }
    }
}

/// The true peak around each sample of a frame, TP_LAG samples late. `x` starts TAPS samples
/// before the frame.
fn true_peaks(x: &[f32; TAPS + FRAME], out: &mut [f32; FRAME]) {
    // The three points after each sample, from the one before the first on.
    const N: usize = FRAME + 8;
    let mut p = [[0.0f32; N]; 3];
    // Zeros after the end: eight at a time, the last few points aren't needed.
    let mut all = [0.0; TAPS + N];
    all[..TAPS + FRAME].copy_from_slice(x);
    for i in (0..N).step_by(8) {
        let mut sums = [[0.0f32; 8]; 3];
        for (k, w) in all[i..i + TAPS + 7].windows(8).enumerate() {
            for j in 0..8 {
                sums[0][j] += QUARTER[k] * w[j];
                sums[1][j] += HALF[k] * w[j];
                sums[2][j] += QUARTER[TAPS - 1 - k] * w[j];
            }
        }
        (0..3).for_each(|n| p[n][i..i + 8].copy_from_slice(&sums[n]));
    }
    // Between the points: the top of the parabola through a high one and its neighbours.
    let tip = |l: f32, c: f32, r: f32| {
        let up = (l - r) * (l - r) / (8.0 * (l - 2.0 * c + r).abs() + 1e-20);
        c.abs() + if c * (c - l) >= 0.0 && c * (c - r) >= 0.0 { up } else { 0.0 }
    };
    let mid = &x[TAPS / 2 - 1..];
    for (i, o) in out.iter_mut().enumerate() {
        let q = [p[2][i], mid[i + 1], p[0][i + 1], p[1][i + 1], p[2][i + 1], mid[i + 2]];
        let (a, b) = (tip(q[0], q[1], q[2]), tip(q[1], q[2], q[3]));
        let (c, d) = (tip(q[2], q[3], q[4]), tip(q[3], q[4], q[5]));
        let (a, c) = (if a > b { a } else { b }, if c > d { c } else { d });
        *o = if a > c { a } else { c };
    }
}

/// The soft corner: from `half` dB under the ceiling, each peak counts as higher than it is, so
/// that it lands on a curve that meets the ceiling `half` dB over it (a quadratic knee).
fn round_off(over: &mut [f32; FRAME], half: f32) {
    let (lo, hi) = (db2lin(-half), db2lin(half));
    for o in over {
        let up = 6.020_6 * log2(o.max(1e-6)) + half;
        let soft = exp2(up * up / (4.0 * half) / 6.020_6);
        *o = if *o > lo && *o < hi { soft } else { *o };
    }
}

/// Where the clip guard puts a steady peak, dB in to dB out: its curve.
pub fn limit_curve_db(l: &Limiter, in_db: f32) -> f32 {
    let (over, half) = (in_db - l.ceiling_db, KNEE_DB * l.soft);
    if over.abs() < half { in_db - (over + half).powi(2) / (4.0 * half) } else { in_db.min(l.ceiling_db) }
}

/// The gain that brings a peak to the ceiling.
#[inline(always)]
fn gain_for(over: f32) -> f32 {
    1.0 / if over > 1.0 { over } else { 1.0 }
}

/// Applies the gains. The clamp, to a ceiling that moves from one to the other, is for the last
/// rounding error. Returns the most it took off, dB.
fn turn_down(x: &mut [f32], gains: &[f32], ceil: [f32; 2]) -> f32 {
    let step = (ceil[1] - ceil[0]) / x.len() as f32;
    for (i, (s, g)) in x.iter_mut().zip(gains).enumerate() {
        let c = ceil[0] + step * i as i32 as f32;
        *s = (*s * g).min(c).max(-c);
    }
    // As whole numbers, like `peak`.
    -20.0 * f32::from_bits(gains.iter().fold(1f32.to_bits() as i32, |m, g| m.min(g.to_bits() as i32)) as u32).log10()
}

/// The gain for each sample of the frame, as it comes out `hold` samples late: low enough for
/// every peak in the window, and moved there smoothly over `ahead` samples. An average of gains
/// that are all low enough is too, so with one no longer than the window the peak meets exactly
/// its gain. (Two averages in a row: a smoother ramp than one.)
fn gains(over: &[f32; PAST + FRAME], ahead: usize, hold: usize) -> [f32; FRAME] {
    let mut all = *over;
    let w = &mut all[PAST - ahead - hold..];
    // Each the highest of itself and the `hold` after it, by windows twice as long each time.
    let mut widen = |by: usize| {
        for i in 0..w.len() - by {
            w[i] = if w[i] > w[i + by] { w[i] } else { w[i + by] };
        }
    };
    let mut len = 1;
    while 2 * len <= hold + 1 {
        widen(len);
        len *= 2;
    }
    if len < hold + 1 {
        widen(hold + 1 - len);
    }
    let w = &mut w[..ahead + FRAME];
    w.iter_mut().for_each(|o| *o = gain_for(*o));
    let half = ahead / 2;
    average(w, half);
    average(&mut w[..ahead - half + FRAME], ahead - half);
    w[..FRAME].try_into().expect("a frame")
}

/// Each the average of itself and the `n` after it. The last `n` come out as rubbish.
fn average(w: &mut [f32], n: usize) {
    if n == 0 {
        return;
    }
    let mut sum = w[..n].iter().map(|&v| v as f64).sum::<f64>();
    let (share, mut gone) = (1.0 / (n + 1) as f64, 0.0);
    for i in 0..w.len() - n {
        sum += w[i + n] as f64 - gone;
        gone = std::mem::replace(&mut w[i], (sum * share) as f32) as f64;
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::math::lin2db;
    use super::*;
    use std::f64::consts::TAU;

    /// Marsaglia's xorshift, 0..1.
    pub struct Rng(pub u32);

    impl Rng {
        pub fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as f32 / u32::MAX as f32
        }
    }

    pub fn sine(hz: f64, n: usize, amp: f32) -> Vec<f32> {
        (0..n).map(|i| ((TAU * hz * i as f64 / 48_000.0).sin() * amp as f64) as f32).collect()
    }

    /// The loudest sample over 10 kHz (48 dB per octave), dB: where a click shows.
    pub fn highs_db(x: &[f32]) -> f32 {
        let mut cut = [0.51, 0.6, 0.9, 2.56].map(|q| Biquad::new(super::super::eq::BandKind::LowCut, 10_000.0, q, 0.0));
        let y: Vec<f32> = x.iter().map(|s| cut.iter_mut().fold(*s, |s, b| b.run(s))).collect();
        lin2db(peak(&y[480..]))
    }

    /// 0.13.0's auto level (its gain) and clip guard (its envelope), one frame.
    pub fn old_agc(gain_db: &mut f32, p: &Params, voice: bool, level_db: f32, x: &mut [f32]) {
        let before = *gain_db;
        if voice {
            let err = p.agc_target_db - (level_db + *gain_db);
            *gain_db = (*gain_db + (err * 0.01).clamp(-0.05, 0.05)).clamp(-12.0, p.agc_max_gain_db);
        }
        for (i, s) in x.iter_mut().enumerate() {
            *s *= db2lin(before + (*gain_db - before) * i as f32 / FRAME as f32);
        }
    }

    pub fn old_limit(env: &mut f32, l: &Limiter, gain_db: f32, x: &mut [f32]) -> f32 {
        let (out_g, ceil, rel) = (db2lin(gain_db), db2lin(l.ceiling_db), coef(l.release_ms));
        let mut worst = 1.0f32;
        for s in x.iter_mut() {
            *s *= out_g;
            *env = s.abs().max(*env * rel);
            if *env > ceil {
                worst = worst.max(*env / ceil);
                *s *= ceil / *env;
            }
        }
        20.0 * worst.log10()
    }

    /// Runs a sound through the clip guard. Its output, and the most it took off.
    fn limited(l: &Limiter, x: &[f32]) -> (Vec<f32>, f32) {
        let mut s = LimitState::default();
        let mut y = x[..x.len() / FRAME * FRAME].to_vec();
        let most = y.chunks_mut(FRAME).map(|f| s.run(l, 0.0, f)).fold(0.0, f32::max);
        (y, most)
    }

    #[test]
    fn an_old_save_sounds_as_it_did() {
        let mut rng = Rng(3);
        let p = Params { agc_max_gain_db: 9.0, output_gain_db: 5.0, ..Default::default() };
        let (mut agc, mut lim) = (Leveler::default(), LimitState::default());
        let (mut old_gain, mut old_env, mut amp) = (0.0, 0.0, 1.0);
        for i in 0..5000 {
            if i % 40 == 0 {
                amp = db2lin(-50.0 + 60.0 * rng.next());
            }
            let x: [f32; FRAME] = std::array::from_fn(|_| amp * (rng.next() * 2.0 - 1.0));
            let level = 10.0 * mean_sq(&x).log10();
            let voice = rng.next() > 0.2;
            let (mut a, mut b) = (x, x);
            agc.run(&p, voice.then_some(level), &mut a);
            old_agc(&mut old_gain, &p, voice, level, &mut b);
            assert!((agc.gain_db - old_gain).abs() < 1e-3, "frame {i}");
            let (la, lb) = (lim.run(&p.limiter, p.output_gain_db, &mut a), old_limit(&mut old_env, &p.limiter, p.output_gain_db, &mut b));
            assert!((la - lb).abs() < 1e-3, "frame {i}: {la} {lb}");
            let off = a.iter().zip(&b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(off < 2e-5, "frame {i}: {off} off");
        }
    }

    #[test]
    fn it_does_nothing_to_what_fits() {
        // Not a bit, with every feature on: a whisper under the ceiling.
        let x = sine(3000.3, 48_000, 0.95);
        assert_eq!(limited(&Limiter::default(), &x).0, x);
        let l = Limiter { lookahead_ms: 5.0, true_peak: true, auto_release: true, ..Default::default() };
        let (y, most) = limited(&l, &x);
        assert_eq!((&y[240..], most), (&x[..x.len() - 240], 0.0));
    }

    /// Any sound and any settings, moved all the time: never a sample over the ceiling (over the
    /// one it came in under, when that moves: at most two frames back).
    #[test]
    fn never_over_the_ceiling() {
        let (mut rng, mut s, mut l, mut was, mut gain, mut hz) = (Rng(7), LimitState::default(), Limiter::default(), [1.0; 2], 0.0, 0.1);
        for i in 0..12_000 {
            if i % 5 == 0 {
                let mut r = |lo: f32, hi: f32| [lo, hi, lo + (hi - lo) * rng.next()][(rng.next() * 3.0) as usize];
                l = Limiter { ceiling_db: r(-24.0, 0.0), release_ms: r(1.0, 1000.0), lookahead_ms: r(0.0, 5.0), true_peak: r(0.0, 1.0) > 0.5, auto_release: r(0.0, 1.0) > 0.5, soft: r(0.0, 1.0) };
                (gain, hz) = (r(-24.0, 24.0), r(0.001, 3.0));
            }
            let amp = [1e-20, 0.1, 1.0, 1.0][(rng.next() * 4.0) as usize];
            let mut x: [f32; FRAME] = match i % 4 {
                0 => std::array::from_fn(|j| amp * (j as f32 * hz).sin()),
                1 => std::array::from_fn(|_| if rng.next() > 0.99 { amp } else { 0.0 }),
                _ => std::array::from_fn(|_| amp * (rng.next() * 2.0 - 1.0)),
            };
            if i % 100 == 50 {
                x[77] = [f32::NAN, f32::INFINITY, -1e30, 1e-40][i / 100 % 4];
            }
            let took = s.run(&l, gain, &mut x);
            let ceil = db2lin(l.ceiling_db);
            assert!(peak(&x) <= ceil.max(was[0]).max(was[1]) * 1.000_001, "frame {i}: {} over {ceil}, {l:?}", peak(&x));
            assert!(took.is_finite() && took >= 0.0);
            was = [was[1], ceil];
        }
        // Broken settings get their frame, and then it's as before.
        for bad in [f32::NAN, f32::INFINITY, -f32::INFINITY] {
            for auto_release in [false, true] {
                s.run(&Limiter { ceiling_db: bad, release_ms: bad, lookahead_ms: bad, true_peak: true, auto_release, soft: bad }, bad, &mut [0.5; FRAME]);
                let mut y = [0.0; FRAME];
                for _ in 0..400 {
                    y = [0.5; FRAME];
                    s.run(&Limiter::default(), 0.0, &mut y);
                }
                assert_eq!(y, [0.5; FRAME], "{bad}");
            }
        }
    }

    /// The true peak by an interpolator of its own: 16 times, 128 taps.
    fn true_peak_db(x: &[f32]) -> f32 {
        let phases: Vec<Vec<f64>> = (0..16).map(|p| {
            let h: Vec<f64> = (0..128).map(|k| {
                let t = k as f64 - 63.0 - p as f64 / 16.0;
                let sinc = if t == 0.0 { 1.0 } else { (TAU / 2.0 * t).sin() / (TAU / 2.0 * t) };
                sinc * (0.42 + 0.5 * (TAU * t / 128.0).cos() + 0.08 * (2.0 * TAU * t / 128.0).cos())
            }).collect();
            let sum: f64 = h.iter().sum();
            h.iter().map(|v| v / sum).collect()
        }).collect();
        let top = x.windows(128).flat_map(|w| phases.iter().map(move |h| h.iter().zip(w).map(|(h, w)| h * *w as f64).sum::<f64>().abs())).fold(0.0, f64::max);
        20.0 * top.log10() as f32
    }

    #[test]
    fn true_peaks_stay_under_the_ceiling() {
        let mut rng = Rng(11);
        let mut sounds: Vec<Vec<f32>> = [1000.0, 5000.3, 9000.3, 11_999.0, 15_000.7, 19_000.7].map(|hz| sine(hz, 9600, 1.9)).into();
        // Noise up to 20 kHz: 200 tones.
        let mut noise = vec![0.0f32; 9600];
        for _ in 0..200 {
            let (hz, at) = (20.0 + 19_980.0 * rng.next() as f64, rng.next() as f64 * TAU);
            noise.iter_mut().enumerate().for_each(|(i, s)| *s += ((TAU * hz * i as f64 / 48_000.0 + at).sin() * 0.25) as f32);
        }
        sounds.push(noise);
        // Never a sample over the ceiling, only what's between them.
        sounds.push((0..9600).map(|i| if i % 4 < 2 { 0.9 } else { -0.9 }).collect());
        for (i, x) in sounds.iter().enumerate() {
            for lookahead_ms in [0.0, 1.0, 5.0] {
                let l = Limiter { lookahead_ms, ..Default::default() };
                let plain = true_peak_db(&limited(&l, x).0[2400..]) - l.ceiling_db;
                let over = true_peak_db(&limited(&Limiter { true_peak: true, ..l }, x).0[2400..]) - l.ceiling_db;
                println!("sound {i}, {lookahead_ms} ms: {over:+.2} dB over the ceiling, {plain:+.2} without");
                assert!(over < 0.1, "sound {i}, {lookahead_ms} ms: {over} dB over");
            }
        }
    }

    /// Everything but the tone itself, dB under it. The last second, a whole number of waves.
    fn distortion_db(x: &[f32], hz: f64) -> f32 {
        let y = &x[x.len() - 48_000..];
        let part = |f: fn(f64) -> f64| y.iter().enumerate().map(|(i, s)| *s as f64 * f(TAU * hz * i as f64 / 48_000.0)).sum::<f64>() / 24_000.0;
        let (a, b) = (part(f64::sin), part(f64::cos));
        let left: f64 = y.iter().enumerate().map(|(i, s)| (*s as f64 - a * (TAU * hz * i as f64 / 48_000.0).sin() - b * (TAU * hz * i as f64 / 48_000.0).cos()).powi(2)).sum();
        (10.0 * (left / 24_000.0 / (a * a + b * b)).log10()) as f32
    }

    /// A louder or quieter ceiling, and auto release switched off after a loud stretch: only a
    /// gain that moves. With a lookahead the ceiling mustn't cut off what's still on its way.
    #[test]
    fn no_click_when_the_ceiling_or_release_moves() {
        for lookahead_ms in [0.0, 1.0, 2.0, 5.0] {
            for (true_peak, auto_release) in [(false, false), (true, false), (false, true)] {
                let old = Limiter { lookahead_ms, true_peak, auto_release, ..Default::default() };
                for (was, new, amp) in [
                    (old, Limiter { ceiling_db: -12.0, ..old }, [1.0, 1.0]),
                    (Limiter { ceiling_db: -12.0, ..old }, old, [1.0, 1.0]),
                    (Limiter { auto_release: true, release_ms: 200.0, ..old }, Limiter { auto_release: false, release_ms: 200.0, ..old }, [2.5, 0.25]),
                ] {
                    let mut s = LimitState::default();
                    let mut y = sine(440.0, FRAME * 100, 1.0);
                    for (i, f) in y.chunks_mut(FRAME).enumerate() {
                        s.run(if i < 70 { &was } else { &new }, lin2db(amp[(i > 40) as usize]), f);
                    }
                    let (at, most) = (highs_db(&y[FRAME * 68..FRAME * 80]), if lookahead_ms > 0.0 || was.release_ms > 100.0 { -95.0 } else { -45.0 });
                    assert!(at < most, "{was:?} to {new:?}: {at} dB over 10 kHz");
                }
            }
        }
    }

    #[test]
    fn low_notes_stay_clean() {
        let thd = |l: Limiter, hz: f64| distortion_db(&limited(&l, &sine(hz, 144_000, 1.94)).0, hz);
        let auto = Limiter { auto_release: true, ..Default::default() };
        for hz in [50.0, 100.0, 200.0, 1000.0] {
            let (plain, look) = (thd(Limiter::default(), hz), thd(Limiter { lookahead_ms: 5.0, ..Default::default() }, hz));
            let (auto, both) = (thd(auto, hz), thd(Limiter { lookahead_ms: 1.0, ..auto }, hz));
            println!("{hz} Hz 6 dB over: {plain:.1} dB, 5 ms ahead {look:.1}, auto release {auto:.1}, with 1 ms ahead {both:.1}");
            assert!(look < plain - 10.0 && auto < -90.0 && both < -90.0);
        }
    }

    #[test]
    fn auto_release_follows_the_sound() {
        // Time until it has let go by half (dB), after a 5 ms and a 500 ms burst 12 dB over.
        let back = |auto_release, ms: usize| {
            let l = Limiter { auto_release, ..Default::default() };
            let n = 48 * ms;
            let x: Vec<f32> = (0..n + 48_000).map(|i| if i / 12 % 2 == 0 { 1.0 } else { -1.0 } * if i < n { 3.88 } else { 0.1 }).collect();
            let y = limited(&l, &x).0;
            (0..40_000).find(|i| lin2db((y[n + i] / x[n + i]).abs()) > -6.0).unwrap() as f32 / 48.0
        };
        let (fixed, click, loud) = (back(false, 5), back(true, 5), back(true, 500));
        println!("half way back after {fixed} ms, auto {click} ms after a click and {loud} ms after a loud half second");
        assert!((back(false, 500) - fixed).abs() < 1.0 && click < 60.0 && loud > 150.0);
    }

    #[test]
    fn the_curve_is_where_it_puts_a_peak() {
        for soft in [0.0, 0.3, 1.0] {
            let l = Limiter { ceiling_db: -6.0, soft, ..Default::default() };
            for db in (-30..12).step_by(2).map(|d| d as f32) {
                let (y, took) = limited(&l, &sine(1000.0, 9600, db2lin(db)));
                let (got, want) = (lin2db(peak(&y[4800..])), limit_curve_db(&l, db));
                assert!((got - want).abs() < 0.1 && (took - (db - want)).abs() < 0.1, "soft {soft}: {db} dB to {got}, drawn {want}, meter {took}");
            }
        }
    }

    #[test]
    fn loudness_reads_as_the_standard_says() {
        // BS.1770: a full-scale 997 Hz sine in one channel is -3.01 LUFS.
        let read = |hz| {
            let mut a = Leveler::default();
            sine(hz, 48_000 * 3, 0.1).chunks(FRAME).filter_map(|f| a.loudness(true, f.try_into().unwrap())).last().unwrap().0
        };
        assert!((read(997.0) + 23.01).abs() < 0.05, "{}", read(997.0));
        assert!(read(10_000.0) - read(997.0) > 3.0 && read(40.0) - read(997.0) < -4.0);
        // One broken sample doesn't keep it down for minutes.
        let mut a = Leveler::default();
        let mut x = sine(997.0, 48_000 * 15, 0.1);
        x[48_100] = 1e15;
        let last = x.chunks(FRAME).filter_map(|f| a.loudness(true, f.try_into().unwrap())).last().unwrap().0;
        assert!((last + 23.01).abs() < 1.0, "{last}");
        // Nor do NaN and infinity, and after silence its filters are at a true 0.
        a.loudness(true, &[f32::NAN; FRAME]);
        a.loudness(true, &[f32::INFINITY; FRAME]);
        (0..1000).for_each(|_| _ = a.loudness(false, &[0.0; FRAME]));
        assert_eq!(a.k.map(|b| b.z), [[0.0; 2]; 2]);
        // Its 3 s are 3 s: nothing of a loud voice is left in it after that.
        let mut a = Leveler::default();
        let mut x = sine(997.0, 48_000 * 10, 0.5);
        x[48_000 * 7..].iter_mut().for_each(|s| *s *= 0.02);
        let last = x.chunks(FRAME).filter_map(|f| a.loudness(true, f.try_into().unwrap())).last().unwrap().0;
        assert!((last + 43.01).abs() < 0.2, "{last}");
    }

    #[test]
    fn auto_level_minds_its_limits() {
        // Seconds of a steady level, in frames the gate calls voice or not.
        let run = |a: &mut Leveler, p: &Params, db: f32, secs: usize, voice: bool| {
            for f in sine(1000.0, 48_000 * secs, db2lin(db + 3.0103)).chunks_mut(FRAME) {
                a.run(p, voice.then_some(db), f);
            }
            a.gain_db
        };
        let p = Params { agc_target_db: -20.0, agc_speed_db_s: 2.0, agc_max_gain_db: 10.0, agc_max_cut_db: 4.0, ..Default::default() };
        let mut a = Leveler::default();
        assert!((run(&mut a, &p, -40.0, 2, true) - 4.0).abs() < 0.05, "2 dB a second");
        assert_eq!(run(&mut a, &p, -70.0, 5, false), a.gain_db, "the room never moves it");
        assert!((run(&mut a, &p, -40.0, 9, true) - 10.0).abs() < 0.01, "no further up");
        assert!((run(&mut a, &p, -3.0, 20, true) + 4.0).abs() < 0.01, "no further down");
        let p = Params { agc_tolerance_db: 3.0, ..p };
        let mut a = Leveler::default();
        assert_eq!(run(&mut a, &p, -22.5, 5, true), 0.0, "near enough");
        assert!((run(&mut a, &p, -26.0, 60, true) - 3.0).abs() < 0.1, "to the edge of near enough");
        let mut a = Leveler::default();
        let p = Params { agc_loudness: true, agc_tolerance_db: 0.0, agc_max_gain_db: 20.0, ..p };
        // At 1 kHz loudness and RMS agree.
        assert!((run(&mut a, &p, -30.0, 60, true) - 10.0).abs() < 0.15, "{}", a.gain_db);
    }

    #[test]
    fn loudness_is_quick_between_phrases_and_steady_in_them() {
        let p = Params { agc: true, agc_loudness: true, agc_target_db: -20.0, agc_speed_db_s: 60.0, agc_max_gain_db: 20.0, agc_max_cut_db: 20.0, ..Default::default() };
        let mut a = Leveler::default();
        let mut run = |db: f32, frames: usize| {
            for f in sine(1000.0, FRAME * frames, db2lin(db + 3.0103)).chunks_mut(FRAME) {
                a.run(&p, Some(db), f);
            }
            a.gain_db
        };
        run(-20.0, 500);
        for db in [-32.0, -12.0, -26.0] {
            let got = run(db, 60);
            assert!((got - (-20.0 - db)).abs() < 1.0, "a phrase at {db} dB, 0.6 s in: {got}");
            run(db, 140);
        }
        run(-40.0, 200);
        let got = run(-12.0, 10);
        assert!(got < 1.0, "a loud word after quiet ones, 0.1 s in: {got}");
        // Words 3 dB up and down around a level: it hardly stirs.
        run(-20.0, 500);
        let gains: Vec<f32> = (0..40).map(|i| run(if i % 2 == 0 { -18.5 } else { -21.5 }, 20)).collect();
        let (lo, hi) = gains.iter().fold((99.0f32, -99.0f32), |(lo, hi), g| (lo.min(*g), hi.max(*g)));
        assert!(hi - lo < 1.0, "{lo} to {hi}");
    }

    /// What they cost per frame, and what 0.13.0's did:
    /// `cargo test --release bench_level -- --ignored --nocapture` (MC_PACED=1: 10 ms apart).
    #[test]
    #[ignore]
    fn bench_level() {
        let (p, mut gain, mut env) = (Params::default(), 0.0, 0.0);
        bench("auto level, 0.13.0", &mut |x| old_agc(&mut gain, &p, true, -20.0, x));
        for (name, p) in [("auto level", p.clone()), ("  loudness", Params { agc_loudness: true, ..p.clone() }), ("  off", Params { agc: false, ..p.clone() })] {
            let mut a = Leveler::default();
            bench(name, &mut |x| a.run(&p, Some(-20.0), x));
        }
        bench("clip guard, 0.13.0", &mut |x| _ = old_limit(&mut env, &p.limiter, 0.0, x));
        let (d, on) = (Limiter::default(), Limiter { lookahead_ms: 5.0, true_peak: true, auto_release: true, soft: 0.5, ..Default::default() });
        for (name, l, gain) in [
            ("clip guard, nothing near", d, 0.0),
            ("clip guard, 12 dB over", d, 24.0),
            ("  lookahead 1 ms", Limiter { lookahead_ms: 1.0, ..d }, 24.0),
            ("  lookahead 5 ms", Limiter { lookahead_ms: 5.0, ..d }, 24.0),
            ("  auto release", Limiter { auto_release: true, ..d }, 24.0),
            ("  soft", Limiter { soft: 1.0, ..d }, 24.0),
            ("  true peak", Limiter { true_peak: true, ..d }, 24.0),
            ("  true peak, close to it", Limiter { true_peak: true, ..d }, 6.0),
            ("  all of it", on, 24.0),
            ("  all of it, nothing near", on, -10.0),
        ] {
            let mut s = LimitState::default();
            bench(name, &mut |x| _ = s.run(&l, gain, x));
        }
        // 2 s of sound, then a minute of silence: no slower.
        let (l, mut s, mut a) = (on, LimitState::default(), Leveler::default());
        let p = Params { agc_loudness: true, ..p };
        let mut run = |amp: f32, n: usize| {
            let x = sine(200.0, FRAME, amp);
            let t = std::time::Instant::now();
            for _ in 0..n {
                let mut y = [0.0; FRAME];
                y.copy_from_slice(&x);
                a.run(&p, Some(-20.0), &mut y);
                s.run(&l, 12.0, &mut y);
            }
            t.elapsed().as_secs_f32() * 1e6 / n as f32
        };
        println!("both, all on: {:.2} us a frame with sound, {:.2} in the minute of silence after", run(0.5, 200), run(0.0, 6000));
    }

    /// Times a stage on noise 12 dB under full scale: us per frame, median and 10th percentile.
    pub fn bench(name: &str, f: &mut dyn FnMut(&mut [f32])) {
        let paced = std::env::var_os("MC_PACED").is_some();
        let per = if paced { 1 } else { 16 };
        let mut rng = Rng(1);
        let clip: Vec<f32> = (0..FRAME * per).map(|_| (rng.next() * 2.0 - 1.0) * 0.25).collect();
        let mut t: Vec<f32> = (0..if paced { 200 } else { 2000 }).map(|_| {
            let mut x = clip.clone();
            if paced {
                std::thread::sleep(std::time::Duration::from_millis(9));
            }
            let t0 = std::time::Instant::now();
            x.as_chunks_mut::<FRAME>().0.iter_mut().for_each(|x| f(x));
            t0.elapsed().as_secs_f32() * 1e6 / per as f32
        }).collect();
        t.sort_by(f32::total_cmp);
        println!("{name:<34} {:>7.2} us median {:>7.2} us p10", t[t.len() / 2], t[t.len() / 10]);
    }
}
