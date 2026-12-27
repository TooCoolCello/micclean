//! Tame loud parts: the compressor.
//!
//! What it hears (side chain filters, then peaks or average) becomes a level, the level a cut in dB (the curve, `Law`),
//! and the cut follows with an attack and a release (`Shape`). Clean does that on every sample and rides the wave, as it
//! always has. The other styles go in steps of `STEP` samples by the loudest of the last few ms, so a steady tone gets a
//! steady gain.

use super::color::ColorState;
use super::eq::BandKind;
use super::filter::{Biquad, Delay};
use super::math::{coef, db2lin, db2lin_fast, lin2db};
use super::params::{Comp, CompStyle, Fx};
use super::{FRAME, FxMeter, Part, SR};

const STEP: usize = 16; // a third of a ms
const STEPS: usize = FRAME / STEP;
/// The averaging behind `Comp::rms`.
const RMS_MS: f32 = 20.0;
/// Lifting fades out between these: below is the room, not a quiet voice.
/// ponytail: fixed levels; follow the noise floor if it lifts someone's room.
const LIFT_LO_DB: f32 = -72.0;
const LIFT_HI_DB: f32 = -48.0;

/// Tame loud parts' running state.
#[derive(Default)]
pub struct CompState {
    /// The cut now, dB.
    pub gr_db: f32,
    /// The cut before a style's second stage (the same without one).
    first_db: f32,
    /// A slow copy of the cut, for a release in two stages.
    slow_db: f32,
    lift_db: f32,
    /// Samples (steps, outside Clean) the cut still holds for.
    held: u32,
    /// Loudest of each step in the frame before this one.
    peaks: [f32; STEPS],
    /// Under 0 while no average is used.
    mean_sq: f32,
    /// Peak and mean power over 200 ms: how peaky the sound is, for Vocal's timing.
    crest: [f32; 2],
    filters: [Biquad; 3],
    /// The filters up to now, for the frame in which the new ones fade in.
    was: Option<([Biquad; 3], [bool; 3])>,
    delay: Delay,
    /// The lookahead now, in samples, and whether the delay line holds the last frame.
    late: usize,
    filled: bool,
    /// The settings as they came last frame, and inside their limits.
    raw: Option<Comp>,
    set: Comp,
    /// Make-up, mix and what was listened to, last frame.
    gain: f32,
    mix: f32,
    listen: Option<Part>,
    /// Frames left in which the cut moves slowly, because a setting moved.
    calm: u8,
    color: ColorState,
}

/// The curve a style works to: the cut for a steady level.
struct Law {
    thr: f32,
    slope: f32,
    half: f32,
    range: f32,
}

impl Law {
    fn of(c: &Comp) -> Self {
        let slope = |ratio: f32| 1.0 - 1.0 / ratio.max(1.0);
        let (slope, knee) = match c.style {
            CompStyle::Vocal => (0.9, 24.0),
            CompStyle::Opto => (slope(c.ratio), c.knee_db + 12.0),
            CompStyle::Pumping => (slope(2.0 * c.ratio - 1.0), c.knee_db),
            _ => (slope(c.ratio), c.knee_db),
        };
        Self { thr: c.threshold_db, slope, half: 0.5 * knee.max(1e-3), range: c.range_db }
    }

    /// Cut for a level `over` dB past the threshold, rounded over the knee.
    #[inline(always)]
    fn bend(&self, over: f32) -> f32 {
        let k = lo(hi(over + self.half, 0.0), 2.0 * self.half);
        self.slope * (k * k * (0.25 / self.half) + hi(over - self.half, 0.0))
    }

    #[inline(always)]
    fn cut(&self, db: f32) -> f32 {
        lo(self.bend(db - self.thr), self.range)
    }

    /// The same curve upside down below the threshold, up to `most` dB.
    #[inline(always)]
    fn lift(&self, db: f32, most: f32) -> f32 {
        lo(self.bend(self.thr - db), most) * lo(hi((db - LIFT_LO_DB) / (LIFT_HI_DB - LIFT_LO_DB), 0.0), 1.0)
    }
}

/// How a style follows its curve. Times in ms.
#[derive(Default)]
struct Shape {
    /// It goes by the loudest of this long.
    window: f32,
    /// At least this much average instead of peaks.
    rms: f32,
    attack: f32,
    release: f32,
    /// A second stage behind the first (0 = none), so the cut starts or ends gently.
    attack2: f32,
    release2: f32,
    /// The release runs down to this share of a slow copy of the cut, which fills and drains in these.
    floor: f32,
    fill: f32,
    drain: f32,
    /// Judges what comes out, not what goes in.
    feedback: bool,
}

impl Shape {
    fn of(c: &Comp) -> Self {
        let (a, r) = (c.attack_ms, c.release_ms);
        let base = Self { window: 10.0, attack: a, release: r, ..Self::default() };
        let mut s = match c.style {
            CompStyle::Clean => base,
            CompStyle::Classic => Self { window: 3.0, attack: 3.0 * a, floor: 0.6, fill: 300.0, drain: 6.0 * r, feedback: true, ..base },
            CompStyle::Opto => Self { rms: 0.5, attack: 2.0 * a, release: 0.5 * r, floor: 0.5, fill: 500.0, drain: 8.0 * r, ..base },
            CompStyle::Vocal => base, // see `vocal`
            CompStyle::Mastering => Self { release: 0.5 * r, floor: 1.0, fill: 30.0 + 6.0 * a, drain: 3.0 * r, ..base },
            CompStyle::Bus => Self { rms: 0.5, release: 0.5 * r, floor: 0.8, fill: 300.0, drain: 5.0 * r, ..base },
            CompStyle::Punch => Self { attack2: a, ..base },
            CompStyle::Pumping => Self { release: 0.5 * r, release2: 0.5 * r, ..base },
        };
        if c.auto_release && c.style != CompStyle::Vocal {
            s.release *= 0.4;
            if s.floor == 0.0 {
                (s.floor, s.fill, s.drain) = (0.8, 300.0, 4.0 * r);
            } else {
                s.drain *= 2.0;
            }
        }
        s.rms = s.rms.max(c.rms);
        s
    }
}

// Plain comparisons: f32::max and min also sort out NaN, which costs the loops below.
#[inline(always)]
fn hi(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

#[inline(always)]
fn lo(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

/// A broken sample (NaN, infinite) counts as silence.
#[inline(always)]
fn sound(x: f32) -> f32 {
    if x.abs() < 1e6 { x } else { 0.0 }
}

/// From `a` to `b` over N samples. (i32: usize to float is slow, 64 bits at a time.)
#[inline(always)]
fn ramp<const N: usize>(a: f32, b: f32, i: usize) -> f32 {
    a + (b - a) * ((i as i32 + 1) as f32 * (1.0 / N as f32))
}

/// How far a one-pole of `ms` gets in a step.
fn rate(ms: f32) -> f32 {
    1.0 - (-(STEP as f32) / (ms.max(0.01) * 0.001 * SR)).exp()
}

/// The most `f` makes of any sample, eight at a time.
#[inline(always)]
fn most(x: &[f32], f: impl Fn(f32) -> f32) -> f32 {
    let mut a = [f32::MIN; 8];
    x.as_chunks::<8>().0.iter().for_each(|x| a.iter_mut().zip(x).for_each(|(a, x)| *a = hi(f(*x), *a)));
    fold(a, hi)
}

/// By halves: one after the other, each would wait for the last.
#[inline(always)]
fn fold(mut a: [f32; 8], f: impl Fn(f32, f32) -> f32) -> f32 {
    for n in [4, 2, 1] {
        for i in 0..n {
            a[i] = f(a[i], a[i + n]);
        }
    }
    a[0]
}

#[inline(always)]
fn mean_square(x: &[f32]) -> f32 {
    let mut a = [0.0; 8];
    x.as_chunks::<8>().0.iter().for_each(|x| a.iter_mut().zip(x).for_each(|(a, x)| *a += x * x));
    fold(a, |a, b| a + b) / x.len() as f32
}

/// The loudest of the last `ms` (up to a frame) at each step.
#[inline(always)]
fn window(peaks: &[f32; 2 * STEPS], ms: f32) -> [f32; STEPS] {
    let n = ((ms * 0.001 * SR / STEP as f32) as usize).clamp(1, STEPS);
    // Twice as long each time, then two that overlap.
    let (mut p, mut long) = (*peaks, 1);
    while 2 * long <= n {
        let q = p;
        for i in long..2 * STEPS {
            p[i] = hi(q[i], q[i - long]);
        }
        long *= 2;
    }
    std::array::from_fn(|k| hi(p[STEPS + k], p[STEPS + k + long - n]))
}

/// Turns `gain` by a gain in dB that goes through `points`, one per step, in straight lines.
#[inline(always)]
fn lines(from_db: f32, points: &[f32; STEPS], gain: &mut [f32]) {
    let to = points.map(db2lin_fast);
    let mut a = db2lin_fast(from_db);
    for (g, b) in gain.as_chunks_mut::<STEP>().0.iter_mut().zip(to) {
        g.iter_mut().enumerate().for_each(|(i, g)| *g *= ramp::<STEP>(a, b, i));
        a = b;
    }
}

/// Turns the side chain's filters: low cut, high cut, bell.
fn set_filters(c: &Comp, f: &mut [Biquad; 3]) {
    let q = std::f32::consts::FRAC_1_SQRT_2;
    f[0].set(BandKind::LowCut, c.sc_lo_hz, q, 0.0);
    f[1].set(BandKind::HighCut, c.sc_hi_hz, q, 0.0);
    f[2].set(BandKind::Bell, c.sc_bell_hz, c.sc_bell_q, c.sc_bell_db);
}

/// The ones that do something.
fn filters_on(c: &Comp) -> [bool; 3] {
    [c.sc_lo_hz > 20.0, c.sc_hi_hz < 20_000.0, c.sc_bell_db != 0.0]
}

fn filter(filters: &mut [Biquad; 3], on: [bool; 3], x: &mut [f32]) {
    if on == [false; 3] {
        return;
    }
    // In one loop: each waits only for its own last sample, so three take little longer than one.
    for s in x {
        for (f, on) in filters.iter_mut().zip(on) {
            if on {
                *s = f.run(*s);
            }
        }
    }
    for (f, on) in filters.iter_mut().zip(on) {
        // In silence it has to reach 0: numbers next to it are slow.
        f.z = f.z.map(|z| if on && z.abs() > 1e-15 { z } else { 0.0 });
    }
}

impl CompState {
    pub fn run(&mut self, c: &Comp, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: just checked.
            return unsafe { self.run_wide(c, listen, x, m) };
        }
        self.work(c, listen, x, m);
    }

    /// `work` compiled for eight at a time.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    fn run_wide(&mut self, c: &Comp, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        self.work(c, listen, x, m);
    }

    #[inline(always)]
    fn work(&mut self, c: &Comp, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        let fresh = self.raw.is_none();
        if self.raw != Some(*c) {
            self.change(c, fresh);
        }
        let c = self.set;
        let law = Law::of(&c);
        let mut shape = Shape::of(&c);

        // What it hears.
        let listening = listen.is_some() || self.listen.is_some();
        let mut level = [0.0; FRAME];
        level.iter_mut().zip(&*x).for_each(|(l, s)| *l = sound(*s));
        let was = self.was.take().map(|(mut filters, on)| {
            let mut was = level;
            filter(&mut filters, on, &mut was);
            was
        });
        filter(&mut self.filters, filters_on(&c), &mut level);
        if let Some(was) = was {
            level.iter_mut().zip(was).enumerate().for_each(|(i, (l, was))| *l = ramp::<FRAME>(was, *l, i));
        }
        let heard = listening.then_some(level);
        level.iter_mut().for_each(|l| *l = l.abs());
        if c.style == CompStyle::Vocal {
            self.vocal(&mut shape, &level);
        }
        if shape.rms > 0.0 {
            self.average(shape.rms, &mut level);
        } else {
            self.mean_sq = -1.0; // unknown
        }
        let loudest = lin2db(most(&level, |l| l));

        let mut gain = [1.0; FRAME];
        let working = self.gr_db + self.first_db > 0.0 || law.cut(loudest) > 0.0;
        let lifting = self.lift_db + c.lift_db > 0.0;
        let mut peaks = [0.0; 2 * STEPS];
        if lifting || (working && c.style != CompStyle::Clean) {
            peaks[..STEPS].copy_from_slice(&self.peaks);
            peaks[STEPS..].iter_mut().zip(level.as_chunks::<STEP>().0.iter()).for_each(|(p, l)| *p = most(l, |l| l));
        }
        self.peaks.copy_from_slice(&peaks[STEPS..]);
        if self.calm > 0 {
            self.calm -= 1;
            (shape.attack, shape.release, shape.feedback) = (shape.attack.max(3.0), shape.release.max(3.0), false);
        }
        if working {
            // With lookahead the cut also holds until the peak it was made for has come out.
            let hold = (c.hold_ms * 0.001 * SR) as u32 + self.late as u32;
            if c.style == CompStyle::Clean {
                self.ride(&law, &shape, hold, &level, &mut gain);
            } else {
                self.glide(&law, &shape, hold, &peaks, &mut gain);
            }
            // Too little to hear, and it would never quite reach 0.
            if hi(self.gr_db, self.first_db) < 1e-4 {
                (self.gr_db, self.first_db, self.slow_db) = (0.0, 0.0, 0.0);
            }
        }
        if lifting {
            self.lift(&law, &shape, c.lift_db, &peaks, &mut gain);
        }

        self.look_ahead(c.lookahead_ms, x);

        let auto = if c.auto_gain { auto_gain_db(&c) } else { 0.0 };
        let least = if working || lifting { -most(&gain, |g| -g) } else { 1.0 };
        *m = FxMeter { change_db: lin2db(1.0 - c.mix + c.mix * least), level_db: loudest, gain_db: auto, ..FxMeter::default() };

        let to = db2lin(c.makeup_db + auto);
        if fresh {
            (self.gain, self.mix, self.listen) = (to, c.mix, listen);
        }
        let mixing = lo(c.mix, self.mix) < 1.0;
        let dry = if mixing || listening { x.first_chunk::<FRAME>().copied() } else { None };
        if self.gain != to {
            gain.iter_mut().enumerate().for_each(|(i, g)| *g *= ramp::<FRAME>(self.gain, to, i));
        } else {
            gain.iter_mut().for_each(|g| *g *= to);
        }
        x.iter_mut().zip(&gain).for_each(|(s, g)| *s *= g);
        self.color.run(c.character, x);
        if let Some(dry) = &dry {
            for (i, (s, d)) in x.iter_mut().zip(dry).enumerate() {
                let mix = ramp::<FRAME>(self.mix, c.mix, i);
                let wet = *s;
                *s = d + (wet - d) * mix;
                if let Some(heard) = &heard {
                    let hear = |part| match part {
                        Some(Part::Detector) => heard[i],
                        Some(Part::Removed) => (d - wet / ramp::<FRAME>(self.gain, to, i)) * mix,
                        _ => *s,
                    };
                    *s = ramp::<FRAME>(hear(self.listen), hear(listen), i);
                }
            }
        }
        (self.gain, self.mix, self.listen) = (to, c.mix, listen);
    }

    /// New settings: from here the cut eases over for a moment instead of jumping.
    fn change(&mut self, c: &Comp, fresh: bool) {
        self.raw = Some(*c);
        let mut fx = Fx::Comp(*c);
        fx.sanitize();
        let Fx::Comp(c) = fx else { return };
        self.calm = if fresh { 0 } else { 2 };
        if c.style != self.set.style {
            self.first_db = self.gr_db;
        }
        let sc = |c: &Comp| (c.sc_lo_hz, c.sc_hi_hz, c.sc_bell_hz, c.sc_bell_db, c.sc_bell_q);
        if !fresh && sc(&c) != sc(&self.set) {
            self.was = Some((self.filters, filters_on(&self.set)));
        }
        set_filters(&c, &mut self.filters);
        self.set = c;
    }

    /// Mixes `by` of the average level into the peaks. A sine reads the same either way.
    fn average(&mut self, by: f32, level: &mut [f32]) {
        let k = rate(RMS_MS);
        if self.mean_sq < 0.0 {
            self.mean_sq = mean_square(level); // just switched on: no dip while it finds out
        }
        for level in level.as_chunks_mut::<STEP>().0 {
            self.mean_sq += k * (mean_square(level) - self.mean_sq);
            let rms = (2.0 * self.mean_sq).sqrt();
            level.iter_mut().for_each(|l| *l += by * (rms - *l));
        }
        if self.mean_sq < 1e-15 {
            self.mean_sq = 0.0;
        }
    }

    /// Vocal's timing: quick while the sound is peaky (consonants), slow while it's dense (a held note). After
    /// Giannoulis, Massberg and Reiss, "Parameter automation in a dynamic range compressor", JAES 61(10), 2013, with
    /// half its times: at most 40 ms and 460 ms.
    fn vocal(&mut self, s: &mut Shape, level: &[f32]) {
        let k = rate(200.0);
        let [mut peak, mut mean] = self.crest;
        for x in level.as_chunks::<STEP>().0 {
            let p = most(x, |x| x * x);
            peak = hi(p, peak + k * (p - peak));
            mean += k * (mean_square(x) - mean);
        }
        self.crest = [hi(peak, 1e-12), hi(mean, 1e-12)];
        let crest = (self.crest[0] / self.crest[1]).clamp(2.0, 30.0);
        s.attack = 80.0 / crest;
        s.release = 1000.0 / crest - s.attack;
    }

    /// The slow copy of the cut, a step on, and how far down it lets the release run.
    #[inline(always)]
    fn floor(&mut self, s: &Shape, cut: f32, fill: f32, drain: f32) -> f32 {
        if cut > self.slow_db {
            self.slow_db += fill * (cut - self.slow_db);
        } else if self.held == 0 {
            self.slow_db += drain * (cut - self.slow_db);
        }
        s.floor * self.slow_db
    }

    /// Clean's cut, sample by sample.
    #[inline(always)]
    fn ride(&mut self, law: &Law, s: &Shape, hold: u32, level: &[f32], gain: &mut [f32]) {
        gain.iter_mut().zip(level).for_each(|(g, l)| *g = law.cut(lin2db(*l)));
        // math's coef stops at 0.1 ms.
        let (att, rel) = ((-1.0 / (s.attack * 0.001 * SR)).exp(), coef(s.release));
        let (fill, drain) = (rate(s.fill), rate(s.drain));
        self.held = self.held.min(hold);
        if s.floor == 0.0 {
            self.slow_db = 0.0;
        }
        // As good as there: rounding mustn't let the hold run out under a steady tone.
        let near = if hold > 0 { 0.01 } else { 0.0 };
        let mut y = self.gr_db;
        for g in gain.as_chunks_mut::<STEP>().0 {
            let floor = if s.floor > 0.0 { self.floor(s, most(g, |g| g), fill, drain) } else { 0.0 };
            if hold == 0 && att <= rel {
                // The attack is the quicker of the two, so it's whichever ends higher. Two samples at once: each only
                // waits for the one before the pair, which is what takes the time here.
                for g in g.as_chunks_mut::<2>().0 {
                    let [t1, t2] = g.map(|t| hi(t, floor));
                    let (a1, r1, a2, r2) = (t1 * (1.0 - att), t1 * (1.0 - rel), t2 * (1.0 - att), t2 * (1.0 - rel));
                    let both = hi(a2 + att * a1 + att * att * y, r2 + rel * r1 + rel * rel * y);
                    *g = [hi(a1 + att * y, r1 + rel * y), hi(both, hi(a2 + att * r1, r2 + rel * a1) + att * rel * y)];
                    y = g[1];
                }
                continue;
            }
            for g in g {
                self.held = if *g > y - near { hold } else { self.held.saturating_sub(1) };
                let t = hi(*g, floor);
                if t > y || self.held == 0 {
                    y = t + if t > y { att } else { rel } * (y - t);
                }
                *g = y;
            }
        }
        (self.gr_db, self.first_db) = (y, y);
        gain.iter_mut().for_each(|g| *g = db2lin_fast(-*g));
    }

    /// The other styles' cut, step by step.
    #[inline(always)]
    fn glide(&mut self, law: &Law, s: &Shape, hold: u32, peaks: &[f32; 2 * STEPS], gain: &mut [f32]) {
        let db = window(peaks, s.window).map(lin2db);
        let cuts = db.map(|db| law.cut(db));
        // A feedback loop in balance is a feed-forward one that moves faster by its ratio. Out of balance (what
        // comes out fell below the threshold) it only lets go.
        let ratio = 1.0 / (1.0 - law.slope);
        let looped = |k: f32| if s.feedback { k * ratio / (1.0 + k * (ratio - 1.0)) } else { k };
        let (rel, att) = (rate(s.release), looped(rate(s.attack)));
        let second = |ms: f32| if ms > 0.0 { rate(ms) } else { 1.0 };
        let (att2, rel2) = (second(s.attack2), second(s.release2));
        let (fill, drain) = (rate(s.fill), rate(s.drain));
        let hold = hold.div_ceil(STEP as u32);
        self.held = self.held.min(hold);
        let from = -self.gr_db;
        let mut points = [0.0; STEPS];
        for ((p, cut), db) in points.iter_mut().zip(cuts).zip(db) {
            let open = s.feedback && db - self.first_db < law.thr - law.half;
            let now = if open { 0.0 } else { cut };
            self.held = if now > self.first_db - 0.01 { hold } else { self.held.saturating_sub(1) };
            let t = hi(now, self.floor(s, cut, fill, drain));
            if t > self.first_db {
                self.first_db += att * (t - self.first_db);
            } else if self.held == 0 {
                self.first_db += if open { rel } else { looped(rel) } * (t - self.first_db);
            }
            self.gr_db += (self.first_db - self.gr_db) * if self.first_db > self.gr_db { att2 } else { rel2 };
            *p = -self.gr_db;
        }
        lines(from, &points, gain);
    }

    /// Raises what's under the threshold. Down as fast as the attack, up as slowly as the release.
    fn lift(&mut self, law: &Law, s: &Shape, most: f32, peaks: &[f32; 2 * STEPS], gain: &mut [f32]) {
        let (att, rel) = (rate(s.attack), rate(s.release));
        let from = self.lift_db;
        let mut points = window(peaks, 10.0).map(|p| law.lift(lin2db(p), most));
        for p in &mut points {
            self.lift_db += (*p - self.lift_db) * if *p < self.lift_db { att } else { rel };
            *p = self.lift_db;
        }
        lines(from, &points, gain);
        if self.lift_db < 1e-4 {
            self.lift_db = 0.0;
        }
    }

    fn look_ahead(&mut self, ms: f32, x: &mut [f32]) {
        let want = (ms * 0.001 * SR).round() as usize;
        if want + self.late == 0 {
            self.filled = false;
            return;
        }
        // Just switched on, there's no last frame to play yet: this one only goes into the line.
        let to = if self.filled { want } else { 0 };
        self.delay.frame(x, self.late, to);
        (self.late, self.filled) = (to, true);
    }
}

/// What `Comp::auto_gain` adds: a fixed gain, from what the curve takes off a voice at auto level's usual level (-22 dBFS while
/// it sounds), less for a slow attack. It isn't measured from the sound, which would undo the evening-out and pump. The
/// numbers fit what recorded singing and speech lost over 480 random settings, to 1.6 dB rms.
/// ponytail: a voice 10 dB off that level comes out up to 10 dB off too; measure the voice's long-term level if it matters.
fn auto_gain_db(c: &Comp) -> f32 {
    let (level, slow) = if c.style == CompStyle::Clean { (-15.0, 0.015) } else { (-13.0, 0.005) };
    let attack = if c.style == CompStyle::Vocal { 0.0 } else { c.attack_ms };
    Law::of(c).cut(level) / (1.0 + slow * attack)
}

/// Compressor output level for a steady input level, both dBFS, make-up and mix included.
pub fn comp_curve_db(c: &Comp, in_db: f32) -> f32 {
    let law = Law::of(c);
    out_db(c, in_db, law.lift(in_db, c.lift_db) - law.cut(in_db), if c.auto_gain { auto_gain_db(c) } else { 0.0 })
}

/// The level coming out now, for the dot on that curve at `m.level_db`.
pub fn comp_out_db(c: &Comp, m: &FxMeter) -> f32 {
    // The meter has the mix in it.
    let wet = if c.mix > 0.0 { 20.0 * hi((db2lin(m.change_db) - 1.0 + c.mix) / c.mix, 1e-6).log10() } else { 0.0 };
    out_db(c, m.level_db, wet, m.gain_db)
}

/// How wide the bend at the threshold is, dB: a style can make it wider than `knee_db`.
pub fn comp_knee_db(c: &Comp) -> f32 {
    2.0 * Law::of(c).half
}

/// How much louder or quieter the side chain hears each frequency, dB.
pub fn comp_hears_db(c: &Comp, hz: &[f32]) -> Vec<f32> {
    let (mut filters, on) = ([Biquad::default(); 3], filters_on(c));
    set_filters(c, &mut filters);
    hz.iter().map(|&hz| filters.iter().zip(on).map(|(f, on)| if on { f.gain_db(hz) } else { 0.0 }).sum()).collect()
}

fn out_db(c: &Comp, in_db: f32, change_db: f32, auto_db: f32) -> f32 {
    in_db + 20.0 * (1.0 - c.mix + c.mix * db2lin(change_db + c.makeup_db + auto_db)).log10()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Character;

    const STYLES: [CompStyle; 8] = {
        use CompStyle::*;
        [Clean, Classic, Opto, Vocal, Mastering, Bus, Punch, Pumping]
    };

    /// No make-up, a hard 4:1.
    fn plain(style: CompStyle) -> Comp {
        Comp { style, threshold_db: -30.0, ratio: 4.0, knee_db: 0.0, attack_ms: 5.0, release_ms: 100.0, makeup_db: 0.0, ..Comp::default() }
    }

    /// Runs `x` through, with the settings each frame starts with. Returns the output and every frame's meters.
    fn run(x: &[f32], mut c: impl FnMut(usize) -> (Comp, Option<Part>)) -> (Vec<f32>, Vec<FxMeter>) {
        let (mut st, mut y) = (CompState::default(), x.to_vec());
        let meters = y.as_chunks_mut::<FRAME>().0.iter_mut().enumerate().map(|(i, f)| {
            let mut m = FxMeter::default();
            let (c, listen) = c(i);
            st.run(&c, listen, f, &mut m);
            m
        });
        let meters = meters.collect();
        (y, meters)
    }

    fn just(x: &[f32], c: Comp) -> Vec<f32> {
        run(x, |_| (c, None)).0
    }

    /// A sine at each level (dBFS peak) for its time in seconds.
    fn sine(hz: f32, parts: &[(f32, f32)]) -> Vec<f32> {
        let level = parts.iter().flat_map(|&(db, s)| std::iter::repeat_n(db2lin(db), (s * SR) as usize));
        level.enumerate().map(|(i, a)| a * (i as f64 * hz as f64 / SR as f64 * std::f64::consts::TAU).sin() as f32).collect()
    }

    /// Something like a voice: notes with harmonics, breaks and hiss.
    fn voice(secs: f32) -> Vec<f32> {
        let mut seed = 1u32;
        (0..(secs * SR) as usize)
            .map(|i| {
                let t = i as f32 / SR;
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let hiss = (seed >> 8) as f32 / 8_388_608.0 - 1.0;
                let beat = (t * 2.3).fract();
                let env = if beat < 0.7 { (beat * 60.0).min(1.0) * (-2.5 * beat).exp() } else { 0.0 };
                let hz = 110.0 + 60.0 * (t * 0.7).floor();
                let tone = (1..12).map(|k| (std::f32::consts::TAU * (hz * k as f32 * t).fract()).sin() / k as f32).sum::<f32>();
                0.5 * env * (tone + 0.1 * hiss) + 1e-4 * hiss
            })
            .collect()
    }

    /// A held note with a tremolo.
    fn sung(secs: f32) -> Vec<f32> {
        let part = |hz: f32, db: f32| sine(hz, &[(db, secs)]);
        let (a, b, c) = (part(150.0, -12.0), part(300.0, -15.0), part(1950.0, -30.0));
        (0..a.len()).map(|i| (a[i] + b[i] + c[i]) * (1.0 + 0.3 * (i as f32 * 5.0 * std::f32::consts::TAU / SR).sin())).collect()
    }

    fn raw(path: &str) -> Vec<f32> {
        std::fs::read(path).unwrap().as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt() as f32
    }

    /// What isn't the tone, against the tone, dB. Whole periods only.
    fn residue(y: &[f32], hz: f32) -> f32 {
        let (mut s, mut c) = (0.0f64, 0.0f64);
        let w = hz as f64 / SR as f64 * std::f64::consts::TAU;
        for (i, y) in y.iter().enumerate() {
            s += *y as f64 * (i as f64 * w).sin();
            c += *y as f64 * (i as f64 * w).cos();
        }
        let n = y.len() as f64 / 2.0;
        let (s, c) = (s / n, c / n);
        let left: f64 = y.iter().enumerate().map(|(i, y)| (*y as f64 - s * (i as f64 * w).sin() - c * (i as f64 * w).cos()).powi(2)).sum();
        10.0 * (left / n / (s * s + c * c)).log10() as f32
    }

    /// The compressor up to 0.13.
    fn old(c: &Comp, x: &mut [f32], gr_db: &mut f32) {
        let (att, rel) = (coef(c.attack_ms), coef(c.release_ms));
        let slope = 1.0 - 1.0 / c.ratio.max(1.0);
        for s in x.iter_mut() {
            let over = 20.0 * s.abs().max(1e-6).log10() - c.threshold_db;
            let knee = c.knee_db;
            let target = if over <= -knee / 2.0 {
                0.0
            } else if over >= knee / 2.0 {
                over * slope
            } else {
                slope * (over + knee / 2.0).powi(2) / (2.0 * knee)
            };
            let k = if target > *gr_db { att } else { rel };
            *gr_db = target + k * (*gr_db - target);
            *s *= db2lin(c.makeup_db - *gr_db);
        }
    }

    #[test]
    fn clean_sounds_like_0_13() {
        let x = voice(4.0);
        for (threshold_db, ratio, attack_ms, release_ms, makeup_db) in [(-24.0, 3.0, 5.0, 120.0, 4.0), (-35.0, 8.0, 0.5, 40.0, 12.0), (-50.0, 20.0, 0.1, 10.0, 0.0), (-30.0, 4.0, 80.0, 20.0, 6.0)] {
            let c = Comp { threshold_db, ratio, attack_ms, release_ms, makeup_db, ..Comp::default() };
            let (mut want, mut gr) = (x.clone(), 0.0);
            old(&c, &mut want, &mut gr);
            let diff: Vec<f32> = just(&x, c).iter().zip(&want).map(|(a, b)| a - b).collect();
            let db = 20.0 * rms(&diff).log10();
            println!("threshold {threshold_db} ratio {ratio} attack {attack_ms} release {release_ms}: {db:.1} dB");
            assert!(db < -95.0, "{c:?}: {db}");
        }
    }

    #[test]
    fn a_steady_level_lands_on_the_curve() {
        let mut worst = 0.0f32;
        let tones = [-66.0, -52.0, -40.0, -31.0, -28.0, -20.0, -8.0, -1.0].map(|db| (db, sine(1000.0, &[(db, 3.0)])));
        for style in STYLES {
            let c = plain(style);
            let others = [
                c,
                Comp { knee_db: 12.0, makeup_db: 3.0, ..c },
                Comp { ratio: 100.0, range_db: 9.0, ..c },
                Comp { lift_db: 12.0, threshold_db: -20.0, ..c },
                Comp { mix: 0.4, auto_gain: true, lift_db: 6.0, ..c },
                Comp { rms: 1.0, auto_release: true, hold_ms: 20.0, lookahead_ms: 3.0, ..c },
            ];
            for (n, c) in others.into_iter().enumerate() {
                // Clean rides a sine. A square wave has one level (and an average 3 dB over its sine's).
                let square = style == CompStyle::Clean && c.rms == 0.0;
                if style == CompStyle::Clean && !square {
                    continue;
                }
                for (db, x) in &tones {
                    let (db, mut x) = (*db, x.clone());
                    if square {
                        x.iter_mut().for_each(|s| *s = db2lin(db).copysign(*s + 1e-9));
                    }
                    let (y, m) = run(&x, |_| (c, None));
                    let tail = y.len() - 4800;
                    let got = db + 20.0 * (rms(&y[tail..]) / rms(&x[tail..])).log10();
                    let (want, dot) = (comp_curve_db(&c, db), comp_out_db(&c, m.last().unwrap()));
                    worst = worst.max((got - want).abs()).max((got - dot).abs());
                    assert!((got - want).abs() < 0.1, "{style:?} {n} at {db}: {got} dB, the curve says {want}");
                    assert!((got - dot).abs() < 0.1, "{style:?} {n} at {db}: {got} dB, the dot says {dot}");
                }
            }
        }
        println!("worst {worst} dB");
    }

    #[test]
    fn auto_gain_gives_back_what_it_takes() {
        // The loud part's level, as the ear would judge it.
        let loud = |x: &[f32]| {
            let mut e: Vec<f32> = x.as_chunks::<4800>().0.iter().map(|x| rms(x).powi(2)).collect();
            e.sort_by(f32::total_cmp);
            10.0 * (e[e.len() / 2..].iter().sum::<f32>() / (e.len() - e.len() / 2) as f32).log10()
        };
        let mut x = voice(6.0);
        let to = db2lin(-22.0 - loud(&x));
        x.iter_mut().for_each(|s| *s *= to);
        for style in STYLES {
            for (threshold_db, ratio) in [(-24.0, 3.0), (-36.0, 4.0), (-30.0, 20.0)] {
                let c = Comp { threshold_db, ratio, auto_gain: true, ..plain(style) };
                let (y, m) = run(&x, |_| (c, None));
                let (off, by) = (loud(&y) + 22.0, m[9].gain_db);
                println!("{style:?} {threshold_db} {ratio}:1  {by:.1} dB back, {off:.1} dB off");
                assert!(by > 5.0 && off.abs() < 5.0, "{style:?} {threshold_db}: {by} dB back, {off} dB off");
                assert!(m.iter().all(|m| m.gain_db == by), "it must not pump");
            }
        }
    }

    #[test]
    fn styles_differ_as_named() {
        // Cut after a step up from silence, and ms until 63 % of it is gone after a short and a long note.
        let cut = |c: Comp, on: f32| {
            let quiet = db2lin(-70.0) / db2lin(-10.0);
            let x: Vec<f32> = sine(1000.0, &[(-10.0, 5.0)]).iter().enumerate().map(|(i, s)| if (i as f32) < on * SR { *s } else { s * quiet }).collect();
            let y = just(&x, c);
            // Each half wave's gain.
            y.as_chunks::<24>().0.iter().zip(x.as_chunks::<24>().0.iter()).map(|(y, x)| -20.0 * (rms(y) / rms(x)).log10()).collect::<Vec<f32>>()
        };
        let back = |c: Comp, on: f32| {
            let g = cut(c, on);
            let end = (on * 2000.0) as usize;
            g[end..].iter().position(|v| *v < 0.37 * g[end - 1]).unwrap_or(9999) as f32 / 2.0
        };
        let show: Vec<(CompStyle, [f32; 5], [f32; 2])> = STYLES
            .iter()
            .map(|&s| {
                let g = cut(plain(s), 4.0);
                (s, [0, 2, 6, 20, 200].map(|i| g[i]), [back(plain(s), 0.03), back(plain(s), 3.0)])
            })
            .collect();
        show.iter().for_each(|(s, g, b)| println!("{:<10} cut after 0/1/3/10/100 ms {:5.1} {:5.1} {:5.1} {:5.1} {:5.1}   back {:4.0} / {:4.0} ms", format!("{s:?}"), g[0], g[1], g[2], g[3], g[4], b[0], b[1]));
        let of = |s: CompStyle| show.iter().find(|v| v.0 == s).unwrap();
        // Punch lets the start through, and nothing about it depends on how long a note was.
        assert!(of(CompStyle::Punch).1[1] < 0.4 * of(CompStyle::Mastering).1[1]);
        assert!((of(CompStyle::Punch).2[1] / of(CompStyle::Punch).2[0]) < 1.4);
        // These go by how long it lasted.
        for s in [CompStyle::Classic, CompStyle::Opto, CompStyle::Mastering, CompStyle::Bus] {
            assert!(of(s).2[1] > 1.5 * of(s).2[0], "{s:?}");
        }
        // So does every other with the automatic release.
        for s in [CompStyle::Clean, CompStyle::Punch, CompStyle::Pumping] {
            let c = Comp { auto_release: true, ..plain(s) };
            assert!(back(c, 3.0) > 2.0 * back(c, 0.03), "{s:?}");
        }
        // Feedback: the more it takes off, the quicker. Two release stages: slowly at first.
        let soon = |s: CompStyle, ratio: f32| cut(Comp { ratio, ..plain(s) }, 1.0)[2] / (20.0 * (1.0 - 1.0 / ratio));
        assert!(soon(CompStyle::Classic, 50.0) > 1.5 * soon(CompStyle::Classic, 2.0) && soon(CompStyle::Mastering, 50.0) < 1.1 * soon(CompStyle::Mastering, 2.0));
        let kept = |s: CompStyle| cut(plain(s), 1.0)[2040] / cut(plain(s), 1.0)[1999];
        assert!(kept(CompStyle::Pumping) > 0.95 && kept(CompStyle::Punch) < 0.93, "{} {}", kept(CompStyle::Pumping), kept(CompStyle::Punch));
        // The release takes its time at any ratio.
        let fall = |ratio: f32| back(Comp { ratio, ..plain(CompStyle::Classic) }, 0.03);
        assert!((fall(50.0) / fall(2.0) - 1.0).abs() < 0.2, "{} {}", fall(50.0), fall(2.0));
        // These go half by the average, which short peaks hardly move.
        let ticks: Vec<f32> = sine(1000.0, &[(-10.0, 1.0)]).iter().enumerate().map(|(i, s)| if i % 480 < 48 { *s } else { 0.0 }).collect();
        let heard = |s: CompStyle| run(&ticks, |_| (plain(s), None)).1[99].level_db;
        for s in [CompStyle::Opto, CompStyle::Bus] {
            assert!(heard(s) < heard(CompStyle::Mastering) - 2.0, "{s:?}: {} {}", heard(s), heard(CompStyle::Mastering));
        }
        // Hold keeps the cut for its time, then lets go.
        for s in STYLES {
            let left = |hold_ms: f32, ms: usize| {
                let g = cut(Comp { hold_ms, ..plain(s) }, 3.0);
                g[6000 + 2 * ms] / g[5999]
            };
            assert!(left(100.0, 95) > 0.97 && left(0.0, 95) < 0.9 && left(100.0, 195) < 0.9, "{s:?}: {} {} {}", left(100.0, 95), left(0.0, 95), left(100.0, 195));
        }
    }

    #[test]
    fn smooth_styles_leave_a_low_note_clean() {
        for style in STYLES {
            let c = Comp { attack_ms: 1.0, release_ms: 50.0, ..plain(style) };
            let thd = [80.0, 120.0, 200.0].map(|hz| residue(&just(&sine(hz, &[(-10.0, 4.0)]), c)[144_000..], hz));
            println!("{:<10} 80/120/200 Hz: {:.0} {:.0} {:.0} dB", format!("{style:?}"), thd[0], thd[1], thd[2]);
            let most = match style {
                CompStyle::Clean => -30.0, // as in 0.13
                CompStyle::Classic => -40.0,
                CompStyle::Bus | CompStyle::Opto => -60.0,
                _ => -90.0,
            };
            assert!(thd.iter().all(|t| *t < most), "{style:?}: {thd:?}");
        }
    }

    #[test]
    fn lookahead_delays_by_exactly_its_time_and_catches_the_peak() {
        for style in STYLES {
            for ms in [0.0, 0.5, 1.37, 5.0, 10.0] {
                let c = Comp { lookahead_ms: ms, ..plain(style) };
                let n = (Fx::Comp(c).latency_ms() * 48.0).round() as usize;
                let mut x = vec![0.0; 4800];
                x[1000] = 0.001; // under the threshold: comes out as it went in
                let y = just(&x, c);
                assert_eq!(y.iter().position(|s| *s != 0.0), Some(1000 + n), "{style:?} {ms} ms");
                assert!((y[1000 + n] - 0.001).abs() < 1e-8);
            }
            // A sudden loud note: with lookahead it's already down when it comes.
            let x: Vec<f32> = sine(1000.0, &[(-90.0, 0.1), (-1.0, 0.3)]);
            let c = Comp { ratio: 100.0, attack_ms: 0.5, ..plain(style) };
            let over = |ms: f32| just(&x, Comp { lookahead_ms: ms, ..c })[4800..].iter().fold(0.0f32, |a, s| a.max(s.abs()));
            println!("{style:?}: loudest sample {:.1} dB, with lookahead {:.1} dB", 20.0 * over(0.0).log10(), 20.0 * over(5.0).log10());
            assert!(over(5.0) < 0.5 * over(0.0) || over(0.0) < db2lin(-24.0), "{style:?}");
            // A peak that's over before it comes out still meets the cut made for it.
            let x: Vec<f32> = sine(1000.0, &[(-90.0, 0.1), (-1.0, 0.001), (-90.0, 0.1)]);
            let y = just(&x, Comp { ratio: 100.0, attack_ms: 0.5, release_ms: 5.0, lookahead_ms: 10.0, ..plain(style) });
            let peak = y.iter().fold(0.0f32, |a, s| a.max(s.abs()));
            assert!(peak < db2lin(-20.0), "{style:?}: {} dB", 20.0 * peak.log10());
        }
    }

    /// Every setting, moved far.
    fn moves(c: Comp) -> Vec<(&'static str, Comp)> {
        let mut v = vec![
            ("threshold", Comp { threshold_db: -45.0, ..c }),
            ("ratio", Comp { ratio: 50.0, ..c }),
            ("knee", Comp { knee_db: 30.0, ..c }),
            ("range", Comp { range_db: 1.0, ..c }),
            ("lift", Comp { lift_db: 24.0, threshold_db: -10.0, ..c }),
            ("attack", Comp { attack_ms: 0.05, ..c }),
            ("release", Comp { release_ms: 5.0, ..c }),
            ("hold", Comp { hold_ms: 100.0, ..c }),
            ("lookahead", Comp { lookahead_ms: 7.3, ..c }),
            ("auto release", Comp { auto_release: true, ..c }),
            ("makeup", Comp { makeup_db: 12.0, ..c }),
            ("auto gain", Comp { auto_gain: true, ..c }),
            ("mix", Comp { mix: 0.0, ..c }),
            ("rms", Comp { rms: 1.0, ..c }),
            ("side chain low", Comp { sc_lo_hz: 1500.0, ..c }),
            ("side chain high", Comp { sc_hi_hz: 1000.0, ..c }),
            ("side chain bell", Comp { sc_bell_db: 24.0, sc_bell_hz: 300.0, ..c }),
            ("character", Comp { character: Character::Warm, ..c }),
            ("many", Comp { threshold_db: -58.0, ratio: 100.0, auto_gain: true, range_db: 48.0, hold_ms: 400.0, ..c }),
        ];
        v.extend(STYLES.map(|style| ("style", Comp { style, ..c })));
        v
    }

    /// The loudest thing above 10 kHz in any 5 ms: a click has some, a low note hasn't.
    fn fizz(y: &[f32]) -> f32 {
        let mut f = [Biquad::new(BandKind::LowCut, 10_000.0, 0.54, 0.0), Biquad::new(BandKind::LowCut, 10_000.0, 1.31, 0.0)];
        let hp: Vec<f32> = y.iter().map(|s| f.iter_mut().fold(*s, |s, f| f.run(s))).collect();
        20.0 * hp[4800..].chunks(240).map(rms).fold(1e-9f32, f32::max).log10()
    }

    #[test]
    fn moving_a_control_does_not_click() {
        let (tone, note) = (sine(220.0, &[(-8.0, 1.0)]), sung(1.0));
        for style in STYLES {
            for (soft, x) in [(false, &tone), (true, &tone), (true, &note)] {
                let a = Comp { attack_ms: if soft { 5.0 } else { 0.1 }, ..plain(style) };
                let as_is = fizz(&just(x, a));
                for (what, b) in moves(a) {
                    // There and back, off the frame of a zero crossing.
                    let y = run(x, |i| (if (41..83).contains(&i) { b } else { a }, None)).0;
                    let still = as_is.max(fizz(&just(x, b)));
                    let moved = fizz(&y);
                    assert!(moved < still.max(-60.0) + 3.0, "{style:?} attack {} {what}: {moved:.1} dB above 10 kHz, {still:.1} when still", a.attack_ms);
                }
                for part in [Part::Detector, Part::Removed] {
                    let alone = |c: Comp| fizz(&run(x, |_| (c, Some(part))).0);
                    let (y, still) = (run(x, |i| (a, (41..83).contains(&i).then_some(part))).0, as_is.max(alone(a)));
                    assert!(fizz(&y) < still.max(-60.0) + 3.0, "{style:?} {part:?}");
                    for (what, b) in moves(a) {
                        let moved = fizz(&run(x, |i| (if (41..83).contains(&i) { b } else { a }, Some(part))).0);
                        let still = still.max(alone(b));
                        assert!(moved < still.max(-60.0) + 3.0, "{style:?} {part:?} {what}: {moved:.1} dB above 10 kHz, {still:.1} when still");
                    }
                }
            }
        }
    }

    #[test]
    fn a_new_one_with_lookahead_starts_smoothly() {
        // From the top of the wave.
        let x = &sine(200.0, &[(-20.0, 0.1)])[60..][..9 * FRAME];
        let y = just(x, Comp { lookahead_ms: 8.0, threshold_db: 0.0, ..plain(CompStyle::Clean) });
        let step = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(y[0] > 0.09 && step(&y) < 1.1 * step(x), "starts at {}, steps of {}", y[0], step(&y));
        assert_eq!(y[2 * FRAME..], x[2 * FRAME - 384..y.len() - 384]);
    }

    #[test]
    fn a_switched_on_release_forgets_the_past() {
        // Loud, then under the threshold's reach with it off, then on again: nothing got louder, so nothing goes down.
        let x = sine(1000.0, &[(-4.0, 3.0), (-28.0, 2.0)]);
        for style in STYLES {
            let c = Comp { auto_release: true, release_ms: 300.0, ..plain(style) };
            let m = run(&x, |i| (Comp { style: if i > 480 { style } else { CompStyle::Clean }, auto_release: !(290..=480).contains(&i), ..c }, None)).1;
            let least = m[481..].iter().fold(0.0f32, |a, m| a.min(m.change_db));
            println!("{style:?} {:.1} then {least:.1}", m[480].change_db);
            assert!(least > m[480].change_db - 4.0, "{style:?}: {least} after {}", m[480].change_db);
        }
    }

    #[test]
    fn the_shortest_attack_is_its_own() {
        let first = |attack_ms: f32| rms(&just(&sine(6000.0, &[(-90.0, 0.1), (-1.0, 0.1)]), Comp { attack_ms, ..plain(CompStyle::Clean) })[4800..4824]);
        assert!(first(0.05) < 0.9 * first(0.1), "{} {}", first(0.05), first(0.1));
    }

    #[test]
    fn hold_lasts_while_another_control_moves() {
        let x = sine(1000.0, &[(-10.0, 1.0), (-70.0, 0.3)]);
        for style in STYLES {
            let c = Comp { hold_ms: 200.0, release_ms: 20.0, ..plain(style) };
            let m = run(&x, |i| (Comp { makeup_db: i as f32 * 0.01, ..c }, None)).1;
            assert!(m[118].change_db < 0.95 * m[99].change_db && m[129].change_db > 0.9 * m[99].change_db, "{style:?}: {} {} {}", m[99].change_db, m[118].change_db, m[129].change_db);
        }
    }

    #[test]
    fn hold_keeps_the_gain_still_through_a_wave() {
        for style in STYLES {
            for k in 0..20 {
                let (db, hz) = (-3.0 - 0.37 * k as f32, 100.0 + 20.0 * (k % 7) as f32);
                let c = Comp { attack_ms: 1.0, release_ms: 20.0, hold_ms: 10.0 + 7.0 * (k % 5) as f32, ..plain(style) };
                let left = residue(&just(&sine(hz, &[(db, 4.0)]), c)[96_000..], hz);
                assert!(left < -110.0, "{style:?} {hz} Hz at {db}: {left} dB");
            }
        }
    }

    #[test]
    fn vocals_timing_goes_by_the_sound_alone() {
        let crest = |c: Comp| {
            let mut st = CompState::default();
            voice(1.2).as_chunks_mut::<FRAME>().0.iter_mut().for_each(|x| st.run(&c, None, x, &mut FxMeter::default()));
            st.crest[0] / st.crest[1]
        };
        let c = plain(CompStyle::Vocal);
        let all = [c, Comp { rms: 1.0, ..c }, Comp { threshold_db: 0.0, ..c }].map(crest);
        assert!(all[0] > 4.0 && all == [all[0]; 3], "{all:?}");
    }

    #[test]
    fn far_settings_ease_in() {
        // From doing nothing to a lot, at the top of a wave.
        let x = sine(220.0, &[(-8.0, 0.6)]);
        for style in STYLES {
            let to = Comp { threshold_db: -58.0, ratio: 100.0, attack_ms: 0.05, ..plain(style) };
            let y = run(&x, |i| (if i < 41 { Comp { threshold_db: 0.0, ..to } } else { to }, None)).0;
            assert!(fizz(&y) < -66.0, "{style:?}: {} dB above 10 kHz", fizz(&y));
            // And half way through Punch's two stages into another style.
            let punch = Comp { attack_ms: 100.0, ..plain(CompStyle::Punch) };
            let y = run(&sine(220.0, &[(-50.0, 0.37), (-8.0, 0.6)]), |i| (Comp { style: if i < 41 { CompStyle::Punch } else { style }, ..punch }, None)).0;
            assert!(fizz(&y[14_000..]) < -78.0, "Punch to {style:?}: {} dB above 10 kHz", fizz(&y[14_000..]));
        }
    }

    #[test]
    fn switching_to_the_average_does_not_let_go() {
        // A sine reads the same by its peaks and by its average.
        for style in STYLES.into_iter().filter(|s| *s != CompStyle::Clean) {
            let c = plain(style);
            let m = run(&sine(1000.0, &[(-10.0, 2.0)]), |i| (Comp { rms: if i < 150 { 0.0 } else { 1.0 }, ..c }, None)).1;
            let (min, max) = m[140..].iter().fold((0.0f32, -99.0f32), |(a, b), m| (a.min(m.change_db), b.max(m.change_db)));
            assert!(max - min < 0.1, "{style:?}: {min} to {max}");
        }
    }

    #[test]
    fn listening_plays_the_parts() {
        let x = voice(2.0);
        for style in STYLES {
            let c = Comp { lookahead_ms: 2.0, mix: 0.7, character: Character::Warm, ..plain(style) };
            let (out, gone) = (just(&x, c), run(&x, |_| (c, Some(Part::Removed))).0);
            // What it does and what it took off add up to the (late) input.
            let left: Vec<f32> = (2 * FRAME..x.len()).map(|i| out[i] + gone[i] - x[i - 96]).collect();
            assert!(rms(&left) < 1e-6 && rms(&gone) > 0.01, "{style:?}: {} {}", rms(&left), rms(&gone));
        }
        let c = Comp { sc_lo_hz: 1000.0, lookahead_ms: 2.0, ..plain(CompStyle::Clean) };
        let heard = run(&sine(100.0, &[(-10.0, 1.0)]), |_| (c, Some(Part::Detector))).0;
        assert!((20.0 * rms(&heard[24_000..]).log10() + 53.0).abs() < 1.0, "a 100 Hz tone 40 dB down");
    }

    #[test]
    fn the_drawn_side_chain_is_what_it_hears() {
        let c = Comp { sc_lo_hz: 200.0, sc_hi_hz: 6000.0, sc_bell_hz: 1500.0, sc_bell_db: 9.0, sc_bell_q: 2.0, ..plain(CompStyle::Clean) };
        let hz = [100.0, 200.0, 1000.0, 1500.0, 6000.0, 12_000.0];
        for (hz, drawn) in hz.into_iter().zip(comp_hears_db(&c, &hz)) {
            let x = sine(hz, &[(-20.0, 1.0)]);
            let heard = run(&x, |_| (c, Some(Part::Detector))).0;
            let is = 20.0 * (rms(&heard[24_000..]) / rms(&x[24_000..])).log10();
            assert!((is - drawn).abs() < 0.1, "{hz} Hz: {is} dB, drawn {drawn}");
        }
    }

    #[test]
    fn its_filters_decide_what_it_hears() {
        let c = plain(CompStyle::Mastering);
        let q = std::f32::consts::FRAC_1_SQRT_2;
        for (c, f) in [
            (Comp { sc_lo_hz: 300.0, ..c }, Biquad::new(BandKind::LowCut, 300.0, q, 0.0)),
            (Comp { sc_hi_hz: 2000.0, ..c }, Biquad::new(BandKind::HighCut, 2000.0, q, 0.0)),
            (Comp { sc_bell_hz: 1000.0, sc_bell_db: -9.0, sc_bell_q: 2.0, ..c }, Biquad::new(BandKind::Bell, 1000.0, 2.0, -9.0)),
        ] {
            for hz in [100.0, 1000.0, 4000.0] {
                let (y, m) = run(&sine(hz, &[(-6.0, 1.0)]), |_| (c, None));
                let level = -6.0 + f.gain_db(hz);
                let out = 20.0 * (rms(&y[43_200..]) * 2f32.sqrt()).log10();
                // At 4 kHz the samples can miss the top of the wave by 0.3 dB.
                assert!((m[99].level_db - level).abs() < 0.3 && (out + 6.0 + (0.75 * (level + 30.0)).max(0.0)).abs() < 0.3, "{hz} Hz: hears {} dB, not {level}, {out} dB out", m[99].level_db);
            }
        }
    }

    #[test]
    fn broken_input_and_wild_settings_do_no_harm() {
        let mut seed = 7u32;
        let mut r = move |lo: f32, hi: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            lo + (hi - lo) * (seed >> 8) as f32 / 16_777_216.0
        };
        let (mut st, mut m) = (CompState::default(), FxMeter::default());
        let mut c = Comp::default();
        let clip = voice(3.0);
        for round in 0..20_000 {
            if round % 3 == 0 {
                c = Comp {
                    style: STYLES[r(0.0, 7.99) as usize],
                    threshold_db: r(-60.0, 0.0),
                    ratio: r(1.0, 10.0).powi(2),
                    knee_db: r(0.0, 40.0),
                    range_db: r(0.0, 60.0),
                    lift_db: r(-12.0, 24.0),
                    attack_ms: r(0.05, 15.0).powi(2),
                    release_ms: r(2.0, 50.0).powi(2),
                    hold_ms: r(-200.0, 500.0),
                    lookahead_ms: r(-5.0, 10.0),
                    auto_release: r(0.0, 1.0) < 0.5,
                    makeup_db: r(-12.0, 24.0),
                    auto_gain: r(0.0, 1.0) < 0.5,
                    mix: r(0.0, 1.5),
                    rms: r(-0.5, 1.0),
                    sc_lo_hz: r(-500.0, 2000.0),
                    sc_hi_hz: r(1000.0, 30_000.0),
                    sc_bell_hz: r(20.0, 20_000.0),
                    sc_bell_db: r(-24.0, 24.0),
                    sc_bell_q: r(0.1, 18.0),
                    character: Character::Clean,
                };
                if round % 50 == 0 {
                    (c.threshold_db, c.attack_ms, c.mix, c.sc_bell_q) = (f32::NAN, f32::INFINITY, f32::NAN, f32::NEG_INFINITY);
                }
            }
            let at = round * FRAME % (clip.len() - FRAME);
            let mut x = clip[at..at + FRAME].to_vec();
            let broken = round % 40 == 0;
            if broken {
                (x[3], x[200], x[300], x[301]) = (f32::NAN, f32::INFINITY, f32::MAX, f32::MIN_POSITIVE / 8.0);
            }
            let listen = [None, None, Some(Part::Detector), Some(Part::Removed)][round / 7 % 4];
            st.run(&c, listen, &mut x, &mut m);
            // A broken sample comes out broken, up to a lookahead later. Nothing else does.
            if round % 40 > 1 {
                let most = x.iter().fold(0.0, |a: f32, s| a.max(s.abs()));
                assert!(x.iter().all(|s| s.is_finite()) && most < 2000.0, "round {round}: {most} {c:?}");
            }
            assert!([m.change_db, m.level_db, m.gain_db, st.gr_db, st.lift_db].iter().all(|v| v.is_finite()), "round {round} {c:?}");
        }
    }

    #[test]
    fn silence_ends_at_rest() {
        for style in STYLES {
            let c = Comp { release_ms: 2500.0, rms: 0.5, lift_db: 12.0, auto_release: true, sc_lo_hz: 100.0, sc_bell_db: 6.0, ..plain(style) };
            let mut st = CompState::default();
            let mut m = FxMeter::default();
            sine(200.0, &[(-3.0, 2.0)]).as_chunks_mut::<FRAME>().0.iter_mut().for_each(|f| st.run(&c, None, f, &mut m));
            assert!(st.gr_db > 1.0);
            let c = Comp { release_ms: 200.0, ..c };
            (0..6000).for_each(|_| st.run(&c, None, &mut [0.0; FRAME], &mut m));
            let left = [st.gr_db, st.first_db, st.slow_db, st.lift_db, st.mean_sq, st.filters[0].z[0], st.filters[2].z[1]];
            assert_eq!(left, [0.0; 7], "{style:?}");
        }
    }

    /// What it costs by itself, per frame, against 0.13's: `cargo test --release comp_cost -- --ignored --nocapture`
    /// (`MC_F32`: another recording, raw 48 kHz f32, `MC_PACED=1`: with the pauses between frames live audio has).
    #[test]
    #[ignore]
    fn comp_cost() {
        let clip = std::env::var("MC_F32").map_or_else(|_| voice(5.0), |f| raw(&f));
        let paced = std::env::var_os("MC_PACED").is_some();
        let time = |name: &str, clip: &[f32], f: &mut dyn FnMut(&mut [f32])| {
            let per = if paced { 1 } else { 16 };
            let mut t: Vec<f32> = Vec::new();
            for x in clip.chunks_exact(FRAME * per).cycle().take(if paced { 300 } else { 1500 }) {
                let mut x = x.to_vec();
                if paced {
                    std::thread::sleep(std::time::Duration::from_millis(9));
                }
                let t0 = std::time::Instant::now();
                x.as_chunks_mut::<FRAME>().0.iter_mut().for_each(|x| f(x));
                t.push(t0.elapsed().as_secs_f32() * 1e6 / per as f32);
                std::hint::black_box(&x);
            }
            t.sort_by(f32::total_cmp);
            println!("{name:<24} {:6.2} us median {:6.2} us p10", t[t.len() / 2], t[t.len() / 10]);
        };
        let d = Comp::default();
        let mut gr = 0.0;
        time("0.13", &clip, &mut |x| old(&d, x, &mut gr));
        let new = |name: &str, clip: &[f32], c: Comp| {
            let (mut st, mut m) = (CompState::default(), FxMeter::default());
            time(name, clip, &mut |x| st.run(&c, None, x, &mut m));
        };
        new("now", &clip, d);
        new("at rest (quiet sound)", &sine(300.0, &[(-50.0, 2.0)]), d);
        new("silence", &[0.0; 48_000], d);
        if paced {
            return;
        }
        for style in STYLES {
            new(&format!("{style:?}"), &clip, Comp { style, ..d });
        }
        let more = moves(d).into_iter().take(17).filter(|(n, _)| !["threshold", "ratio", "knee", "range", "attack", "release", "makeup"].contains(n));
        more.for_each(|(name, c)| new(&format!("Clean + {name}"), &clip, c));
        new("everything", &clip, Comp { lift_db: 6.0, hold_ms: 5.0, lookahead_ms: 5.0, auto_release: true, auto_gain: true, mix: 0.5, rms: 0.5, sc_lo_hz: 100.0, sc_hi_hz: 9000.0, sc_bell_db: 3.0, ..d });
    }

    /// Runs only the compressor, for comparisons: each line of the file `MC_JOBS` is `in.f32|out.f32|(style: Opto)`, raw
    /// 48 kHz f32 files and the settings in RON.
    #[test]
    #[ignore]
    fn comp_files() {
        for job in std::fs::read_to_string(std::env::var("MC_JOBS").unwrap()).unwrap().lines() {
            let [from, to, c] = job.split('|').collect::<Vec<_>>()[..] else { panic!("{job}") };
            let mut x = raw(from);
            x.resize(x.len().next_multiple_of(FRAME), 0.0);
            let y = just(&x, ron::from_str(c).unwrap());
            std::fs::write(to, y.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
    }
}
