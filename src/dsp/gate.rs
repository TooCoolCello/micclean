//! The voice gate and expander.

use super::analysis::Match;
use super::eq::BandKind;
use super::filter::Biquad;
use super::level::{mean_sq, rest};
use super::math::{db2lin, db2lin_fast, lin2db};
use super::params::{GateMode, Params};
use super::{FRAME, Meters, Part, SR};

/// The gate's running state.
pub struct GateState {
    /// Which part to hear by itself, and which that was last frame.
    pub listen: Option<Part>,
    was: Option<Part>,
    /// Left before it closes: frames, or samples in Level mode.
    hold: u32,
    gain: f32,
    /// Level mode: whether it's open, the peak it judges, and the highest of the last three
    /// times HELD samples.
    open: bool,
    env: f32,
    tops: [f32; 3],
    /// What narrows down the sound it judges, and where that's set.
    sc: [Biquad; 2],
    sc_hz: [f32; 2],
    /// Last frame's delay, and its sound, when that's kept.
    delay: usize,
    kept: bool,
    past: [f32; FRAME],
}

impl Default for GateState {
    fn default() -> Self {
        Self { listen: None, was: None, hold: 0, gain: 1.0, open: false, env: 0.0, tops: [0.0; 3], sc: Default::default(), sc_hz: [0.0; 2], delay: 0, kept: true, past: [0.0; FRAME] }
    }
}

/// In Voice mode, a sound that isn't your voice counts as at least this far under the
/// threshold: an expander turns it down well too, a gate all the way.
pub const NOT_VOICE_DB: f32 = 12.0;

/// Level mode's peak detector: it holds a peak for three to four times this long (over a period of
/// the lowest voice, so it doesn't follow the waveform), and how fast it falls then.
const HELD: usize = 240;
const FALL_MS: f32 = 5.0;

/// What the gate makes of a steady level while it's closed, dB in to dB out: its curve. It
/// opens over the threshold and closes the hysteresis under it. Level mode goes by peaks,
/// Voice mode by RMS, with a sound that isn't your voice at most NOT_VOICE_DB under the
/// threshold and a learned noise always at the floor.
pub fn gate_curve_db(p: &Params, in_db: f32) -> f32 {
    in_db + closed_db(p, in_db)
}

/// How far that is from the level itself. The soft corner is all under the threshold: what's
/// over it is never touched.
#[inline(always)]
fn closed_db(p: &Params, in_db: f32) -> f32 {
    let (under, slope, knee) = (p.gate_threshold_db - in_db, p.gate_ratio - 1.0, p.gate_knee_db);
    let line = slope * (under - knee * 0.5);
    let bend = slope * under * under / (2.0 * knee + 1e-9);
    // All the way up it's a gate: no slope at all.
    let line = if p.gate_ratio >= 100.0 { 1e3 } else { line };
    let down = if under < knee { bend } else { line };
    let down = if under <= 0.0 { 0.0 } else { down };
    if down < -p.gate_floor_db { -down } else { p.gate_floor_db }
}

/// `math::coef` stops at 0.1 ms.
fn coef(ms: f32) -> f32 {
    (-1.0 / (ms.max(0.01) * 0.001 * SR)).exp()
}

impl GateState {
    /// Bypass: open, no delay, and it starts over when that's switched off.
    pub fn bypass(&mut self, x: &mut [f32]) {
        let x: &mut [f32; FRAME] = x.try_into().expect("a whole frame");
        (self.hold, self.open) = (0, false);
        self.late(0, x);
        self.turn(1.0, coef(3.0), x);
    }

    /// Judges the frame and turns it down. The level of your voice when this is it, with the
    /// hold left out: what auto level goes by.
    pub fn run(&mut self, p: &Params, class: Option<Match>, vad: f32, singing: bool, x: &mut [f32], m: &mut Meters) -> Option<f32> {
        let x: &mut [f32; FRAME] = x.try_into().expect("a whole frame");
        let rms = |x: &[f32; FRAME]| 10.0 * (mean_sq(x) + 1e-12).log10();
        let loud = rms(x);
        m.loud_db = loud;
        let narrow = p.gate_sc_lo_hz > 20.0 || p.gate_sc_hi_hz < 20_000.0;
        // Copied only for what needs it: memory that's cold every 10 ms is most of the cost.
        let listen = [std::mem::replace(&mut self.was, self.listen), self.listen];
        let listens = listen != [None; 2];
        let heard = (narrow || p.gate_mode == GateMode::Level || listens).then(|| {
            let mut heard = *x;
            if narrow {
                self.narrow(p, &mut heard);
            }
            heard
        });
        let delay = if p.gate { (p.gate_lookahead_ms * 0.001 * SR).round() as usize } else { 0 };
        self.late(delay.min(FRAME), x);
        let dry = listens.then_some(*x);

        let (open_c, close_c) = (coef(p.gate_attack_ms), coef(p.gate_release_ms));
        let want;
        if p.gate_mode == GateMode::Voice {
            let level = if narrow && let Some(heard) = &heard { rms(heard) } else { loud };
            // Hysteresis: a note fading out stays open until it's clearly below the threshold.
            // meters.gate_open still holds last frame's state here.
            let thresh = p.gate_threshold_db - if m.gate_open { p.gate_hysteresis_db } else { 0.0 };
            let noise = matches!(class, Some(Match::Noise(_)));
            let voice = class == Some(Match::Keep) || vad >= p.vad_threshold || singing;
            let reason;
            (want, reason) = match class {
                _ if level <= thresh => (false, "quiet"),
                Some(Match::Noise(_)) => (false, "learned noise"),
                Some(Match::Keep) => (true, "learned voice"),
                None if vad >= p.vad_threshold => (true, "voice"),
                None if singing => (true, "singing"),
                None => (false, "not voice"),
            };
            let hold = (p.gate_hold_ms / 10.0) as u32;
            self.hold = if want { hold } else { self.hold.min(hold).saturating_sub(1) };
            if !want && noise && vad < p.vad_threshold {
                // A learned noise right after you stop talking (typing, say) doesn't ride the hold.
                self.hold = 0;
            }
            let open = want || self.hold > 0;
            m.gate_open = open || !p.gate;
            m.reason = if !p.gate {
                "gate off"
            } else if !want && open {
                "hold"
            } else {
                reason
            };
            let target = if m.gate_open {
                1.0
            } else if noise {
                db2lin(p.gate_floor_db)
            } else {
                db2lin(closed_db(p, if voice { level } else { level.min(p.gate_threshold_db - NOT_VOICE_DB) }))
            };
            self.turn(target, if target > self.gain { open_c } else { close_c }, x);
            m.gate_level_db = level;
        } else {
            let mut levels = [0.0; FRAME];
            want = self.by_level(p, heard.as_ref().unwrap_or(x), &mut levels);
            m.gate_open = self.open || !p.gate;
            m.reason = match (p.gate, want, self.open) {
                (false, ..) => "gate off",
                (_, true, _) => "loud enough",
                (_, _, true) => "hold",
                _ => "quiet",
            };
            // The lowest and the highest ask for the same: so do all between.
            let ends = levels.iter().fold([1e3f32, 0.0], |[lo, hi], l| [lo.min(*l), hi.max(*l)]).map(|l| db2lin(closed_db(p, lin2db(l))));
            if !p.gate {
                self.turn(1.0, open_c, x);
            } else if ends[0] == ends[1] {
                self.turn(ends[0], if ends[0] > self.gain { open_c } else { close_c }, x);
            } else {
                levels.iter_mut().for_each(|l| *l = db2lin_fast(closed_db(p, lin2db(*l))));
                for (s, t) in x.iter_mut().zip(&levels) {
                    let c = if *t > self.gain { open_c } else { close_c };
                    self.gain = t + c * (self.gain - t);
                    *s *= self.gain;
                }
            }
            m.gate_level_db = lin2db(self.env);
        }
        if !self.gain.is_finite() {
            self.gain = 1.0;
        }
        m.gate_gain_db = 20.0 * self.gain.max(1e-6).log10();
        if let (Some(dry), Some(heard)) = (dry, heard) {
            // What you hear fades over within a frame when that changes.
            for (i, s) in x.iter_mut().enumerate() {
                let [a, b] = listen.map(|l| match l {
                    Some(Part::Removed) => dry[i] - *s,
                    Some(Part::Detector) => heard[i],
                    _ => *s,
                });
                *s = a + (b - a) * (i as i32 as f32 / FRAME as f32);
            }
        }
        want.then_some(loud)
    }

    /// Only the sound between the detector's two filters.
    fn narrow(&mut self, p: &Params, x: &mut [f32; FRAME]) {
        let hz = [p.gate_sc_lo_hz, p.gate_sc_hi_hz];
        if hz != self.sc_hz {
            self.sc[0].set(BandKind::LowCut, hz[0], std::f32::consts::FRAC_1_SQRT_2, 0.0);
            self.sc[1].set(BandKind::HighCut, hz[1], std::f32::consts::FRAC_1_SQRT_2, 0.0);
            self.sc_hz = hz;
        }
        let [lo, hi] = &mut self.sc;
        x.iter_mut().for_each(|s| *s = hi.run(lo.run(*s)));
        self.sc.iter_mut().for_each(rest);
    }

    /// Level mode: the level each sample is judged by, 1e3 while it's open. True when anything
    /// was over the threshold.
    fn by_level(&mut self, p: &Params, heard: &[f32; FRAME], levels: &mut [f32; FRAME]) -> bool {
        let (open_at, close_at) = (db2lin(p.gate_threshold_db), db2lin(p.gate_threshold_db - p.gate_hysteresis_db));
        let (hold, fall) = ((p.gate_hold_ms * 0.001 * SR) as u32, coef(FALL_MS));
        self.hold = self.hold.min(hold);
        let mut any = false;
        for (x, levels) in heard.as_chunks::<HELD>().0.iter().zip(levels.as_chunks_mut::<HELD>().0) {
            let [a, b, c] = self.tops;
            let (held, mut now) = (a.max(b).max(c), 0.0);
            for (s, l) in x.iter().zip(levels) {
                now = if s.abs() > now { s.abs().min(1e3) } else { now };
                let top = if now > held { now } else { held };
                // Branches: most samples change nothing, and guessing that is quicker than sums.
                if top > self.env {
                    self.env = top;
                } else if top <= self.env * 0.98 {
                    self.env *= fall;
                }
                if self.env > if self.open { close_at } else { open_at } {
                    (self.open, self.hold, any) = (true, hold, true);
                } else if self.hold > 0 {
                    self.hold -= 1;
                } else {
                    self.open = false;
                }
                *l = if self.open { 1e3 } else { self.env };
            }
            self.tops = [now, a, b];
        }
        if self.env < 1e-9 {
            self.env = 0.0;
        }
        any
    }

    /// Delays the sound by `n` samples; when that changes, it fades over within the frame.
    fn late(&mut self, n: usize, x: &mut [f32; FRAME]) {
        // Without a delay nothing is kept, so the first frame that asks for one only keeps.
        let keep = n > 0;
        let n = if self.kept { n } else { 0 };
        self.kept = keep;
        if !keep && self.delay == 0 {
            return;
        }
        let new = *x;
        let late = |n: usize, y: &mut [f32; FRAME]| {
            y[..n].copy_from_slice(&self.past[FRAME - n..]);
            y[n..].copy_from_slice(&new[..FRAME - n]);
        };
        if n > 0 {
            late(n, x);
        }
        if n != self.delay {
            let mut old = [0.0; FRAME];
            late(self.delay, &mut old);
            for (i, (y, o)) in x.iter_mut().zip(old).enumerate() {
                *y = o + (*y - o) * (i as i32 as f32 / FRAME as f32);
            }
            self.delay = n;
        }
        self.past = new;
    }

    /// Glides to a gain, `c` of the way left after each sample.
    fn turn(&mut self, target: f32, c: f32, x: &mut [f32; FRAME]) {
        let left = self.gain - target;
        if left.abs() <= 1e-6 * target {
            self.gain = target;
            if target != 1.0 {
                x.iter_mut().for_each(|s| *s *= target);
            }
            return;
        }
        // Eight samples at a time, each eight after the last.
        let mut left: [f32; 8] = std::array::from_fn(|i| left * c.powi(i as i32 + 1));
        let c8 = c.powi(8);
        for x in x.as_chunks_mut::<8>().0 {
            self.gain = target + left[7];
            for (s, l) in x.iter_mut().zip(&mut left) {
                *s *= target + *l;
                *l = if l.abs() > 1e-12 { *l * c8 } else { 0.0 };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::level::tests::{Rng, highs_db, sine};
    use super::super::{Chain, Limiter, Listen, Profiles};
    use super::*;

    /// The gate as 0.13.0 had it: (hold, gain), one frame. True when it's your voice.
    pub fn old(s: &mut (u32, f32), p: &Params, class: Option<Match>, vad: f32, singing: bool, x: &mut [f32], m: &mut Meters) -> bool {
        use super::super::math::{coef, rms_db};
        let level = rms_db(x);
        let thresh = p.gate_threshold_db - if m.gate_open { p.gate_hysteresis_db } else { 0.0 };
        let (want, reason) = match class {
            _ if level <= thresh => (false, "quiet"),
            Some(Match::Noise(_)) => (false, "learned noise"),
            Some(Match::Keep) => (true, "learned voice"),
            None if vad >= p.vad_threshold => (true, "voice"),
            None if singing => (true, "singing"),
            None => (false, "not voice"),
        };
        if want {
            s.0 = (p.gate_hold_ms / 10.0) as u32;
        } else if matches!(class, Some(Match::Noise(_))) && vad < p.vad_threshold {
            s.0 = 0;
        } else {
            s.0 = s.0.saturating_sub(1);
        }
        let open = want || s.0 > 0;
        m.gate_open = open || !p.gate;
        m.reason = if !p.gate { "gate off" } else if !want && open { "hold" } else { reason };
        let target = if m.gate_open { 1.0 } else { db2lin(p.gate_floor_db) };
        let (open_c, close_c) = (coef(p.gate_attack_ms), coef(p.gate_release_ms));
        for x in x.iter_mut() {
            s.1 = target + if target > s.1 { open_c } else { close_c } * (s.1 - target);
            *x *= s.1;
        }
        m.gate_level_db = level;
        want
    }

    #[test]
    fn an_old_save_gates_as_it_did() {
        let mut rng = Rng(1);
        for p in [Params::default(), Params { gate_floor_db: -20.0, gate_hold_ms: 35.0, gate_attack_ms: 30.0, gate_release_ms: 5.0, ..Default::default() }] {
            let (mut a, mut b) = (GateState::default(), (0, 1.0));
            let (mut ma, mut mb) = (Meters::default(), Meters::default());
            let (mut class, mut vad, mut sings, mut amp) = (None, 0.0, false, 0.1);
            for i in 0..5000 {
                if i % 7 == 0 {
                    class = [None, None, None, Some(Match::Keep), Some(Match::Noise(0))][(rng.next() * 5.0) as usize];
                    (vad, sings, amp) = (rng.next(), rng.next() > 0.7, db2lin(-70.0 + 60.0 * rng.next()));
                }
                let x: [f32; FRAME] = std::array::from_fn(|_| amp * (rng.next() * 2.0 - 1.0));
                let (mut xa, mut xb) = (x, x);
                let voice = a.run(&p, class, vad, sings, &mut xa, &mut ma);
                assert_eq!(voice.is_some(), old(&mut b, &p, class, vad, sings, &mut xb, &mut mb), "frame {i}");
                assert_eq!((ma.gate_open, ma.reason), (mb.gate_open, mb.reason), "frame {i}");
                assert!((ma.gate_level_db - mb.gate_level_db).abs() < 0.001);
                let off = xa.iter().zip(&xb).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(off < 2e-6, "frame {i}: {off} off");
            }
        }
    }

    /// Runs a sound through a gate that hears speech in all of it.
    fn gated(p: &Params, x: &[f32]) -> (Vec<f32>, Meters) {
        let (mut g, mut m) = (GateState::default(), Meters::default());
        let mut y = x[..x.len() / FRAME * FRAME].to_vec();
        for f in y.chunks_mut(FRAME) {
            g.run(p, None, 1.0, false, f, &mut m);
        }
        (y, m)
    }

    fn top_db(x: &[f32]) -> f32 {
        20.0 * super::super::level::peak(x).log10()
    }

    #[test]
    fn the_curve_is_what_it_does() {
        for gate_mode in [GateMode::Voice, GateMode::Level] {
            for (gate_ratio, gate_knee_db, gate_floor_db) in [(1.0, 0.0, -60.0), (2.0, 0.0, -60.0), (2.0, 20.0, -90.0), (4.0, 12.0, -40.0), (100.0, 0.0, -60.0), (100.0, 10.0, -60.0)] {
                let p = Params { gate_mode, gate_ratio, gate_knee_db, gate_floor_db, gate_threshold_db: -30.0, ..Default::default() };
                for db in (-80..0).step_by(3).map(|d| d as f32) {
                    let (y, m) = gated(&p, &sine(1000.0, 48_000, db2lin(db)));
                    // Level mode goes by the peak, Voice mode by RMS.
                    let level = if gate_mode == GateMode::Level { db } else { db - 3.0103 };
                    let (want, got) = (gate_curve_db(&p, level) - level, top_db(&y[y.len() - 4800..]) - db);
                    assert!((got - want).abs() < 0.1, "{gate_mode:?} {gate_ratio}:1 knee {gate_knee_db}: {db} dB changed by {got}, drawn {want}");
                    assert!((m.gate_level_db - level).abs() < 0.1 && (m.gate_gain_db - want).abs() < 0.1, "meters");
                }
            }
        }
    }

    #[test]
    fn the_curve_goes_where_the_settings_say() {
        let at = |gate_ratio, gate_knee_db, db| gate_curve_db(&Params { gate_threshold_db: -30.0, gate_floor_db: -60.0, gate_ratio, gate_knee_db, ..Default::default() }, db);
        // 2:1 is 2 dB down for each under the threshold. A knee of 20 bends over all of its
        // 20 dB, and ends 10 dB above the line without one.
        for (ratio, knee, db, out) in [(2.0, 0.0, -29.0, -29.0), (2.0, 0.0, -50.0, -70.0), (4.0, 0.0, -35.0, -50.0), (2.0, 20.0, -40.0, -42.5), (2.0, 20.0, -50.0, -60.0), (2.0, 20.0, -60.0, -80.0), (100.0, 0.0, -31.0, -91.0)] {
            assert!((at(ratio, knee, db) - out).abs() < 0.01, "{ratio}:1 knee {knee}: {db} to {}", at(ratio, knee, db));
        }
    }

    #[test]
    fn hysteresis_and_hold_keep_it_open() {
        for gate_mode in [GateMode::Level, GateMode::Voice] {
            // Loud, then 3 dB under the threshold, with other settings halfway through that.
            let open = |p: &Params, then: &Params| {
                let (mut g, mut m) = (GateState::default(), Meters::default());
                let mut run = |p: &Params, peak| sine(1000.0, 24_000, db2lin(peak)).chunks_mut(FRAME).for_each(|f| _ = g.run(p, None, 1.0, false, f, &mut m));
                let peak = if gate_mode == GateMode::Level { -43.0 } else { -40.0 };
                run(p, -10.0);
                run(p, peak);
                run(then, peak);
                m.gate_open
            };
            let p = Params { gate_mode, gate_threshold_db: -40.0, gate_hold_ms: 0.0, gate_hysteresis_db: 6.0, ..Default::default() };
            let none = Params { gate_hysteresis_db: 0.0, ..p.clone() };
            let hold = Params { gate_hold_ms: 2000.0, ..none.clone() };
            assert!(open(&p, &p) && !open(&none, &none) && open(&hold, &hold), "{gate_mode:?}");
            assert!(!open(&hold, &none), "{gate_mode:?}: a hold turned down holds no longer than it says");
        }
    }

    #[test]
    fn a_broken_setting_does_not_stick() {
        for gate_mode in [GateMode::Level, GateMode::Voice] {
            for bad in [f32::NAN, f32::INFINITY, -f32::INFINITY] {
                let p = Params { gate_mode, gate_hold_ms: 0.0, gate_ratio: 2.0, gate_threshold_db: -10.0, ..Default::default() };
                let (mut g, mut m) = (GateState::default(), Meters::default());
                g.run(&Params { gate_floor_db: bad, gate_ratio: 100.0, ..p.clone() }, None, 0.0, false, &mut [0.01; FRAME], &mut m);
                let mut x = [0.0; FRAME];
                for i in 0..50 {
                    // Never the same level twice: each sample its own gain.
                    x = std::array::from_fn(|j| 0.1 * 0.9999f32.powi(i * 480 + j as i32));
                    g.run(&p, None, 0.0, false, &mut x, &mut m);
                }
                assert!(x.iter().all(|s| s.is_finite()) && x[479] > 0.0 && m.gate_gain_db.is_finite(), "{gate_mode:?} {bad}");
            }
        }
    }

    #[test]
    fn level_mode_keeps_its_times() {
        let p = Params { gate_mode: GateMode::Level, gate_threshold_db: -30.0, gate_hold_ms: 50.0, gate_attack_ms: 0.05, gate_release_ms: 20.0, ..Default::default() };
        // A burst that starts and ends inside a frame, in the quiet noise a gate is for.
        let (from, to) = (10_000, 20_000);
        let x: Vec<f32> = sine(1000.0, 48_000, 1.0).iter().enumerate().map(|(i, s)| s * if (from..to).contains(&i) { 0.3 } else { 0.003 }).collect();
        let gain = |p: &Params| {
            let n = (p.gate_lookahead_ms * 48.0) as usize;
            let y = gated(p, &x).0;
            // By the crests, every 48 samples.
            let x = &x;
            move |i: usize| lin2db((y[(i / 48) * 48 + 12 + n] / x[(i / 48) * 48 + 12]).abs())
        };
        let g = gain(&p);
        assert!(g(from - 100) < -59.0 && g(from + 48) > -0.1, "opens: {} {}", g(from - 100), g(from + 48));
        // 15 to 20 ms of held peak, 14.7 ms down to where it closes, 50 ms of hold.
        let shuts = (to..to + 9600).step_by(48).find(|&i| g(i) < -0.5).unwrap() - to;
        assert!((2400 + 720 + 700..2400 + 960 + 850).contains(&shuts), "holds for {} ms", shuts as f32 / 48.0);
        // One time constant: a gate's gain is 63% of the way down.
        let one = 20.0 * (0.001f32 + 0.999 * (-1.0f32).exp()).log10();
        assert!((g(to + shuts + 20 * 48) - one).abs() < 0.8, "{} dB after one release, not {one}", g(to + shuts + 960));
        // With lookahead it's open before the first sample comes out.
        let p = Params { gate_attack_ms: 1.0, gate_lookahead_ms: 5.0, ..p };
        let g = gain(&p);
        assert!(g(from - 260) < -50.0 && g(from) > -0.3, "ahead: {} {}", g(from - 260), g(from));
    }

    #[test]
    fn a_fading_note_closes_once() {
        // Level mode, down 20 dB a second through the threshold with a vibrato's wobble.
        let p = Params { gate_mode: GateMode::Level, gate_threshold_db: -40.0, gate_hold_ms: 0.0, ..Default::default() };
        let x: Vec<f32> = sine(110.0, 192_000, 1.0).iter().enumerate().map(|(i, s)| s * db2lin(-20.0 - 20.0 * i as f32 / SR + 2.0 * (i as f32 / SR * 35.0).sin())).collect();
        let (mut g, mut m, mut was, mut shut) = (GateState::default(), Meters::default(), true, 0);
        for f in x.chunks(FRAME) {
            g.run(&p, None, 0.0, false, &mut f.to_vec(), &mut m);
            shut += (was && !m.gate_open) as u32;
            was = m.gate_open;
        }
        assert_eq!(shut, 1);
        // Sung low: one high peak a period, each a little lower than the last.
        for hz in [82.0, 110.0, 147.0] {
            let x: Vec<f32> = (0..FRAME * 500).map(|i| {
                let t = i as f32 / SR;
                let at = std::f32::consts::TAU * (hz * t).fract();
                (1..20).map(|k| (at * k as f32).cos() / k as f32).sum::<f32>() * db2lin(-20.0 - 9.0 * t) * (1.0 + 0.2 * (35.0 * t).sin())
            }).collect();
            let (mut g, mut m, mut was, mut shut) = (GateState::default(), Meters::default(), true, 0);
            for f in x.chunks(FRAME) {
                g.run(&p, None, 0.0, false, &mut f.to_vec(), &mut m);
                shut += (was && !m.gate_open) as u32;
                was = m.gate_open;
            }
            assert_eq!(shut, 1, "{hz} Hz");
        }
    }

    #[test]
    fn the_detector_hears_only_its_band() {
        // A loud 60 Hz rumble opens it, but not with the lows filtered out of what it judges.
        let x = sine(60.0, 48_000, 0.1);
        for gate_mode in [GateMode::Level, GateMode::Voice] {
            let p = Params { gate_mode, gate_threshold_db: -40.0, ..Default::default() };
            assert!(gated(&p, &x).1.gate_open);
            let p = Params { gate_sc_lo_hz: 600.0, ..p };
            assert!(!gated(&p, &x).1.gate_open);
            assert!(gated(&p, &sine(1000.0, 48_000, 0.1)).1.gate_open);
        }
    }

    #[test]
    fn listening_plays_what_it_says() {
        let p = Params { gate_ratio: 3.0, gate_threshold_db: -20.0, gate_lookahead_ms: 3.0, gate_sc_lo_hz: 300.0, gate_mode: GateMode::Level, ..Default::default() };
        let mut rng = Rng(5);
        let x: Vec<f32> = (0..FRAME * 100).map(|i| (rng.next() - 0.5) * if i / 9000 % 2 == 0 { 0.5 } else { 0.01 }).collect();
        let heard = |listen| {
            let (mut g, mut m) = (GateState { listen, was: listen, ..Default::default() }, Meters::default());
            let mut y = x.clone();
            y.chunks_mut(FRAME).for_each(|f| _ = g.run(&p, None, 1.0, false, f, &mut m));
            y
        };
        let (out, gone, det) = (heard(None), heard(Some(Part::Removed)), heard(Some(Part::Detector)));
        assert!((FRAME..x.len()).all(|i| (out[i] + gone[i] - x[i - 144]).abs() < 1e-6));
        let mut cut = Biquad::new(BandKind::LowCut, 300.0, std::f32::consts::FRAC_1_SQRT_2, 0.0);
        let mut top = Biquad::new(BandKind::HighCut, 20_000.0, std::f32::consts::FRAC_1_SQRT_2, 0.0);
        assert!(x.iter().zip(&det).all(|(x, d)| (top.run(cut.run(*x)) - d).abs() < 1e-6));
    }

    #[test]
    fn bypass_shows_an_open_gate() {
        let (mut chain, mut p) = (Chain::default(), Params { gate_threshold_db: -10.0, ..Default::default() });
        for f in sine(300.0, FRAME * 100, 0.01).chunks_mut(FRAME) {
            p.bypass = chain.meters.frames >= 90;
            chain.process(&p, &Profiles::default(), f);
            assert!(chain.meters.frames != 90 || chain.meters.gate_gain_db < -59.0);
        }
        assert_eq!((chain.meters.gate_open, chain.meters.gate_gain_db), (true, 0.0));
    }

    #[test]
    fn listening_and_bypass_start_and_stop_without_a_click() {
        // An expander half closed, after auto level turned the voice up.
        let p = Params { denoise: false, rack: Default::default(), gate_ratio: 2.0, gate_lookahead_ms: 5.0, gate_sc_lo_hz: 300.0, agc_target_db: -10.0, vad_threshold: 0.0, ..Default::default() };
        for part in [Some(Part::Removed), Some(Part::Detector), None] {
            let (mut chain, mut y) = (Chain::default(), sine(310.0, FRAME * 400, 0.1));
            for (i, f) in y.chunks_mut(FRAME).enumerate() {
                let on = (300..350).contains(&i);
                chain.listen = part.filter(|_| on).map_or(Listen::Off, Listen::Gate);
                chain.process(&Params { bypass: on && part.is_none(), gate_threshold_db: if i < 200 { -40.0 } else { -10.0 }, ..p.clone() }, &Profiles::default(), f);
                assert!(i != 299 || chain.meters.agc_db > 5.0 && chain.meters.gate_gain_db < -10.0);
            }
            for at in [300, 350] {
                let highs = highs_db(&y[FRAME * (at - 1)..FRAME * (at + 5)]);
                // Bypass opens the gate in 3 ms, as any attack does.
                assert!(highs < if part.is_some() { -80.0 } else { -65.0 }, "{part:?} at {at}: {highs} dB over 10 kHz");
            }
            assert!(top_db(&y[FRAME * 340..FRAME * 350]) > -30.0, "{part:?} is heard");
        }
    }

    /// The chain delays by exactly what the settings say it does.
    #[test]
    fn the_delay_is_the_one_reported() {
        let at = |p: &Params| {
            let mut chain = Chain::default();
            let mut x = vec![0.0f32; FRAME * 8];
            x[FRAME * 3 + 77] = 0.5;
            x.chunks_mut(FRAME).for_each(|f| chain.process(p, &Profiles::default(), f));
            assert!(x.iter().filter(|s| s.abs() > 1e-4).count() == 1, "one click in, one out");
            x.iter().position(|s| s.abs() > 1e-4).unwrap()
        };
        let bare = Params { denoise: false, agc: false, rack: Default::default(), gate_mode: GateMode::Level, gate_attack_ms: 0.05, ..Default::default() };
        let none = at(&Params { gate: false, ..bare.clone() });
        assert_eq!(none, FRAME * 4 + 77, "noise removal's 10 ms");
        for (gate, look) in [(0.0, 0.0), (0.02, 0.0), (3.333, 0.0), (10.0, 0.0), (0.0, 1.0), (0.0, 5.0), (10.0, 5.0)] {
            for true_peak in [false, true] {
                // The gate opens on the click itself, so with lookahead it's open by then.
                let p = Params { gate: gate > 0.0, gate_lookahead_ms: gate, limiter: Limiter { lookahead_ms: look, true_peak, ..Default::default() }, ..bare.clone() };
                assert!(((at(&p) - none) as f32 - p.latency_ms() * 48.0).abs() < 1e-3, "gate {gate} ms, clip guard {look} ms, true peak {true_peak}");
            }
        }
        let limiter = Limiter { lookahead_ms: 2.0, true_peak: true, ..Default::default() };
        assert_eq!(at(&Params { bypass: true, gate_lookahead_ms: 5.0, limiter, ..bare }), none);
    }

    /// Everything about the gate, auto level and the clip guard moved while a tone or a voice
    /// plays: no click, which would show over 10 kHz.
    #[test]
    fn nothing_clicks_when_it_moves() {
        let base = Params { denoise: false, agc: true, rack: Default::default(), gate_mode: GateMode::Level, gate_threshold_db: -30.0, gate_hold_ms: 0.0, ..Default::default() };
        let tone = sine(440.0, FRAME * 110, 0.25);
        // 30 harmonics of 150 Hz with a singer's vibrato.
        let voice: Vec<f32> = (0..FRAME * 110).map(|i| {
            let t = i as f32 / SR;
            let at = std::f32::consts::TAU * (150.0 * t + 0.5 * (std::f32::consts::TAU * 5.0 * t).sin());
            (1..=30).map(|k| (at * k as f32).sin() / k as f32).sum::<f32>() * 0.15
        }).collect();
        type Move = fn(&mut Params);
        let moves: [(&str, Move); 24] = [
            ("gate off", |p| p.gate = false),
            ("voice mode", |p| p.gate_mode = GateMode::Voice),
            ("threshold", |p| p.gate_threshold_db = -10.0),
            ("floor", |p| p.gate_floor_db = -10.0),
            ("ratio", |p| (p.gate_ratio, p.gate_threshold_db) = (2.0, -10.0)),
            ("knee", |p| (p.gate_knee_db, p.gate_threshold_db) = (30.0, -10.0)),
            ("gate lookahead", |p| p.gate_lookahead_ms = 10.0),
            ("lookahead a little", |p| p.gate_lookahead_ms = 0.1),
            ("detector", |p| p.gate_sc_lo_hz = 2000.0),
            ("attack", |p| p.gate_attack_ms = 0.05),
            ("auto level off", |p| p.agc = false),
            ("target", |p| p.agc_target_db = -36.0),
            ("fast", |p| (p.agc_target_db, p.agc_speed_db_s) = (-10.0, 30.0)),
            ("loudness", |p| p.agc_loudness = true),
            ("most gain", |p| p.agc_max_gain_db = 0.0),
            ("ceiling", |p| p.limiter.ceiling_db = -20.0),
            ("lookahead", |p| p.limiter.lookahead_ms = 5.0),
            ("true peak", |p| p.limiter.true_peak = true),
            ("soft", |p| (p.limiter.soft, p.limiter.ceiling_db) = (1.0, -9.0)),
            ("auto release", |p| (p.limiter.auto_release, p.limiter.ceiling_db) = (true, -20.0)),
            ("release", |p| p.limiter.release_ms = 5.0),
            ("output", |p| p.output_gain_db = 6.0),
            ("bypass", |p| p.bypass = true),
            ("tolerance", |p| p.agc_tolerance_db = 6.0),
        ];
        let mut worst = Vec::new();
        for (name, change) in moves {
            for back in [false, true] {
                let mut moved = base.clone();
                change(&mut moved);
                let (a, b) = if back { (&moved, &base) } else { (&base, &moved) };
                for (sound, x) in [("tone", &tone), ("voice", &voice)] {
                    let (mut chain, mut y) = (Chain::default(), x.clone());
                    for (i, f) in y.chunks_mut(FRAME).enumerate() {
                        chain.process(if i < 50 { a } else { b }, &Profiles::default(), f);
                    }
                    // Against the settled sound: a clip guard at work has highs of its own.
                    let at = |from: usize, to: usize| highs_db(&y[FRAME * from..FRAME * to]);
                    let still = at(30, 48).max(at(90, 110));
                    worst.push((at(48, 85) - still.max(-54.0), at(48, 85), sound, name, back));
                }
            }
        }
        worst.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!("over 10 kHz, dB more than settled (or -54): {:.1?}", &worst[..12]);
        // -54 is what the clip guard makes of this voice by itself when it starts to work.
        assert!(worst[0].0 < 1.0, "{:?}", worst[0]);
    }

    /// Any settings, changed every few frames, and broken sound in between: what comes out is
    /// finite and no louder than what went in, and nothing sticks.
    #[test]
    fn nothing_breaks_it() {
        let mut rng = Rng(9);
        let (mut g, mut m) = (GateState::default(), Meters::default());
        let mut p = Params::default();
        for i in 0..20_000 {
            if i % 3 == 0 {
                let mut r = |lo: f32, hi: f32| [lo, hi, lo + (hi - lo) * rng.next()][(rng.next() * 3.0) as usize];
                p = Params {
                    gate: r(0.0, 1.0) < 0.9,
                    gate_mode: if r(0.0, 1.0) < 0.5 { GateMode::Level } else { GateMode::Voice },
                    gate_threshold_db: r(-80.0, -10.0),
                    gate_hold_ms: r(0.0, 2000.0),
                    gate_floor_db: r(-90.0, 0.0),
                    gate_attack_ms: r(0.05, 50.0),
                    gate_release_ms: r(5.0, 2000.0),
                    gate_hysteresis_db: r(0.0, 20.0),
                    gate_ratio: r(1.0, 100.0),
                    gate_knee_db: r(0.0, 30.0),
                    gate_lookahead_ms: r(0.0, 10.0),
                    gate_sc_lo_hz: r(20.0, 2000.0),
                    gate_sc_hi_hz: r(1000.0, 20_000.0),
                    ..Params::default()
                };
                if i % 999 == 0 {
                    (p.gate_floor_db, p.gate_ratio, p.gate_threshold_db, p.gate_attack_ms) = (f32::NAN, f32::INFINITY, f32::NAN, f32::NAN);
                } else {
                    p.sanitize();
                }
            }
            let amp = [0.0, 1e-30, 1e-3, 1.0][(rng.next() * 4.0) as usize];
            let mut x: [f32; FRAME] = std::array::from_fn(|_| amp * (rng.next() * 2.0 - 1.0));
            let bad = i % 50 == 7;
            if bad {
                x[(rng.next() * 400.0) as usize] = [f32::NAN, f32::INFINITY, -f32::INFINITY, 1e30][(rng.next() * 4.0) as usize];
            }
            g.run(&p, None, rng.next(), false, &mut x, &mut m);
            // The delay may still hold the broken sample, and a broken setting gets one frame.
            if i % 50 > 8 && i % 50 < 49 && i % 999 > 4 {
                assert!(x.iter().all(|s| s.abs() <= 1.0), "frame {i}: {p:?}");
                assert!(m.gate_gain_db.is_finite() && m.gate_level_db.is_finite(), "frame {i}");
            }
        }
    }

    /// After a sound, silence: every filter and envelope at a true 0, not in the denormals the
    /// CPU is slow at.
    #[test]
    fn silence_ends_at_zero() {
        let p = Params { gate_mode: GateMode::Level, gate_sc_lo_hz: 100.0, ..Default::default() };
        let (mut g, mut m) = (GateState::default(), Meters::default());
        for i in 0..2000 {
            let mut x: [f32; FRAME] = std::array::from_fn(|j| if i < 200 { (j as f32 * 0.1).sin() * 0.5 } else { 0.0 });
            g.run(&p, None, 1.0, false, &mut x, &mut m);
        }
        assert!(g.env == 0.0 && g.sc.iter().all(|b| b.z == [0.0; 2]));
        assert!((g.gain - db2lin(p.gate_floor_db)).abs() < 1e-6);
    }

    #[test]
    fn a_learned_noise_goes_to_the_floor_in_an_expander_too() {
        let p = Params { gate_ratio: 2.0, ..Default::default() };
        let run = |class| {
            let (mut g, mut m) = (GateState::default(), Meters::default());
            (0..100).for_each(|_| _ = g.run(&p, class, 0.0, false, &mut sine(1000.0, FRAME, 0.1), &mut m));
            m.gate_gain_db
        };
        assert!((run(Some(Match::Noise(0))) - p.gate_floor_db).abs() < 0.1);
        // Any other sound that isn't a voice: as if it was NOT_VOICE_DB under the threshold.
        assert!((run(None) + NOT_VOICE_DB).abs() < 0.1);
    }

    /// What it costs per frame, and what 0.13.0's did:
    /// `cargo test --release bench_gate -- --ignored --nocapture` (MC_PACED=1: 10 ms apart).
    #[test]
    #[ignore]
    fn bench_gate() {
        use super::super::level::tests::bench;
        let (mut s, mut m) = ((0, 1.0), Meters::default());
        let d = Params::default();
        bench("gate, 0.13.0", &mut |x| _ = old(&mut s, &d, None, 1.0, false, x, &mut m));
        for (name, vad, p) in [
            ("gate, open", 1.0, d.clone()),
            ("gate, closed", 0.0, d.clone()),
            ("gate, off", 1.0, Params { gate: false, ..d.clone() }),
            ("  10 ms lookahead", 1.0, Params { gate_lookahead_ms: 10.0, ..d.clone() }),
            ("  expander 2:1", 0.0, Params { gate_ratio: 2.0, ..d.clone() }),
            ("  detector 100 to 8000 Hz", 1.0, Params { gate_sc_lo_hz: 100.0, gate_sc_hi_hz: 8000.0, ..d.clone() }),
            ("  Level mode, open", 1.0, Params { gate_mode: GateMode::Level, ..d.clone() }),
            ("  Level mode, 2:1 in its range", 1.0, Params { gate_mode: GateMode::Level, gate_ratio: 2.0, gate_threshold_db: -10.0, ..d.clone() }),
        ] {
            let (mut g, mut m) = (GateState::default(), Meters::default());
            bench(name, &mut |x| _ = g.run(&p, None, vad, false, x, &mut m));
        }
    }
}
