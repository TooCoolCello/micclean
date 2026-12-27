//! Soften S sounds: the de-esser.

use super::eq::BandKind;
use super::filter::{Biquad, Moving, STEP};
use super::math::{Follower, db2lin_fast, fade_over, lin2db, scrub, settle, turned};
use super::params::{Deess, DeessMode};
use super::{FRAME, FxMeter, Part, SR};

/// Judged against the voice: the voice's level until there has been some (-30 dBFS) and the least
/// it counts as (as power), how far under it an average S is (measured on read speech), which is
/// what `relative_db` 0 stands for, and where rumble and hum end.
const VOICE_START: f32 = 1e-3;
const VOICE_MIN: f32 = 1e-7;
const S_UNDER_VOICE_DB: f32 = -9.0;
const BODY_HZ: f32 = 200.0;

/// Listens to the S range and turns it down while it's over the threshold: with a shelf, a bell
/// or the whole sound. At rest that's a filter at 0 dB, so the sound goes through as it is.
/// (Splitting into x - HP(x) and HP(x) doesn't work: the HP's phase shift leaves most of an
/// 8 kHz "s" in the "low" part.)
#[derive(Clone)]
pub struct DeessState {
    /// The settings the filters are set for.
    p: Option<Deess>,
    /// The S range: over `lo_hz`, under `hi_hz`.
    det: [Biquad; 2],
    env: f32,
    /// For `relative`: the sound without rumble and hum (under BODY_HZ), the voice's level, and the S
    /// range's and the rest's right now, as power.
    body: Biquad,
    voice: f32,
    now: [f32; 2],
    cut: Moving,
    /// Wide's gain now.
    gain: f32,
    /// The last frame in, for the lookahead, while `keep` says so.
    past: [f32; FRAME],
    keep: bool,
}

impl Default for DeessState {
    fn default() -> Self {
        Self {
            p: None,
            det: [Biquad::default(); 2],
            env: 0.0,
            body: Biquad::new(BandKind::LowCut, BODY_HZ, 0.707, 0.0),
            voice: VOICE_START,
            now: [0.0; 2],
            cut: Moving::new(BandKind::HighShelf, 4500.0, 0.707),
            gain: 1.0,
            past: [0.0; FRAME],
            keep: false,
        }
    }
}

/// The filter that does the cutting: its kind, Hz and Q. Wide has none.
fn cut_shape(p: &Deess) -> Option<(BandKind, f32, f32)> {
    match p.mode {
        DeessMode::Shelf => Some((BandKind::HighShelf, p.lo_hz * 0.9, 0.707)),
        // All of the cut in the middle, about half of it at either end.
        DeessMode::Band => Some((BandKind::Bell, (p.lo_hz * p.hi_hz).sqrt(), (p.lo_hz * p.hi_hz).sqrt() / (p.hi_hz - p.lo_hz))),
        DeessMode::Wide => None,
    }
}

/// How much the de-esser takes off (dB) at an S level, over the threshold it's using.
pub fn deess_cut_db(p: &Deess, level_db: f32, thresh_db: f32) -> f32 {
    ((level_db - thresh_db) * (1.0 - 1.0 / p.ratio)).min(p.range_db).max(0.0)
}

/// What it does to frequency `hz` (dB) while it takes off `cut_db`.
pub fn deess_response_db(p: &Deess, cut_db: f32, hz: f32) -> f32 {
    cut_shape(p).map_or(-cut_db, |(kind, f, q)| Biquad::new(kind, f, q, -cut_db).gain_db(hz))
}

impl DeessState {
    pub fn run(&mut self, p: &Deess, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        scrub(x);
        // The lookahead reads the frame before this one. That's only kept while it's on, so
        // switched on it starts a frame later.
        let mut p = *p;
        let ready = self.keep || self.p.is_none();
        self.keep = p.lookahead_ms > 0.0;
        if !ready {
            p.lookahead_ms = 0.0;
        }
        // 0.13's settings keep its sound, steps in the gain and all. Not while they change: a
        // new threshold moves the gain a long way at once.
        let stepped = p == Deess { threshold_db: p.threshold_db, ..Deess::default() };
        if self.p == Some(p) {
            *m = self.frame(listen, x, stepped);
        } else if self.p.is_none() {
            self.set(&p);
            *m = self.frame(listen, x, stepped);
        } else {
            let mut old = self.clone();
            self.set(&p);
            if self.det[0].b != old.det[0].b || self.det[1].b != old.det[1].b {
                // The detector remembers the old range and would swing, which looks like an S.
                let mut lead = turned(x);
                self.det.iter_mut().for_each(|f| f.run_slice(&mut lead));
            }
            fade_over(x, |x| _ = old.frame(listen, x, false), |x| *m = self.frame(listen, x, false));
        }
        scrub(x);
    }

    fn set(&mut self, p: &Deess) {
        self.p = Some(*p);
        self.det[0].set(BandKind::LowCut, p.lo_hz, 0.707, 0.0);
        self.det[1].set(BandKind::HighCut, p.hi_hz, 0.707, 0.0);
        if let Some((kind, f, q)) = cut_shape(p) {
            self.cut.reshape(kind, f, q);
        }
    }

    fn frame(&mut self, listen: Option<Part>, x: &mut [f32], stepped: bool) -> FxMeter {
        let p = self.p.unwrap_or_default();
        let mut s = [0.0; FRAME];
        s.copy_from_slice(x);
        self.det[0].run_slice(&mut s);
        if p.hi_hz < 20_000.0 {
            self.det[1].run_slice(&mut s);
        }

        // How much to take off, every STEP samples.
        let mut body = [0.0; FRAME];
        if p.relative {
            body.copy_from_slice(x);
            self.body.run_slice(&mut body);
        }
        let level = Follower::new(p.attack_ms, p.release_ms);
        let voice = [300.0, 5000.0].map(|ms| Follower::new(50.0 / STEP as f32, ms / STEP as f32));
        let quick = Follower::new(3.2 / STEP as f32, 16.0 / STEP as f32);
        let (mut cut, mut thresh) = ([0.0; FRAME / STEP], p.threshold_db);
        for ((c, s), body) in cut.iter_mut().zip(s.chunks(STEP)).zip(body.chunks(STEP)) {
            self.env = level.run(self.env, s);
            let mut share = 1.0;
            if p.relative {
                let power = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>() / STEP as f32;
                let (hiss, all) = (power(s), power(body));
                let rest = (all - hiss).max(VOICE_MIN);
                // Bright vowels reach the threshold too, but most of their sound is under the S
                // range: none of the cut while that's 9 dB louder, all of it from 3 dB up.
                self.now = [quick.run(self.now[0], &[hiss]), quick.run(self.now[1], &[rest])];
                share = ((0.5 * lin2db(self.now[0] / self.now[1]) + 9.0) / 6.0).clamp(0.0, 1.0);
                // The voice's level follows what isn't an S, and waits out pauses (30 dB down), only
                // slowly giving in.
                if share < 1.0 {
                    self.voice = voice[(rest <= (self.voice * 1e-3).max(VOICE_MIN)) as usize].run(self.voice, &[rest]);
                }
                thresh = 0.5 * lin2db(self.voice) + p.relative_db + S_UNDER_VOICE_DB;
            }
            *c = -deess_cut_db(&p, lin2db(self.env), thresh) * share;
        }
        self.env = settle(self.env);
        self.now = self.now.map(settle);
        self.voice = settle(self.voice).max(VOICE_MIN);

        // The sound itself waits for the lookahead.
        let late = ((p.lookahead_ms * 0.001 * SR).round() as usize).min(FRAME);
        if self.keep || late > 0 {
            let mut both = [0.0; 2 * FRAME];
            both[..FRAME].copy_from_slice(&self.past);
            both[FRAME..].copy_from_slice(x);
            self.past.copy_from_slice(x);
            x.copy_from_slice(&both[FRAME - late..2 * FRAME - late]);
        }
        let mut dry = [0.0; FRAME];
        if listen == Some(Part::Removed) {
            dry.copy_from_slice(x);
        }

        if p.mode == DeessMode::Wide {
            for (x, c) in x.chunks_mut(STEP).zip(&cut) {
                let (was, to) = (self.gain, db2lin_fast(*c));
                x.iter_mut().enumerate().for_each(|(i, x)| *x *= was + (to - was) * (i + 1) as f32 / STEP as f32);
                self.gain = to;
            }
        } else {
            self.cut.run(x, &cut, stepped);
        }

        match listen {
            Some(Part::Detector) => x.copy_from_slice(&s),
            Some(Part::Removed) => x.iter_mut().zip(&dry).for_each(|(x, dry)| *x = dry - *x),
            _ => {}
        }
        FxMeter { change_db: cut[FRAME / STEP - 1], level_db: lin2db(self.env), thresh_db: if p.relative { thresh } else { 0.0 }, ..FxMeter::default() }
    }
}

/// What the tests here, in sat.rs and in color.rs share.
#[cfg(test)]
pub(super) mod checks {
    use super::*;
    use std::f32::consts::TAU;
    use std::fmt::Debug;

    pub fn sine(hz: f32, amp: f32) -> impl Fn(usize) -> f32 + Copy {
        move |i| (TAU * (hz * i as f32 / SR).fract()).sin() * amp
    }

    /// Random numbers, the same every time.
    pub struct Dice(pub u32);

    impl Dice {
        pub fn roll(&mut self, lo: f32, hi: f32) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            lo + (hi - lo) * (self.0 >> 8) as f32 / (1 << 24) as f32
        }

        pub fn pick<T: Copy>(&mut self, from: &[T]) -> T {
            from[self.roll(0.0, from.len() as f32 - 0.01) as usize]
        }
    }

    /// Bursts of hiss over a tone, a voice as far as these effects can tell.
    pub fn voice(seconds: f32) -> Vec<f32> {
        let (mut dice, low) = (Dice(1), sine(210.0, 0.15));
        let mut hiss = Biquad::new(BandKind::LowCut, 5000.0, 0.707, 0.0);
        (0..(seconds * SR) as usize / FRAME * FRAME)
            .map(|i| {
                let (n, burst) = (hiss.run(dice.roll(-1.0, 1.0)), i / 4800 % 4 == 3);
                if burst { low(i) * 0.05 + n * 0.3 } else { low(i) + n * 0.002 }
            })
            .collect()
    }

    /// `x` through `run`, which gets each frame and its number.
    pub fn through(x: &[f32], mut run: impl FnMut(usize, &mut [f32])) -> Vec<f32> {
        let mut y = x.to_vec();
        y.chunks_mut(FRAME).enumerate().for_each(|(n, x)| run(n, x));
        y
    }

    /// How loud (dB, of its peaks) `hz` is in the last half second of `y`.
    pub fn level(y: &[f32], hz: f32) -> f32 {
        let tail = &y[y.len() - 24_000..];
        let (s, c) = tail.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, v)| {
            let ph = std::f64::consts::TAU * (hz as f64 * i as f64 / SR as f64);
            (s + *v as f64 * ph.sin(), c + *v as f64 * ph.cos())
        });
        20.0 * ((s * s + c * c).sqrt() / 12_000.0).max(1e-10).log10() as f32
    }

    pub fn rms_db(y: impl Iterator<Item = f32>) -> f32 {
        let (sum, n) = y.fold((0.0f64, 0.0), |(s, n), v| (s + (v as f64).powi(2), n + 1.0));
        (10.0 * (sum / n + 1e-20).log10()) as f32
    }

    pub fn apart_db(a: &[f32], b: &[f32]) -> f32 {
        rms_db(a.iter().zip(b).map(|(a, b)| a - b))
    }

    /// The loudest moment over 10 kHz, where clicks show.
    fn click(y: &[f32]) -> f32 {
        let mut hp = [Biquad::new(BandKind::LowCut, 10_000.0, 0.54, 0.0), Biquad::new(BandKind::LowCut, 10_000.0, 1.31, 0.0)];
        y.iter().map(|s| hp.iter_mut().fold(*s, |s, f| f.run(s)).abs()).skip(9600).fold(0.0, f32::max)
    }

    /// Every way to run an effect wrong: `make` gives a fresh one, `others` are settings to
    /// switch `base` to and back, `broken` ones no control can make.
    pub fn abuse<P: Copy + Debug, F: FnMut(&P, &mut [f32])>(base: P, others: &[P], broken: &[P], make: impl Fn() -> F, random: impl Fn(&mut Dice) -> P) {
        // Switching clicks no louder than the louder of the two sounds by itself, on a voice's
        // level and on loud lows, where nothing covers a click.
        for [(low, a), (high, b)] in [[(300.0, 0.15), (3500.0, 0.1)], [(70.0, 0.9), (3500.0, 0.0)]] {
            let (low, high) = (sine(low, a), sine(high, b));
            let tone: Vec<f32> = (0..FRAME * 100).map(|i| low(i) + high(i)).collect();
            let still = |p: &P| {
                let mut fx = make();
                click(&through(&tone, |_, x| fx(p, x)))
            };
            for p in others {
                let mut fx = make();
                let got = click(&through(&tone, |n, x| fx(if n / 7 % 2 == 0 { &base } else { p }, x)));
                let quiet = still(&base).max(still(p));
                assert!(got < quiet * 1.2 + 1e-4, "{p:?} clicks: {got}, by itself {quiet}");
            }
        }

        // Nothing broken stays in it.
        let x = voice(4.0);
        let mut fx = make();
        let clean = through(&x, |_, x| fx(&base, x));
        let end = x.len() - 48_000;
        let recovers = |what: String, run: &mut dyn FnMut(usize, &mut [f32])| {
            let y = through(&x, run);
            assert!(y[52 * FRAME..].iter().all(|s| s.abs() < 20.0), "{what} stays");
            let off = apart_db(&y[end..], &clean[end..]);
            assert!(off < -80.0, "{what} left it {off} dB apart");
        };
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, 1e9, 1e-42] {
            let mut fx = make();
            recovers(format!("{bad} in the sound"), &mut |n, x| {
                if n == 50 {
                    x[100..110].fill(bad);
                }
                fx(&base, x);
            });
        }
        for p in broken {
            let mut fx = make();
            recovers(format!("{p:?}"), &mut |n, x| fx(if (45..50).contains(&n) { p } else { &base }, x));
        }

        // Any settings, changing any time, on anything up to full scale.
        let (mut dice, mut fx) = (Dice(7), make());
        let mut p = base;
        for n in 0..4000 {
            if dice.roll(0.0, 1.0) < 0.5 {
                p = random(&mut dice);
            }
            let (hiss, hz) = (dice.roll(0.0, 1.0), dice.roll(20.0, 20_000.0));
            let mut x: [f32; FRAME] = std::array::from_fn(|i| dice.roll(-1.0, 1.0) * hiss + sine(hz, 1.0 - hiss)(i));
            fx(&p, &mut x);
            assert!(x.iter().all(|s| s.abs() < 20.0), "frame {n}, {p:?}: {:?}", x.iter().find(|s| s.is_nan() || s.abs() >= 20.0));
        }

        // A minute of silence costs no more than sound (denormals would, ten times over).
        let mut fx = make();
        let mut quickest = |x: &[f32]| {
            let time = |x: &[f32]| {
                let mut x = x.to_vec();
                let t = std::time::Instant::now();
                x.chunks_mut(FRAME).for_each(|x| fx(&base, x));
                t.elapsed()
            };
            x.chunks(FRAME * 50).map(time).min().unwrap()
        };
        let (sound, _, silence) = (quickest(&x), quickest(&vec![0.0; 48_000 * 55]), quickest(&vec![0.0; 48_000 * 5]));
        assert!(silence < sound * 3 + std::time::Duration::from_micros(50), "silence {silence:?}, sound {sound:?} a half second");
    }
}

#[cfg(test)]
mod tests {
    use super::checks::*;
    use super::*;
    use crate::dsp::params::Fx;

    fn make() -> impl FnMut(&Deess, &mut [f32]) {
        let mut st = DeessState::default();
        move |p, x| st.run(p, None, x, &mut FxMeter::default())
    }

    /// `x` through one setting, and its last meters.
    fn run(p: &Deess, listen: Option<Part>, x: &[f32]) -> (Vec<f32>, FxMeter) {
        let (mut st, mut m) = (DeessState::default(), FxMeter::default());
        (through(x, |_, x| st.run(p, listen, x, &mut m)), m)
    }

    /// Cuts at a voice's level, so a change of anything shows.
    const BASE: fn() -> Deess = || Deess { threshold_db: -45.0, ..Deess::default() };

    #[test]
    fn defaults_sound_as_in_0_13() {
        use crate::dsp::math::coef;
        let x = voice(4.0);
        for threshold_db in [-24.0, -39.0, -55.0] {
            let (mut det, mut shelf) = (Biquad::new(BandKind::LowCut, 5000.0, 0.707, 0.0), Biquad::new(BandKind::HighShelf, 4500.0, 0.707, 0.0));
            let (mut env, mut shelf_db) = (0.0f32, 0.0f32);
            let old: Vec<f32> = (1..)
                .zip(&x)
                .map(|(n, s)| {
                    let hi = det.run(*s).abs();
                    env = hi + if hi > env { coef(1.0) } else { coef(60.0) } * (env - hi);
                    let gr = ((20.0 * env.max(1e-6).log10() - threshold_db) * 0.75).clamp(0.0, 12.0);
                    if n % 32 == 0 && (gr - shelf_db).abs() > 0.05 {
                        shelf_db = gr;
                        shelf.set(BandKind::HighShelf, 4500.0, 0.707, -gr);
                    }
                    shelf.run(*s)
                })
                .collect();
            let off = apart_db(&run(&Deess { threshold_db, ..Deess::default() }, None, &x).0, &old);
            assert!(off < -95.0, "{off} dB apart at {threshold_db}");
        }
    }

    #[test]
    fn takes_any_abuse() {
        let b = BASE();
        let others = [
            Deess { threshold_db: -30.0, ..b },
            Deess { range_db: 3.0, ..b },
            Deess { ratio: 1.5, ..b },
            Deess { attack_ms: 20.0, ..b },
            Deess { release_ms: 5.0, ..b },
            Deess { lo_hz: 2000.0, ..b },
            Deess { hi_hz: 7000.0, ..b },
            Deess { mode: DeessMode::Band, ..b },
            Deess { mode: DeessMode::Wide, ..b },
            Deess { relative: true, ..b },
            Deess { lookahead_ms: 7.3, ..b },
        ];
        let nan = f32::NAN;
        let broken = [
            Deess { threshold_db: nan, ..b },
            Deess { range_db: nan, ..b },
            Deess { ratio: 0.0, ..b },
            Deess { attack_ms: nan, release_ms: nan, ..b },
            Deess { lo_hz: nan, hi_hz: f32::INFINITY, ..b },
            Deess { mode: DeessMode::Wide, range_db: f32::INFINITY, ratio: nan, ..b },
            Deess { relative: true, relative_db: nan, ..b },
            Deess { lookahead_ms: f32::INFINITY, ..b },
        ];
        abuse(b, &others, &broken, make, |d| {
            let lo_hz = d.roll(1000.0, 16_000.0);
            Deess {
                threshold_db: d.roll(-60.0, 0.0),
                range_db: d.roll(0.0, 24.0),
                ratio: d.roll(1.0, 20.0),
                attack_ms: d.roll(0.05, 50.0),
                release_ms: d.roll(5.0, 500.0),
                lo_hz,
                hi_hz: d.roll(2000.0, 20_000.0).max(lo_hz * 1.2),
                mode: d.pick(&[DeessMode::Shelf, DeessMode::Band, DeessMode::Wide]),
                relative: d.pick(&[false, true]),
                relative_db: d.roll(-30.0, 10.0),
                lookahead_ms: d.roll(0.0, 10.0),
            }
        });
    }

    #[test]
    fn the_lookahead_delays_by_what_it_says_and_no_more() {
        let mut x = vec![0.0; FRAME * 4];
        x[700] = 0.5;
        for lookahead_ms in [0.0, 0.5, 3.33, 10.0] {
            let p = Deess { threshold_db: 0.0, lookahead_ms, ..Deess::default() };
            let late = (Fx::Deess(p).latency_ms() * 0.001 * SR).round() as usize;
            let y = run(&p, None, &x).0;
            // At rest nothing else happens to the sound.
            assert!(y.iter().enumerate().all(|(i, s)| *s == if i == 700 + late { 0.5 } else { 0.0 }), "{lookahead_ms} ms");
        }
    }

    #[test]
    fn cuts_what_the_graphs_say() {
        // A steady S at 8 kHz, and faint tones to measure the rest by.
        let tones = [8000.0, 500.0, 2500.0, 5500.0, 12_000.0].map(|hz| (hz, sine(hz, if hz == 8000.0 { 0.1 } else { 0.001 })));
        let x: Vec<f32> = (0..FRAME * 150).map(|i| tones.iter().map(|(_, t)| t(i)).sum()).collect();
        for p in [
            BASE(),
            Deess { ratio: 2.0, ..BASE() },
            Deess { range_db: 5.0, lo_hz: 4000.0, ..BASE() },
            Deess { mode: DeessMode::Band, hi_hz: 11_000.0, ..BASE() },
            Deess { mode: DeessMode::Wide, threshold_db: -35.0, ..BASE() },
        ] {
            let (y, m) = run(&p, None, &x);
            assert!((deess_cut_db(&p, m.level_db, p.threshold_db) + m.change_db).abs() < 0.1, "{p:?}: {} at {}", m.change_db, m.level_db);
            assert!(m.change_db < -4.0, "{p:?} cuts: {}", m.change_db);
            for (hz, _) in tones {
                let (got, want) = (level(&y, hz) - level(&x, hz), deess_response_db(&p, -m.change_db, hz));
                assert!((got - want).abs() < 0.1, "{p:?} at {hz} Hz: {got} dB, the graph says {want}");
            }
        }
    }

    #[test]
    fn relative_treats_quiet_and_loud_alike_and_leaves_vowels() {
        let p = Deess { relative: true, ..Deess::default() };
        let cut = |x: &[f32]| run(&p, Some(Part::Removed), x).0;
        let x = voice(6.0);
        let at = |db: f32| {
            let g = crate::dsp::db2lin(db);
            rms_db(cut(&x.iter().map(|s| s * g).collect::<Vec<_>>()).into_iter().skip(96_000)) - db
        };
        let (loud, mid, quiet) = (at(6.0), at(0.0), at(-18.0));
        assert!(mid > -45.0, "it cuts: {mid} dB");
        assert!((loud - mid).abs() < 1.0 && (quiet - mid).abs() < 1.0, "{loud} {mid} {quiet}");
        // A bright vowel: overtones in the S range well over its threshold, under a louder voice.
        let (low, high) = (sine(200.0, 0.2), sine(5600.0, 0.03));
        let vowel: Vec<f32> = (0..FRAME * 200).map(|i| low(i) + high(i)).collect();
        assert!(rms_db(cut(&vowel).into_iter()) < -90.0);
        assert!(rms_db(run(&Deess { threshold_db: -39.0, ..Deess::default() }, Some(Part::Removed), &vowel).0.into_iter()) > -60.0);
    }

    #[test]
    fn relative_hears_the_voice_past_rumble_and_catches_up() {
        // Set so that an S gets part of the range: with all of it a wrong threshold wouldn't show.
        let p = Deess { relative: true, relative_db: 6.0, range_db: 24.0, ratio: 2.0, ..Deess::default() };
        let x = voice(6.0);
        // What it takes off in the last second and a half.
        let cut = |with: &dyn Fn(usize, f32) -> f32| {
            let x: Vec<f32> = x.iter().enumerate().map(|(i, s)| with(i, *s)).collect();
            rms_db(run(&p, Some(Part::Removed), &x).0.into_iter().skip(216_000))
        };
        let (bare, hum, thump) = (cut(&|_, s| s), sine(50.0, 0.14), sine(45.0, 0.7));
        let with = [
            cut(&|i, s| s + hum(i)),
            cut(&|_, s| s + 0.05),
            cut(&|i, s| s + if (211_200..216_000).contains(&i) { thump(i) } else { 0.0 }),
            // 12 dB quieter from 3 s on.
            cut(&|i, s| s * if i < 144_000 { 2.0 } else { 0.5 }) + 6.0,
        ];
        assert!(with.iter().all(|c| (c - bare).abs() < 1.0), "{bare} dB, with hum, DC, a thump, after loud: {with:?}");
    }

    #[test]
    fn every_control_does_its_part() {
        let near = |a: f32, b: f32, what: &str| assert!((a - b).abs() < 0.5, "{what}: {a}, not {b}");
        // A steady 8 kHz tone, its level as the detector reads it: with a quick attack its peaks.
        let b = Deess { attack_ms: 0.1, release_ms: 500.0, range_db: 24.0, ratio: 2.0, threshold_db: -40.0, ..Deess::default() };
        let tone = |hz, amp| (0..FRAME * 100).map(sine(hz, amp)).collect::<Vec<f32>>();
        let cut = |p: &Deess, x: &[f32]| -run(p, None, x).1.change_db;
        let x = tone(8000.0, 0.1);
        let over = run(&b, None, &x).1.level_db - b.threshold_db;
        assert!((18.0..20.0).contains(&over), "{over} dB over");
        near(cut(&b, &x), over / 2.0, "ratio 2");
        near(cut(&Deess { ratio: 4.0, ..b }, &x), over * 0.75, "ratio 4");
        near(cut(&Deess { threshold_db: -30.0, ..b }, &x), over / 2.0 - 5.0, "10 dB less over");
        near(cut(&Deess { range_db: 6.0, ..b }, &x), 6.0, "range");
        // The range it listens to: a tone an octave outside it counts 12 dB less, 15 up there.
        near(cut(&Deess { hi_hz: 6000.0, ..b }, &tone(12_000.0, 0.1)), over / 2.0 - 7.7, "an octave over hi_hz");
        near(cut(&Deess { lo_hz: 10_000.0, ..b }, &tone(5000.0, 0.1)), over / 2.0 - 7.1, "an octave under lo_hz");
        // Band: all of it in the middle of the range, half at its ends.
        let band = Deess { mode: DeessMode::Band, lo_hz: 4000.0, hi_hz: 9000.0, ..b };
        for (hz, db) in [(4000.0, -5.0), (6000.0, -10.0), (9000.0, -5.0)] {
            assert!((deess_response_db(&band, 10.0, hz) - db).abs() < 1.2, "Band at {hz}: {}", deess_response_db(&band, 10.0, hz));
        }
        // How soon it cuts, and lets go: 10 ms into a burst, 50 ms after it.
        let burst: Vec<f32> = x.iter().enumerate().map(|(i, s)| if (24_000..36_000).contains(&i) { *s } else { 0.0 }).collect();
        let after = |p: &Deess, frames: usize| cut(p, &burst[..frames * FRAME]);
        assert!(after(&Deess { attack_ms: 50.0, ..b }, 51) < after(&b, 51) - 3.0);
        assert!(after(&Deess { release_ms: 10.0, ..b }, 80) < after(&b, 80) - 5.0);
        // Judged against the voice, it's `relative_db` that sets how much.
        let (r, v) = (Deess { relative: true, ..b }, voice(3.0));
        let (at, up) = (run(&r, None, &v).1.thresh_db, run(&Deess { relative_db: r.relative_db + 6.0, ..r }, None, &v).1.thresh_db);
        near(up - at, 6.0, "relative_db");
        let voice_db = rms_db((0..48_000).map(sine(210.0, 0.15)));
        assert!((at - voice_db - r.relative_db - S_UNDER_VOICE_DB).abs() < 1.5, "{at} dB for a voice of {voice_db}");
    }

    #[test]
    fn listening_plays_the_detector_and_what_is_removed() {
        let x = voice(3.0);
        let p = Deess { lookahead_ms: 2.0, mode: DeessMode::Band, hi_hz: 12_000.0, ..BASE() };
        let (out, removed) = (run(&p, None, &x).0, run(&p, Some(Part::Removed), &x).0);
        assert!(out.iter().zip(&removed).skip(96).zip(&x).all(|((o, r), x)| (o + r - x).abs() < 1e-6));
        assert!(rms_db(removed.into_iter()) > -50.0);
        let heard = run(&p, Some(Part::Detector), &x).0;
        assert!(level(&heard, 210.0) < level(&x, 210.0) - 40.0);
    }
}
