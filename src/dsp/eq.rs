//! Tone: up to BANDS parametric bands in series, each static or dynamic.

use super::color::ColorState;
use super::filter::{Analog, Svf, solve};
use super::math::{coef, db2lin_fast, exp2, lin2db, log2};
use super::params::{Tone, fix};
use super::{FRAME, FxMeter, Part, SR};
use realfft::num_complex::Complex;
use serde::de::{SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ops::{Deref, DerefMut};

pub const BANDS: usize = 24;

/// `Band::slope` of a cut that drops like a wall. Other shapes read it as 96.
pub const BRICKWALL: u8 = 102;

/// Filter shape of an EQ band.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum BandKind {
    Bell,
    LowShelf,
    HighShelf,
    LowCut,
    HighCut,
    Notch,
    BandPass,
    /// Up on one side, down on the other, turning at `freq`.
    Tilt,
    /// The same as a straight line across the whole range.
    FlatTilt,
    /// Leaves the level alone and turns the phase.
    AllPass,
}

impl BandKind {
    pub const ALL: [BandKind; 10] = [
        Self::Bell,
        Self::LowShelf,
        Self::HighShelf,
        Self::LowCut,
        Self::HighCut,
        Self::Notch,
        Self::BandPass,
        Self::Tilt,
        Self::FlatTilt,
        Self::AllPass,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Bell => "Bell",
            Self::LowShelf => "Low shelf",
            Self::HighShelf => "High shelf",
            Self::LowCut => "Low cut",
            Self::HighCut => "High cut",
            Self::Notch => "Notch",
            Self::BandPass => "Band pass",
            Self::Tilt => "Tilt",
            Self::FlatTilt => "Flat tilt",
            Self::AllPass => "All pass",
        }
    }

    /// Cuts, notches and passes have no gain, only frequency and Q.
    pub fn has_gain(self) -> bool {
        matches!(self, Self::Bell | Self::LowShelf | Self::HighShelf | Self::Tilt | Self::FlatTilt)
    }

    /// The values of `Band::slope` that sound different, for a menu. A bell, notch or band pass has
    /// two sides, so its steps are twice as far apart.
    pub fn slopes(self) -> &'static [u8] {
        match self {
            Self::LowCut | Self::HighCut => &[6, 12, 18, 24, 30, 36, 42, 48, 54, 60, 66, 72, 78, 84, 90, 96, BRICKWALL],
            Self::LowShelf | Self::HighShelf | Self::Tilt => &[6, 12, 18, 24, 30, 36, 42, 48, 54, 60, 66, 72, 78, 84, 90, 96],
            Self::Bell | Self::Notch | Self::BandPass => &[12, 24, 36, 48, 60, 72, 84, 96],
            Self::FlatTilt | Self::AllPass => &[],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Band {
    pub kind: BandKind,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
    pub on: bool,
    /// dB per octave, 6..96 in steps of 6, or BRICKWALL (cuts). For a bell, notch or band pass: how
    /// steep its sides are, in steps of 12. `BandKind::slopes` lists them.
    pub slope: u8,
    /// How far the gain moves when the band's sound gets loud: -6 with a gain of 0 ducks it by
    /// up to 6 dB, +6 lifts it. 0 = a static band.
    pub dyn_db: f32,
    /// The threshold follows the sound's own level.
    pub dyn_auto: bool,
    pub dyn_threshold_db: f32,
    pub dyn_attack_ms: f32,
    pub dyn_release_ms: f32,
    /// Listen to `sc_lo`..`sc_hi` instead of to the band's own range.
    pub sc_free: bool,
    pub sc_lo: f32,
    pub sc_hi: f32,
    /// Moves only the frequencies in the band that stick out, not the whole band.
    pub spectral: bool,
    /// 0..1: how narrow the pieces a spectral band works on are.
    pub density: f32,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            kind: BandKind::Bell,
            freq: 1000.0,
            gain_db: 0.0,
            q: 0.707,
            on: true,
            slope: 12,
            dyn_db: 0.0,
            dyn_auto: true,
            dyn_threshold_db: -30.0,
            dyn_attack_ms: 5.0,
            dyn_release_ms: 100.0,
            sc_free: false,
            sc_lo: 20.0,
            sc_hi: 20_000.0,
            spectral: false,
            density: 0.5,
        }
    }
}

impl Band {
    /// A static band, switched on.
    pub fn new(kind: BandKind, freq: f32, q: f32, gain_db: f32) -> Self {
        Self { kind, freq, q, gain_db, ..Self::default() }
    }

    /// Its gain moves with the sound.
    pub fn dynamic(&self) -> bool {
        self.dyn_db != 0.0 && self.kind.has_gain()
    }

    pub(super) fn sanitize(&mut self) {
        let d = Self::default();
        fix(&mut self.freq, 20.0, 20_000.0, d.freq);
        fix(&mut self.q, 0.1, 40.0, d.q);
        fix(&mut self.gain_db, -30.0, 30.0, d.gain_db);
        self.slope = self.slope.clamp(6, BRICKWALL) / 6 * 6;
        fix(&mut self.dyn_db, -30.0, 30.0, d.dyn_db);
        fix(&mut self.dyn_threshold_db, -80.0, 0.0, d.dyn_threshold_db);
        fix(&mut self.dyn_attack_ms, 0.1, 500.0, d.dyn_attack_ms);
        fix(&mut self.dyn_release_ms, 5.0, 2500.0, d.dyn_release_ms);
        fix(&mut self.sc_lo, 20.0, 16_000.0, d.sc_lo);
        fix(&mut self.sc_hi, 30.0, 20_000.0, d.sc_hi);
        self.sc_hi = self.sc_hi.max(self.sc_lo * 1.2);
        fix(&mut self.density, 0.0, 1.0, d.density);
    }
}

/// A Tone's bands (None = unused). Saved as a list up to the last one used; saves from before
/// there were 24 hold a tuple of 5.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bands(pub [Option<Band>; BANDS]);

impl Default for Bands {
    fn default() -> Self {
        Self([None; BANDS])
    }
}

impl Deref for Bands {
    type Target = [Option<Band>; BANDS];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Bands {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// The first BANDS of them.
impl From<&[Option<Band>]> for Bands {
    fn from(from: &[Option<Band>]) -> Self {
        let mut b = Self::default();
        b.iter_mut().zip(from).for_each(|(b, f)| *b = *f);
        b
    }
}

impl Serialize for Bands {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let used = self.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        self.0[..used].serialize(s)
    }
}

impl<'de> Deserialize<'de> for Bands {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Bands;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a list of bands")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<Bands, A::Error> {
                let mut b = Bands::default();
                let mut i = 0;
                while let Some(band) = s.next_element::<Option<Band>>()? {
                    if let Some(free) = b.get_mut(i) {
                        *free = band;
                    }
                    i += 1;
                }
                Ok(b)
            }
        }
        d.deserialize_any(V)
    }
}

// The bands' filters.

/// The most sections a band takes: 96 dB per octave.
const SECS: usize = 8;

/// The gains a band reaches and works with, dB.
const MAX_DB: f32 = 30.0;

/// A 12th-order elliptic low pass (0.02 dB of ripple up to 1, 90 dB down from 1.15), as sections:
/// the zero's and the pole's frequency, the pole's Q. scipy.signal.ellipap(12, 0.02, 90).
const WALL: [(f64, f64, f64); 6] = [
    (6.3196301026, 0.4487010875, 0.5634017775),
    (2.2672368404, 0.6399705903, 1.0352193231),
    (1.5456155281, 0.8171090007, 2.0671165058),
    (1.2911256138, 0.9292284528, 4.2064294694),
    (1.1857950354, 0.9891214270, 9.2550905425),
    (1.1460282470, 1.0143649298, 32.2663485404),
];

/// Up to N of something, without a heap.
#[derive(Clone, Copy)]
struct Few<T, const N: usize> {
    v: [T; N],
    n: usize,
}

impl<T: Copy, const N: usize> Few<T, N> {
    fn new(fill: T) -> Self {
        Self { v: [fill; N], n: 0 }
    }
    fn put(&mut self, t: T) {
        self.v[self.n] = t;
        self.n += 1;
    }
}

impl<T, const N: usize> Deref for Few<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.v[..self.n]
    }
}

impl Band {
    /// The slope it runs at, in filter orders (6 dB per octave each).
    fn order(&self) -> usize {
        self.slope.clamp(6, 96) as usize / 6
    }

    /// Its analogue filters at a gain of `gain_db`, around `freq`. Together they're what the band
    /// should sound like; `design` makes them digital. Not for the kinds `design` does itself.
    ///
    /// With u = f / freq, G the gain and n the order: cuts are Butterworth. A low shelf is
    /// |H|^2 = (u^2n + G) / (u^2n + 1/G), half the gain at `freq` whatever the slope. A bell is that
    /// shelf with q (u - 1/u) for u, a notch and a band pass are cuts made the same way (n = 1 per
    /// 12 dB there). Q only sharpens the last section of a cut or shelf.
    fn analog(&self, gain_db: f64) -> Few<Analog, SECS> {
        use BandKind::*;
        let mut out = Few::new(Analog { n: [1.0, 2.0, 1.0], d: [1.0, 2.0, 1.0] });
        let q = self.q as f64;
        let sided = matches!(self.kind, LowCut | HighCut | LowShelf | HighShelf | Tilt);
        let n = if sided { self.order() } else { self.order().div_ceil(2) };
        let gain = if self.kind == Tilt { 2.0 * gain_db } else { gain_db };
        // The shelf's zeros sit at `r` and its poles at 1 / `r`.
        let r = 10f64.powf(gain / 40.0 / n as f64);
        let r2 = r * r;
        if n % 2 == 1 {
            out.put(match self.kind {
                LowCut => Analog { n: [0.0, 1.0, 0.0], d: [1.0, 1.0, 0.0] },
                HighCut => Analog { n: [1.0, 0.0, 0.0], d: [1.0, 1.0, 0.0] },
                LowShelf => Analog { n: [r, 1.0, 0.0], d: [1.0 / r, 1.0, 0.0] },
                HighShelf | Tilt => Analog { n: [1.0, r, 0.0], d: [1.0, 1.0 / r, 0.0] },
                Notch => Analog { n: [1.0, 0.0, 1.0], d: [1.0, 1.0 / q, 1.0] },
                BandPass => Analog { n: [0.0, 1.0 / q, 0.0], d: [1.0, 1.0 / q, 1.0] },
                _ => Analog { n: [1.0, r / q, 1.0], d: [1.0, 1.0 / (r * q), 1.0] },
            });
        }
        for j in 0..n / 2 {
            // 1 / Q of the j-th Butterworth pair, sharpest first.
            let mut c = 2.0 * ((2 * j + 1) as f64 * std::f64::consts::PI / (2 * n) as f64).sin();
            if sided && j == 0 {
                c /= q * std::f64::consts::SQRT_2;
            }
            match self.kind {
                LowCut => out.put(Analog { n: [0.0, 0.0, 1.0], d: [1.0, c, 1.0] }),
                HighCut => out.put(Analog { n: [1.0, 0.0, 0.0], d: [1.0, c, 1.0] }),
                LowShelf => out.put(Analog { n: [r2, r * c, 1.0], d: [1.0 / r2, c / r, 1.0] }),
                HighShelf | Tilt => out.put(Analog { n: [1.0, r * c, r2], d: [1.0, c / r, 1.0 / r2] }),
                // A pair becomes two: one below `freq`, one above.
                kind => {
                    let split = |r: f64| {
                        let p = Complex::new(-c / 2.0, (1.0 - c * c / 4.0).max(0.0).sqrt()) * (r / q);
                        let z = (p + (p * p - 4.0).sqrt()) / 2.0;
                        let z = if z.norm_sqr() < 1.0 { z.inv() } else { z };
                        (z.norm_sqr(), -2.0 * z.re)
                    };
                    let (w, s) = split(if kind == Bell { 1.0 / r } else { 1.0 });
                    let (lo, hi) = ([1.0 / w, s / w, 1.0], [w, s, 1.0]);
                    let (nlo, nhi) = match kind {
                        Notch => ([1.0, 0.0, 1.0], [1.0, 0.0, 1.0]),
                        BandPass => ([0.0, 1.0 / q, 0.0], [0.0, 1.0 / q, 0.0]),
                        _ => {
                            let (w, s) = split(r);
                            ([1.0 / w, s / w, 1.0], [w, s, 1.0])
                        }
                    };
                    out.put(Analog { n: nlo, d: lo });
                    out.put(Analog { n: nhi, d: hi });
                }
            }
        }
        out
    }

    /// Its filters at a gain of `gain_db`: always as many of them, whatever the gain.
    fn design(&self, gain_db: f32) -> Few<Svf, SECS> {
        use BandKind::*;
        let mut out = Few::new(Svf::PASS);
        let (f0, q, gain) = (self.freq as f64, self.q as f64, gain_db as f64);
        match self.kind {
            AllPass => {
                let half = Analog { n: [1.0, 1.0 / q, 1.0], d: [1.0, 1.0 / q, 1.0] };
                let s = Svf::bilinear(&half, f0);
                out.put(Svf { n: [1.0, -s.k, 1.0], ..s });
            }
            FlatTilt => {
                // Poles and zeros take turns on the real axis, evenly spaced in octaves: how far the
                // zeros sit before the poles sets the slope (Smith and Smith 2016). `gain_db` is
                // what's reached 5 octaves above `freq`.
                const STEP: f64 = 14.0 / 12.0;
                let shift = 2f64.powf(gain / 5.0 / 6.0206 * STEP / 2.0);
                // Two pairs to a section, 1 / R apart.
                const R: f64 = 0.4454493591; // 2^-STEP
                for i in 0..SECS - 2 {
                    let low = 5.0 * 2f64.powf((2 * i) as f64 * STEP + STEP / 2.0);
                    let pair = |s: f64| [1.0, s * (1.0 + R), s * s * R];
                    out.put(Svf::matched(&Analog { n: pair(shift), d: pair(1.0 / shift) }, low));
                }
                let level = out.iter().map(|s| s.power(f0)).product::<f64>().sqrt();
                out.v[0].n = out.v[0].n.map(|n| n / level);
            }
            LowCut | HighCut if self.slope > 96 => {
                for (z, w, q) in WALL {
                    let (n, d) = ([w * w, 0.0, w * w / (z * z)], [w * w, w / q, 1.0]);
                    let flip = |c: [f64; 3]| [c[2], c[1], c[0]];
                    let a = if self.kind == HighCut { Analog { n, d } } else { Analog { n: flip(n), d: flip(d) } };
                    out.put(Svf::bilinear(&a, f0));
                }
            }
            kind => {
                for a in self.analog(gain).iter() {
                    out.put(Svf::matched(a, f0));
                }
                if kind == Tilt {
                    out.v[0].n = out.v[0].n.map(|n| n * 10f64.powf(-gain / 20.0));
                }
            }
        }
        out
    }

    /// Its gain and how far that can move, dB, once `scale` and the limits are on.
    pub fn reach(&self, scale: f32) -> (f32, f32) {
        let gain = if self.kind.has_gain() { (self.gain_db * scale).clamp(-MAX_DB, MAX_DB) } else { 0.0 };
        let moved = if self.dynamic() { (gain + self.dyn_db * scale).clamp(-MAX_DB, MAX_DB) - gain } else { 0.0 };
        (gain, moved)
    }
}

fn response(b: &Band, gain_db: f32, freqs: &[f32]) -> Vec<f32> {
    let s = b.design(gain_db);
    freqs.iter().map(|&f| 10.0 * s.iter().map(|s| s.power(f as f64)).product::<f64>().max(1e-20).log10() as f32).collect()
}

/// One band's magnitude response in dB at each frequency, for drawing: at rest, for a dynamic one.
pub fn band_response(b: &Band, freqs: &[f32]) -> Vec<f32> {
    response(b, b.gain_db, freqs)
}

/// The whole EQ's magnitude response in dB at each frequency, for drawing the curve: with `scale`,
/// and with the dynamic bands where `moved` (`Meters::eq_moved_db`; zeros = at rest) has them.
/// Without `output_db` and the automatic gain, and without what a spectral band moves: that's only
/// a few narrow pieces.
pub fn eq_curve(t: &Tone, moved: &[f32; BANDS], freqs: &[f32]) -> Vec<f32> {
    let mut sum = vec![0.0; freqs.len()];
    for (b, moved) in t.bands.iter().zip(moved) {
        let Some(b) = b.filter(|b| b.on) else { continue };
        let gain = b.reach(t.scale).0 + if b.dynamic() && !b.spectral { *moved } else { 0.0 };
        sum.iter_mut().zip(response(&b, gain, freqs)).for_each(|(s, g)| *s += g);
    }
    sum
}

// The running state.

/// A dynamic band's gain moves in straight lines, one per this many samples.
const BLOCK: usize = 32;
const BLOCKS: usize = FRAME / BLOCK;

/// A whole-band dynamic band's filters are worked out at this many gains; in between it slides
/// from one to the next.
const KNOTS: usize = 8;

/// Turns a dynamic band's threshold into a gentle bend, this many dB wide for a range (made for
/// ranges of 1 to 30 dB).
fn knee(range: f32) -> f32 {
    4.0 + range * range / 21.7
}

/// Louder than any sound: a broken sample.
const LOUD: f32 = 1e4;

/// The spectrum of a raised voice, between talking and singing (ANSI S3.5-1997, table 3, with the ends
/// from Byrne et al. 1994), through the loudness meter's K weighting (ITU-R BS.1770): Hz and dB. What
/// the automatic gain listens to.
const VOICE: [(f32, f32); 22] = [
    (100.0, -15.0),
    (125.0, -15.5),
    (160.0, -11.8),
    (200.0, -10.5),
    (250.0, -4.4),
    (315.0, -3.7),
    (400.0, -2.1),
    (500.0, 0.0),
    (630.0, -0.3),
    (800.0, -1.5),
    (1000.0, -2.6),
    (1250.0, -3.0),
    (1600.0, -4.3),
    (2000.0, -5.8),
    (2500.0, -7.3),
    (3150.0, -8.2),
    (4000.0, -10.4),
    (5000.0, -14.7),
    (6300.0, -17.5),
    (8000.0, -19.0),
    (10000.0, -21.1),
    (12500.0, -21.7),
];

/// What makes up for bands with these responses (dB at VOICE's frequencies, all bands added up).
fn make_up(curve: &[f32]) -> f32 {
    let (mut all, mut left) = (0.0, 0.0);
    for ((_, w), c) in VOICE.iter().zip(curve) {
        all += db2lin_fast(2.0 * w);
        left += db2lin_fast(2.0 * (w + c));
    }
    (-10.0 * (left / all).log10()).clamp(-MAX_DB, MAX_DB)
}

/// The gain `Tone::auto_gain` adds, dB: it evens out what the bands at rest do to the loudness of
/// a typical voice. From the curve alone, so it never pumps.
pub fn auto_gain_db(t: &Tone) -> f32 {
    make_up(&eq_curve(t, &[0.0; BANDS], &VOICE.map(|(f, _)| f)))
}

#[inline(always)]
fn fma<const F: bool>(a: f32, b: f32, c: f32) -> f32 {
    // Without the instruction, `mul_add` is a slow library call.
    if F { a.mul_add(b, c) } else { a * b + c }
}

#[derive(Clone, Copy)]
#[repr(align(32))]
struct Lanes<const N: usize>([f32; N]);

/// One sample through N filters at once: Zavalishin's and Simper's trapezoidal state variable
/// filter. `c` is `Svf::coefs`; lanes that aren't `on` keep their state.
#[inline(always)]
fn step<const N: usize, const F: bool>(c: &[Lanes<N>; 6], s: &mut [Lanes<N>; 2], x: &[f32; N], on: Option<&[bool; N]>) -> [f32; N] {
    let [a1, c2, c3, m0, h1, h2] = c;
    let [s1, s2] = s;
    let mut y = [0.0; N];
    for i in 0..N {
        let d = x[i] - s2.0[i];
        let n2 = fma::<F>(c3.0[i], d, fma::<F>(c2.0[i], s1.0[i], s2.0[i]));
        let n1 = fma::<F>(a1.0[i], s1.0[i], c2.0[i] * d);
        y[i] = fma::<F>(h1.0[i], s1.0[i] + n1, fma::<F>(h2.0[i], s2.0[i] + n2, m0.0[i] * x[i]));
        s1.0[i] = if on.is_none_or(|on| on[i]) { n1 } else { s1.0[i] };
        s2.0[i] = if on.is_none_or(|on| on[i]) { n2 } else { s2.0[i] };
    }
    y
}

/// N filters in series over `x`, all of them at once: each works two samples behind the one before
/// it, and the ends of `x` are made up for, so nothing is late. `at`: the filters' numbers at each
/// block's edge, or just the one set.
#[inline(always)]
fn cascade<const N: usize, const EDGES: usize, const F: bool>(at: &[[Lanes<N>; 6]; EDGES], s: &mut [Lanes<N>; 2], x: &mut [f32]) {
    const LAG: usize = 2;
    let (len, skew) = (x.len(), LAG * (N - 1));
    let (mut c, mut dc, mut st) = (at[0], [Lanes([0.0; N]); 6], *s);
    let mut late = [[0.0; N]; LAG];
    for t in 0..len + skew {
        if EDGES > 1 && t % BLOCK < LAG * N && t % LAG == 0 {
            // One filter gets to its next block.
            let k = t % BLOCK / LAG;
            if t >= LAG * k {
                let b = t / BLOCK;
                for j in 0..6 {
                    let from = at[b.min(EDGES - 1)][j].0[k];
                    c[j].0[k] = from;
                    dc[j].0[k] = (at[(b + 1).min(EDGES - 1)][j].0[k] - from) / BLOCK as f32;
                }
            }
        }
        let mut i = [0.0; N];
        i[1..].copy_from_slice(&late[LAG - 1][..N - 1]);
        i[0] = if t < len { x[t] } else { 0.0 };
        let y = if t >= skew && t < len {
            step::<N, F>(&c, &mut st, &i, None)
        } else {
            let on = std::array::from_fn(|k| t >= LAG * k && t - LAG * k < len);
            step::<N, F>(&c, &mut st, &i, Some(&on))
        };
        if EDGES > 1 {
            for (c, d) in c.iter_mut().zip(&dc) {
                (0..N).for_each(|i| c.0[i] += d.0[i]);
            }
        }
        late[1] = late[0];
        late[0] = y;
        if t >= skew {
            x[t - skew] = y[N - 1];
        }
    }
    *s = st;
}

/// N pairs of filters side by side on the same sound. `top`: how loud each one's got, per block,
/// where `env` falls by `fall` per sample. Their sum is added to `sum`.
#[inline(always)]
fn listen_in<const N: usize, const F: bool>(
    c: &[[Lanes<N>; 6]; 2],
    s: &mut [[Lanes<N>; 2]; 2],
    env: &mut Lanes<N>,
    fall: &Lanes<N>,
    x: &[f32],
    top: &mut [Lanes<N>; BLOCKS],
    mut sum: Option<&mut [f32; FRAME]>,
) {
    let (mut st, mut e) = (*s, *env);
    for (b, (x, top)) in x.chunks(BLOCK).zip(top).enumerate() {
        let mut t = Lanes([0.0; N]);
        for (n, x) in x.iter().enumerate() {
            let y = step::<N, F>(&c[0], &mut st[0], &[*x; N], None);
            let y = step::<N, F>(&c[1], &mut st[1], &y, None);
            for i in 0..N {
                let (y, d) = (y[i].abs(), e.0[i] * fall.0[i]);
                e.0[i] = if y > d { y } else { d };
                t.0[i] = if e.0[i] > t.0[i] { e.0[i] } else { t.0[i] };
            }
            if let Some(sum) = &mut sum {
                sum[b * BLOCK + n] += y.iter().sum::<f32>();
            }
        }
        *top = t;
    }
    (*s, *env) = (st, e);
}

/// Sum of squares.
#[inline(always)]
fn energy(x: &[f32]) -> f32 {
    let (whole, rest) = x.as_chunks::<8>();
    let mut sum = [0.0; 8];
    for x in whole {
        (0..8).for_each(|i| sum[i] += x[i] * x[i]);
    }
    sum.iter().sum::<f32>() + rest.iter().map(|x| x * x).sum::<f32>()
}

/// The most pieces a spectral band works with, and the most of its neighbours each looks at.
const PIECES: usize = 48;
const REACH: usize = 24;
/// Samples between two decisions of a spectral band.
const HOP: usize = 96;
/// How many pieces are worked out side by side: three AVX registers at a time beat both one or two
/// (each waits for its own last result) and all six (they don't fit).
const ROW: usize = 24;

/// Where a spectral band's pieces go. They sit on a grid that doesn't move with the band, so
/// dragging it doesn't disturb them.
#[derive(Clone, Copy)]
struct Grid {
    /// Pieces per octave.
    per_oct: f32,
    /// The first piece, counted from 20 Hz.
    first: usize,
    n: usize,
    /// How much of the band's range each may use, -1..1.
    w: [f32; PIECES],
}

impl Grid {
    fn hz(&self, i: usize) -> f32 {
        20.0 * exp2((self.first + i) as f32 / self.per_oct)
    }

    fn new(b: &Band, moved: f32) -> Self {
        const EDGE: f32 = 0.125;
        let shape = b.analog(moved as f64);
        let level = if b.kind == BandKind::Tilt { -1.0 } else { 0.0 };
        // ponytail: a flat tilt's own line, 5 octaves to full range.
        let w = |f: f32| match b.kind {
            BandKind::FlatTilt => (log2(f / b.freq) / 5.0).clamp(-1.0, 1.0),
            _ => {
                let u2 = (f / b.freq).powi(2) as f64;
                let db = 10.0 * shape.iter().map(|a| a.power(u2)).product::<f64>().log10() as f32;
                (db / moved + level).clamp(-1.0, 1.0)
            }
        };
        let middle = 20.0f32.max(b.freq.min(18_000.0));
        let mut g = Self { per_oct: 0.0, first: 0, n: 0, w: [0.0; PIECES] };
        // From 4.5 pieces per octave up to 18, or as many as there are for this range.
        // ponytail: in steps, as each starts the pieces over.
        let mut fit = |steps: i32| {
            g.per_oct = 4.5 * exp2(steps as f32 / 4.0);
            let top = (g.per_oct * log2(18_000.0 / 20.0)) as usize;
            // The band's range is where it does at least an eighth of what it does at most, and
            // never narrower than a piece.
            let at = ((g.per_oct * log2(middle / 20.0)).round() as usize).min(top);
            let used = |i: &usize| *i == at || w(20.0 * exp2(*i as f32 / g.per_oct)).abs() > EDGE;
            let (lo, hi) = ((0..at).find(used).unwrap_or(at), (at..=top).rev().find(used).unwrap_or(at));
            // And the neighbours to compare the outermost with.
            let edge = (0.7 * g.per_oct).round() as usize;
            g.first = lo.saturating_sub(edge);
            g.n = (hi + edge).min(top) + 1 - g.first;
            g.n <= PIECES
        };
        let most = (1..=8).rev().find(|s| fit(*s)).unwrap_or(0);
        fit((b.density * most as f32).round() as i32);
        g.n = g.n.min(PIECES);
        for i in 0..g.n {
            let w = if b.kind == BandKind::Bell && (g.hz(i) / middle).max(middle / g.hz(i)) < exp2(0.5 / g.per_oct) { 1.0 } else { w(g.hz(i)) };
            g.w[i] = if w.abs() > EDGE { w } else { 0.0 };
        }
        g
    }
}

/// A spectral band at work: a row of narrow band passes, each adding or taking away its own piece of
/// the sound (nothing at rest, so there's no colour and no delay). A piece moves when it's louder
/// than the loudest ones on both sides of it, a third of an octave to an octave away, would have it.
#[derive(Clone, Copy)]
struct Bank {
    grid: Grid,
    /// Wrong pieces for what the band is set to by now: fades out, then starts over.
    leaving: bool,
    range: f32,
    manual: Option<f32>,
    /// How much of the way it goes in one HOP.
    attack: f32,
    release: f32,
    /// Frequency (tan) and half of 1 / Q.
    at: [f32; PIECES],
    k: [f32; PIECES],
    s: [[f32; PIECES]; 2],
    /// Level (as power), how much of it stays per HOP, and the gain in dB and as what's added.
    e: [f32; PIECES],
    keep: [f32; PIECES],
    g: [f32; PIECES],
    m: [f32; PIECES],
}

impl Bank {
    fn new(grid: Grid) -> Self {
        let zero = [0.0; PIECES];
        Self { grid, leaving: false, range: 0.0, manual: None, attack: 0.0, release: 0.0, at: zero, k: zero, s: [zero; 2], e: zero, keep: zero, g: zero, m: zero }
    }

    /// Takes on a band's settings. False if its pieces can't become the new ones without a jump.
    fn set(&mut self, b: &Band, moved: f32, grid: &Grid) -> bool {
        let shift = grid.first as i32 - self.grid.first as i32;
        let old = |i: usize| usize::try_from(i as i32 + shift).ok().filter(|i| *i < PIECES);
        let kept = |i: usize| (0..grid.n as i32).contains(&(i as i32 - shift));
        if self.leaving || grid.per_oct != self.grid.per_oct || (0..self.grid.n).any(|i| !kept(i) && self.m[i].abs() > 1e-3) {
            return false;
        }
        for v in self.s.iter_mut().chain([&mut self.e, &mut self.g, &mut self.m]) {
            *v = std::array::from_fn(|i| old(i).filter(|_| i < grid.n).map_or(0.0, |i| v[i]));
        }
        self.grid = *grid;
        (self.range, self.manual) = (moved, (!b.dyn_auto).then_some(b.dyn_threshold_db));
        (self.attack, self.release) = (1.0 - per(HOP, b.dyn_attack_ms), 1.0 - per(HOP, b.dyn_release_ms));
        (self.at, self.k) = ([0.0; PIECES], [0.0; PIECES]);
        for i in 0..grid.n {
            let f = grid.hz(i);
            // Each is 4.8 dB down at its neighbours' frequencies, up to the top: a digital filter gets
            // narrower towards 24 kHz, so `k` has to grow.
            let g = |f: f32| (std::f64::consts::PI * f as f64 / SR as f64).tan();
            let (lo, at, hi) = (g(f / exp2(1.0 / grid.per_oct)), g(f), g(f * exp2(1.0 / grid.per_oct)));
            let k = ((hi / at - at / hi + at / lo - lo / at) / 8f64.sqrt()) as f32;
            (self.at[i], self.k[i]) = (at as f32, k / 2.0);
            self.keep[i] = per(HOP, (1500.0 / (std::f32::consts::PI * f * k)).max(5.0));
        }
        true
    }

    /// The strongest movement among its pieces, dB.
    fn moved(&self) -> f32 {
        self.g.iter().fold(0.0, |a: f32, b| if b.abs() > a.abs() { *b } else { a })
    }

    #[inline(always)]
    fn run<const F: bool>(&mut self, x: &mut [f32]) {
        // The band pass is k (s1 + n1) / 2; the k / 2 goes into the gains and the level.
        let len = x.len();
        for (h, x) in x.chunks_mut(HOP).enumerate() {
            let to = if self.leaving { self.m.map(|m| m * (1.0 - ((h + 1) * HOP) as f32 / len as f32).max(0.0)) } else { self.decide() };
            // What the pieces add, still in eight sums.
            let mut add = [Lanes([0.0; 8]); HOP];
            for i in (0..self.grid.n).step_by(ROW) {
                let row = |v: &[f32; PIECES]| Lanes::<ROW>(std::array::from_fn(|j| v[i + j]));
                let (mut s, mut m, end) = (self.s.each_ref().map(row), row(&self.m), row(&to));
                // What `Svf::coefs` starts with.
                let (at, k) = (row(&self.at), row(&self.k));
                let mut c = [Lanes([0.0; ROW]); 3];
                for j in 0..ROW {
                    let a = 2.0 / (1.0 + at.0[j] * (at.0[j] + 2.0 * k.0[j]));
                    (c[0].0[j], c[1].0[j], c[2].0[j]) = (a - 1.0, at.0[j] * a, at.0[j] * at.0[j] * a);
                }
                let dm = Lanes::<ROW>(std::array::from_fn(|j| (end.0[j] - m.0[j]) * k.0[j] / x.len() as f32));
                (0..ROW).for_each(|j| m.0[j] *= k.0[j]);
                let mut e = Lanes([0.0; ROW]);
                for (x, add) in x.iter().zip(&mut add) {
                    let mut y = [0.0; ROW];
                    for j in 0..ROW {
                        let d = *x - s[1].0[j];
                        let n2 = fma::<F>(c[2].0[j], d, fma::<F>(c[1].0[j], s[0].0[j], s[1].0[j]));
                        let n1 = fma::<F>(c[0].0[j], s[0].0[j], c[1].0[j] * d);
                        let bp = s[0].0[j] + n1;
                        (s[0].0[j], s[1].0[j]) = (n1, n2);
                        e.0[j] = fma::<F>(bp, bp, e.0[j]);
                        m.0[j] += dm.0[j];
                        y[j] = bp * m.0[j];
                    }
                    for y in y.as_chunks::<8>().0 {
                        (0..8).for_each(|j| add.0[j] += y[j]);
                    }
                }
                for j in 0..ROW {
                    let keep = self.keep[i + j];
                    self.e[i + j] = settle(keep * self.e[i + j] + (1.0 - keep) * e.0[j] * k.0[j] * k.0[j] / x.len() as f32);
                    (0..2).for_each(|n| self.s[n][i + j] = settle(s[n].0[j]));
                }
            }
            x.iter_mut().zip(&add).for_each(|(x, a)| *x += a.0.iter().sum::<f32>());
            self.m = to;
        }
    }

    /// The gains the pieces go to next, from how loud they are by now.
    #[inline(always)]
    fn decide(&mut self) -> [f32; PIECES] {
        const N: usize = PIECES;
        const NONE: f32 = -999.0;
        /// How far a piece may stick out, and how gently it starts to matter, dB.
        const MARGIN: f32 = 3.0;
        const BEND: f32 = 6.0;
        /// The gain that makes the pieces and their neighbours' skirts add up to what was asked.
        const APART: [f32; 7] = [-0.014, 0.0123, -0.377, 1.2508, -0.377, 0.0123, -0.014];
        let n = self.grid.n;
        let mut level = [NONE; PIECES + 2 * REACH];
        for i in 0..N {
            level[REACH + i] = 3.0103 * log2(2.0 * self.e[i] + 1e-9);
        }
        level[REACH + n..].fill(NONE);
        let level = &level;
        // The loudest neighbours below and above, and how far away they are.
        let (mut below, mut above) = ((Lanes([NONE; N]), Lanes([1.0; N])), (Lanes([NONE; N]), Lanes([1.0; N])));
        let (near, far) = ((self.grid.per_oct / 3.0 - 0.01).ceil() as usize, (self.grid.per_oct * 1.2) as usize);
        for d in near..=far {
            let (down, up) = (&level[REACH - d..][..N], &level[REACH + d..][..N]);
            for i in 0..N {
                let (l, u) = (down[i], up[i]);
                below.1.0[i] = if l > below.0.0[i] { d as f32 } else { below.1.0[i] };
                below.0.0[i] = if l > below.0.0[i] { l } else { below.0.0[i] };
                above.1.0[i] = if u > above.0.0[i] { d as f32 } else { above.1.0[i] };
                above.0.0[i] = if u > above.0.0[i] { u } else { above.0.0[i] };
            }
        }
        let (range, sign) = (self.range.abs(), self.range.signum());
        let (auto, manual) = (self.manual.is_none(), self.manual.unwrap_or(0.0));
        let mut gain = [0.0; N];
        for i in 0..N {
            let ((lo, dl), (hi, dh)) = ((below.0.0[i], below.1.0[i]), (above.0.0[i], above.1.0[i]));
            let line = lo + (hi - lo) * dl / (dl + dh);
            let line = if lo == NONE { hi } else { line };
            let line = if hi == NONE { lo } else { line };
            let l = level[REACH + i];
            let line = if auto { line + MARGIN } else { manual };
            let over = l - line + BEND / 2.0;
            let over = if over > BEND { over - BEND / 2.0 } else { over.max(0.0) * over.max(0.0) / (2.0 * BEND) };
            let over = if auto { 2.0 * over } else { over };
            let to = sign * over.min(range) * self.grid.w[i];
            let g = self.g[i];
            let g = g + (to - g) * if to.abs() > g.abs() { self.attack } else { self.release };
            gain[i] = if to == 0.0 && g.abs() < 1e-3 { 0.0 } else { g };
        }
        self.g = gain;
        let mut add = [0.0; N + 6];
        for (add, g) in add[3..].iter_mut().zip(&gain) {
            *add = db2lin_fast(*g) - 1.0;
        }
        let mut m = [0.0; PIECES];
        for (j, apart) in APART.iter().enumerate() {
            m.iter_mut().zip(&add[j..]).for_each(|(m, a)| *m += apart * a);
        }
        m
    }
}

/// What stays after `n` samples of a one-pole fall with a time constant of `ms`.
fn per(n: usize, ms: f32) -> f32 {
    (-(n as f32) / (ms * 0.001 * SR)).exp()
}

type Coefs = [f32; 6];

#[inline(always)]
fn slide(a: &Coefs, b: &Coefs, t: f32) -> Coefs {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Whether its states die away by themselves (Jury's test, written so that nothing cancels at low
/// frequencies).
fn settles([a1, c2, c3, ..]: &Coefs) -> bool {
    a1 * (1.0 - c3) + c2 * c2 < 1.0 && c3 * (1.0 - a1) + c2 * c2 > 0.0 && (1.0 + a1) * (2.0 - c3) + c2 * c2 > 0.0
}

/// What a band works on, as a pair of filters: what a dynamic one listens to (`free`: in the
/// range it was given), and what's heard when it's listened to by itself.
fn region(b: &Band, free: bool) -> [Svf; 2] {
    use BandKind::*;
    let at = |f: f32, k: f32, n: [f64; 3]| Svf { g: (std::f64::consts::PI * f as f64 / SR as f64).tan(), k: k as f64, n };
    let below = |f| at(f, std::f32::consts::SQRT_2, [1.0, 0.0, 0.0]);
    let above = |f| at(f, std::f32::consts::SQRT_2, [0.0, 0.0, 1.0]);
    let pass = Svf::PASS;
    match b.kind {
        _ if free => [above(b.sc_lo), below(b.sc_hi)],
        LowShelf | LowCut => [below(b.freq), pass],
        HighShelf | HighCut => [above(b.freq), pass],
        kind => {
            // Half as wide again as the band.
            let k = 1.0 / (1.5 * if kind == FlatTilt { 0.707 } else { b.q });
            [at(b.freq, k, [0.0, k as f64, 0.0]), pass]
        }
    }
}

/// How much of each frequency is left, in dB, of a band that's listened to by itself, for drawing;
/// with `detector`, of what makes a dynamic one move.
pub fn heard_response(b: &Band, detector: bool, freqs: &[f32]) -> Vec<f32> {
    let s = region(b, detector && b.sc_free && !b.spectral);
    freqs.iter().map(|&f| 10.0 * (s[0].power(f as f64) * s[1].power(f as f64)).max(1e-12).log10() as f32).collect()
}

/// The most sections that run in one pass over the sound.
const MOST: usize = 24;

/// A section that leaves the sound as it is.
const PASS: Coefs = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// How a band's gain moves.
#[derive(Clone, Copy)]
#[allow(clippy::large_enum_variant)] // no heap on the audio thread
enum Moves {
    Still,
    /// All of it: each section's filters from the gain at rest to the full range.
    Whole([[Coefs; KNOTS]; SECS]),
    /// Only what sticks out.
    Pieces(Bank),
}

/// One band at work.
#[derive(Clone, Copy)]
#[repr(C)]
struct Runner {
    /// The sections that run, and their states.
    n: usize,
    to: [Coefs; SECS],
    s: [[f32; 2]; SECS],
    /// It fades from `was` within this frame. `alike`: to the same filters set a bit differently,
    /// which go on from the same states.
    fading: bool,
    alike: bool,
    was: [Coefs; SECS],
    moves: Moves,
    /// How far its gain can move, and how much of that it does at each block's edge, dB.
    range: f32,
    path: [f32; BLOCKS + 1],
    /// The threshold, or None and it follows how loud it's been lately.
    manual: Option<f32>,
    lately: f32,
    /// How much of the way the gain goes in one block.
    attack: f32,
    release: f32,
    /// What it listens to.
    ear: [Coefs; 2],
    ear_s: [[f32; 2]; 2],
    env: f32,
    fall: f32,
    /// How loud that got last, dB.
    level: f32,
    /// What it adds at rest at VOICE's frequencies, dB.
    curve: [f32; VOICE.len()],
}

impl Default for Runner {
    fn default() -> Self {
        Self {
            n: 0,
            to: [PASS; SECS],
            s: [[0.0; 2]; SECS],
            fading: false,
            alike: false,
            was: [PASS; SECS],
            moves: Moves::Still,
            range: 0.0,
            path: [0.0; BLOCKS + 1],
            manual: None,
            lately: QUIET,
            attack: 0.0,
            release: 0.0,
            ear: [[0.0; 6]; 2],
            ear_s: [[0.0; 2]; 2],
            env: 0.0,
            fall: 0.0,
            level: 0.0,
            curve: [0.0; VOICE.len()],
        }
    }
}

/// The quietest an automatic threshold takes a band's loud parts to be, dB: noise alone doesn't move it.
const QUIET: f32 = -50.0;

impl Runner {
    /// Takes on new settings (None = off), fading there within a frame (`now`: at once). Returns how
    /// many filters that took to work out, or None if it has to be asked again after this frame.
    fn set(&mut self, set: Option<Band>, scale: f32, now: bool) -> Option<usize> {
        let band = set.map(|mut b| {
            b.sanitize();
            b
        });
        let (gain, moved) = band.map_or((0.0, 0.0), |b| b.reach(scale));
        let grid = band.filter(|b| b.spectral && moved != 0.0).map(|b| Grid::new(&b, moved));
        if let Moves::Pieces(bank) = &mut self.moves
            && !band.zip(grid).is_some_and(|(b, g)| bank.set(&b, moved, &g))
        {
            // Its pieces fade out first; the rest waits for that.
            bank.leaving = true;
            return None;
        }
        self.was = std::array::from_fn(|i| if i < self.n { self.at(i, BLOCKS) } else { PASS });
        let design = band.map_or(Few::new(Svf::PASS), |b| b.design(gain));
        let mut cost = design.n;
        self.n = design.n;
        self.to = std::array::from_fn(|i| design.get(i).map_or(PASS, Svf::coefs));
        // It can't have moved further than the new range goes, or the other way.
        let reach = if moved * self.range < 0.0 { 0.0 } else { moved.abs() };
        self.path = self.path.map(|p| p.min(reach));
        self.range = moved;
        self.moves = match (band, grid) {
            (Some(b), Some(grid)) => match self.moves {
                Moves::Pieces(bank) => Moves::Pieces(bank),
                _ => {
                    let mut bank = Bank::new(grid);
                    bank.set(&b, moved, &grid);
                    Moves::Pieces(bank)
                }
            },
            (Some(b), None) if moved != 0.0 => {
                let mut table = self.to.map(|c| [c; KNOTS]);
                for k in 1..KNOTS {
                    let design = b.design(gain + moved * k as f32 / (KNOTS - 1) as f32);
                    design.iter().zip(&mut table).for_each(|(s, t)| t[k] = s.coefs());
                }
                cost *= KNOTS;
                Moves::Whole(table)
            }
            _ => Moves::Still,
        };
        if let Some(b) = band.filter(Band::dynamic) {
            self.manual = (!b.dyn_auto).then_some(b.dyn_threshold_db);
            (self.attack, self.release) = (1.0 - per(BLOCK, b.dyn_attack_ms), 1.0 - per(BLOCK, b.dyn_release_ms));
            self.ear = region(&b, b.sc_free && !b.spectral).map(|s| s.coefs());
            let low = if b.sc_free { b.sc_lo } else { b.freq };
            // Three cycles of what it listens to, so the level doesn't ripple.
            self.fall = coef((3000.0 / low).clamp(1.0, 30.0));
        }
        self.curve = VOICE.map(|(f, _)| 10.0 * design.iter().map(|s| s.power(f as f64)).product::<f64>().max(1e-12).log10() as f32);
        self.fading = !now;
        Some(cost)
    }

    /// Where the gain goes in each block, from how loud its range got there.
    fn follow(&mut self, loud: &[f32; BLOCKS]) {
        let range = self.range.abs();
        let knee = knee(range);
        self.path[0] = self.path[BLOCKS];
        for (b, l) in loud.iter().enumerate() {
            let l = lin2db(*l);
            self.level = l;
            self.lately += if l > self.lately {
                (l - self.lately) * 0.02 // 33 ms
            } else if l > (self.lately - 30.0).min(QUIET) {
                -0.0013 // 2 dB a second, while there's something to hear
            } else {
                0.0
            };
            self.lately = self.lately.max(QUIET);
            let over = l - self.threshold() + knee / 2.0;
            let over = if over > knee { over - knee / 2.0 } else { over.max(0.0).powi(2) / (2.0 * knee) };
            let (to, was) = (over.min(range), self.path[b]);
            let now = was + (to - was) * if to > was { self.attack } else { self.release };
            self.path[b + 1] = if to == 0.0 && now < 0.005 { 0.0 } else { now };
        }
    }

    /// What its gain starts to move at, dB. On its own, so that the loudest it's been lately
    /// gets the whole range.
    fn threshold(&self) -> f32 {
        self.manual.unwrap_or(self.lately - self.range.abs())
    }

    /// Its filters change within this frame.
    fn gliding(&self) -> bool {
        matches!(self.moves, Moves::Whole(_)) && self.path.iter().any(|p| *p != self.path[0])
    }

    /// Section `i` at the edge of block `b`.
    #[inline(always)]
    fn at(&self, i: usize, b: usize) -> Coefs {
        match &self.moves {
            Moves::Whole(table) => {
                let p = (self.path[b] / self.range.abs()).min(1.0) * (KNOTS - 1) as f32;
                let k = (p as usize).saturating_sub(1).min(KNOTS - 4);
                let [a, b, c, d] = [0.0, 1.0, 2.0, 3.0].map(|i| p - k as f32 - i);
                let w = [-b * c * d / 6.0, a * c * d / 2.0, -a * b * d / 2.0, a * b * c / 6.0];
                let t = &table[i][k..k + 4];
                // A cubic through the four gains around it: nearly always within 0.1 dB, but where the
                // fit found another kind of answer for the next gain it can miss both and run away.
                // Between two filters that settle there's always one that does.
                let cubic = std::array::from_fn(|n| w[0] * t[0][n] + w[1] * t[1][n] + w[2] * t[2][n] + w[3] * t[3][n]);
                let k = (p as usize).min(KNOTS - 2);
                if settles(&cubic) { cubic } else { slide(&table[i][k], &table[i][k + 1], p - k as f32) }
            }
            _ => self.to[i],
        }
    }

    /// How far its gain has moved by now, dB. The strongest piece's, for a spectral band.
    fn moved(&self) -> f32 {
        match &self.moves {
            Moves::Still => 0.0,
            Moves::Whole(_) => self.path[BLOCKS] * self.range.signum(),
            Moves::Pieces(bank) => bank.moved(),
        }
    }
}

/// What can be listened to instead of the whole sound.
struct Parts {
    dry: [f32; FRAME],
    ears: [f32; FRAME],
    removed: [f32; FRAME],
}

fn whole(x: &[f32]) -> [f32; FRAME] {
    let mut all = [0.0; FRAME];
    all[..x.len()].copy_from_slice(x);
    all
}

/// Runs `f` in a stack frame of its own. On Windows a big frame touches each of its pages when it
/// starts, so what's rarely needed would cost time in every frame.
#[inline(always)]
fn apart<const F: bool>(f: impl FnOnce()) {
    #[cfg(target_arch = "x86_64")]
    if F {
        #[inline(never)]
        #[target_feature(enable = "avx2,fma")]
        fn wide(f: impl FnOnce()) {
            f();
        }
        // SAFETY: F is only set there if the CPU has both.
        return unsafe { wide(f) };
    }
    #[inline(never)]
    fn plain(f: impl FnOnce()) {
        f();
    }
    plain(f)
}

/// The numbers of the bits that are set.
fn bits(mut of: u32) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let i = of.trailing_zeros() as usize;
        of &= of.wrapping_sub(1);
        (i < 32).then_some(i)
    })
}

/// Tone's running state.
///
/// What every frame needs comes first and together (hence `repr(C)`): between two frames other programs
/// push it all out of the CPU's cache, and fetching it again takes longer than a few filters do.
#[repr(C)]
pub struct EqState {
    /// The bands that have anything to do, as bits, and which of those are dynamic and spectral.
    live: u32,
    whole: u32,
    pieces: u32,
    started: bool,
    /// The gain at the end, linear, and the automatic part of it in dB, if it's on.
    gain: f32,
    make_up: f32,
    /// What was heard in the last frame.
    heard: Option<Part>,
    /// The band to look at first: only so many filters are worked out per frame.
    turn: usize,
    /// What the bands are set to by now, and the `scale` that was set with.
    scale: [f32; BANDS],
    set: [Option<Band>; BANDS],
    bands: [Runner; BANDS],
    color: ColorState,
    /// The filters for one band by itself.
    solo: ([Coefs; 2], [Lanes<2>; 2]),
}

impl Default for EqState {
    fn default() -> Self {
        Self {
            live: 0,
            whole: 0,
            pieces: 0,
            started: false,
            gain: 1.0,
            make_up: 0.0,
            heard: None,
            turn: 0,
            scale: [1.0; BANDS],
            set: [None; BANDS],
            bands: [Runner::default(); BANDS],
            color: ColorState::default(),
            solo: ([[0.0; 6]; 2], [Lanes([0.0; 2]); 2]),
        }
    }
}

impl EqState {
    pub fn run(&mut self, p: &Tone, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        for x in x.chunks_mut(FRAME) {
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2,fma")]
                fn wide(s: &mut EqState, p: &Tone, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
                    s.frame::<true>(p, listen, x, m);
                }
                if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                    // SAFETY: the CPU has both.
                    unsafe { wide(self, p, listen, x, m) };
                    continue;
                }
            }
            apart::<false>(|| self.frame::<{ cfg!(target_arch = "aarch64") }>(p, listen, x, m));
        }
    }

    /// How far each dynamic band's gain has moved by now, dB. For a spectral band: its strongest
    /// piece's.
    pub fn moved_db(&self) -> [f32; BANDS] {
        let mut moved = [0.0; BANDS];
        bits(self.live).for_each(|i| moved[i] = self.bands[i].moved());
        moved
    }

    /// How loud what each band that moves as a whole listens to is, and what its gain starts to move
    /// at, dB. None for the others: every piece of a spectral band has its own.
    pub fn level_db(&self) -> [Option<(f32, f32)>; BANDS] {
        let mut out = [None; BANDS];
        bits(self.whole).for_each(|i| out[i] = Some((self.bands[i].level, self.bands[i].threshold())));
        out
    }

    #[inline(always)]
    fn frame<const F: bool>(&mut self, p: &Tone, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        for x in x.iter_mut() {
            *x = if x.abs() < LOUD { *x } else { 0.0 };
        }
        self.update(p);
        if listen.or(self.heard).is_some() {
            apart::<F>(|| self.work::<F>(p, listen, x, m, Some(Parts { dry: whole(x), ears: [0.0; FRAME], removed: [0.0; FRAME] })));
        } else {
            self.work::<F>(p, None, x, m, None);
        }
    }

    #[inline(always)]
    fn work<const F: bool>(&mut self, p: &Tone, listen: Option<Part>, x: &mut [f32], m: &mut FxMeter, mut parts: Option<Parts>) {
        let before = energy(x);
        let detector = Some(Part::Detector);
        let ears = parts.as_mut().filter(|_| listen == detector || self.heard == detector).map(|p| &mut p.ears);
        let who = self.whole | if ears.is_some() { self.pieces } else { 0 };
        if who != 0 {
            apart::<F>(|| self.detect::<F>(who, x, ears));
        }
        for i in bits(self.pieces) {
            let b = &mut self.bands[i];
            if let Moves::Pieces(bank) = &mut b.moves {
                apart::<F>(|| bank.run::<F>(x));
                if bank.leaving {
                    // And now what it's set to.
                    (b.moves, self.scale[i]) = (Moves::Still, f32::NAN);
                }
            }
        }
        self.filter::<F>(x);
        self.color.run(p.character, x);

        // The gain at the end.
        let (mut out, d) = (p.output_db, Tone::default());
        fix(&mut out, -24.0, 24.0, d.output_db);
        m.gain_db = if p.auto_gain { self.make_up } else { 0.0 };
        let gain = db2lin_fast(out + m.gain_db);
        let from = if self.started { self.gain } else { gain };
        if let Some(p) = &mut parts {
            p.removed.iter_mut().zip(p.dry.iter().zip(&*x)).for_each(|(r, (d, x))| *r = d - x);
        }
        if (from, gain) != (1.0, 1.0) {
            let step = (gain - from) / x.len() as f32;
            x.iter_mut().enumerate().for_each(|(i, x)| *x *= from + step * i as f32);
        }
        let after = energy(x);
        let mut heard = after;
        if let Some(Parts { mut dry, ears, removed }) = parts {
            // What was heard before fades into what's asked for now.
            let all = whole(x);
            self.solo::<F>(p, listen, &mut dry[..x.len()]);
            let pick = |part: Option<Part>| match part {
                None => &all,
                Some(Part::Removed) => &removed,
                Some(Part::Detector) => &ears,
                Some(Part::Band(_)) => &dry,
            };
            let (a, b, len) = (pick(self.heard), pick(listen), x.len() as f32);
            x.iter_mut().zip(a.iter().zip(b)).enumerate().for_each(|(i, (x, (a, b)))| *x = a + (b - a) * (i as f32 / len));
            heard = energy(x);
        }
        (self.gain, self.heard, self.started) = (gain, listen, true);

        // ponytail: way out of range (bands stacked to hundreds of dB) it goes silent and starts over.
        let fine = after < 1e9 && heard < 1e9;
        if !fine {
            x.fill(0.0);
            self.forget();
        }

        m.change_db = if before > 1e-9 && after > 1e-9 && fine { 3.0103 * log2(after / before) } else { 0.0 };
        // The dynamic band that moves the most.
        let busy = bits(self.whole).map(|i| &self.bands[i]).max_by(|a, b| a.path[BLOCKS].total_cmp(&b.path[BLOCKS]));
        if let Some(b) = busy {
            m.level_db = b.level;
            m.thresh_db = if b.manual.is_none() { b.threshold() } else { 0.0 };
        }
    }

    #[cold]
    #[inline(never)]
    fn forget(&mut self) {
        for b in &mut self.bands {
            (b.s, b.ear_s, b.env) = ([[0.0; 2]; SECS], [[0.0; 2]; 2], 0.0);
            if let Moves::Pieces(bank) = &mut b.moves {
                (bank.s, bank.e) = ([[0.0; PIECES]; 2], [0.0; PIECES]);
            }
        }
        (self.solo.1, self.color) = ([Lanes([0.0; 2]); 2], ColorState::default());
    }

    /// Takes on what changed in the settings, band by band.
    #[inline(always)]
    fn update(&mut self, p: &Tone) {
        let mut scale = p.scale;
        fix(&mut scale, 0.0, 2.0, 1.0);
        if (0..BANDS).any(|i| self.change(p, scale, i).is_some()) {
            self.take_on(p, scale);
        }
    }

    /// What band `i` has to change to, if it has to.
    #[inline(always)]
    fn change(&self, p: &Tone, scale: f32, i: usize) -> Option<Option<Band>> {
        let set = p.bands[i].filter(|b| b.on);
        (set != self.set[i] || scale != self.scale[i] && set.is_some()).then_some(set)
    }

    #[inline(never)]
    fn take_on(&mut self, p: &Tone, scale: f32) {
        /// A few tenths of a ms of work.
        const BUDGET: usize = 64;
        let (mut spent, mut changed) = (0, false);
        for i in 0..BANDS {
            let i = (self.turn + i) % BANDS;
            let Some(set) = self.change(p, scale, i) else { continue };
            if spent >= BUDGET {
                // ponytail: the rest waits for the next frame.
                self.turn = i;
                break;
            }
            if let Some(cost) = self.bands[i].set(set, scale, !self.started) {
                let near = |a: f32, b: f32| a < 2.0 * b && b < 2.0 * a;
                self.bands[i].alike = self.set[i].zip(set).is_some_and(|(a, b)| (a.kind, a.slope) == (b.kind, b.slope) && near(a.q, b.q) && near(a.freq, b.freq));
                (self.set[i], self.scale[i]) = (set, scale);
                let (bit, moves) = (1 << i, &self.bands[i].moves);
                self.live |= bit;
                self.whole = self.whole & !bit | if matches!(moves, Moves::Whole(_)) { bit } else { 0 };
                self.pieces = self.pieces & !bit | if matches!(moves, Moves::Pieces(_)) { bit } else { 0 };
                (spent, changed) = (spent + cost, true);
            }
        }
        if changed {
            let mut sum = [0.0; VOICE.len()];
            for b in &self.bands {
                sum.iter_mut().zip(&b.curve).for_each(|(s, c)| *s += c);
            }
            self.make_up = make_up(&sum);
        }
    }

    /// The dynamic bands' ears: how loud each one's range is, and so where its gain goes. With `sum`,
    /// also what they hear.
    #[inline(always)]
    fn detect<const F: bool>(&mut self, who: u32, x: &[f32], mut sum: Option<&mut [f32; FRAME]>) {
        let mut list = Few::<usize, BANDS>::new(0);
        bits(who).for_each(|i| list.put(i));
        for who in list.chunks(8) {
            if who.len() > 4 { self.hear::<8, F>(who, x, sum.as_deref_mut()) } else { self.hear::<4, F>(who, x, sum.as_deref_mut()) }
        }
    }

    #[inline(always)]
    fn hear<const N: usize, const F: bool>(&mut self, who: &[usize], x: &[f32], sum: Option<&mut [f32; FRAME]>) {
        let zero = Lanes([0.0; N]);
        let (mut c, mut s, mut env, mut fall, mut top) = ([[zero; 6]; 2], [[zero; 2]; 2], zero, zero, [zero; BLOCKS]);
        for (i, b) in who.iter().map(|b| &self.bands[*b]).enumerate() {
            for j in 0..2 {
                (0..6).for_each(|n| c[j][n].0[i] = b.ear[j][n]);
                (0..2).for_each(|n| s[j][n].0[i] = b.ear_s[j][n]);
            }
            (env.0[i], fall.0[i]) = (b.env, b.fall);
        }
        listen_in::<N, F>(&c, &mut s, &mut env, &fall, x, &mut top, sum);
        for (i, b) in who.iter().enumerate() {
            let b = &mut self.bands[*b];
            b.ear_s = std::array::from_fn(|j| std::array::from_fn(|n| settle(s[j][n].0[i])));
            b.env = settle(env.0[i]);
            if matches!(b.moves, Moves::Whole(_)) {
                b.follow(&top.map(|t| t.0[i]));
            }
        }
    }

    /// The sound through all the bands, one after the other.
    #[inline(always)]
    fn filter<const F: bool>(&mut self, x: &mut [f32]) {
        // More at once than AVX has room for in its registers is still faster there.
        let most = if F && cfg!(target_arch = "x86_64") { MOST } else { 16 };
        let (mut now, mut glide) = (Few::<(u8, u8), MOST>::new((0, 0)), false);
        for i in bits(self.live) {
            let b = &mut self.bands[i];
            let glides = b.gliding();
            if b.fading {
                self.pass::<F>(&now, glide, x);
                (now.n, glide) = (0, false);
                apart::<F>(|| self.fade::<F>(i, x));
                continue;
            }
            if self.whole >> i & 1 == 0 && b.to[..b.n].iter().all(|c| c[3..] == PASS[3..]) {
                // It leaves the sound as it is.
                b.s = [[0.0; 2]; SECS];
                continue;
            }
            for j in 0..b.n {
                if now.n >= if glide || glides { 8 } else { most } {
                    self.pass::<F>(&now, glide, x);
                    (now.n, glide) = (0, false);
                }
                now.put((i as u8, j as u8));
                glide |= glides;
            }
        }
        self.pass::<F>(&now, glide, x);
        for i in bits(self.live) {
            let b = &mut self.bands[i];
            b.fading = false;
            if b.n == 0 && matches!(b.moves, Moves::Still) {
                self.live &= !(1 << i);
            }
        }
    }

    /// Band `i` goes from what it was to what it's set to. The sound fades, not the filters'
    /// numbers: halfway between two steep ones there can be a very loud one.
    #[inline(always)]
    fn fade<const F: bool>(&mut self, i: usize, x: &mut [f32]) {
        let mut was = whole(x);
        let b = &mut self.bands[i];
        let at = std::array::from_fn(|n| Lanes(b.was.map(|c| c[n])));
        let mut s = [0, 1].map(|n| Lanes(b.s.map(|s| s[n])));
        cascade::<SECS, 1, F>(&[at], &mut s, &mut was[..x.len()]);
        if !b.alike {
            b.s = [[0.0; 2]; SECS];
        }
        let (glides, mut now) = (b.gliding(), Few::<(u8, u8), SECS>::new((0, 0)));
        (0..b.n).for_each(|j| now.put((i as u8, j as u8)));
        self.pass::<F>(&now, glides, x);
        let step = 1.0 / x.len() as f32;
        x.iter_mut().zip(was).enumerate().for_each(|(i, (x, was))| {
            // Smooth at both ends, or dragging a knob buzzes.
            let t = i as f32 * step;
            *x = was + (*x - was) * (t * t * (3.0 - 2.0 * t));
        });
    }

    #[inline(always)]
    fn pass<const F: bool>(&mut self, now: &[(u8, u8)], glide: bool, x: &mut [f32]) {
        const GLIDE: usize = BLOCKS + 1;
        match (now.len(), glide) {
            (0, _) => {}
            (1, true) => apart::<F>(|| self.cascade::<1, GLIDE, F>(now, x)),
            (2, true) => apart::<F>(|| self.cascade::<2, GLIDE, F>(now, x)),
            (3..=4, true) => apart::<F>(|| self.cascade::<4, GLIDE, F>(now, x)),
            (_, true) => apart::<F>(|| self.cascade::<8, GLIDE, F>(now, x)),
            (1, _) => self.cascade::<1, 1, F>(now, x),
            (2, _) => apart::<F>(|| self.cascade::<2, 1, F>(now, x)),
            (3..=4, _) => apart::<F>(|| self.cascade::<4, 1, F>(now, x)),
            (5..=8, _) => apart::<F>(|| self.cascade::<8, 1, F>(now, x)),
            (9..=16, _) => apart::<F>(|| self.cascade::<16, 1, F>(now, x)),
            _ => apart::<F>(|| self.cascade::<MOST, 1, F>(now, x)),
        }
    }

    #[inline(always)]
    fn cascade<const N: usize, const EDGES: usize, const F: bool>(&mut self, sections: &[(u8, u8)], x: &mut [f32]) {
        let (zero, one) = (Lanes([0.0; N]), Lanes([1.0; N]));
        let mut at = [[zero, zero, zero, one, zero, zero]; EDGES];
        let mut s = [zero; 2];
        for (i, (b, j)) in sections.iter().enumerate() {
            let (b, j) = (&self.bands[*b as usize], *j as usize);
            for (e, at) in at.iter_mut().enumerate() {
                let c = b.at(j, e);
                (0..6).for_each(|n| at[n].0[i] = c[n]);
            }
            (0..2).for_each(|n| s[n].0[i] = b.s[j][n]);
        }
        cascade::<N, EDGES, F>(&at, &mut s, x);
        for (i, (b, j)) in sections.iter().enumerate() {
            self.bands[*b as usize].s[*j as usize] = [settle(s[0].0[i]), settle(s[1].0[i])];
        }
    }

    /// Leaves only what the band that's listened to works on in `x`.
    #[inline(always)]
    fn solo<const F: bool>(&mut self, p: &Tone, listen: Option<Part>, x: &mut [f32]) {
        let was = matches!(self.heard, Some(Part::Band(_)));
        let from = self.solo.0;
        let to = match listen {
            Some(Part::Band(i)) => match p.bands.get(i as usize).copied().flatten() {
                Some(mut b) => {
                    b.sanitize();
                    region(&b, false).map(|s| s.coefs())
                }
                None => from.map(|c| [c[0], c[1], c[2], 0.0, 0.0, 0.0]),
            },
            _ if was => from,
            _ => return,
        };
        if !was {
            self.solo.1 = [Lanes([0.0; 2]); 2];
        }
        let from = if was { from } else { to };
        let at: [_; BLOCKS + 1] = std::array::from_fn(|e| {
            let c = [0, 1].map(|j| slide(&from[j], &to[j], e as f32 / BLOCKS as f32));
            std::array::from_fn(|n| Lanes([c[0][n], c[1][n]]))
        });
        cascade::<2, { BLOCKS + 1 }, F>(&at, &mut self.solo.1, x);
        self.solo.1 = self.solo.1.map(|s| Lanes(s.0.map(settle)));
        self.solo.0 = to;
    }
}

/// A filter's memory fades to numbers so small that the CPU gets slow on them: 0 from there on.
#[inline(always)]
fn settle(s: f32) -> f32 {
    if s.abs() > 1e-20 { s } else { 0.0 }
}

// EQ match.

/// Up to `max` bells and shelves whose curve comes closest to `db` at `freqs`: for a match, how much
/// louder the wanted sound is there than the current one. Also the level that leaves over, dB, for
/// `output_db`. Works on 64 points spread over the range, so detail finer than about a sixth of an
/// octave is averaged. A few ms: not for the audio thread.
pub fn match_bands(freqs: &[f32], db: &[f32], max: usize) -> (Vec<Band>, f32) {
    const POINTS: usize = 64;
    let mut known: Vec<(f32, f32)> = freqs.iter().zip(db).filter(|(f, d)| (20.0..=20_000.0).contains(*f) && d.is_finite()).map(|(f, d)| (f.log2(), *d)).collect();
    known.sort_by(|a, b| a.0.total_cmp(&b.0));
    let [(from, _), .., (to, _)] = known[..] else { return (Vec::new(), 0.0) };
    if from == to {
        return (Vec::new(), 0.0);
    }
    let read = |f: f32| {
        let i = known.partition_point(|k| k.0 < f).clamp(1, known.len() - 1);
        let ((a, x), (b, y)) = (known[i - 1], known[i]);
        if b > a { x + (y - x) * (f - a) / (b - a) } else { y }
    };
    let step = (to - from) / POINTS as f32;
    let f: Vec<f32> = (0..POINTS).map(|i| (from + step * (i as f32 + 0.5)).exp2()).collect();
    let want: Vec<f32> = (0..POINTS).map(|i| (0..8).map(|j| read(from + step * (i as f32 + (j as f32 + 0.5) / 8.0))).sum::<f32>() / 8.0).collect();

    // The analogue curve is near enough to see which way to go; the real one decides.
    let guess = |b: &Band| -> Vec<f32> {
        let a = b.analog(b.gain_db as f64);
        f.iter().map(|f| 10.0 * a.iter().map(|a| a.power((f / b.freq).powi(2) as f64)).product::<f64>().log10() as f32).collect()
    };
    let real = |b: &Band| response(b, b.gain_db, &f);
    let power = |v: &[f32]| v.iter().map(|v| v * v).sum::<f32>() / POINTS as f32;

    let mut sorted = want.clone();
    sorted.sort_by(f32::total_cmp);
    let mut level = sorted[POINTS / 2];
    let mut left: Vec<f32> = want.iter().map(|w| w - level).collect();
    let mut bands: Vec<Band> = Vec::new();

    // One Levenberg-Marquardt step for one band and the level, the others staying put; `n` = 2 moves
    // only the gain.
    let refine = |b: &mut Band, level: &mut f32, left: &mut Vec<f32>, n: usize| {
        let (now, base) = (real(b), guess(b));
        let slope = |c: Band, d: f32| -> Vec<f32> { guess(&c).iter().zip(&base).map(|(c, b)| (c - b) / d).collect() };
        let mut j = vec![vec![1.0; POINTS], slope(Band { gain_db: b.gain_db + 0.1, ..*b }, 0.1)];
        if n > 2 {
            j.push(slope(Band { freq: b.freq * 1.01, ..*b }, 1.01f32.log2()));
            j.push(slope(Band { q: b.q * 1.02, ..*b }, 1.02f32.log2()));
        }
        // A little pull towards small gains keeps two bands from pushing against each other.
        let pull = if n > 2 { 2e-3 } else { 5e-4 };
        let cost = |left: &[f32], b: &Band| power(left) + pull * b.gain_db * b.gain_db;
        let was = cost(left, b);
        for damp in [1e-3, 0.03, 0.5, 8.0] {
            let (mut a, mut v) = ([[0.0; 4]; 4], [0.0; 4]);
            for r in 0..n {
                v[r] = j[r].iter().zip(&*left).map(|(j, l)| (j * l) as f64).sum::<f64>();
                for c in 0..=r {
                    a[r][c] = j[r].iter().zip(&j[c]).map(|(a, b)| (a * b) as f64).sum::<f64>();
                }
            }
            a[1][1] += (pull * POINTS as f32) as f64;
            v[1] -= (pull * POINTS as f32 * b.gain_db) as f64;
            for (i, row) in a.iter_mut().enumerate().take(n) {
                row[i] += damp * row[i] + 1e-6;
            }
            let d = solve(a, v, n).map(|d| d as f32);
            let (lo, hi) = if b.kind == BandKind::Bell { (0.3, 8.0) } else { (0.4, 1.2) };
            let new = Band {
                gain_db: (b.gain_db + d[1]).clamp(-MAX_DB, MAX_DB),
                freq: (b.freq * d[2].clamp(-0.5, 0.5).exp2()).clamp(20.0, 20_000.0),
                q: (b.q * d[3].clamp(-0.7, 0.7).exp2()).clamp(lo, hi),
                ..*b
            };
            let then: Vec<f32> = left.iter().zip(now.iter().zip(real(&new))).map(|(l, (a, b))| l + a - b - d[0]).collect();
            if cost(&then, &new) < was {
                (*b, *left) = (new, then);
                *level += d[0];
                break;
            }
        }
    };

    // Shapes to start a band from, each as its curve at 6 dB.
    let mut shapes = Vec::new();
    for i in 0..40 {
        let f = (from + (to - from) * (i as f32 + 0.5) / 40.0).exp2();
        shapes.extend([0.5, 1.0, 2.0, 4.0].map(|q| Band::new(BandKind::Bell, f, q, 6.0)));
        shapes.extend([BandKind::LowShelf, BandKind::HighShelf].map(|k| Band::new(k, f, 0.707, 6.0)));
    }
    let shapes: Vec<_> = shapes.into_iter().map(|b| (b, guess(&b))).collect();
    // Nobody hears a quarter of a dB: no point in going further.
    while bands.len() < max.min(BANDS) && power(&left) > 0.25 * 0.25 {
        // How much of what's left a shape explains, and at which gain.
        let fits = |s: &[f32]| {
            let (sl, ss) = s.iter().zip(&left).fold((0.0, 0.0), |a, (s, l)| (a.0 + s * l, a.1 + s * s));
            (sl * sl / ss, 6.0 * sl / ss)
        };
        // The best shape isn't always the best start: the first of each kind gets a go, and so does
        // the best narrow bell.
        let tries = [(BandKind::Bell, 0.0), (BandKind::Bell, 1.5), (BandKind::LowShelf, 0.0), (BandKind::HighShelf, 0.0)].map(|(kind, q)| {
            let of = shapes.iter().filter(|(b, _)| b.kind == kind && b.q > q);
            let (b, s) = of.max_by(|a, b| fits(&a.1).0.total_cmp(&fits(&b.1).0)).unwrap_or(&shapes[0]);
            let b = Band { gain_db: fits(s).1.clamp(-MAX_DB, MAX_DB), ..*b };
            let (mut bands, mut level, mut left) = (bands.clone(), level, left.clone());
            left.iter_mut().zip(real(&b)).for_each(|(l, r)| *l -= r);
            bands.push(b);
            for _ in 0..5 {
                bands.iter_mut().rev().for_each(|b| refine(b, &mut level, &mut left, 4));
            }
            (power(&left), bands, level, left)
        });
        let Some(best) = tries.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)) else { break };
        if best.0 > 0.93 * power(&left) {
            break; // not worth a band
        }
        (_, bands, level, left) = best;
    }

    // Numbers a person would have picked, and the gains that suit those best.
    let round = |v: f32, steps: f64| {
        let unit = 10f64.powi(v.log10().floor() as i32) / steps;
        ((v as f64 / unit).round() * unit) as f32
    };
    bands.retain(|b| b.gain_db.abs() > 0.3);
    for b in &mut bands {
        // One shelf up is the other one down and a different level: the side to turn is the short one.
        let kind = if b.freq.log2() > (from + to) / 2.0 { BandKind::HighShelf } else { BandKind::LowShelf };
        if b.kind != BandKind::Bell && b.kind != kind {
            level += b.gain_db;
            (b.kind, b.gain_db) = (kind, -b.gain_db);
        }
        (b.freq, b.q) = (round(b.freq, 20.0).clamp(20.0, 20_000.0), round(b.q, 10.0));
    }
    let rest = |bands: &[Band], level: f32| -> Vec<f32> {
        let mut left: Vec<f32> = want.iter().map(|w| w - level).collect();
        bands.iter().for_each(|b| left.iter_mut().zip(real(b)).for_each(|(l, r)| *l -= r));
        left
    };
    let mut left = rest(&bands, level);
    for _ in 0..4 {
        bands.iter_mut().for_each(|b| refine(b, &mut level, &mut left, 2));
    }
    bands.iter_mut().for_each(|b| b.gain_db = (b.gain_db * 10.0).round() / 10.0);
    level += rest(&bands, level).iter().sum::<f32>() / POINTS as f32;
    bands.sort_by(|a, b| a.freq.total_cmp(&b.freq));
    (bands, (level * 10.0).round() / 10.0)
}

#[cfg(test)]
mod tests {
    use super::super::filter::Biquad;
    use super::super::math::db2lin;
    use super::*;

    fn tone(f: f32, a: f32, frames: usize) -> Vec<f32> {
        (0..frames * FRAME).map(|i| a * (std::f64::consts::TAU * f as f64 * i as f64 / SR as f64).sin() as f32).collect()
    }

    /// White noise, -a..a.
    fn noise(a: f32, frames: usize) -> Vec<f32> {
        let mut seed = 1u32;
        (0..frames * FRAME).map(|_| a * random(&mut seed)).collect()
    }

    /// -1..1.
    fn random(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *seed as i32 as f32 / 2_147_483_648.0
    }

    fn with(bands: &[Band]) -> Tone {
        Tone { bands: Bands::from(&bands.iter().copied().map(Some).collect::<Vec<_>>()[..]), ..Tone::default() }
    }

    fn run(p: &Tone, x: &[f32]) -> Vec<f32> {
        let mut y = x.to_vec();
        EqState::default().run(p, None, &mut y, &mut FxMeter::default());
        y
    }

    /// The level of `x` at `f` against `of`, dB.
    fn gain_at(f: f32, x: &[f32], of: &[f32]) -> f32 {
        let level = |x: &[f32]| {
            let w = std::f64::consts::TAU * f as f64 / SR as f64;
            // Hann, so that whatever else is in there stays out.
            let hann = |i: usize| 1.0 - (std::f64::consts::TAU * i as f64 / x.len() as f64).cos();
            x.iter().enumerate().map(|(i, x)| Complex::from_polar(*x as f64 * hann(i), w * i as f64)).sum::<Complex<f64>>().norm()
        };
        20.0 * (level(x) / level(of)).log10() as f32
    }

    /// Every kind at a gentle and a steep slope.
    fn kinds() -> Vec<Band> {
        let steep = BandKind::ALL.map(|k| Band { slope: 48, ..Band::new(k, 5000.0, 1.0, -8.0) });
        let wall = Band { slope: BRICKWALL, ..Band::new(BandKind::HighCut, 4000.0, 1.0, 0.0) };
        BandKind::ALL.map(|k| Band::new(k, 900.0, 2.0, 9.0)).into_iter().chain(steep).chain([wall]).collect()
    }

    /// Any filter through the plainest loop there is.
    fn plain(sections: &[Svf], x: &[f32]) -> Vec<f32> {
        let mut x: Vec<f64> = x.iter().map(|x| *x as f64).collect();
        for s in sections {
            let [a1, c2, c3, m0, h1, h2] = s.coefs().map(|c| c as f64);
            let (mut s1, mut s2) = (0.0, 0.0);
            for x in &mut x {
                let d = *x - s2;
                let (n1, n2) = (a1 * s1 + c2 * d, s2 + c2 * s1 + c3 * d);
                *x = m0 * *x + h1 * (s1 + n1) + h2 * (s2 + n2);
                (s1, s2) = (n1, n2);
            }
        }
        x.iter().map(|x| *x as f32).collect()
    }

    #[test]
    fn all_bands_at_once_are_the_same_as_one_after_the_other() {
        let x = noise(0.2, 20);
        for p in [with(&kinds()), with(&kinds()[..3]), with(&kinds()[4..5])] {
            let sections: Vec<Svf> = p.bands.iter().flatten().flat_map(|b| b.design(b.gain_db).to_vec()).collect();
            let want = plain(&sections, &x);
            // With and without the instructions this CPU has. A sample late would show here too.
            let mut narrow = x.clone();
            let mut s = EqState::default();
            narrow.chunks_mut(FRAME).for_each(|x| s.frame::<false>(&p, None, x, &mut FxMeter::default()));
            for y in [run(&p, &x), narrow] {
                let off: f32 = y.iter().zip(&want).map(|(a, b)| (a - b).powi(2)).sum();
                let off = 10.0 * (off / energy(&want)).log10();
                assert!(off < -100.0, "{} filters: {off} dB off", sections.len());
            }
        }
    }

    #[test]
    fn it_sounds_like_its_curve() {
        let freqs = [40.0, 170.0, 500.0, 900.0, 1500.0, 3000.0, 5000.0, 7000.0, 12_000.0, 19_000.0];
        let mut click = vec![0.0; 100 * FRAME];
        click[50 * FRAME] = 1.0;
        let check = |p: Tone| {
            let y = run(&p, &click);
            for (f, want) in freqs.iter().zip(eq_curve(&p, &[0.0; BANDS], &freqs)) {
                let got = gain_at(*f, &y, &click);
                assert!((got - want).abs() < 0.05 || got.max(want) < -80.0, "{:?} at {f}: {got} dB, drawn {want}", p.bands[0]);
            }
        };
        kinds().iter().for_each(|b| check(with(&[*b])));
        check(Tone { scale: 1.4, ..with(&kinds()[..4]) });
        check(with(&[Band { on: false, ..kinds()[0] }]));
    }

    /// What the band's analogue filters do at `f`, dB.
    fn analog(b: &Band, f: f32) -> f32 {
        let level = if b.kind == BandKind::Tilt { b.gain_db } else { 0.0 };
        10.0 * b.analog(b.gain_db as f64).iter().map(|a| a.power((f as f64 / b.freq as f64).powi(2))).product::<f64>().log10() as f32 - level
    }

    #[test]
    fn filters_keep_their_shape_up_to_nyquist() {
        use BandKind::*;
        let (mut off, mut was) = (0.0f32, 0.0f32);
        for kind in [Bell, LowShelf, HighShelf, Tilt, LowCut, HighCut, Notch, BandPass] {
            for (freq, q, gain) in [(1000.0, 0.7, 6.0), (5000.0, 0.7, -12.0), (5000.0, 4.0, 12.0), (10_000.0, 0.7, 12.0), (10_000.0, 2.0, -6.0), (16_000.0, 1.0, 9.0)] {
                let b = Band::new(kind, freq, q, gain);
                let old = Biquad::new(kind, freq, q, gain);
                for f in (1..=100).map(|i| 200.0 * i as f32) {
                    let want = analog(&b, f);
                    if want > -30.0 {
                        off = off.max((band_response(&b, &[f])[0] - want).abs());
                        was = was.max((old.gain_db(f) - want).abs());
                    }
                }
            }
        }
        assert!(off < 1.0 && was > 10.0, "{off} dB off, the cookbook's {was}");
    }

    #[test]
    fn far_below_a_band_nothing_changes() {
        for (kind, slope) in [(BandKind::Notch, 12), (BandKind::Notch, 96), (BandKind::Bell, 96), (BandKind::HighCut, 96)] {
            for freq in [5000.0, 16_000.0, 20_000.0] {
                let g = band_response(&Band { slope, ..Band::new(kind, freq, 1.0, 12.0) }, &[30.0])[0];
                assert!(g.abs() < 0.02, "{kind:?} at {freq}, {slope}: {g} dB at 30 Hz");
            }
        }
    }

    #[test]
    fn a_band_from_before_the_slopes_sounds_the_same() {
        use BandKind::*;
        for kind in [Bell, LowShelf, HighShelf, Tilt, LowCut, HighCut, Notch, BandPass, AllPass] {
            for freq in [80.0, 200.0, 1000.0, 3000.0] {
                for q in [0.5, 0.707, 2.0, 8.0] {
                    let (b, old) = (Band::new(kind, freq, q, 8.0), Biquad::new(kind, freq, q, 8.0));
                    for f in (0..36).map(|i| 20.0 * exp2(i as f32 / 4.0)) {
                        let (now, then) = (band_response(&b, &[f])[0], old.gain_db(f));
                        // Where the old one had the right shape itself.
                        let right = kind == AllPass || (then - analog(&b, f)).abs() < 0.02;
                        assert!(!right || then < -40.0 || (now - then).abs() < 0.11, "{b:?} at {f}: {now} dB, was {then}");
                    }
                }
            }
        }
    }

    #[test]
    fn slopes_fall_as_steeply_as_they_say() {
        for slope in BandKind::LowCut.slopes() {
            for (kind, freq, to) in [(BandKind::LowCut, 4000.0, 0.5f32), (BandKind::HighCut, 200.0, 2.0)] {
                let b = Band { slope: *slope, ..Band::new(kind, freq, 0.707, 0.0) };
                let at = |f: f32| band_response(&b, &[f])[0];
                if *slope == BRICKWALL {
                    assert!(at(freq) > -0.1 && at(freq * to.powf(0.2)) < -88.0, "{} and {}", at(freq), at(freq * to.powf(0.2)));
                    continue;
                }
                let fall = at(freq * to) - at(freq * to * to);
                assert!((fall / *slope as f32 - 1.0).abs() < 0.03 + 0.2 / *slope as f32 * 6.0, "{b:?} falls {fall} dB");
                assert!((at(freq) + 3.01).abs() < 0.2, "{b:?}: {} dB at its corner", at(freq));
            }
            // A shelf turns faster, up to the same gain.
            let b = Band { slope: (*slope).min(96), ..Band::new(BandKind::LowShelf, 600.0, 0.707, 12.0) };
            let [low, middle, high] = band_response(&b, &[20.0, 600.0, 18_000.0])[..] else { panic!() };
            assert!((low - 12.0).abs() < 0.5 && (middle - 6.0).abs() < 0.2 && high.abs() < 0.5, "{b:?}: {low} {middle} {high}");
        }
        // A bell gets a flat top and steep sides, and stays as wide at half its gain.
        let bell = |slope: u8, f: f32| band_response(&Band { slope, ..Band::new(BandKind::Bell, 1000.0, 1.0, 12.0) }, &[f])[0];
        let half = 500.0 * (1.0 + 5f32.sqrt());
        for slope in BandKind::Bell.slopes() {
            assert!((bell(*slope, half) - 6.0).abs() < 0.1 && (bell(*slope, 1000.0) - 12.0).abs() < 0.1, "{slope}: {} dB", bell(*slope, half));
        }
        assert!(bell(96, 1300.0) > 11.9 && bell(12, 1300.0) < 10.0 && bell(96, 2200.0) < 0.1 && bell(12, 2200.0) > 2.0);
    }

    #[test]
    fn a_flat_tilt_is_a_straight_line() {
        for gain in [-12.0, 3.0, 10.0] {
            let b = Band::new(BandKind::FlatTilt, 700.0, 1.0, gain);
            for f in (0..=100).map(|i| 20.0 * 1000f32.powf(i as f32 / 100.0)) {
                let (is, line) = (band_response(&b, &[f])[0], gain * (f / 700.0).log2() / 5.0);
                assert!((is - line).abs() < 0.15, "{gain} dB at {f}: {is}, not {line}");
            }
        }
    }

    /// A band whose gain moves by `range` with 1 kHz over `threshold`.
    fn dynamic(range: f32, threshold: f32) -> Band {
        Band { dyn_db: range, dyn_auto: false, dyn_threshold_db: threshold, ..Band::new(BandKind::Bell, 1000.0, 1.0, 0.0) }
    }

    #[test]
    fn a_dynamic_band_moves_over_its_threshold() {
        for (range, over, want) in [(-12.0, -20.0, 0.0), (-12.0, 0.0, -1.33), (-12.0, 8.0, -8.0), (-12.0, 25.0, -12.0), (12.0, 8.0, 8.0), (-6.0, 0.0, -0.71), (-30.0, 0.0, -5.69), (-30.0, 26.0, -26.0)] {
            let x = tone(1000.0, 0.1, 100);
            let p = with(&[dynamic(range, -20.0 - over)]);
            let (mut s, mut y, mut m) = (EqState::default(), x.clone(), FxMeter::default());
            s.run(&p, None, &mut y, &mut m);
            let (x, y) = (&x[60 * FRAME..], &y[60 * FRAME..]);
            let got = gain_at(1000.0, y, x);
            assert!((got - want).abs() < 0.1 && (s.moved_db()[0] - want).abs() < 0.1, "{over} dB over at a range of {range}: {got}, says {}", s.moved_db()[0]);
            assert!((m.change_db - want).abs() < 0.1 && (m.level_db + 20.0).abs() < 0.1 && m.thresh_db == 0.0, "meters {} {}", m.change_db, m.level_db);
            // At rest it isn't there at all.
            assert!(over > -20.0 || x == y);
        }
    }

    #[test]
    fn a_moving_band_sounds_like_its_curve_at_every_gain() {
        // 11 kHz moves the gain, quieter tones measure the filter.
        let freqs = [100.0, 400.0, 700.0, 1000.0, 1500.0, 3000.0, 6000.0];
        let mut x = tone(11_000.0, 0.1, 100);
        freqs.iter().for_each(|f| x.iter_mut().zip(tone(*f, 0.001, 100)).for_each(|(x, t)| *x += t));
        for kind in [BandKind::Bell, BandKind::LowShelf, BandKind::HighShelf, BandKind::Tilt] {
            for over in [0.0, 3.0, 7.0, 11.0, 30.0] {
                let b = Band { kind, gain_db: 4.0, slope: 24, sc_free: true, sc_lo: 9000.0, sc_hi: 14_000.0, ..dynamic(-15.0, -20.0 - over) };
                let (mut s, mut y) = (EqState::default(), x.clone());
                s.run(&with(&[b]), None, &mut y, &mut FxMeter::default());
                for (f, want) in freqs.iter().zip(eq_curve(&with(&[b]), &s.moved_db(), &freqs)) {
                    let got = gain_at(*f, &y[60 * FRAME..], &x[60 * FRAME..]);
                    assert!((got - want).abs() < 0.1, "{kind:?} moved {} dB, at {f}: {got} dB, drawn {want}", s.moved_db()[0]);
                }
            }
        }
    }

    #[test]
    fn attack_and_release_take_as_long_as_set() {
        let b = Band { dyn_attack_ms: 50.0, dyn_release_ms: 200.0, ..dynamic(-12.0, -40.0) };
        let mut s = EqState::default();
        let mut after = |a: f32, frames: usize| {
            s.run(&with(&[b]), None, &mut tone(1000.0, a, frames), &mut FxMeter::default());
            s.moved_db()[0]
        };
        // A time constant each: 63% of the way.
        assert!((after(0.5, 5) + 7.6).abs() < 0.5);
        assert!((after(0.5, 50) + 12.0).abs() < 0.05);
        let left = after(0.0, 21);
        assert!((left + 4.4).abs() < 0.5, "{left} dB left");
        assert_eq!(after(0.0, 300), 0.0);
    }

    #[test]
    fn an_automatic_threshold_follows_the_level() {
        // The same tone 25 dB apart ends up with the same range; something quiet leaves it alone.
        let p = with(&[Band { dyn_auto: true, ..dynamic(-9.0, 0.0) }]);
        let mut s = EqState::default();
        let mut m = FxMeter::default();
        for (level, want) in [(0.02, -9.0), (0.35, -9.0), (0.001, 0.0)] {
            s.run(&p, None, &mut tone(1000.0, level, 300), &mut m);
            assert!((s.moved_db()[0] - want).abs() < 0.8, "{} dB at {level}", s.moved_db()[0]);
        }
        // 2 dB a second under -9.1 (the loud part) - 9 dB.
        let before = m.thresh_db;
        assert!((-26.0..-18.0).contains(&before), "{before}");
        // A pause leaves it where it is.
        s.run(&p, None, &mut vec![0.0; 3000 * FRAME], &mut m);
        assert!((m.thresh_db - before).abs() < 0.5, "{} dB after a pause, {before} before", m.thresh_db);
        // A bump of the mic doesn't switch it off for good.
        for (level, frames) in [(0.01, 200), (0.9, 10), (0.01, 2500)] {
            s.run(&p, None, &mut tone(1000.0, level, frames), &mut m);
        }
        assert!((s.moved_db()[0] + 9.0).abs() < 0.8, "{} dB, over {} dB", s.moved_db()[0], m.thresh_db);
        // Noise by itself never gets it to move.
        let mut s = EqState::default();
        s.run(&p, None, &mut tone(1000.0, 0.0005, 4000), &mut m);
        assert_eq!((s.moved_db()[0], m.thresh_db), (0.0, QUIET - 9.0));
    }

    #[test]
    fn a_smaller_range_holds_at_once() {
        let slow = Band { dyn_release_ms: 1000.0, ..dynamic(-30.0, -60.0) };
        let mut s = EqState::default();
        let mut after = |b: Band, frames: usize| {
            s.run(&with(&[b]), None, &mut tone(1000.0, 0.5, frames), &mut FxMeter::default());
            s.moved_db()[0]
        };
        assert!(after(slow, 200) < -29.9);
        // Nothing is over 0 dB: it lets go of 3 dB within a second, not of the 30 from before.
        let b = Band { dyn_db: -3.0, dyn_threshold_db: 0.0, ..slow };
        assert!(after(b, 1) > -3.01 && after(b, 100) > -1.2);
    }

    #[test]
    fn a_spectral_band_takes_only_what_sticks_out() {
        let b = Band { spectral: true, dyn_auto: true, freq: 3000.0, q: 0.5, ..dynamic(-12.0, 0.0) };
        let x = noise(0.3, 400);
        let y = run(&with(&[b]), &x);
        let change = |y: &[f32], x: &[f32], f: f32| {
            let level = |x: &[f32]| energy(&run(&with(&[Band { slope: 24, ..Band::new(BandKind::BandPass, f, 6.0, 0.0) }]), &x[100 * FRAME..]));
            10.0 * (level(y) / level(x)).log10()
        };
        for f in [1500.0, 3000.0, 6000.0] {
            assert!(change(&y, &x, f).abs() < 0.8, "plain noise at {f}: {} dB", change(&y, &x, f));
        }
        // The same noise with a ring at 3.2 kHz.
        let ring = run(&with(&[Band::new(BandKind::Bell, 3200.0, 12.0, 18.0)]), &x);
        let (mut s, mut y) = (EqState::default(), ring.clone());
        s.run(&with(&[b]), None, &mut y, &mut FxMeter::default());
        assert!(change(&y, &ring, 3200.0) < -5.0 && s.moved_db()[0] < -5.0, "the ring: {} dB, says {}", change(&y, &ring, 3200.0), s.moved_db()[0]);
        for f in [1500.0, 2000.0, 5000.0, 7000.0] {
            assert!(change(&y, &ring, f).abs() < 0.8, "away from it, {f}: {} dB", change(&y, &ring, f));
        }
    }

    #[test]
    fn a_spectral_band_with_everything_over_moves_its_whole_shape() {
        use BandKind::*;
        let x = noise(0.3, 300);
        let level = |x: &[f32], f: f32| energy(&run(&with(&[Band { slope: 24, ..Band::new(BandPass, f, 6.0, 0.0) }]), &x[100 * FRAME..]));
        for (kind, freqs) in [(Bell, [100.0, 2000.0]), (LowShelf, [100.0, 9000.0]), (HighShelf, [100.0, 9000.0]), (Tilt, [100.0, 9000.0]), (FlatTilt, [100.0, 9000.0])] {
            for range in [-12.0, 9.0] {
                let b = Band { kind, freq: if kind == Bell { 2000.0 } else { 1000.0 }, spectral: true, ..dynamic(range, -80.0) };
                let y = run(&with(&[b]), &x);
                for (f, want) in freqs.iter().zip(band_response(&Band { gain_db: range, ..b }, &freqs)) {
                    let got = 10.0 * (level(&y, *f) / level(&x, *f)).log10();
                    assert!((got - want).abs() < 2.0, "{b:?} at {f}: {got} dB, not {want}");
                }
            }
        }
    }

    #[test]
    fn a_spectral_band_holds_on_while_it_is_dragged() {
        // A steady tone stays held down: its piece stays where it is.
        let mut s = EqState::default();
        let mut y = tone(3200.0, 0.3, 200);
        for (i, y) in y.chunks_mut(FRAME).enumerate() {
            let along = (i as f32 / 50.0 - 2.0).clamp(0.0, 1.0);
            let b = Band { spectral: true, freq: 2700.0 * 1.4f32.powf(along), ..dynamic(-12.0, -60.0) };
            s.run(&with(&[b]), None, y, &mut FxMeter::default());
        }
        let level: Vec<f32> = y.chunks(FRAME).skip(80).map(|y| 10.0 * (energy(y) / energy(&tone(3200.0, 0.3, 1))).log10()).collect();
        assert!(level[0] < -9.0 && level.windows(2).all(|l| (l[1] - l[0]).abs() < 0.4), "{level:.1?}");
    }

    #[test]
    fn density_aims_better() {
        // A narrow ring in noise: denser pieces take more of it, and no more of what's beside it.
        let x = noise(0.3, 300);
        let ring = run(&with(&[Band::new(BandKind::Bell, 3200.0, 40.0, 20.0)]), &x);
        let level = |x: &[f32], f: f32| energy(&run(&with(&[Band { slope: 24, ..Band::new(BandKind::BandPass, f, 12.0, 0.0) }]), &x[100 * FRAME..]));
        let taken = |density: f32| {
            let b = Band { spectral: true, dyn_auto: true, freq: 3200.0, q: 3.0, density, ..dynamic(-12.0, 0.0) };
            let y = run(&with(&[b]), &ring);
            [3200.0, 2700.0].map(|f| 10.0 * (level(&ring, f) / level(&y, f)).log10())
        };
        let ([coarse, beside], [fine, beside_fine]) = (taken(0.0), taken(1.0));
        assert!(fine > coarse + 2.0 && beside_fine < beside + 0.2, "{coarse} dB and {beside} beside it, {fine} and {beside_fine}");
    }

    #[test]
    fn scale_and_the_limits_are_on_every_gain() {
        let x = noise(0.3, 60);
        let p = |scale: f32, bands: &[(f32, f32)]| Tone { scale, ..with(&bands.iter().map(|(gain_db, range)| Band { gain_db: *gain_db, ..dynamic(*range, -40.0) }).collect::<Vec<_>>()) };
        for (a, b) in [(p(0.5, &[(8.0, -12.0), (-6.0, 3.0)]), p(1.0, &[(4.0, -6.0), (-3.0, 1.5)])), (p(1.0, &[(20.0, 30.0)]), p(1.0, &[(20.0, 10.0)])), (p(2.0, &[(-20.0, 0.0)]), p(1.0, &[(-30.0, 0.0)]))] {
            assert!(run(&a, &x) == run(&b, &x), "{:?}", a.bands[0]);
        }
        let out = |output_db: f32| run(&Tone { output_db, ..Tone::default() }, &x);
        assert!(out(99.0) == out(24.0) && out(f32::NAN) == x);
    }

    #[test]
    fn a_low_note_stays_clean() {
        // The gain doesn't follow each swing of it.
        let b = Band { kind: BandKind::LowShelf, freq: 150.0, dyn_attack_ms: 1.0, dyn_release_ms: 20.0, ..dynamic(-12.0, -30.0) };
        let y = run(&with(&[b]), &tone(50.0, 0.1, 200));
        let third = gain_at(150.0, &y[100 * FRAME..], &tone(150.0, 0.1, 100));
        assert!(third < -40.0, "{third} dB");
    }

    #[test]
    fn every_band_gets_its_turn() {
        // More filters than a frame has time for, and the first ones never stop changing.
        let all = [Band { slope: 96, ..dynamic(-6.0, -30.0) }; BANDS];
        let mut s = EqState::default();
        for frame in 0..100 {
            s.run(&Tone { scale: 1.0 + 0.001 * frame as f32, ..with(&all) }, None, &mut [0.0; FRAME], &mut FxMeter::default());
        }
        assert!(s.scale.iter().all(|s| *s > 1.05), "{:?}", s.scale);
        // And the last change arrives at all of them.
        let (p, x) = (with(&all), noise(0.1, 100));
        let mut y = x.clone();
        s.run(&p, None, &mut y, &mut FxMeter::default());
        let off = y.iter().zip(run(&p, &x)).skip(80 * FRAME).fold(0.0f32, |m, (y, z)| m.max((y - z).abs()));
        assert!(off < 1e-3, "{off}");
    }

    #[test]
    fn broken_or_far_too_loud_sound_is_over_soon() {
        let flat = with(&[]);
        let x = tone(1000.0, 0.1, 1);
        let mut s = EqState::default();
        for broken in [f32::NAN, f32::INFINITY, 1e30] {
            let mut y = x.clone();
            y[100] = broken;
            s.run(&flat, None, &mut y, &mut FxMeter::default());
            assert!(y[..100] == x[..100] && y[100] == 0.0 && y[101..] == x[101..]);
        }
        // Bands stacked to more than a number holds, then only the last of them.
        let cut = Band::new(BandKind::LowCut, 1000.0, 40.0, 0.0);
        s.run(&with(&[cut; BANDS]), None, &mut tone(1000.0, 0.1, 50), &mut FxMeter::default());
        let mut last = flat;
        last.bands[BANDS - 1] = Some(cut);
        for (p, want) in [(last, band_response(&cut, &[1000.0])[0]), (flat, 0.0)] {
            let (x, mut y) = (tone(1000.0, 0.01, 100), tone(1000.0, 0.01, 100));
            s.run(&p, None, &mut y, &mut FxMeter::default());
            let got = gain_at(1000.0, &y[50 * FRAME..], &x[50 * FRAME..]);
            assert!((got - want).abs() < 0.05, "{got} dB, not {want}");
        }
    }

    #[test]
    fn listening_to_a_part() {
        let hear = |p: &Tone, part: Part, x: &[f32]| {
            let mut y = x.to_vec();
            EqState::default().run(p, Some(part), &mut y, &mut FxMeter::default());
            y[FRAME..].to_vec()
        };
        let x = noise(0.2, 60);
        let p = Tone { output_db: 6.0, ..with(&[Band::new(BandKind::Bell, 1000.0, 1.0, -9.0), Band { sc_free: true, sc_lo: 5000.0, sc_hi: 9000.0, ..dynamic(-12.0, -30.0) }]) };
        // What's removed and what's left add up to what came in.
        let (left, gone) = (run(&p, &x), hear(&p, Part::Removed, &x));
        let off = x[FRAME..].iter().zip(&left[FRAME..]).zip(&gone).map(|((x, y), g)| (x - y / db2lin(6.0) - g).abs()).fold(0.0, f32::max);
        assert!(off < 1e-6, "{off}");
        let at = |y: &[f32], f: f32| gain_at(f, y, &x[FRAME..]);
        // One band's range.
        let y = hear(&p, Part::Band(0), &x);
        assert!(at(&y, 1000.0).abs() < 0.5 && at(&y, 100.0) < -20.0 && at(&y, 10_000.0) < -20.0);
        // What the dynamic one listens to.
        let y = hear(&p, Part::Detector, &x);
        assert!(at(&y, 6700.0) > -2.5 && at(&y, 1000.0) < -20.0 && at(&y, 20_000.0) < -20.0, "{} {} {}", at(&y, 6700.0), at(&y, 1000.0), at(&y, 20_000.0));
        for (kind, spectral, in_it, out_of_it) in [(BandKind::LowShelf, false, 200.0, 5000.0), (BandKind::HighShelf, false, 5000.0, 200.0), (BandKind::Bell, true, 1000.0, 50.0)] {
            let y = hear(&with(&[Band { kind, spectral, ..dynamic(-12.0, -30.0) }]), Part::Detector, &x);
            assert!(at(&y, in_it).abs() < 0.5 && at(&y, out_of_it) < -20.0, "{kind:?}: {} {}", at(&y, in_it), at(&y, out_of_it));
        }
    }

    #[test]
    fn nothing_clicks_when_a_setting_changes() {
        let bell = Band::new(BandKind::Bell, 220.0, 1.0, 6.0);
        let cut = Band::new(BandKind::LowCut, 150.0, 0.7, 0.0);
        let moving = Band { freq: 220.0, gain_db: 6.0, ..dynamic(-12.0, -30.0) };
        let pieces = Band { spectral: true, dyn_auto: true, ..moving };
        let changes = [
            (bell, Band { gain_db: -24.0, ..bell }),
            (bell, Band { freq: 8000.0, ..bell }),
            (bell, Band { q: 20.0, ..bell }),
            (bell, Band { on: false, ..bell }),
            (Band { on: false, ..bell }, bell),
            (bell, cut),
            (cut, Band { slope: 96, ..cut }),
            (Band { slope: 96, ..cut }, Band { slope: BRICKWALL, ..cut }),
            (bell, Band { kind: BandKind::FlatTilt, ..bell }),
            (bell, Band { kind: BandKind::AllPass, ..bell }),
            (bell, moving),
            (moving, Band { dyn_db: 12.0, ..moving }),
            (moving, Band { dyn_threshold_db: 0.0, dyn_attack_ms: 0.1, dyn_release_ms: 5.0, ..moving }),
            (moving, Band { freq: 440.0, ..moving }),
            (moving, pieces),
            (pieces, moving),
            (pieces, Band { freq: 800.0, ..pieces }),
            (pieces, Band { freq: 260.0, ..pieces }),
            (pieces, Band { density: 1.0, ..pieces }),
        ];
        // At its peak when the change comes.
        let x = tone(220.25, 0.25, 130);
        let above = Band { slope: 48, ..Band::new(BandKind::LowCut, 10_000.0, 0.7, 0.0) }.design(0.0);
        let check = |a: Tone, b: Tone, parts: [Option<Part>; 2]| {
            let mut y = x.clone();
            let mut s = EqState::default();
            for (i, y) in y.chunks_mut(FRAME).enumerate() {
                let late = (i >= 100) as usize;
                s.run([&a, &b][late], parts[late], y, &mut FxMeter::default());
            }
            // A click is what's above a pure tone.
            let peak = plain(&above, &y)[99 * FRAME..].iter().fold(0.0f32, |p, y| p.max(y.abs()));
            assert!(peak < db2lin(-62.0), "{:?} {parts:?} to {:?}: {} dB", a.bands[0], b.bands[0], lin2db(peak));
        };
        for (a, b) in changes {
            check(with(&[a]), with(&[b]), [None; 2]);
        }
        let on = with(&[moving]);
        check(on, Tone { scale: 2.0, ..on }, [None; 2]);
        check(on, Tone { output_db: 12.0, auto_gain: true, ..on }, [None; 2]);
        for part in [Part::Band(0), Part::Detector, Part::Removed] {
            check(on, on, [None, Some(part)]);
            check(on, on, [Some(part), None]);
        }
    }

    #[test]
    fn any_settings_at_any_time_stay_sane() {
        let mut seed = 7;
        let mut s = EqState::default();
        let x = noise(0.5, 4000);
        let mut p = Tone::default();
        let mut spoilt = 0;
        for (n, x) in x.chunks(FRAME).enumerate() {
            let mut r = |lo: f32, hi: f32| {
                let v = (random(&mut seed) + 1.0) / 2.0;
                // Either end often, broken numbers sometimes.
                match (v * 100.0) as u32 {
                    0..15 => lo,
                    15..30 => hi,
                    30..32 => [f32::NAN, f32::INFINITY, -1e30][n % 3],
                    _ => lo + (hi - lo) * (v * 1000.0).fract(),
                }
            };
            for _ in 0..n % 3 {
                let kind = BandKind::ALL[r(0.0, 9.9) as usize % 10];
                let mut b = Band { kind, freq: 20.0 * exp2(r(0.0, 10.0)), gain_db: r(-30.0, 30.0), q: 0.1 * exp2(r(0.0, 8.7)), slope: r(0.0, 255.0) as u8, on: r(0.0, 1.0) < 0.8, ..Band::default() };
                (b.dyn_db, b.dyn_auto, b.dyn_threshold_db) = (r(-40.0, 25.0).max(-30.0), r(0.0, 1.0) < 0.5, r(-80.0, 0.0));
                (b.dyn_attack_ms, b.dyn_release_ms, b.spectral, b.density) = (r(0.1, 500.0), r(5.0, 2500.0), r(0.0, 1.0) < 0.4, r(0.0, 1.0));
                (b.sc_free, b.sc_lo, b.sc_hi) = (r(0.0, 1.0) < 0.5, r(20.0, 16_000.0), r(30.0, 20_000.0));
                // Three bands at most: more of them at +30 dB are loud, not broken.
                p.bands[[0, 7, 23][r(0.0, 2.9) as usize % 3]] = Some(b);
            }
            (p.scale, p.output_db, p.auto_gain) = (r(0.0, 2.0), r(-24.0, 24.0), r(0.0, 1.0) < 0.5);
            let listen = [None, None, None, None, Some(Part::Band(n as u8)), Some(Part::Detector), Some(Part::Removed)][n / 40 % 7];
            let mut y = x.to_vec();
            if n % 50 == 0 {
                (y[17], y[200], y[333]) = (f32::NAN, f32::NEG_INFINITY, 1e30);
                spoilt += 1;
            }
            s.run(&p, listen, &mut y, &mut FxMeter::default());
            assert!(y.iter().all(|y| y.abs() < 1e6), "frame {n}: {p:?}");
        }
        assert!(spoilt > 50);
        // And after all that it still does what it's told.
        let p = with(&[Band::new(BandKind::Bell, 1000.0, 1.0, 6.0)]);
        let x = tone(1000.0, 0.1, 200);
        let mut y = x.clone();
        s.run(&p, None, &mut y, &mut FxMeter::default());
        let got = gain_at(1000.0, &y[150 * FRAME..], &x[150 * FRAME..]);
        assert!((got - 6.0).abs() < 0.05, "{got}");
    }

    #[test]
    fn nothing_is_left_of_a_sound_long_gone() {
        // Numbers that fade forever get tiny, and then the CPU is slow on them.
        let mut p = with(&[Band::new(BandKind::LowCut, 20.0, 40.0, 0.0), dynamic(-12.0, -40.0), Band { spectral: true, freq: 60.0, ..dynamic(-12.0, -40.0) }]);
        p.bands[3] = Some(Band { kind: BandKind::FlatTilt, gain_db: 6.0, ..Band::default() });
        let mut s = EqState::default();
        let mut x = noise(0.5, 100);
        x.resize(8000 * FRAME, 0.0);
        s.run(&p, None, &mut x, &mut FxMeter::default());
        let states = s.bands.iter().flat_map(|b| b.s.iter().chain(&b.ear_s).flatten().chain([&b.env]));
        assert!(states.chain(x[7000 * FRAME..].iter()).all(|s| *s == 0.0));
        let Moves::Pieces(bank) = &s.bands[2].moves else { panic!() };
        assert!(bank.s.iter().flatten().chain(&bank.e).chain(&bank.g).chain(&bank.m).all(|s| *s == 0.0 || s.is_normal()), "{:?} {:?}", bank.e, bank.g);
    }

    #[test]
    fn a_change_is_never_louder_than_what_it_changes() {
        use BandKind::*;
        let band = |kind, freq, q, slope| Some(Band { slope, ..Band::new(kind, freq, q, 6.0) });
        let (notch, cut) = (band(Notch, 1700.0, 0.2, 96), band(HighCut, 230.0, 0.5, 72));
        for ((from, to), x) in [
            (None, notch),
            (notch, None),
            (band(LowShelf, 1700.0, 0.2, 96), notch),
            (notch, band(Notch, 1700.0, 3.0, 96)),
            (cut, band(HighCut, 230.0, 0.5, BRICKWALL)),
            (band(BandPass, 60.0, 5.0, 96), band(BandPass, 450.0, 5.0, 96)),
            (band(HighShelf, 60.0, 0.3, 96), band(BandPass, 60.0, 0.3, 96)),
            (band(BandPass, 60.0, 20.0, 72), band(BandPass, 60.0, 0.3, 72)),
        ]
        .into_iter()
        .flat_map(|c| [(c, noise(0.3, 24)), (c, tone(55.0, 0.3, 24))])
        {
            let top = |x: &[f32]| x[12 * FRAME..].iter().fold(0.0f32, |t, x| t.max(x.abs()));
            let set = |b: Option<Band>| with(b.as_slice());
            let (mut s, mut y) = (EqState::default(), x.clone());
            let (a, b) = y.split_at_mut(12 * FRAME);
            s.run(&set(from), None, a, &mut FxMeter::default());
            s.run(&set(to), None, b, &mut FxMeter::default());
            let most = top(&x).max(top(&run(&set(from), &x))).max(top(&run(&set(to), &x)));
            assert!(top(&y) < 1.4 * most, "{} instead of {most}: {from:?} to {to:?}", top(&y));
        }
    }

    #[test]
    fn dragging_a_knob_doesnt_buzz() {
        let above = Band { slope: 96, ..Band::new(BandKind::LowCut, 4000.0, 0.7, 0.0) }.design(0.0);
        let freq = |along: f32| Band::new(BandKind::Bell, 200.0 * 10f32.powf(along), 20.0, 12.0);
        let gain = |along: f32| Band::new(BandKind::Bell, 440.0, 1.0, 12.0 - 24.0 * along);
        for drag in [&freq as &dyn Fn(f32) -> Band, &gain] {
            let mut s = EqState::default();
            let mut y = tone(440.0, 0.25, 160);
            for (i, y) in y.chunks_mut(FRAME).enumerate() {
                let along = (i as f32 / 50.0 - 1.0).clamp(0.0, 1.0);
                s.run(&with(&[drag(along)]), None, y, &mut FxMeter::default());
            }
            let buzz = plain(&above, &y)[40 * FRAME..].iter().fold(0.0f32, |p, y| p.max(y.abs()));
            assert!(buzz < db2lin(-106.0), "{} dB", lin2db(buzz));
        }
    }

    #[test]
    fn only_the_band_that_changed_is_worked_out() {
        let mut p = with(&kinds());
        let mut s = EqState::default();
        s.update(&p);
        s.started = true;
        s.filter::<false>(&mut [0.0; FRAME]);
        if let Some(b) = &mut p.bands[5] {
            b.q = 3.0;
        }
        s.update(&p);
        let moving: Vec<_> = (0..BANDS).filter(|i| s.bands[*i].fading).collect();
        assert_eq!(moving, [5]);
    }

    #[test]
    fn automatic_gain_evens_out_the_loudness() {
        let p = Tone { auto_gain: true, scale: 1.5, ..with(&[Band::new(BandKind::Bell, 1000.0, 1.0, 8.0), Band::new(BandKind::LowCut, 80.0, 0.7, 0.0)]) };
        let mut m = FxMeter::default();
        EqState::default().run(&p, None, &mut noise(0.1, 2), &mut m);
        assert!((m.gain_db - auto_gain_db(&p)).abs() < 1e-3 && (-9.0..-4.0).contains(&m.gain_db), "{} {}", m.gain_db, auto_gain_db(&p));
        // And the sound gets it.
        let (x, plain) = (noise(0.1, 20), Tone { auto_gain: false, ..p });
        let louder = 10.0 * (energy(&run(&p, &x)) / energy(&run(&plain, &x))).log10();
        assert!((louder - m.gain_db).abs() < 0.01, "{louder} dB, says {}", m.gain_db);
        // The same all over is taken back whole.
        let shelf = |f: f32| Tone { auto_gain: true, ..with(&[Band::new(BandKind::HighShelf, f, 0.7, 8.0)]) };
        assert!((auto_gain_db(&shelf(20.0)) + 8.0).abs() < 0.1 && auto_gain_db(&shelf(16_000.0)).abs() < 0.1);
    }

    #[test]
    fn match_bands_find_a_curve() {
        let freqs: Vec<f32> = (0..200).map(|i| 25.0 * 700f32.powf(i as f32 / 199.0)).collect();
        let fits = |want: &[f32], max: usize| {
            let (bands, level) = match_bands(&freqs, want, max);
            let got = eq_curve(&with(&bands), &[0.0; BANDS], &freqs);
            let off = want.iter().zip(got).map(|(w, g)| (w - g - level).powi(2)).sum::<f32>() / freqs.len() as f32;
            (off.sqrt(), bands.len())
        };
        let set = [Band::new(BandKind::LowShelf, 150.0, 0.7, -5.0), Band::new(BandKind::Bell, 700.0, 2.0, 4.0), Band::new(BandKind::HighShelf, 6000.0, 0.7, 6.0)];
        let known: Vec<f32> = eq_curve(&with(&set), &[0.0; BANDS], &freqs).iter().map(|g| g + 2.0).collect();
        let tilt: Vec<f32> = freqs.iter().map(|f| -1.5 * (f / 1000.0).log2()).collect();
        for (want, limit) in [(known, 0.3), (tilt, 0.4)] {
            let (off, n) = fits(&want, 8);
            assert!(off < limit && n <= 5, "{off} dB rms off with {n} bands");
        }
        assert_eq!(match_bands(&freqs, &[3.0; 200], 8), (vec![], 3.0));
        assert_eq!(match_bands(&[], &[], 8), (vec![], 0.0));
        assert_eq!(match_bands(&[100.0, 200.0], &[f32::NAN, 1.0], 8), (vec![], 0.0));
    }

    #[test]
    fn a_moving_band_never_runs_away() {
        use BandKind::*;
        let mut seed = 3;
        let mut r = |lo: f32, hi: f32| lo + (hi - lo) * (random(&mut seed) + 1.0) / 2.0;
        for n in 0..4000 {
            let kind = [Bell, LowShelf, HighShelf, Tilt, FlatTilt][n % 5];
            let b = Band { freq: 50.0 * exp2(r(0.0, 8.0)), q: 0.4 * exp2(r(0.0, 4.0)), gain_db: r(-10.0, 10.0), slope: r(6.0, 60.0) as u8, dyn_db: r(-15.0, 15.0), ..Band::new(kind, 0.0, 0.0, 0.0) };
            let mut s = Runner::default();
            s.set(Some(b), 1.0, true);
            for step in 0..40 {
                s.path = [s.range.abs() * step as f32 / 39.0; BLOCKS + 1];
                for i in 0..s.n {
                    let [a1, c2, c3, ..] = s.at(i, 0).map(|c| c as f64);
                    let (sum, product) = (a1 + 1.0 - c3, a1 * (1.0 - c3) + c2 * c2);
                    assert!(product < 1.0 && sum.abs() < 1.0 + product, "section {i} at step {step} of {b:?}");
                }
            }
        }
    }
}
