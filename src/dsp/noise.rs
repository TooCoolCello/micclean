//! Noise removal: the engines, the level they hear the voice at, and the guard that keeps held notes.

use super::analysis::{Match, Pitch, YIN_TMAX, YIN_TMIN};
use super::{Denoiser, FRAME, Meters, Params};
use crate::dfn::Dfn;
use nnnoiseless::DenoiseState;
use realfft::num_complex::Complex32;

const BINS: usize = FRAME + 1;
/// Hz between two bins.
const BIN: f32 = 50.0;

/// EXPERIMENTS ONLY.
fn k(name: &str, d: f32) -> f32 {
    #[cfg(test)]
    if let Ok(v) = std::env::var(format!("K_{name}")) {
        return v.parse().unwrap();
    }
    let _ = name;
    d
}

pub struct Noise {
    rnn: Box<DenoiseState<'static>>,
    dfn: Dfn,
    /// The raw frame, late by the one frame the engines are.
    dry: [f32; FRAME],
    mix: f32,
    /// How much of the denoised sound is DeepFilterNet's (it fades in and out over a frame) and how
    /// many frames it has run in a row.
    pub(super) deep_mix: f32,
    pub(super) deep_run: u32,
    pitch: Pitch,
    guard: Guard,
}

impl Default for Noise {
    fn default() -> Self {
        Self {
            rnn: DenoiseState::new(),
            dfn: Dfn::new(),
            dry: [0.0; FRAME],
            mix: 1.0,
            deep_mix: 0.0,
            deep_run: 0,
            pitch: Pitch::default(),
            guard: Guard::default(),
        }
    }
}

impl Noise {
    /// A held note, by the tracker the gate goes by.
    pub fn singing(&self) -> bool {
        self.pitch.singing()
    }

    /// Cleans `x`, one frame late, and leaves what it took out in `wet`. `class`: the last frame's
    /// learned sound. Returns how sure it is of a voice, 0 to 1.
    pub fn run(&mut self, p: &Params, class: Option<Match>, x: &mut [f32], wet: &mut [f32; FRAME], meters: &mut Meters) -> f32 {
        self.pitch.upto = self.guard.upto();
        self.pitch.narrow = p.denoise && !p.bypass && self.guard.k.bp > 0.0;
        let f0 = self.pitch.push(x);
        meters.pitch_hz = f0;

        // RNNoise always runs: its voice detector drives the gate with noise removal off too,
        // and its one-frame delay never comes and goes, so switching noise removal or Bypass
        // can't replay a stale frame or skip one. Off just mixes in none of its output.
        let mut inp = [0.0; FRAME];
        for (i, s) in x.iter().enumerate() {
            inp[i] = s * 32768.0; // RNNoise wants i16-scaled floats
        }
        let vad = self.rnn.process_frame(wet, &inp);
        wet.iter_mut().for_each(|s| *s /= 32768.0);

        self.deep_step(p, x, vad, wet);

        // Pitch decides before the denoised frame comes out, so this is a free 10 ms lookahead.
        // Learned sounds are matched after noise removal, so it goes by last frame's match.
        let singing = self.pitch.track(f0, vad >= p.vad_threshold);
        let protect = if singing || class == Some(Match::Keep) { p.sing_protect * (1.0 - self.deep_mix) } else { 0.0 };
        let target = if p.denoise && !p.bypass { p.denoise_strength * (1.0 - protect) } else { 0.0 };
        // Energy in vs out over the same (delayed) frame: what noise removal took away.
        let (mut e_in, mut e_out) = (1e-12f32, 1e-12f32);
        for (i, s) in x.iter_mut().enumerate() {
            let m = self.mix + (target - self.mix) * i as f32 / FRAME as f32;
            let dry = std::mem::replace(&mut self.dry[i], *s);
            *s = dry * (1.0 - m) + wet[i] * m;
            wet[i] = dry - *s; // what it took out, for `Listen::Denoise`
            e_in += dry * dry;
            e_out += *s * *s;
        }
        self.mix = target;
        let cut = (10.0 * (e_in / e_out).log10()).max(0.0);
        meters.denoise_db += (cut - meters.denoise_db) * 0.1;
        meters.vad = vad;
        vad
    }

    /// DeepFilterNet, when it's picked, in place of RNNoise's output in `wet`. Both are one frame
    /// late, so they line up. Its first frames after a pause still carry what it heard before it, so
    /// they're left out.
    fn deep_step(&mut self, p: &Params, x: &[f32], vad: f32, wet: &mut [f32; FRAME]) {
        let want = p.denoiser == Denoiser::DeepFilterNet && p.denoise && !p.bypass;
        if !want && self.deep_mix == 0.0 {
            self.deep_run = 0;
            return;
        }
        let mut out = [0.0; FRAME];
        let (guard, pitch) = (&mut self.guard, &self.pitch);
        self.dfn.skip = guard.k.skip > 0.0;
        self.dfn.level = guard.k.lift;
        self.dfn.hold = if guard.k.hold > 0.0 && guard.age <= 5 { guard.k.hold } else { 0.0 };
        self.dfn.process(x.first_chunk().expect("a whole frame"), |x, y, _| guard.shape(x, y, vad, pitch), &mut out);
        self.deep_run = self.deep_run.saturating_add(1);
        let target = if want && self.deep_run > 10 { 1.0 } else { 0.0 };
        for (i, (w, o)) in wet.iter_mut().zip(out.iter()).enumerate() {
            let m = self.deep_mix + (target - self.deep_mix) * i as f32 / FRAME as f32;
            *w = *w * (1.0 - m) + o * m;
        }
        self.deep_mix = target;
    }
}

struct K {
    skip: f32,
    lift: f32,
    over: f32,
    start: f32,
    keep: f32,
    comb: f32,
    over0: f32,
    ramp: f32,
    hold: f32,
    lo: f32,
    hi: f32,
    part: f32,
    fill: f32,
    w: f32,
    top: f32,
    geo: f32,
    sm: f32,
    over2: f32,
    start0: f32,
    snr0: f32,
    dip: f32,
    off: f32,
    cap: f32,
    hang: f32,
    harm: f32,
    harm1: f32,
    hmin: f32,
    bp: f32,
    offr: f32,
    clear: f32,
}

/// Keeps the harmonics of a held note at the level a Wiener filter would leave them, whatever the
/// engine thinks of them.
struct Guard {
    k: K,
    /// The room's power per bin, learned while there's no voice, and from how many frames.
    room: [f32; BINS],
    seen: u32,
    /// The note's period (0 = none), for how many frames it has run and been missing, and whether it
    /// has shown to be a voice.
    period: f32,
    run: u32,
    miss: u32,
    latched: bool,
    /// The held note's frequency and how many frames ago it was last heard.
    f0: f32,
    age: u32,
    snr: Box<[[f32; 13]; 400]>,
    was: [f32; 400],
    offavg: [f32; 5],
    clear: f32,
}

impl Default for Guard {
    fn default() -> Self {
        let k = K {
            skip: k("skip", 0.0),
            lift: super::db2lin(k("lift", 15.0)),
            over: k("over", 4.0),
            start: k("start", 12.0),
            keep: k("keep", 0.4),
            comb: k("comb", 1.0),
            over0: k("over0", 0.0),
            ramp: k("ramp", 10.0),
            hold: k("hold", 0.0),
            lo: k("lo", 0.0),
            hi: k("hi", 0.0),
            part: k("part", 0.0),
            fill: k("fill", 0.0),
            w: k("w", 60.0),
            top: k("top", 400.0),
            geo: k("geo", 0.0),
            sm: k("sm", 0.0),
            over2: k("over2", 2.0),
            start0: k("start0", 99.0),
            snr0: k("snr0", 30.0),
            dip: k("dip", 0.0),
            hang: k("hang", 5.0),
            harm: k("harm", 0.0),
            harm1: k("harm1", 3.0),
            hmin: k("hmin", 150.0),
            bp: k("bp", 1.0),
            offr: k("offr", 0.0),
            clear: k("clear", 9.0),
            off: k("off", 0.0),
            cap: k("cap", 0.0),
        };
        Self { k, room: [0.0; BINS], seen: 0, period: 0.0, run: 0, miss: 99, latched: false, f0: 0.0, age: 99, snr: Box::new([[0.0; 13]; 400]), was: [0.0; 400], offavg: [0.0; 5], clear: 9.0 }
    }
}

impl Guard {
    /// The longest period `follow` looks at.
    fn upto(&self) -> usize {
        if self.period > 0.0 { (self.period * 1.12).ceil() as usize + 1 } else { 0 }
    }

    /// Follows the pitch: a running note needs only a weak dip near its last period, a new one a
    /// clear one.
    fn follow(&mut self, pitch: &Pitch) -> Option<f32> {
        let c = &pitch.costs;
        let mut tau = None;
        if self.period > 0.0 {
            let (a, b) = ((self.period / 1.12) as usize, (self.period * 1.12).ceil() as usize);
            let at = (a.max(YIN_TMIN)..=b.min(YIN_TMAX)).min_by(|&a, &b| c[a].total_cmp(&c[b]));
            tau = at.filter(|&t| c[t] < self.k.keep);
        }
        if let Some(dip) = pitch.dip
            && tau.is_none_or(|t| c[t] > 0.15)
        {
            tau = Some(dip);
        }
        if tau.is_none() && self.k.dip > 0.0 && pitch.dip.is_none() && c[0] >= 0.0 {
            tau = (YIN_TMIN..YIN_TMAX).find(|&t| c[t] < self.k.dip && c[t] <= c[t - 1] && c[t] < c[t + 1]);
        }
        let Some(t) = tau else {
            self.miss += 1;
            if self.miss > 5 {
                (self.period, self.run, self.latched) = (0.0, 0, false);
            }
            return None;
        };
        // a parabola through the dip: a whole-sample period is 3% off at 500 Hz
        let bend = if t < YIN_TMAX { (0.5 * (c[t - 1] - c[t + 1]) / (c[t - 1] - 2.0 * c[t] + c[t + 1]).max(1e-9)).clamp(-0.5, 0.5) } else { 0.0 };
        self.clear = c[t];
        self.period = t as f32 + bend;
        (self.miss, self.run) = (0, self.run + 1);
        Some(16_000.0 / self.period)
    }

    /// `x` is the frame's spectrum, `y` the engine's version of it.
    fn shape(&mut self, x: &[Complex32; BINS], y: &mut [Complex32; BINS], vad: f32, pitch: &Pitch) {
        let power: [f32; BINS] = std::array::from_fn(|i| x[i].norm_sqr());
        if self.seen == 0 && self.room[1] == 0.0 {
            self.room = power;
        }
        let f0 = self.follow(pitch);
        let mut early = false;
        if let Some(f0) = f0 {
            let (mut sig, mut room) = (0.0, 0.0);
            for i in 0..100 {
                let f = i as f32 * BIN;
                if (f - (f / f0).round().max(1.0) * f0).abs() <= 60.0 {
                    sig += power[i];
                    room += self.room[i];
                }
            }
            self.latched |= vad >= 0.5 || sig > 10.0 * room;
            early = self.run >= self.k.start0 as u32 && self.clear < self.k.clear && sig > self.k.snr0 * room;
        }
        if early {
            self.run = self.run.max(self.k.start as u32);
        }
        let held = self.miss <= 5 && self.run >= self.k.start as u32 && self.latched;
        if vad < 0.3 && !held {
            self.seen += 1;
            let step = (1.0 / self.seen as f32).max(0.02) * if f0.is_some() && self.seen > 20 { 0.1 } else { 1.0 };
            for (r, p) in self.room.iter_mut().zip(&power) {
                if self.k.geo > 0.0 {
                    *r *= ((p + 1e-18) * self.k.geo / (*r + 1e-18)).powf(step);
                } else {
                    *r += step * (p - *r);
                }
            }
        }
        match f0 {
            Some(f0) if held => (self.f0, self.age) = (f0, 0),
            _ => self.age += 1,
        }
        if self.age > self.k.hang as u32 || self.k.comb == 0.0 {
            self.snr.as_flattened_mut().fill(0.0);
            self.was.fill(0.0);
            self.offavg.fill(0.0);
            return;
        }
        let over = if self.k.over0 > 0.0 { self.k.over + (self.k.over0 - self.k.over) * (1.0 - self.run as f32 / self.k.ramp).max(0.0) } else { self.k.over };
        // regions: 0-1k 1-2k 2-4k 4-8k 8-20k
        let region = |i: usize| match i {
            ..20 => 0,
            ..40 => 1,
            ..80 => 2,
            ..160 => 3,
            _ => 4,
        };
        let mut off = [[0.0f32; 2]; 5];
        if self.k.off > 0.0 && self.f0 > 170.0 {
            for i in 3..400 {
                let f = i as f32 * BIN;
                let h = (f / self.f0).round().max(1.0);
                if (f - h * self.f0).abs() > (0.3 * self.f0).max(60.0) {
                    off[region(i)][0] += power[i];
                    off[region(i)][1] += self.room[i];
                }
            }
        }
        let mut sure = [1.0f32; 5];
        if self.k.harm > 0.0 && self.f0 >= self.k.hmin {
            let mut e = [[1e-20f32, 0.0, 1e-20, 0.0]; 5];
            for i in 3..400 {
                let f = i as f32 * BIN;
                let d = (f - (f / self.f0).round().max(1.0) * self.f0).abs();
                let r = &mut e[region(i)];
                if d <= 0.2 * self.f0 {
                    r[0] += power[i];
                    r[1] += 1.0;
                } else if d >= 0.35 * self.f0 {
                    r[2] += power[i];
                    r[3] += 1.0;
                }
            }
            for (s, e) in sure.iter_mut().zip(e) {
                let q = (e[0] / e[1].max(1.0)) / (e[2] / e[3].max(1.0));
                *s = ((q - self.k.harm) / (self.k.harm1 - self.k.harm)).clamp(0.0, 1.0);
            }
        }
        let mut n = 0;
        let was = &mut self.offavg;
        let off = off.map(|[p, r]| {
            n += 1;
            if r > 0.0 {
                let now = p / r;
                let a = &mut was[n - 1];
                let q = if self.k.offr > 0.0 && *a > 0.0 { if now > self.k.offr * *a { now } else { 1.0 } } else { now };
                *a = if *a == 0.0 { now } else { *a + 0.1 * (now.min(4.0 * *a) - *a) };
                (self.k.off * q).max(1.0)
            } else {
                1.0
            }
        });
        let mut g = [0.0f32; 400];
        let mut sums = [[1e-20f32; 2]; 400];
        let mut of = [0usize; 400];
        for i in 0..self.k.top as usize {
            let f = i as f32 * BIN;
            let h = (f / self.f0).round().max(1.0);
            of[i] = if self.k.part == 1.0 { h as usize } else if self.k.part == 2.0 { (f / 500.0) as usize } else { 0 };
            if (f - h * self.f0).abs() <= (0.012 * f).max(self.k.w) {
                let xi = (power[i] / (over * self.room[i] * off[region(i)] + 1e-18) - 1.0).max(0.0);
                g[i] = xi / (1.0 + xi);
                if self.k.sm > 0.0 {
                    let d = (i as isize - (h * self.f0 / BIN).round() as isize + 6).clamp(0, 12) as usize;
                    let s = &mut self.snr[(h as usize).min(399)][d];
                    let now = power[i] / (self.room[i] + 1e-18);
                    *s = if *s == 0.0 { now } else { *s * self.k.sm + now * (1.0 - self.k.sm) };
                    g[i] = g[i].max(1.0 - self.k.over2 / *s);
                }
                sums[of[i]][0] += y[i].norm_sqr();
                sums[of[i]][1] += g[i] * g[i] * power[i];
            }
        }
        let mut scale = [1.0f32; 400];
        let mut of2 = [0usize; 400];
        if self.k.cap > 0.0 {
            let mut e = [[0.0f32; 2]; 400];
            for i in 0..400 {
                of2[i] = ((i as f32 * BIN / self.f0).round().max(1.0) as usize).min(399);
                if g[i] > 0.0 {
                    e[of2[i]][0] += g[i] * g[i] * power[i];
                    e[of2[i]][1] += y[i].norm_sqr();
                }
            }
            for h in 0..400 {
                let [f, m] = e[h];
                if f <= 0.0 {
                    self.was[h] *= 0.8;
                    continue;
                }
                // the note doesn't jump: what's louder than it just was is something else
                let lim = if self.was[h] > 0.0 { self.k.cap * self.was[h].max(m) } else { f };
                scale[h] = (lim / f).min(1.0).sqrt();
                self.was[h] = m.max(f.min(lim));
            }
        }
        for i in 0..self.k.top as usize {
            if g[i] > 0.0 {
                let w = if self.k.hi != self.k.lo {
                    let r = 10.0 * (sums[of[i]][0] / sums[of[i]][1]).log10();
                    ((self.k.hi - r) / (self.k.hi - self.k.lo)).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let g = g[i] * w * scale[of2[i]] * sure[region(i)];
                let e = y[i].norm_sqr();
                if e < g * g * power[i] {
                    if self.k.fill > 0.0 {
                        y[i] += x[i] * (g - (e / power[i]).sqrt());
                    } else {
                        y[i] = x[i] * g;
                    }
                }
            }
        }
    }
}
