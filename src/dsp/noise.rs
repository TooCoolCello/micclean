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
/// Frames without a voice or a note until DeepFilterNet may leave out work on what it takes for noise:
/// any sooner and soft notes start late.
const IDLE: u32 = 100;
/// Frames in which nothing stood out until it doesn't run at all. Any sooner and it hears more of the
/// odd louder frame than of the room, and is slow to know a voice after that.
const STILL: u32 = 10;
/// How far down an empty room goes at least, dB.
const EMPTY_DB: f32 = 30.0;

pub struct Noise {
    rnn: Rnn,
    pub(super) dfn: Dfn,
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
        let vad = if light {
            let shape = |x: &Bins, y: &mut Bins, vad| {
                guard.hear(&now, vad, x);
                guard.run(&now, x, y, meters);
            };
            self.rnn.process(&input, shape, &mut wet)
        } else {
            self.rnn.voice(&input)
        };

        if heard && (deep || self.deep_mix > 0.0) {
            self.dfn.level = gain;
            let x = self.dfn.take(&input);
            if !light {
                guard.hear(&now, vad, x);
            }
            let vad = guard.vad;
            self.dfn.hold = guard.age <= 5;
            self.dfn.skip = guard.idle > IDLE && vad < 0.3 && f0.is_none();
            self.dfn.rest = guard.still > STILL && !light;
            let used = self.deep_mix.max(deep_to) > 0.0;
            let mut full = [0.0; FRAME];
            self.dfn.put(|x, y, _| if used { guard.run(&now, x, y, meters) }, &mut full);
            for (i, (w, f)) in wet.iter_mut().zip(&full).enumerate() {
                let m = self.deep_mix + (deep_to - self.deep_mix) * i as f32 / FRAME as f32;
                *w = *w * (1.0 - m) + f * m;
            }
            self.deep_run = self.deep_run.saturating_add(1);
        } else {
            self.deep_run = 0;
        }
        let vad = if heard { guard.vad } else { vad };
        // the guard's note is an old one while noise removal is off
        self.level.learn(vad >= 0.6 || (on && guard.f0 > 0.0), &input);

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
            self.voice += (now - self.voice) / self.frames;
        }
    }

    fn gain(&mut self, p: &Params) -> f32 {
        let want = if p.denoise_auto_level { (VOICE_DB - 10.0 * (self.voice + 1e-12).log10()).clamp(-10.0, 40.0) } else { p.denoise_level_db };
        // 10 dB a second
        self.gain_db += (want - self.gain_db).clamp(-0.1, 0.1);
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

/// How long a pitch has to last to be a held note, frames.
const HELD: u32 = 12;
/// From how long a note is surely sung, frames, and as long again until it's guarded in full.
const SUNG: u32 = 30;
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
    /// For how many frames nobody has said or sung anything, how much this is only the room (0 to 1),
    /// and for how many frames next to nothing has stood out of it.
    idle: u32,
    empty: f32,
    still: u32,
    /// What each of the `PARTS` averages (dB), and for how many frames all of them have stayed near
    /// that without a pitch. The voice detector takes some steady hiss for a voice for good, so then
    /// it isn't believed: `vad` is what's left of it.
    even: [f32; PARTS.len()],
    steady: u32,
    vad: f32,
    /// The voice detector's last peak, falling: a whisper keeps it jumping, clicks and hum don't.
    hint: f32,
    /// How much of the noise removal each bin gets, and the settings it was worked out from.
    amount: [f32; BINS],
    amount_for: [f32; 6],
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
            idle: 0,
            empty: 0.0,
            still: 0,
            even: [-60.0; PARTS.len()],
            steady: 0,
            vad: 0.0,
            hint: 0.0,
            amount: [1.0; BINS],
            amount_for: [1.0; 6],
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
        // A muted mic sends zeros: that isn't the room.
        let silent = self.power.iter().all(|p| *p < 1e-15);
        if !silent && self.seen == 0 && self.room[1] == 0.0 {
            self.room = self.power;
        }
        let f0 = self.follow(now.pitch);
        let (mut near, mut from) = (f0.is_none(), 3);
        for (even, to) in self.even.iter_mut().zip(PARTS) {
            let off = 10.0 * (self.power[from..to].iter().sum::<f32>() / (to - from) as f32 + 1e-18).log10() - *even;
            *even += 0.05 * off;
            near &= off.abs() < 5.0;
            from = to;
        }
        self.steady = if near { (self.steady + 1).min(100) } else { self.steady.saturating_sub(20) };
        self.vad = if self.steady < 50 { vad } else { 0.0 };
        let vad = self.vad;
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
            if self.cost < 0.06 && loud > 30.0 * room {
                self.run = self.run.max(HELD);
            }
        }
        self.hint = vad.max(self.hint * 0.97);
        let held = self.miss <= 5 && self.run >= HELD && self.latched;
        if vad < 0.3 && !held && !silent {
            self.seen = self.seen.saturating_add(1);
            // half a second or so, and slower while something has a pitch
            let step = (1.0 / self.seen as f32).max(0.02) * if (f0.is_some() || self.hint > 0.15) && self.seen > 20 { 0.1 } else { 1.0 };
            for (r, p) in self.room.iter_mut().zip(&self.power) {
                // a noise's mean in dB is 2.5 dB under its mean
                *r *= exp2(step * log2((p + 1e-18) * 1.78 / (*r + 1e-18)));
            }
        }
        self.age = if held && f0.is_some() { 0 } else { self.age.saturating_add(1) };
        self.f0 = f0.filter(|_| held).unwrap_or(0.0);
        self.idle = if vad < 0.3 && self.miss > 5 { self.idle.saturating_add(1) } else { 0 };
        let out = if self.idle > IDLE { self.stands_out(now.pitch) } else { 1.0 };
        self.empty = (self.empty + 0.1).min(1.0 - out);
        self.still = if out < 0.4 { self.still.saturating_add(1) } else { 0 };
    }

    /// How far something stands out of the room's noise: 0 not at all, 1 clearly.
    fn stands_out(&self, pitch: &Pitch) -> f32 {
        // the pitch of a soft note shows before the note does
        if pitch.costs[YIN_TMIN..=YIN_TMAX].iter().any(|c| *c < 0.5) {
            return 1.0;
        }
        let (now, room) = (&self.power, &self.room);
        let mut most = 0.0f32;
        let mut from = 3;
        for to in PARTS {
            let over: f32 = now[from..to].iter().zip(&room[from..to]).map(|(p, r)| p / (r + 1e-18)).sum();
            most = most.max(over / (to - from) as f32 / 1.6);
            from = to;
        }
        for (p, r) in now[3..TOP].windows(3).zip(room[3..TOP].windows(3)) {
            most = most.max((p[0] + p[1] + p[2]) / (r[0] + r[1] + r[2] + 1e-18) / 5.0);
        }
        (most - 1.0).clamp(0.0, 1.0)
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
        // from 6 dB on. A long one can be heard sinking by less: from 0.5 and 1 dB once it's sung.
        let lost = 10.0 * (asked / made).log10();
        let sung = ((self.run as f32 - SUNG as f32) / SUNG as f32).clamp(0.0, 1.0);
        let (from, over) = (3.0 - 2.5 * sung, 3.0 - 2.5 * sung);
        let by = strength * ((lost - from) / over).clamp(0.0, 1.0);
        if by > 0.0 {
            for (f, w) in floor.iter_mut().zip(want) {
                *f = f.max(w * by);
            }
        }
    }

    /// `x` is the frame's spectrum, `y` the engine's version of it. After `hear`, and twice while one
    /// engine takes over from the other.
    fn run(&mut self, now: &Now, x: &Bins, y: &mut Bins, meters: &mut Meters) {
        let p = now.p;
        // between words, what the engine turned down goes down as many times over again
        let strict = p.denoise_strict * (self.idle as f32 / 10.0).min(1.0);
        if strict > 0.0 {
            for (y, x) in y.iter_mut().zip(&self.power) {
                let left = (y.norm_sqr() / (x + 1e-18) + 1e-12).min(1.0);
                *y *= exp2(0.5 * strict * log2(left));
            }
        }
        // an engine now and then takes a swelling fan for something
        if self.empty > 0.0 {
            let most = db2lin(-2.0 * EMPTY_DB * self.empty);
            for (y, x) in y.iter_mut().zip(&self.power) {
                *y *= (most * x / (y.norm_sqr() + 1e-18)).min(1.0).sqrt();
            }
        }
        let limit = if p.denoise_limit_db < 60.0 { db2lin(-p.denoise_limit_db) } else { 0.0 };
        let mut floor = [limit; BINS];
        if self.f0 > 0.0 && p.denoise_guard > 0.0 {
            self.note(y, p.denoise_guard, &mut floor);
        } else {
            self.was.fill(0.0);
        }
        // a second without a pitch, and still something like a voice
        let whisper = if self.miss > 100 { ((self.hint - 0.2) / 0.3).clamp(0.0, 1.0) } else { 0.0 };
        let all = p.denoise_guard * if now.keep { 1.0 } else { whisper };
        if all > 0.0 {
            for (i, f) in floor.iter_mut().enumerate() {
                *f = f.max(all * self.wiener(i));
            }
        }
        if limit > 0.0 || self.f0 > 0.0 || all > 0.0 {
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
            let was = meters.cut.0[i].max(0.0);
            meters.cut.0[i] = was + (cut - was) * 0.2;
            let loudest = self.room[from..to].iter().fold(0.0f32, |m, r| m.max(*r));
            meters.room.0[i] = 10.0 * (loudest + 1e-14).log10() + ROOM_DB;
        }
    }
}

/// From the engines' spectra to the scale of `Meters::spec_in`, for noise.
const ROOM_DB: f32 = 11.5;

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
