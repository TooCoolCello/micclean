//! Noise removal: two engines to pick from, how loud they hear the voice, and what both leave to
//! this file: keeping held notes, and the controls. All of it in the engine's own spectrum, so it
//! adds nothing to its 10 ms of delay.

use super::analysis::{Match, Pitch, YIN_TMAX, YIN_TMIN};
use super::math::{db2lin, exp2, log2};
use super::{Denoiser, FRAME, Meters, Params, SPEC_BINS, SPEC_LO, SPEC_SPAN};
use crate::dfn::Dfn;
use crate::rnn::Rnn;
use realfft::num_complex::Complex32;
use std::ops::Range;

const BINS: usize = FRAME + 1;
/// Hz between two bins.
const BIN: f32 = 50.0;
type Bins = [Complex32; BINS];
/// Frames DeepFilterNet runs unheard after a pause: they still carry what it heard before it.
const WARM: u32 = 10;

/// EXPERIMENTS ONLY.
pub fn knob(i: usize, d: f32) -> f32 {
    static T: std::sync::LazyLock<Vec<Option<f32>>> = std::sync::LazyLock::new(|| (0..40).map(|i| std::env::var(format!("T{i}")).ok().map(|v| v.parse().unwrap())).collect());
    T[i].unwrap_or(d)
}

pub struct Noise {
    rnn: Rnn,
    dfn: Dfn,
    /// The raw frame, late by the one frame the engines are.
    dry: [f32; FRAME],
    /// Whether the cleaned sound is in, and whether that is DeepFilterNet's: 0 or 1, and it fades
    /// over a frame.
    mix: f32,
    pub(super) deep_mix: f32,
    /// How many frames DeepFilterNet has run in a row.
    pub(super) deep_run: u32,
    pitch: Pitch,
    level: Level,
    guard: Guard,
}

impl Default for Noise {
    fn default() -> Self {
        Self {
            rnn: Rnn::new(),
            dfn: Dfn::new(),
            dry: [0.0; FRAME],
            mix: 0.0,
            deep_mix: 0.0,
            deep_run: 0,
            pitch: Pitch::default(),
            level: Level::default(),
            guard: Guard::default(),
        }
    }
}

impl Noise {
    /// A held note, by the tracker the gate goes by.
    pub fn singing(&self) -> bool {
        self.pitch.singing()
    }

    /// Where the last chain's `Meters::denoise_level_db` was (audio restarted), so it picks up there.
    pub fn set_level(&mut self, db: f32) {
        self.level.set(db);
    }

    /// Cleans `x`, one frame late, and leaves what it took out in `taken`. `class`: the last frame's
    /// learned sound. `viz`: someone looks at the meters' spectra. Returns how sure it is of a voice,
    /// 0 to 1.
    pub fn run(&mut self, p: &Params, class: Option<Match>, viz: bool, x: &mut [f32], taken: &mut [f32; FRAME], meters: &mut Meters) -> f32 {
        let on = p.denoise && !p.bypass;
        let input: [f32; FRAME] = *x.first_chunk().expect("a whole frame");
        self.pitch.upto = self.guard.upto();
        self.pitch.narrow = on;
        let f0 = self.pitch.push(x);
        meters.pitch_hz = f0;

        // Which engines run: only the one that's heard, and both while one takes over. RNNoise's
        // voice detector always does, it drives the gate with noise removal off too.
        let deep = on && p.denoiser == Denoiser::DeepFilterNet;
        let deep_to = match on {
            true if deep && self.deep_run >= WARM => 1.0,
            true => 0.0,
            false => self.deep_mix,
        };
        let heard = on || self.mix > 0.0;
        let light = heard && self.deep_mix.min(deep_to) < 1.0;
        let gain = if on { self.level.gain(p) } else { 1.0 };
        meters.denoise_level_db = self.level.gain_db;
        let guard = &mut self.guard;
        let now = Now { p, pitch: &self.pitch, keep: class == Some(Match::Keep), viz };

        let mut wet = [0.0; FRAME];
        self.rnn.level = if knob(0, 0.0) > 0.0 { gain } else { 1.0 };
        let vad = if light { self.rnn.process(&input, |x, y, vad| guard.run(&now, true, vad, x, y, meters), &mut wet) } else { self.rnn.voice(&input) };

        if heard && (deep || self.deep_mix > 0.0) {
            self.dfn.level = gain;
            self.dfn.hold = guard.age <= 5;
            guard.busy = if vad >= knob(2, 0.3) || f0.is_some() || guard.miss <= 5 { 0 } else { guard.busy + 1 };
            self.dfn.skip = guard.busy > knob(1, 1e9) as u32;
            let used = self.deep_mix.max(deep_to) > 0.0;
            let mut full = [0.0; FRAME];
            self.dfn.process(&input, |x, y, _| if used { guard.run(&now, !light, vad, x, y, meters) }, &mut full);
            for (i, (w, f)) in wet.iter_mut().zip(&full).enumerate() {
                let m = self.deep_mix + (deep_to - self.deep_mix) * i as f32 / FRAME as f32;
                *w = *w * (1.0 - m) + f * m;
            }
            self.deep_run = self.deep_run.saturating_add(1);
        } else {
            self.deep_run = 0;
        }
        self.level.learn(vad >= 0.6 || guard.f0 > 0.0, &input);

        // Pitch decides before the denoised frame comes out, so this is a free 10 ms lookahead.
        self.pitch.track(f0, vad >= p.vad_threshold);
        let to = if on { 1.0 } else { 0.0 };
        // Energy in vs out over the same (delayed) frame: what noise removal took away.
        let (mut e_in, mut e_out) = (1e-12f32, 1e-12f32);
        for (i, s) in x.iter_mut().enumerate() {
            let m = self.mix + (to - self.mix) * i as f32 / FRAME as f32;
            let dry = std::mem::replace(&mut self.dry[i], *s);
            *s = dry * (1.0 - m) + wet[i] * m;
            taken[i] = dry - *s;
            e_in += dry * dry;
            e_out += *s * *s;
        }
        self.mix = to;
        self.deep_mix = if on { deep_to } else { 0.0 };
        let cut = (10.0 * (e_in / e_out).log10()).max(0.0);
        meters.denoise_db += (cut - meters.denoise_db) * 0.1;
        meters.vad = vad;
        vad
    }
}

/// How loud the voice is, learned while there is one, and how much louder the engines hear it for
/// that. They work best on a voice at about `VOICE_DB`; what comes out keeps its own level.
struct Level {
    /// Mean square, over how many frames (up to `MEMORY`).
    voice: f32,
    frames: f32,
    gain_db: f32,
}

const VOICE_DB: f32 = -10.0;
/// 3 s of voice.
const MEMORY: f32 = 300.0;

impl Default for Level {
    fn default() -> Self {
        // where Smart setup puts a voice, until there is one
        let mut s = Self { voice: 0.0, frames: 0.0, gain_db: 0.0 };
        s.set(16.0);
        s
    }
}

impl Level {
    fn set(&mut self, db: f32) {
        self.gain_db = if db.is_finite() { db.clamp(-10.0, 40.0) } else { 16.0 };
        self.voice = 10f32.powf((VOICE_DB - self.gain_db) / 10.0);
        self.frames = 50.0;
    }

    fn learn(&mut self, voiced: bool, x: &[f32; FRAME]) {
        let now = x.iter().map(|s| s * s).sum::<f32>() / FRAME as f32;
        if voiced && now.is_finite() {
            self.frames = (self.frames + 1.0).min(MEMORY);
            // far quieter than the voice so far: someone else's, or the end of a note
            let far = self.frames == MEMORY && now < 0.06 * self.voice;
            self.voice += (now - self.voice) / self.frames * if far { 0.1 } else { 1.0 };
        }
    }

    fn gain(&mut self, p: &Params) -> f32 {
        let want = if p.denoise_auto_level { (VOICE_DB - 10.0 * (self.voice + 1e-12).log10()).clamp(-10.0, 40.0) } else { p.denoise_level_db };
        let speed = knob(3, 0.05);
        self.gain_db += (want - self.gain_db).clamp(-speed, speed);
        db2lin(self.gain_db)
    }
}

/// What a frame comes with.
struct Now<'a> {
    p: &'a Params,
    pitch: &'a Pitch,
    /// It sounded like the learned voice a moment ago.
    keep: bool,
    viz: bool,
}

/// Most harmonics a note has: 70 Hz is the lowest, 20 kHz the highest looked at.
const HARMONICS: usize = 288;
const TOP: usize = 400;
/// The parts of the spectrum whose harmonics are believed or not on their own, up to these bins.
const PARTS: [usize; 5] = [20, 40, 80, 160, TOP];

/// Has the last word on what the engine made of a frame. It follows the pitch and learns the room's
/// noise; the harmonics of a held note stay at least at the level a Wiener filter would leave them,
/// whatever the engine thinks of them; and the controls are worked in.
struct Guard {
    /// The room's power per bin (what its hum and hiss average, in dB), learned while there's no
    /// voice, and from how many frames.
    room: [f32; BINS],
    seen: u32,
    power: [f32; BINS],
    /// The pitch: its period (0 = none), how well that repeats (0 = exactly), for how many frames it
    /// has run and been missing, and whether it has shown to be a voice.
    period: f32,
    cost: f32,
    run: u32,
    miss: u32,
    latched: bool,
    /// The held note's frequency (0 = none) and how many frames ago there was one.
    f0: f32,
    age: u32,
    /// How loud each harmonic of it came out last.
    was: [f32; HARMONICS],
    /// 0 to 1 while nobody has said or sung anything for a moment.
    quiet: f32,
    /// What `denoise_smooth` last left of each bin.
    left: [f32; BINS],
    /// How much of the noise removal each bin gets, and the settings it was worked out from.
    amount: [f32; BINS],
    amount_for: [f32; 6],
    busy: u32,
}

impl Default for Guard {
    fn default() -> Self {
        Self {
            room: [0.0; BINS],
            seen: 0,
            power: [0.0; BINS],
            period: 0.0,
            cost: 1.0,
            run: 0,
            miss: 99,
            latched: false,
            f0: 0.0,
            age: 99,
            was: [0.0; HARMONICS],
            quiet: 0.0,
            left: [0.0; BINS],
            amount: [1.0; BINS],
            amount_for: [1.0; 6],
            busy: 0,
        }
    }
}

/// The bins no more than `reach` Hz from harmonic `h`, and nearer to it than to the next one.
fn around(f0: f32, h: usize, reach: f32) -> Range<usize> {
    let h = h as f32;
    let (from, to) = ((h * f0 - reach).max((h - 0.5) * f0), (h * f0 + reach).min((h + 0.5) * f0));
    // the first one reaches down to 0
    let from = if h == 1.0 { f0 - reach } else { from };
    ((from.max(0.0) / BIN).ceil() as usize).min(TOP)..((to / BIN).ceil() as usize).min(TOP)
}

impl Guard {
    /// The longest period `follow` looks at.
    fn upto(&self) -> usize {
        if self.period > 0.0 { (self.period * 1.12).ceil() as usize + 1 } else { 0 }
    }

    /// Follows the pitch: a running one needs only a weak dip near its last period, a new one a
    /// clearer one. Its frequency, while it's there.
    fn follow(&mut self, pitch: &Pitch) -> Option<f32> {
        let c = &pitch.costs;
        let mut tau = None;
        if self.period > 0.0 {
            let (a, b) = ((self.period / 1.12) as usize, (self.period * 1.12).ceil() as usize);
            let at = (a.max(YIN_TMIN)..=b.min(YIN_TMAX)).min_by(|&a, &b| c[a].total_cmp(&c[b]));
            tau = at.filter(|&t| c[t] < 0.45);
        }
        if let Some(dip) = pitch.dip {
            if tau.is_none_or(|t| c[t] > 0.15) {
                tau = Some(dip);
            }
        } else if tau.is_none() {
            // with no clear dip every cost is there
            tau = (YIN_TMIN..YIN_TMAX).find(|&t| c[t] < 0.3 && c[t] <= c[t - 1] && c[t] < c[t + 1]);
        }
        let Some(t) = tau else {
            self.miss = self.miss.saturating_add(1);
            if self.miss > 5 {
                (self.period, self.run, self.latched) = (0.0, 0, false);
            }
            return None;
        };
        // a parabola through the dip: a whole-sample period is 3% off at 500 Hz
        let bend = if t < YIN_TMAX { (0.5 * (c[t - 1] - c[t + 1]) / (c[t - 1] - 2.0 * c[t] + c[t + 1]).max(1e-9)).clamp(-0.5, 0.5) } else { 0.0 };
        (self.cost, self.period) = (c[t], t as f32 + bend);
        (self.miss, self.run) = (0, self.run + 1);
        Some(16_000.0 / self.period)
    }

    /// Whether a note is held, and what the room sounds like. Once per frame.
    fn hear(&mut self, now: &Now, vad: f32, x: &Bins) {
        for (p, x) in self.power.iter_mut().zip(x) {
            *p = x.norm_sqr();
        }
        if self.seen == 0 && self.room[1] == 0.0 {
            self.room = self.power;
        }
        let start = (now.p.denoise_note_ms / 10.0).round() as u32;
        let f0 = self.follow(now.pitch);
        if let Some(f0) = f0 {
            let (mut loud, mut room) = (0.0, 0.0);
            for h in 1..=(5000.0 / f0) as usize + 1 {
                for i in around(f0, h, 60.0) {
                    loud += self.power[i];
                    room += self.room[i];
                }
            }
            self.latched |= vad >= 0.5 || loud > 10.0 * room;
            // one that rings out clearly counts almost at once
            if self.cost < 0.06 && loud > 30.0 * room && self.run + 11 >= start {
                self.run = self.run.max(start);
            }
        }
        let held = self.miss <= 5 && self.run >= start && self.latched;
        if vad < 0.3 && !held {
            self.seen = self.seen.saturating_add(1);
            // half a second or so, and slower while something has a pitch
            let step = (1.0 / self.seen as f32).max(0.02) * if f0.is_some() && self.seen > 20 { 0.1 } else { 1.0 };
            for (r, p) in self.room.iter_mut().zip(&self.power) {
                // a noise's mean in dB is 2.5 dB under its mean
                *r *= exp2(step * log2((p + 1e-18) * 1.78 / (*r + 1e-18)));
            }
        }
        self.age = if held && f0.is_some() { 0 } else { self.age.saturating_add(1) };
        self.f0 = f0.filter(|_| held).unwrap_or(0.0);
        self.quiet = if vad < 0.3 && self.miss > 5 { (self.quiet + 0.1).min(1.0) } else { 0.0 };
    }

    /// What a Wiener filter would leave of a bin.
    fn wiener(&self, i: usize) -> f32 {
        let snr = self.power[i] / (2.0 * self.room[i] + 1e-18) - 1.0;
        snr.max(0.0) / (1.0 + snr.max(0.0))
    }

    /// Raises `floor` to what the note's harmonics should have at least.
    fn note(&mut self, y: &Bins, strength: f32, floor: &mut [f32; BINS]) {
        // Where there's more between the harmonics than on them it's something else that's loud.
        let mut sure = [1.0f32; PARTS.len()];
        if self.f0 >= 150.0 {
            let mut from = 3;
            for (sure, to) in sure.iter_mut().zip(PARTS) {
                let (mut on, mut off) = ((1e-20, 0.0f32), (1e-20, 0.0f32));
                for i in from..to {
                    let at = i as f32 * BIN / self.f0;
                    let away = (at - (at + 0.5).floor().max(1.0)).abs();
                    let sum = if away <= 0.2 { &mut on } else if away >= 0.35 { &mut off } else { continue };
                    *sum = (sum.0 + self.power[i], sum.1 + 1.0);
                }
                let q = (on.0 / on.1.max(1.0)) / (off.0 / off.1.max(1.0));
                *sure = ((q - 1.5) / 1.5).clamp(0.0, 1.0);
                from = to;
            }
        }
        let mut want = [0.0f32; TOP];
        let (mut made, mut asked) = (1e-20f32, 1e-20f32);
        for h in 1..HARMONICS {
            let near = around(self.f0, h, (0.012 * h as f32 * self.f0).max(60.0));
            if near.start == TOP {
                self.was[h..].fill(0.0);
                break;
            }
            let (mut has, mut needs) = (0.0, 0.0);
            for i in near.clone() {
                want[i] = self.wiener(i);
                let e = y[i].norm_sqr();
                made += e;
                if want[i] > 0.0 {
                    has += e;
                    needs += want[i] * want[i] * self.power[i];
                }
            }
            asked += needs;
            if needs == 0.0 {
                self.was[h] *= 0.8;
                continue;
            }
            // a note doesn't jump: what's a lot louder than it just was is a key or a door
            let most = if self.was[h] > 0.0 { 2.5 * self.was[h].max(has) } else { needs };
            self.was[h] = has.max(needs.min(most));
            let scale = (most / needs).min(1.0).sqrt();
            for i in near {
                want[i] *= scale * sure[PARTS.iter().position(|to| i < *to).unwrap_or(0)];
            }
        }
        // Only a note the engine takes away needs keeping: nothing while it's within 3 dB, all of it
        // from 6 dB on.
        let lost = 10.0 * (asked / made).log10();
        let by = strength * ((lost - 3.0) / 3.0).clamp(0.0, 1.0);
        if by > 0.0 {
            for (f, w) in floor.iter_mut().zip(want) {
                *f = f.max(w * by);
            }
        }
    }

    /// `x` is the frame's spectrum, `y` the engine's version of it. `fresh`: its first time here (it
    /// comes twice while one engine takes over from the other).
    fn run(&mut self, now: &Now, fresh: bool, vad: f32, x: &Bins, y: &mut Bins, meters: &mut Meters) {
        let p = now.p;
        if fresh {
            self.hear(now, vad, x);
        }
        // what's left of a bin's power: twice as many dB off, slowly down
        let (strict, slow) = (p.denoise_strict * self.quiet, p.denoise_smooth);
        if strict > 0.0 || slow > 0.0 {
            let fall = if slow > 0.0 { exp2(-knob(4, 1.0) / slow) } else { 0.0 };
            for i in 0..BINS {
                let is = y[i].norm_sqr() / (self.power[i] + 1e-18) + 1e-12;
                let mut to = is.min(1.0) * exp2(strict * log2(is.min(1.0)));
                to = to.max(self.left[i] * fall);
                self.left[i] = to;
                if to < is || slow > 0.0 {
                    y[i] *= (to / is).sqrt();
                }
            }
        }
        let limit = if p.denoise_limit_db < 60.0 { db2lin(-p.denoise_limit_db) } else { 0.0 };
        let mut floor = [limit; BINS];
        if self.f0 > 0.0 && p.denoise_guard > 0.0 {
            self.note(y, p.denoise_guard, &mut floor);
        } else {
            self.was.fill(0.0);
        }
        if now.keep {
            for (i, f) in floor.iter_mut().enumerate() {
                *f = f.max(p.denoise_guard * self.wiener(i));
            }
        }
        if limit > 0.0 || self.f0 > 0.0 || now.keep {
            for i in 0..BINS {
                if y[i].norm_sqr() < floor[i] * floor[i] * self.power[i] {
                    y[i] = x[i] * floor[i];
                }
            }
        }
        let [a, b, c, d, e] = p.denoise_bands;
        let amount_for = [p.denoise_strength, a, b, c, d, e];
        if self.amount_for != amount_for {
            self.amount_for = amount_for;
            for (i, a) in self.amount.iter_mut().enumerate() {
                *a = p.denoise_strength * band_amount(&p.denoise_bands, i as f32 * BIN);
            }
        }
        if amount_for != [1.0; 6] {
            for i in 0..BINS {
                y[i] = x[i] + (y[i] - x[i]) * self.amount[i];
            }
        }
        if now.viz {
            self.show(y, meters);
        }
    }

    fn show(&self, y: &Bins, meters: &mut Meters) {
        meters.holding = self.f0 > 0.0;
        let bin = |i: usize| SPEC_LO * SPEC_SPAN.powf(i as f32 / SPEC_BINS as f32) / BIN;
        for i in 0..SPEC_BINS {
            let from = (bin(i) as usize).max(1);
            let to = (bin(i + 1) as usize).max(from + 1);
            let sum = |v: &mut dyn Iterator<Item = f32>| v.sum::<f32>() + 1e-14;
            let (before, after) = (sum(&mut self.power[from..to].iter().copied()), sum(&mut y[from..to].iter().map(|c| c.norm_sqr())));
            let cut = (10.0 * (before / after).log10()).clamp(0.0, 60.0);
            meters.cut.0[i] += (cut - meters.cut.0[i]) * 0.2;
            let loudest = self.room[from..to].iter().fold(0.0f32, |m, r| m.max(*r));
            meters.room.0[i] = 10.0 * (loudest + 1e-14).log10() + ROOM_DB;
        }
    }
}

/// From the engines' spectra to the scale of `Meters::spec_in`, for noise.
const ROOM_DB: f32 = 0.0;

/// Where `Params::denoise_bands` sit, Hz: rumble, lows, mids, presence, hiss.
pub const NOISE_BANDS: [f32; 5] = [80.0, 300.0, 1000.0, 4000.0, 12_000.0];

/// How much of noise removal `hz` gets: a line from each band's amount to the next one's.
pub fn band_amount(bands: &[f32; 5], hz: f32) -> f32 {
    let i = NOISE_BANDS.iter().position(|b| hz < *b).unwrap_or(5);
    if i == 0 || i == 5 {
        return bands[i.min(4)];
    }
    let at = (hz / NOISE_BANDS[i - 1]).ln() / (NOISE_BANDS[i] / NOISE_BANDS[i - 1]).ln();
    bands[i - 1] + (bands[i] - bands[i - 1]) * at
}
