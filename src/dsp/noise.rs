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
    dump: f32,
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
            dump: k("dump", 0.0),
        };
        Self { k, room: [0.0; BINS], seen: 0, period: 0.0, run: 0, miss: 99, latched: false, f0: 0.0, age: 99 }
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
        let Some(t) = tau else {
            self.miss += 1;
            if self.miss > 5 {
                (self.period, self.run, self.latched) = (0.0, 0, false);
            }
            return None;
        };
        // a parabola through the dip: a whole-sample period is 3% off at 500 Hz
        let bend = if t < YIN_TMAX { (0.5 * (c[t - 1] - c[t + 1]) / (c[t - 1] - 2.0 * c[t] + c[t + 1]).max(1e-9)).clamp(-0.5, 0.5) } else { 0.0 };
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
        }
        let held = self.miss <= 5 && self.run >= self.k.start as u32 && self.latched;
        if vad < 0.3 && !held {
            self.seen += 1;
            let step = (1.0 / self.seen as f32).max(0.02) * if f0.is_some() && self.seen > 20 { 0.1 } else { 1.0 };
            for (r, p) in self.room.iter_mut().zip(&power) {
                *r += step * (p - *r);
            }
        }
        match f0 {
            Some(f0) if held => (self.f0, self.age) = (f0, 0),
            _ => self.age += 1,
        }
        if self.age > 5 || self.k.comb == 0.0 {
            return;
        }
        for i in 0..400 {
            let f = i as f32 * BIN;
            if (f - (f / self.f0).round().max(1.0) * self.f0).abs() <= (0.012 * f).max(60.0) {
                let xi = (power[i] / (self.k.over * self.room[i] + 1e-18) - 1.0).max(0.0);
                let g = xi / (1.0 + xi);
                if y[i].norm_sqr() < g * g * power[i] {
                    y[i] = x[i] * g;
                }
            }
        }
    }
}
