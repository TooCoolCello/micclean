//! Warmth and Air: the effects that add harmonics.

use super::eq::BandKind;
use super::filter::{Biquad, Moving, STEP};
use super::math::{Follower, db2lin, exp2, fade_over, lin2db, log2, scrub, settle, turned};
use super::level::peak;
use super::params::{Air, Drive, Warmth};
use super::{FRAME, FxMeter, Part, SR};

/// tanh to within 2e-7, branch-free (see `exp2`).
#[inline(always)]
fn tanh(x: f32) -> f32 {
    1.0 - 2.0 / (1.0 + exp2(x * (2.0 * std::f32::consts::LOG2_E)))
}

/// The sum of `a` times `b`, eight side by side.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0.0f32; 8];
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for i in 0..8 {
            sums[i] += a[i] * b[i];
        }
    }
    sums.iter().sum()
}

/// Air's high shelf at full Amount.
pub const AIR_MAX_DB: f32 = 8.0;

/// Air: a high shelf (9 kHz) for an open top end, plus a gentle exciter that makes harmonics
/// from the 2.5..6 kHz range and adds only what lands above 6 kHz, so a dull mic gets a top end
/// too. Both back off while S sounds dominate (the 5 kHz+ share of the sound is high), so it
/// never makes them harsher.
#[derive(Clone)]
pub struct AirState {
    /// The settings the filters are set for.
    p: Option<Air>,
    /// The S detector (5 kHz+), and the levels of what it hears and of the whole sound.
    det: Biquad,
    levels: [f32; 2],
    /// How far the lift is open: 0 on an S, 1 on a vowel.
    open: f32,
    shelf: Moving,
    /// The exciter's source band and the high-pass its harmonics go through.
    source: [Biquad; 2],
    top: Biquad,
}

impl Default for AirState {
    fn default() -> Self {
        Self {
            p: None,
            det: Biquad::new(BandKind::LowCut, 5000.0, 0.707, 0.0),
            levels: [0.0; 2],
            open: 0.0,
            shelf: Moving::new(BandKind::HighShelf, 9000.0, 0.707),
            source: [Biquad::default(); 2],
            top: Biquad::default(),
        }
    }
}

/// What Air does to frequency `hz` (dB) while its shelf is up `lift_db` (its meter's `change_db`).
pub fn air_response_db(p: &Air, lift_db: f32, hz: f32) -> f32 {
    Biquad::new(BandKind::HighShelf, p.freq_hz, 0.707, lift_db).gain_db(hz)
}

impl AirState {
    pub fn run(&mut self, p: &Air, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        scrub(x);
        if self.p == Some(*p) {
            *m = self.frame(listen, x);
        } else if self.p.is_none() {
            self.set(p);
            *m = self.frame(listen, x);
        } else {
            let mut old = self.clone();
            self.set(p);
            fade_over(x, |x| _ = old.frame(listen, x), |x| *m = self.frame(listen, x));
        }
        scrub(x);
    }

    fn set(&mut self, p: &Air) {
        self.p = Some(*p);
        self.shelf.reshape(BandKind::HighShelf, p.freq_hz, 0.707);
        // The exciter follows the shelf (2.5..6 kHz and 6 kHz up at 9 kHz). Its source stays
        // under 6 kHz, whose 3rd harmonic still fits under the 24 kHz limit.
        self.source[0].set(BandKind::LowCut, (p.freq_hz / 3.6).min(2500.0), 0.707, 0.0);
        self.source[1].set(BandKind::HighCut, (p.freq_hz / 1.5).min(6000.0), 0.707, 0.0);
        self.top.set(BandKind::LowCut, p.freq_hz / 1.5, 0.707, 0.0);
    }

    fn frame(&mut self, listen: Option<Part>, x: &mut [f32]) -> FxMeter {
        const N: usize = FRAME / 8;
        let p = self.p.unwrap_or_default();
        let (mut s, mut dry) = ([0.0; FRAME], [0.0; FRAME]);
        s.copy_from_slice(x);
        self.det.run_slice(&mut s);
        if listen == Some(Part::Removed) {
            dry.copy_from_slice(x);
        }

        // How far to open, every 8 samples. S sounds put over a quarter of the level above 5 kHz
        // (-12 dB); vowels well under a tenth. Full lift under -20 dB, none over -8.
        let level = Follower::new(1.0, 80.0);
        let mut share = [0.0; N];
        for ((o, s), x) in share.iter_mut().zip(s.as_chunks::<8>().0).zip(x.as_chunks::<8>().0) {
            self.levels = [level.run(self.levels[0], s), level.run(self.levels[1], x)];
            *o = self.levels[0].max(1e-9) / self.levels[1].max(1e-9);
        }
        self.levels = self.levels.map(settle);
        let mut open = share;
        open.iter_mut().for_each(|o| *o = 1.0 - p.duck * (1.0 - ((-8.0 - 6.020_6 * log2(*o)) / 12.0).clamp(0.0, 1.0)));

        let lifts: [f32; FRAME / STEP] = std::array::from_fn(|k| AIR_MAX_DB * p.amount * open[(k + 1) * (STEP / 8) - 1]);
        let amount = 2.0 * p.amount * p.shimmer;
        let mut h = [0.0; FRAME];
        if amount > 0.0 {
            h.copy_from_slice(x);
            self.source.iter_mut().for_each(|f| f.run_slice(&mut h));
            // Driven 24 dB (a voice's presence band sits around -35 dBFS here), the curve scaled
            // back to slope 1: what's left is the harmonics.
            h.iter_mut().for_each(|s| *s = tanh(*s * 16.0) / 16.0 - *s);
            self.top.run_slice(&mut h);
            for (h, to) in h.as_chunks_mut::<8>().0.iter_mut().zip(&open) {
                for (i, h) in h.iter_mut().enumerate() {
                    *h *= amount * (self.open + (to - self.open) * (i + 1) as f32 / 8.0);
                }
                self.open = *to;
            }
        }
        self.shelf.run(x, &lifts);
        if amount > 0.0 {
            x.iter_mut().zip(&h).for_each(|(x, h)| *x -= h);
        }

        match listen {
            Some(Part::Detector) => x.copy_from_slice(&s),
            Some(Part::Removed) => x.iter_mut().zip(&dry).for_each(|(x, dry)| *x = dry - *x),
            _ => {}
        }
        let lift = lifts.iter().fold(0.0f32, |m, l| m.max(*l));
        FxMeter { change_db: lift, level_db: lin2db(share[N - 1]), ..FxMeter::default() }
    }
}

/// How hard Warmth drives at full Amount.
const WARMTH_DRIVE_DB: f32 = 18.0;

/// The peak level `follow` drives everything as if it had (a voice at about -25 dBFS), and the
/// quietest one it still turns up to that.
const FOLLOW_TO: f32 = 0.2;
const FOLLOW_MIN: f32 = 0.01;

/// Half of a 43-tap half-band low-pass (Parks-McClellan, flat to 19 kHz, 78 dB down from 29 kHz
/// at 96 kHz): every other tap, times two. The ones between are 0 but for the middle one, 0.5.
const HALF_BAND: [f32; 11] = [
    5.742_223_7e-4, -1.681_172_2e-3, 3.942_482e-3, -7.950_828e-3, 1.452_661_5e-2, -2.480_790_7e-2, 4.058_701_7e-2, -6.532_715e-2, 1.077_495_1e-1, -1.999_169e-1,
    6.324_285e-1,
];
/// What going up to twice the rate and back takes, in samples: what `smooth` delays the sound by.
const SMOOTH_DELAY: usize = 21;
pub const SMOOTH_DELAY_MS: f32 = SMOOTH_DELAY as f32 * 1000.0 / SR;

/// `x` through the half-band's taps, with the samples before it.
fn half_band(past: &mut [f32; 21], x: &mut [f32; FRAME]) {
    let mut b = [0.0; FRAME + 21];
    b[..21].copy_from_slice(past);
    b[21..].copy_from_slice(x);
    past.copy_from_slice(&b[FRAME..]);
    for (n, out) in x.as_chunks_mut::<16>().0.iter_mut().enumerate() {
        let b = &b[n * 16..][..16 + 21];
        let mut sum = [0.0; 16];
        for (j, k) in HALF_BAND.iter().enumerate() {
            let (a, c) = (&b[j..][..16], &b[21 - j..][..16]);
            for i in 0..16 {
                sum[i] += k * (a[i] + c[i]);
            }
        }
        *out = sum;
    }
}

/// `x` later by as many samples as `past` holds.
fn late(past: &mut [f32], x: &mut [f32]) {
    let n = past.len();
    x.rotate_right(n);
    x[..n].swap_with_slice(past);
}

/// A drive curve: how far up it's driven to compare with Tube (dB), how lopsided `even` makes it,
/// what the sound goes through before it (and back, after it): kind, Hz, dB.
fn curve_shape(d: Drive) -> (f32, f32, Option<(BandKind, f32, f32)>) {
    match d {
        Drive::Tube => (0.0, 1.0, None),
        Drive::Tape => (0.0, 0.2, Some((BandKind::HighShelf, 2500.0, 9.0))),
        Drive::Iron => (-6.0, 0.3, Some((BandKind::LowShelf, 250.0, 12.0))),
        Drive::Soft => (0.0, 0.5, None),
        Drive::Hard => (3.0, 0.3, None),
    }
}

/// The curves, slope 1 at 0.
#[inline(always)]
fn tape(u: f32) -> f32 {
    // A cubic that ends flat at 1.
    let u = u.clamp(-1.5, 1.5);
    u - u * u * u * (4.0 / 27.0)
}

#[inline(always)]
fn soft(u: f32) -> f32 {
    // asinh: it bends less and less and never gets flat.
    (log2(u.abs() + (u * u + 1.0).sqrt()) * std::f32::consts::LN_2).copysign(u)
}

#[inline(always)]
fn hard(u: f32) -> f32 {
    // Straight to nearly 1, then flat.
    let u = u.clamp(-64.0, 64.0);
    let u8 = (u * u) * (u * u) * ((u * u) * (u * u));
    u / (1.0 + u8).sqrt().sqrt().sqrt()
}

/// Leaves just the harmonics the curve makes of `x` driven `drive` times (scaled back to slope 1,
/// minus the sound itself). `bias` makes it lopsided.
fn harmonics(d: Drive, bias: f32, drive: &[f32; FRAME], x: &mut [f32; FRAME]) {
    #[inline(always)]
    fn go(bias: f32, drive: &[f32; FRAME], x: &mut [f32; FRAME], f: impl Fn(f32) -> f32, slope: f32) {
        let rest = f(bias);
        for (x, d) in x.iter_mut().zip(drive) {
            *x = (f(*x * d + bias) - rest) / (d * slope) - *x;
        }
    }
    match d {
        Drive::Tube | Drive::Iron => go(bias, drive, x, tanh, 1.0 - tanh(bias) * tanh(bias)),
        Drive::Tape => go(bias, drive, x, tape, 1.0 - bias * bias * (4.0 / 9.0)),
        Drive::Soft => go(bias, drive, x, soft, 1.0 / (1.0 + bias * bias).sqrt()),
        Drive::Hard => go(bias, drive, x, hard, (1.0 + bias.powi(8)).powf(-9.0 / 8.0)),
    }
}

/// How hard Warmth drives, how lopsided, and how much of the harmonics it adds. Even undriven
/// the curve makes some (2.6% on a voice-level tone): it fades in over the first quarter of
/// Amount, so 0 is clean.
fn warmth_drive(p: &Warmth) -> (f32, f32, f32) {
    let (trim_db, lean, _) = curve_shape(p.drive);
    (db2lin(WARMTH_DRIVE_DB * p.amount + trim_db), p.even * lean, (4.0 * p.amount).min(1.0) * db2lin(p.level_db))
}

/// What Warmth turns a sample `x` of the driven band into, by itself: its transfer curve. (Its
/// filters and level matching come on top. Tape's highs and Iron's lows are driven harder.)
pub fn warmth_curve(p: &Warmth, x: f32) -> f32 {
    let (drive, bias, level) = warmth_drive(p);
    let mut h = [x; FRAME];
    harmonics(p.drive, bias, &[drive; FRAME], &mut h);
    x + h[0] * level
}

/// The 2nd to 7th harmonic Warmth adds to a steady 200 Hz note at -14 dBFS, in dB against the
/// note. The effect itself, run on that note until it settles, so every setting is in it.
pub fn warmth_harmonics(p: &Warmth) -> [f32; 6] {
    // Two rounds of the note are a frame, so its harmonics fall on whole bins.
    let turn = |k: usize, i: usize| std::f32::consts::TAU * (2 * k * i % FRAME) as f32 / FRAME as f32;
    let note: [f32; FRAME] = std::array::from_fn(|i| 0.2 * turn(1, i).sin());
    let (mut state, mut y) = (WarmthState::default(), note);
    for _ in 0..60 {
        y = note;
        state.run(p, None, &mut y, &mut FxMeter::default());
    }
    let level = |k: usize| {
        let (sin, cos) = y.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, v)| (s + v * turn(k, i).sin(), c + v * turn(k, i).cos()));
        f32::hypot(sin, cos)
    };
    std::array::from_fn(|i| lin2db(level(i + 2) / level(1)))
}

/// Warmth: soft saturation run on part of the voice (under 6 kHz), added on top as just the
/// harmonics it makes. The voice itself keeps its level and timing, and the harmonics that
/// matter (up to the 3rd of 6 kHz) stay under the 24 kHz limit instead of folding back down as
/// grit. `smooth` keeps the rest from folding too.
#[derive(Clone)]
pub struct WarmthState {
    /// The settings the filters are set for.
    p: Option<Warmth>,
    band: [Biquad; 2],
    /// Before the curve and back after it.
    lean: [Biquad; 2],
    dc: Biquad,
    tone: Biquad,
    /// The driven band's level and the drive it asks for, for `follow`.
    level: f32,
    follow: f32,
    /// How much of the sound itself is in the harmonics: sums of the two times each other and
    /// of the sound squared, and the share they make.
    sums: [f32; 2],
    share: f32,
    /// The samples before this frame: the sound, the driven band, and at twice the rate the
    /// curve's input and its output.
    dry: [f32; SMOOTH_DELAY],
    sound: [f32; SMOOTH_DELAY],
    up: [f32; 21],
    up_mid: [f32; 10],
    down: [f32; 21],
    down_mid: [f32; 11],
}

impl Default for WarmthState {
    fn default() -> Self {
        Self {
            p: None,
            band: [Biquad::default(); 2],
            lean: [Biquad::default(); 2],
            // The lopsided curve leaves a little DC: a 10 Hz high-pass takes it out.
            dc: Biquad { b: [1.0, -1.0, 0.0], a: [-0.9987, 0.0], z: [0.0; 2] },
            tone: Biquad::default(),
            level: 0.0,
            follow: 1.0,
            sums: [0.0; 2],
            share: 0.0,
            dry: [0.0; SMOOTH_DELAY],
            sound: [0.0; SMOOTH_DELAY],
            up: [0.0; 21],
            up_mid: [0.0; 10],
            down: [0.0; 21],
            down_mid: [0.0; 11],
        }
    }
}

impl WarmthState {
    pub fn run(&mut self, p: &Warmth, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        scrub(x);
        if self.p == Some(*p) {
            *m = self.frame(listen, x);
        } else if self.p.is_none() {
            self.set(p);
            *m = self.frame(listen, x);
        } else {
            let mut old = self.clone();
            self.set(p);
            let was = old.p.unwrap_or_default().lo_hz;
            if was <= 20.0 || p.lo_hz < 0.7 * was {
                // The low cut comes from far up, or from being off: what it remembers would make it
                // thump, ten times over full scale at worst. It starts over instead.
                let (mut lead, low) = (turned(x), &mut self.band[0]);
                low.z = [-low.b[0] * lead[0], low.b[2] * lead[0]];
                low.run_slice(&mut lead);
            }
            fade_over(x, |x| _ = old.frame(listen, x), |x| *m = self.frame(listen, x));
        }
        scrub(x);
    }

    fn set(&mut self, p: &Warmth) {
        self.p = Some(*p);
        self.band[0].set(BandKind::LowCut, p.lo_hz, 0.707, 0.0);
        self.band[1].set(BandKind::HighCut, p.hi_hz, 0.707, 0.0);
        if let (_, _, Some((kind, f, db))) = curve_shape(p.drive) {
            self.lean[0].set(kind, f, 0.5, db);
            self.lean[1].set(kind, f, 0.5, -db);
        }
        self.tone.set(BandKind::Tilt, 1500.0, 0.5, p.tone_db);
    }

    fn frame(&mut self, listen: Option<Part>, x: &mut [f32]) -> FxMeter {
        let p = self.p.unwrap_or_default();
        let mut l = [0.0; FRAME];
        l.copy_from_slice(x);
        if p.lo_hz > 20.0 {
            self.band[0].run_slice(&mut l);
        }
        if p.hi_hz < 20_000.0 {
            self.band[1].run_slice(&mut l);
        }

        let (drive, bias, level) = warmth_drive(&p);
        let mut drives = [drive; FRAME];
        if p.follow {
            let f = Follower::new(3.0, 200.0);
            for (d, l) in drives.chunks_mut(STEP).zip(l.chunks(STEP)) {
                self.level = f.run(self.level, l);
                let (was, to) = (self.follow, FOLLOW_TO / self.level.max(FOLLOW_MIN));
                d.iter_mut().enumerate().for_each(|(i, d)| *d *= was + (to - was) * (i + 1) as f32 / STEP as f32);
                self.follow = to;
            }
            self.level = settle(self.level);
        }

        let mut h = l;
        let leans = curve_shape(p.drive).2.is_some();
        if leans {
            self.lean[0].run_slice(&mut h);
        }
        let mut on_curve = h;
        if p.follow {
            on_curve.iter_mut().zip(&drives).for_each(|(h, d)| *h *= d / drive);
        }
        let peak = peak(&on_curve);
        if p.smooth {
            // Up to twice the rate, through the curve and back down. The sound itself is taken off
            // up there, so what the filters leave of it doesn't count as harmonics.
            let mut mid = h;
            half_band(&mut self.up, &mut h);
            late(&mut self.up_mid, &mut mid);
            harmonics(p.drive, bias, &drives, &mut h);
            harmonics(p.drive, bias, &drives, &mut mid);
            half_band(&mut self.down, &mut h);
            late(&mut self.down_mid, &mut mid);
            h.iter_mut().zip(&mid).for_each(|(h, m)| *h = 0.5 * (*h + m));
            late(&mut self.dry, x);
            late(&mut self.sound, &mut l);
        } else {
            // Ready for when `smooth` comes on (to within half a sample).
            self.up.copy_from_slice(&h[FRAME - 21..]);
            self.up_mid.copy_from_slice(&h[FRAME - 10..]);
            harmonics(p.drive, bias, &drives, &mut h);
            self.down.copy_from_slice(&h[FRAME - 31..FRAME - 10]);
            self.down_mid.copy_from_slice(&h[FRAME - 21..FRAME - 10]);
            self.dry.copy_from_slice(&x[FRAME - SMOOTH_DELAY..]);
            self.sound.copy_from_slice(&l[FRAME - SMOOTH_DELAY..]);
        }
        if leans {
            self.lean[1].run_slice(&mut h);
        }
        self.dc.run_slice(&mut h);

        // A curve squashes peaks, so part of what it adds is the sound itself upside down, more
        // the harder it's driven. Taken out, the voice keeps its level and only harmonics join it.
        let mut given_back = 0.0;
        if p.keep_level {
            self.sums = [settle(0.9 * self.sums[0] + dot(&h, &l)), settle(0.9 * self.sums[1] + dot(&l, &l))];
            let (was, to) = (self.share, self.sums[0] / self.sums[1].max(1e-9));
            for (i, (h, l)) in h.iter_mut().zip(&l).enumerate() {
                *h -= l * (was + (to - was) * (i + 1) as f32 / FRAME as f32);
            }
            self.share = settle(to);
            given_back = -lin2db((1.0 + to * level).max(0.01));
        }
        if p.tone_db != 0.0 {
            self.tone.run_slice(&mut h);
        }
        h.iter_mut().for_each(|h| *h *= level);

        // Harmonics against the voice. With nothing coming in (between words, the gate
        // shut) there are none: not the 0 dB two equal floors would make, which drew
        // as a full red bar.
        let (e_x, e_h) = (dot(x, x), dot(&h, &h) + 1e-12);
        let level_db = if e_x > FRAME as f32 * 1e-9 { 10.0 * (e_h / e_x).log10() } else { -90.0 };
        match listen {
            Some(Part::Detector) => x.copy_from_slice(&l),
            Some(Part::Removed) => x.iter_mut().zip(&h).for_each(|(x, h)| *x = -h),
            _ => x.iter_mut().zip(&h).for_each(|(x, h)| *x += h),
        }
        FxMeter { level_db, gain_db: given_back, peak, ..FxMeter::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::deess::checks::*;
    use crate::dsp::math::coef;
    use crate::dsp::params::Fx;

    const DRIVES: [Drive; 5] = [Drive::Tube, Drive::Tape, Drive::Iron, Drive::Soft, Drive::Hard];

    fn warmth(p: &Warmth, listen: Option<Part>, x: &[f32]) -> Vec<f32> {
        let mut st = WarmthState::default();
        through(x, |_, x| st.run(p, listen, x, &mut FxMeter::default()))
    }

    fn air(p: &Air, listen: Option<Part>, x: &[f32]) -> (Vec<f32>, FxMeter) {
        let (mut st, mut m) = (AirState::default(), FxMeter::default());
        (through(x, |_, x| st.run(p, listen, x, &mut m)), m)
    }

    fn tones(of: &[(f32, f32)]) -> Vec<f32> {
        (0..FRAME * 120).map(|i| of.iter().map(|(hz, amp)| sine(*hz, *amp)(i)).sum()).collect()
    }

    /// Harmonics `n` of a tone against the tone, dB.
    fn harmonic(y: &[f32], hz: f32, n: u32) -> f32 {
        level(y, hz * n as f32) - level(y, hz)
    }

    #[test]
    fn defaults_sound_as_in_0_13() {
        let x = voice(4.0);
        for amount in [0.1, 0.3, 1.0] {
            let mut lp = Biquad::new(BandKind::HighCut, 6000.0, 0.707, 0.0);
            let (drive, t) = (db2lin(18.0 * amount), 0.3f32.tanh());
            let (mut dc_x, mut dc_y) = (0.0, 0.0);
            let old = x.iter().map(|s| {
                let l = lp.run(*s);
                let h = ((l * drive + 0.3).tanh() - t) / (drive * (1.0 - t * t)) - l;
                (dc_y, dc_x) = (h - dc_x + 0.9987 * dc_y, h);
                s + dc_y * (4.0 * amount).min(1.0)
            });
            let off = apart_db(&warmth(&Warmth { amount, ..Warmth::default() }, None, &x), &old.collect::<Vec<_>>());
            assert!(off < -120.0, "Warmth at {amount}: {off} dB apart");

            let [mut det, mut hp, mut lp, mut out] = [(BandKind::LowCut, 5000.0), (BandKind::LowCut, 2500.0), (BandKind::HighCut, 6000.0), (BandKind::LowCut, 6000.0)].map(|(k, f)| Biquad::new(k, f, 0.707, 0.0));
            let mut shelf = Biquad::new(BandKind::HighShelf, 9000.0, 0.707, 0.0);
            let (mut s_env, mut all_env, mut lift) = (0.0, 0.0, 0.0f32);
            let old = (1..).zip(&x).map(|(n, x)| {
                let follow = |env: &mut f32, v: f32| *env = v + if v > *env { coef(1.0) } else { coef(80.0) } * (*env - v);
                follow(&mut s_env, det.run(*x).abs());
                follow(&mut all_env, x.abs());
                let open = ((-8.0 - 20.0 * (s_env.max(1e-9) / all_env.max(1e-9)).log10()) / 12.0).clamp(0.0, 1.0);
                if n % 32 == 0 && (8.0 * amount * open - lift).abs() > 0.05 {
                    lift = 8.0 * amount * open;
                    shelf.set(BandKind::HighShelf, 9000.0, 0.707, lift);
                }
                let src = lp.run(hp.run(*x));
                shelf.run(*x) - out.run((src * 16.0).tanh() / 16.0 - src) * 2.0 * amount * open
            });
            let off = apart_db(&air(&Air { amount, ..Air::default() }, None, &x).0, &old.collect::<Vec<_>>());
            // Not closer: the shelf glides where 0.13's jumped.
            assert!(off < -45.0, "Air at {amount}: {off} dB apart");
        }
    }

    #[test]
    fn warmth_adds_harmonics_and_keeps_the_voice_level() {
        // A 200 Hz tone at -18 dBFS RMS, a voice's level after auto level and a little EQ.
        let x = tones(&[(200.0, 0.178)]);
        // Distortion (harmonics against the fundamental, %) and the fundamental's change (dB).
        let measure = |amount: f32| {
            let y = warmth(&Warmth { amount, ..Warmth::default() }, None, &x);
            let harmonics = (2..12).map(|n| db2lin(harmonic(&y, 200.0, n)).powi(2)).sum::<f32>();
            (harmonics.sqrt() * 100.0, level(&y, 200.0) - level(&x, 200.0))
        };
        let thd: Vec<(f32, f32, f32)> = [0.0, 0.1, 0.3, 0.6, 1.0].into_iter().map(|a| (a, measure(a).0, measure(a).1)).collect();
        assert!(thd[0].1 < 0.05, "Amount 0 adds nothing: {thd:?}");
        assert!(thd.windows(2).all(|w| w[1].1 > w[0].1), "more Amount, more harmonics: {thd:?}");
        assert!((2.0..8.0).contains(&thd[2].1), "the default (30%) is a gentle few %: {thd:?}");
        assert!(thd[4].1 > 10.0 && thd[4].1 < 20.0, "full Amount is plainly saturated: {thd:?}");
        assert!(thd[..4].iter().all(|t| t.2 > -1.0), "the voice keeps its level: {thd:?}");
    }

    #[test]
    fn every_drive_has_its_own_colour_at_the_voices_level() {
        let at = |p: &Warmth, hz: f32, n: u32| harmonic(&warmth(p, None, &tones(&[(hz, 0.178)])), hz, n);
        let x = voice(4.0);
        for drive in DRIVES {
            let p = Warmth { drive, amount: 0.8, even: 0.5, keep_level: true, ..Warmth::default() };
            assert!(at(&Warmth { even: 0.0, ..p }, 200.0, 2) < -90.0, "{drive:?}: `even` 0 leaves only odd ones");
            assert!(at(&Warmth { even: 1.0, ..p }, 200.0, 2) > at(&p, 200.0, 2) + 3.0, "{drive:?}: `even` adds even ones");
            for (amount, follow) in [(0.3, false), (1.0, false), (1.0, true)] {
                let y = warmth(&Warmth { amount, follow, ..p }, None, &x);
                let louder = rms_db(y.iter().copied()) - rms_db(x.iter().copied());
                assert!(louder.abs() < 0.5, "{drive:?} at {amount}: {louder} dB louder");
            }
        }
        let p = |drive| Warmth { drive, amount: 0.6, ..Warmth::default() };
        assert!(at(&p(Drive::Tape), 4000.0, 3) > at(&p(Drive::Tape), 200.0, 3) + 5.0, "Tape: highs first");
        assert!(at(&p(Drive::Iron), 60.0, 3) > at(&p(Drive::Iron), 1000.0, 3) + 10.0, "Iron: lows first");
        assert!(at(&p(Drive::Tube), 200.0, 2) > at(&p(Drive::Tube), 200.0, 3) + 5.0, "Tube: mostly even");
        let quiet = |drive| harmonic(&warmth(&p(drive), None, &tones(&[(200.0, 0.05)])), 200.0, 3);
        assert!(quiet(Drive::Hard) < quiet(Drive::Soft) - 20.0, "Hard: clean until its corner");
    }

    #[test]
    fn warmth_controls_do_what_they_say() {
        let b = Warmth { amount: 0.6, even: 0.4, ..Warmth::default() };
        let added = |p: &Warmth, of: &[(f32, f32)]| warmth(p, Some(Part::Removed), &tones(of));
        // The band: a tone outside it is hardly driven.
        let banded = Warmth { lo_hz: 300.0, hi_hz: 2000.0, ..b };
        let h2 = |p: &Warmth, hz: f32| level(&added(p, &[(hz, 0.15)]), 2.0 * hz);
        assert!((h2(&banded, 800.0) - h2(&b, 800.0)).abs() < 1.5);
        assert!(h2(&banded, 50.0) < h2(&b, 50.0) - 40.0 && h2(&banded, 7000.0) < h2(&b, 7000.0) - 20.0);
        // Tone tilts what's added, not the voice.
        let bright = Warmth { tone_db: 12.0, ..b };
        assert!(h2(&bright, 100.0) < h2(&b, 100.0) - 4.0 && h2(&bright, 4000.0) > h2(&b, 4000.0) + 4.0);
        let x = tones(&[(100.0, 0.15)]);
        assert!((level(&warmth(&bright, None, &x), 100.0) - level(&x, 100.0)).abs() < 0.1);
        // Level turns it up as a whole.
        assert!((h2(&Warmth { level_db: -6.0, ..b }, 200.0) - h2(&b, 200.0) + 6.0).abs() < 0.1);
        // Follow: the same colour quiet or loud.
        let colour = |follow, amp| harmonic(&warmth(&Warmth { follow, ..b }, None, &tones(&[(200.0, amp)])), 200.0, 2);
        assert!((colour(true, 0.3) - colour(true, 0.02)).abs() < 1.0);
        assert!(colour(false, 0.3) > colour(false, 0.02) + 10.0);
    }

    #[test]
    fn smooth_keeps_grit_out_and_delays_by_what_it_says() {
        let p = |smooth| Warmth { drive: Drive::Soft, amount: 1.0, hi_hz: 20_000.0, smooth, ..Warmth::default() };
        // 9 kHz's 3rd harmonic, 27 kHz, folds down to 21 and its 4th to 12.
        let grit = |smooth| level(&warmth(&p(smooth), None, &tones(&[(9000.0, 0.178)])), 12_000.0);
        assert!(grit(true) < -100.0 && grit(false) > -70.0, "{} {}", grit(true), grit(false));
        let x = tones(&[(200.0, 0.15), (900.0, 0.05)]);
        let late = (Fx::Warmth(p(true)).latency_ms() * 0.001 * SR).round() as usize;
        let (plain, smooth) = (warmth(&Warmth { smooth: false, amount: 0.3, ..p(false) }, None, &x), warmth(&Warmth { smooth: true, amount: 0.3, ..p(false) }, None, &x));
        assert!(apart_db(&smooth[late..], &plain) < -90.0, "the same but for the delay: {}", apart_db(&smooth[late..], &plain));
        assert_eq!(Fx::Warmth(p(false)).latency_ms(), 0.0);
        let nothing = warmth(&Warmth { amount: 0.0, ..p(true) }, None, &x);
        assert_eq!(nothing[late..], x[..x.len() - late], "the sound itself is only delayed");
    }

    #[test]
    fn the_curve_is_what_warmth_does() {
        let x = tones(&[(200.0, 0.3)]);
        for drive in [Drive::Tube, Drive::Soft, Drive::Hard] {
            let p = Warmth { drive, amount: 0.7, hi_hz: 20_000.0, even: 0.6, ..Warmth::default() };
            let (got, want) = (warmth(&p, None, &x), x.iter().map(|x| warmth_curve(&p, *x)).collect::<Vec<_>>());
            for n in 2..6 {
                let (a, b) = (level(&got, 200.0 * n as f32), level(&want, 200.0 * n as f32));
                assert!((a - b).abs() < 0.1 || b < -80.0, "{drive:?} harmonic {n}: {a} dB, the graph says {b}");
            }
        }
    }

    #[test]
    fn the_low_cut_comes_down_without_a_thump() {
        let x = tones(&[(140.0, 0.3), (700.0, 0.1)]);
        let p = |lo_hz| Warmth { lo_hz, amount: 0.6, keep_level: true, ..Warmth::default() };
        let there = warmth(&p(30.0), None, &x);
        for (from, at) in [(1000.0, 50), (20.0, 51), (400.0, 52), (2000.0, 53)] {
            let mut st = WarmthState::default();
            let y = through(&x, |n, x| st.run(&p(if n < at { from } else { 30.0 }), None, x, &mut FxMeter::default()));
            let off = y.iter().zip(&there).skip(at * FRAME).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(off < 0.1, "from {from} Hz: {off} off");
        }
    }

    #[test]
    fn warmth_takes_any_abuse() {
        let b = Warmth { amount: 0.6, even: 0.5, ..Warmth::default() };
        let mut others = vec![
            Warmth::default(),
            Warmth { amount: 0.0, ..b },
            Warmth { amount: 1.0, ..b },
            Warmth { even: 0.0, ..b },
            Warmth { lo_hz: 500.0, ..b },
            Warmth { hi_hz: 1500.0, ..b },
            Warmth { tone_db: -12.0, ..b },
            Warmth { level_db: 12.0, ..b },
            Warmth { follow: true, ..b },
            Warmth { smooth: true, ..b },
        ];
        others.extend(DRIVES.map(|drive| Warmth { drive, ..b }));
        let nan = f32::NAN;
        let broken = [
            Warmth { amount: nan, ..b },
            Warmth { even: nan, tone_db: nan, follow: true, ..b },
            Warmth { lo_hz: nan, hi_hz: nan, smooth: true, ..b },
            Warmth { level_db: f32::INFINITY, drive: Drive::Iron, ..b },
        ];
        let make = || {
            let mut st = WarmthState::default();
            move |p: &Warmth, x: &mut [f32]| st.run(p, None, x, &mut FxMeter::default())
        };
        abuse(b, &others, &broken, make, |d| {
            let lo_hz = d.roll(20.0, 2000.0);
            Warmth {
                amount: d.roll(0.0, 1.0),
                drive: d.pick(&DRIVES),
                even: d.roll(0.0, 1.0),
                lo_hz,
                hi_hz: d.roll(1000.0, 20_000.0).max(lo_hz * 1.2),
                tone_db: d.roll(-12.0, 12.0),
                level_db: d.roll(-24.0, 12.0),
                follow: d.pick(&[false, true]),
                smooth: d.pick(&[false, true]),
                keep_level: d.roll(0.0, 1.0) < 0.5,
            }
        });
    }

    #[test]
    fn air_lifts_the_top_end_but_not_s_sounds() {
        let at = |amount: f32| Air { amount, ..Air::default() };
        // A vowel: a loud 200 Hz with a faint 10 kHz overtone. Half Amount lifts the overtone
        // about 4 dB (half of 8 at the shelf's top) and leaves the rest alone.
        let x = tones(&[(200.0, 0.2), (10_000.0, 0.005)]);
        let (y, m) = air(&at(0.5), None, &x);
        assert!((3.0..5.0).contains(&m.change_db), "lift {} dB", m.change_db);
        let lift = level(&y, 10_000.0) - level(&x, 10_000.0);
        assert!((2.0..5.0).contains(&lift), "overtone {lift} dB");
        assert!((level(&y, 200.0) - level(&x, 200.0)).abs() < 0.3);
        // An S: most of the sound is at 7 kHz, so it backs right off, unless told not to.
        let s = tones(&[(200.0, 0.02), (7000.0, 0.2)]);
        assert!(air(&at(1.0), None, &s).1.change_db < 0.5);
        assert!(air(&Air { duck: 0.0, ..at(1.0) }, None, &s).1.change_db > 7.9);
        // The exciter: a voice's 3.5 kHz presence gets its 3rd harmonic (10.5 kHz) added. (A
        // 3.5 kHz tone alone would count as an S.)
        let mid = tones(&[(200.0, 0.2), (3500.0, 0.05)]);
        let third = |p: Air| harmonic(&air(&p, None, &mid).0, 3500.0, 3);
        assert!(third(at(1.0)) > -35.0, "harmonic {} dB", third(at(1.0)));
        assert!(third(Air { shimmer: 2.0, ..at(1.0) }) > third(at(1.0)) + 5.5);
        assert!(third(Air { shimmer: 0.0, ..at(1.0) }) < -70.0, "{}", third(Air { shimmer: 0.0, ..at(1.0) }));
        // It moves along with the shelf.
        let low = |freq_hz| harmonic(&air(&Air { freq_hz, ..at(1.0) }, None, &tones(&[(200.0, 0.2), (1500.0, 0.05)])).0, 1500.0, 3);
        assert!(low(4000.0) > low(9000.0) + 26.0, "{} {}", low(4000.0), low(9000.0));
        // Amount 0 sends the sound as it was.
        assert!(air(&at(0.0), None, &x).0 == x);
    }

    #[test]
    fn air_lifts_what_the_graph_says() {
        let hz = [1000.0, 4000.0, 8000.0, 15_000.0];
        let x = tones(&[(200.0, 0.2), (hz[0], 0.001), (hz[1], 0.001), (hz[2], 0.001), (hz[3], 0.001)]);
        for freq_hz in [3000.0, 9000.0, 16_000.0] {
            let p = Air { amount: 0.8, freq_hz, shimmer: 0.0, ..Air::default() };
            let (y, m) = air(&p, None, &x);
            for hz in hz {
                let (got, want) = (level(&y, hz) - level(&x, hz), air_response_db(&p, m.change_db, hz));
                assert!((got - want).abs() < 0.1, "{freq_hz} Hz up, at {hz}: {got} dB, the graph says {want}");
            }
        }
    }

    #[test]
    fn air_takes_any_abuse() {
        let b = Air { amount: 0.6, freq_hz: 8000.0, ..Air::default() };
        let others = [Air::default(), Air { amount: 0.0, ..b }, Air { amount: 1.0, ..b }, Air { freq_hz: 3000.0, ..b }, Air { shimmer: 0.0, ..b }, Air { shimmer: 2.0, ..b }, Air { duck: 0.0, ..b }];
        let nan = f32::NAN;
        let broken = [Air { amount: nan, ..b }, Air { freq_hz: nan, ..b }, Air { shimmer: f32::INFINITY, duck: nan, ..b }];
        let make = || {
            let mut st = AirState::default();
            move |p: &Air, x: &mut [f32]| st.run(p, None, x, &mut FxMeter::default())
        };
        abuse(b, &others, &broken, make, |d| Air { amount: d.roll(0.0, 1.0), freq_hz: d.roll(3000.0, 16_000.0), shimmer: d.roll(0.0, 2.0), duck: d.roll(0.0, 1.0) });
    }

    #[test]
    fn meters_tell_the_truth() {
        let (p, x) = (Warmth { amount: 1.0, keep_level: true, ..Warmth::default() }, tones(&[(200.0, 0.178)]));
        let meter = |p: &Warmth| {
            let (mut st, mut m) = (WarmthState::default(), FxMeter::default());
            through(&x, |_, x| st.run(p, None, x, &mut m));
            m
        };
        let of = |y: Vec<f32>| rms_db(y.into_iter().skip(FRAME * 60));
        let added = of(warmth(&p, Some(Part::Removed), &x)) - of(warmth(&p, None, &x));
        assert!((meter(&p).level_db - added).abs() < 0.5, "{} dB of harmonics, really {added}", meter(&p).level_db);
        // What the level matching gives back is what's lost without it.
        let was = Warmth { keep_level: false, ..p };
        let lost = level(&x, 200.0) - level(&warmth(&was, None, &x), 200.0);
        assert!(lost > 1.0 && (meter(&p).gain_db - lost).abs() < 0.2, "{} dB back, really {lost}", meter(&p).gain_db);
        assert_eq!(meter(&was).gain_db, 0.0);
        // Air: the S range against the whole sound.
        let level_db = |s: f32| air(&Air::default(), None, &tones(&[(200.0, 0.1), (9000.0, s)])).1.level_db;
        assert!((-7.0..-4.0).contains(&level_db(0.1)) && (-22.0..-17.0).contains(&level_db(0.01)), "{} {}", level_db(0.1), level_db(0.01));
    }

    #[test]
    fn listening_plays_the_detector_and_what_is_added() {
        let x = voice(2.0);
        let sums = |out: &[f32], removed: &[f32], late: usize| out.iter().zip(removed).skip(late).zip(&x).all(|((o, r), x)| (o + r - x).abs() < 1e-5);
        for smooth in [false, true] {
            let p = Warmth { smooth, hi_hz: 1000.0, ..Warmth::default() };
            let (out, removed) = (warmth(&p, None, &x), warmth(&p, Some(Part::Removed), &x));
            assert!(sums(&out, &removed, if smooth { SMOOTH_DELAY } else { 0 }));
            assert!((-70.0..-30.0).contains(&rms_db(removed.into_iter())));
            let heard = warmth(&p, Some(Part::Detector), &tones(&[(200.0, 0.1), (8000.0, 0.1)]));
            assert!((level(&heard, 200.0) + 20.0).abs() < 0.1 && level(&heard, 8000.0) < -50.0);
        }
        let a = Air::default();
        let (out, removed) = (air(&a, None, &x).0, air(&a, Some(Part::Removed), &x).0);
        assert!(sums(&out, &removed, 0) && rms_db(removed.into_iter()) > -70.0);
        assert!(level(&air(&a, Some(Part::Detector), &x).0, 210.0) < level(&x, 210.0) - 40.0);
    }
}
