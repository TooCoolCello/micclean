//! The filters the effects are built from.

use super::SR;
use super::eq::BandKind;
use super::math::{db2lin, settle};
use realfft::num_complex::Complex;

#[derive(Clone, Copy, Default)]
pub struct Biquad {
    pub b: [f32; 3],
    pub a: [f32; 2],
    pub z: [f32; 2],
}

impl Biquad {
    pub fn new(shape: BandKind, f: f32, q: f32, gain_db: f32) -> Self {
        let mut b = Self::default();
        b.set(shape, f, q, gain_db);
        b
    }

    /// RBJ cookbook coefficients. Keeps filter state so slider moves don't click.
    pub fn set(&mut self, shape: BandKind, f: f32, q: f32, gain_db: f32) {
        if matches!(shape, BandKind::Tilt | BandKind::FlatTilt) {
            // Up on one side of `f`, down as much on the other: a shelf of twice the gain, lowered.
            self.set(BandKind::HighShelf, f, q, 2.0 * gain_db);
            self.b.iter_mut().for_each(|b| *b *= db2lin(-gain_db));
            return;
        }
        // Just under Nyquist: the bilinear transform has nothing left above it.
        let w = 2.0 * std::f32::consts::PI * f.min(SR * 0.49) / SR;
        let (sn, cs) = w.sin_cos();
        let al = sn / (2.0 * q.max(0.05));
        let a = 10f32.powf(gain_db / 40.0);
        let sa = 2.0 * a.sqrt() * al;
        let (b0, b1, b2, a0, a1, a2) = match shape {
            BandKind::LowCut => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + al, -2.0 * cs, 1.0 - al),
            BandKind::HighCut => ((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + al, -2.0 * cs, 1.0 - al),
            BandKind::Notch => (1.0, -2.0 * cs, 1.0, 1.0 + al, -2.0 * cs, 1.0 - al),
            BandKind::BandPass => (al, 0.0, -al, 1.0 + al, -2.0 * cs, 1.0 - al),
            BandKind::AllPass => (1.0 - al, -2.0 * cs, 1.0 + al, 1.0 + al, -2.0 * cs, 1.0 - al),
            BandKind::Bell => (1.0 + al * a, -2.0 * cs, 1.0 - al * a, 1.0 + al / a, -2.0 * cs, 1.0 - al / a),
            BandKind::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cs + sa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                a * ((a + 1.0) - (a - 1.0) * cs - sa),
                (a + 1.0) + (a - 1.0) * cs + sa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                (a + 1.0) + (a - 1.0) * cs - sa,
            ),
            BandKind::HighShelf | BandKind::Tilt | BandKind::FlatTilt => (
                a * ((a + 1.0) + (a - 1.0) * cs + sa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                a * ((a + 1.0) + (a - 1.0) * cs - sa),
                (a + 1.0) - (a - 1.0) * cs + sa,
                2.0 * ((a - 1.0) - (a + 1.0) * cs),
                (a + 1.0) - (a - 1.0) * cs - sa,
            ),
        };
        self.b = [b0 / a0, b1 / a0, b2 / a0];
        self.a = [a1 / a0, a2 / a0];
    }

    #[inline(always)]
    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    pub fn gain_db(&self, f: f32) -> f32 {
        let z1 = Complex::from_polar(1.0, -2.0 * std::f32::consts::PI * f / SR);
        let z2 = z1 * z1;
        let num = self.b[0] + z1 * self.b[1] + z2 * self.b[2];
        let den = Complex::new(1.0, 0.0) + z1 * self.a[0] + z2 * self.a[1];
        20.0 * (num.norm() / den.norm()).log10()
    }
}

/// A delay line for lookahead, up to 10 ms. No heap: effects are made on the audio thread.
#[derive(Clone, Copy)]
pub struct Delay {
    buf: [f32; Delay::LEN],
    pos: usize,
}

impl Default for Delay {
    fn default() -> Self {
        Self { buf: [0.0; Self::LEN], pos: 0 }
    }
}

impl Delay {
    const LEN: usize = 512;

    /// `x` in, what went in `n` samples ago out (`n` under 512; 0 = `x` itself).
    #[inline(always)]
    pub fn run(&mut self, x: f32, n: usize) -> f32 {
        self.pos = (self.pos + 1) % Self::LEN;
        self.buf[self.pos] = x;
        self.buf[(self.pos + Self::LEN - n % Self::LEN) % Self::LEN]
    }

    /// `run` for a whole frame (up to `LEN`). The delay fades from `from` to `to` samples over it, so changing it
    /// doesn't click.
    pub fn frame(&mut self, x: &mut [f32], from: usize, to: usize) {
        // Everything in order: what's in the line, then the frame.
        let mut all = [0.0; 2 * Self::LEN];
        let (new, old) = self.buf.split_at(self.pos + 1);
        all[..old.len()].copy_from_slice(old);
        all[old.len()..Self::LEN].copy_from_slice(new);
        all[Self::LEN..][..x.len()].copy_from_slice(x);
        let (a, b) = (&all[Self::LEN - from..][..x.len()], &all[Self::LEN - to..][..x.len()]);
        if from == to {
            x.copy_from_slice(b);
        } else {
            let step = 1.0 / x.len() as f32;
            for (i, (s, (a, b))) in x.iter_mut().zip(a.iter().zip(b)).enumerate() {
                *s = a + (b - a) * ((i + 1) as f32 * step);
            }
        }
        self.buf.copy_from_slice(&all[x.len()..][..Self::LEN]);
        self.pos = Self::LEN - 1;
    }
}

/// A second-order (or first-order: `n[2] = d[2] = 0`) analogue filter around 1 rad/s:
/// (n0 + n1 s + n2 s^2) / (d0 + d1 s + d2 s^2).
#[derive(Clone, Copy, Debug)]
pub struct Analog {
    pub n: [f64; 3],
    pub d: [f64; 3],
}

impl Analog {
    /// |H|^2 at `u2` = (f / f0)^2.
    pub fn power(&self, u2: f64) -> f64 {
        let p = |c: &[f64; 3]| (c[0] - c[2] * u2).powi(2) + c[1] * c[1] * u2;
        p(&self.n) / p(&self.d)
    }
}

/// A digital second-order section as a state variable filter (Zavalishin's and Simper's
/// trapezoidal one): resonance frequency `g` = tan(pi f / SR), damping `k` = 1/Q, and how much of
/// its low, band and high pass outputs to add up. Unlike a biquad's, its coefficients can slide
/// from any filter to any other while it runs: both states together never grow from a slide.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Svf {
    pub g: f64,
    pub k: f64,
    pub n: [f64; 3],
}

const RATE: f64 = SR as f64;
/// As high as a section's own frequency goes: there's nothing to match closer to Nyquist.
const TOP: f64 = 0.498 * RATE;

/// sin^2(w/2): what a digital filter's |H|^2 is a ratio of polynomials in.
fn warp(f: f64) -> f64 {
    (std::f64::consts::PI * f / RATE).sin().powi(2)
}

impl Svf {
    /// Changes nothing.
    pub const PASS: Self = Self { g: 1.0, k: 2.0, n: [1.0, 2.0, 1.0] };

    /// The runtime numbers: `a1, c2, c3` move the states, `m0, h1, h2` mix the output (see
    /// `eq::step`).
    pub fn coefs(&self) -> [f32; 6] {
        let Self { g, k, n } = *self;
        let a = 1.0 / (1.0 + g * (g + k));
        [2.0 * a - 1.0, 2.0 * g * a, 2.0 * g * g * a, n[2], (n[1] - k * n[2]) / 2.0, (n[0] - n[2]) / 2.0].map(|v| v as f32)
    }

    /// |H|^2 at `f` Hz.
    pub fn power(&self, f: f64) -> f64 {
        let (s, c) = (std::f64::consts::PI * (f / RATE).min(0.5)).sin_cos();
        // s-plane point j tan(w/2) / g, with both sides times (g cos)^2 so Nyquist is no special case.
        let (hh, bb, ll) = (s * s, self.g * s * c, (self.g * c).powi(2));
        let p = |n: &[f64; 3]| (n[0] * ll - n[2] * hh).powi(2) + (n[1] * bb).powi(2);
        p(&self.n) / p(&[1.0, self.k, 1.0])
    }

    /// The usual bilinear design: exact at `f0`, cramped towards Nyquist.
    pub fn bilinear(a: &Analog, f0: f64) -> Self {
        let t = (std::f64::consts::PI * f0.min(0.49 * RATE) / RATE).tan();
        let Analog { n, d } = a;
        let w = (d[0] / d[2]).sqrt();
        Self { g: t * w, k: d[1] / (d[0] * d[2]).sqrt(), n: [n[0] / d[0], n[1] * w / d[0], n[2] / d[2]] }
    }

    /// |H|^2 as (n0 + n1 x + n2 x^2) / (1 + d1 x + d2 x^2), `x` = warp(f) / x0, back into a
    /// filter: the one of the possible ones with all poles and zeros inside the unit circle
    /// (Vicanek 2016, eq. 29, in this form). None = no filter has that response.
    fn from_power(n: [f64; 3], d: [f64; 2], x0: f64) -> Option<Self> {
        let xm = 1.0 / x0;
        let (dn, nn) = (1.0 + (d[0] + d[1] * xm) * xm, n[0] + (n[1] + n[2] * xm) * xm);
        let kk = 2.0 + 2.0 * dn.sqrt() + d[0] * xm;
        // Written so that NaN fails too.
        if !(dn > 0.0 && kk > 1e-9 * dn.sqrt() && nn > -1e-6 * (1.0 + n[0])) {
            return None;
        }
        let (g, nn) = (dn.powf(-0.25), nn.max(0.0));
        let bp = 2.0 * n[0] + 2.0 * (n[0] * nn).sqrt() + n[1] * xm;
        Some(Self { g, k: g * kk.sqrt(), n: [n[0].sqrt(), g * bp.max(0.0).sqrt(), (nn / dn).sqrt()] })
    }

    /// A digital filter with the analogue one's magnitude all the way up to Nyquist, where the
    /// bilinear transform squeezes it (at 10 kHz a bell comes out about half as wide).
    ///
    /// |H|^2 of a digital section is a ratio of quadratics in sin^2(w/2) (Vicanek, "Matched Second
    /// Order Digital Filters", 2016). Where he solves for it at two or three points, this fits it
    /// by weighted least squares (Sanathanan and Koerner, 1963: two linear solves) to points
    /// around the poles and zeros and up to Nyquist, which also works for high gains, low Q and
    /// the uneven sections of steep slopes. The gain at 0 Hz stays exact.
    pub fn matched(a: &Analog, f0: f64) -> Self {
        let same = a.n == a.d;
        // A first-order one gets a zero and a pole on top of each other, for the fit to use.
        let extra = |c: [f64; 3]| [c[0], c[1] + c[0] * f0 / 30e3, c[1] * f0 / 30e3];
        let a = &if a.d[2] == 0.0 { Analog { n: extra(a.n), d: extra(a.d) } } else { *a };
        // Where the zeros and the poles are, and their Q.
        let pole = ((a.d[0] / a.d[2]).sqrt(), (a.d[0] * a.d[2]).sqrt() / a.d[1]);
        let zero = if a.n[0] > 0.0 && a.n[1] > 0.0 && a.n[2] > 0.0 { ((a.n[0] / a.n[2]).sqrt(), (a.n[0] * a.n[2]).sqrt() / a.n[1]) } else { pole };
        // The start, and the way out if nothing fits: zeros and poles each at their own frequency.
        let plain = {
            let t = |w: f64| (std::f64::consts::PI * (f0 * w).min(TOP) / RATE).tan();
            let (g, r) = (t(pole.0), t(pole.0) / t(zero.0));
            let w = r * zero.0;
            Self { g, k: 1.0 / pole.1, n: [a.n[0], a.n[1] * w, a.n[2] * w * w].map(|n| n / a.d[0]) }
        };
        if same {
            return Self { n: [1.0, plain.k, 1.0], ..plain };
        }
        let mut f = [0.0; 27];
        for (i, o) in [0.0, 0.3, -0.3, 0.8, -0.8, 1.8, -1.8, 3.5, -3.5].into_iter().enumerate() {
            for (j, (w, q)) in [zero, pole].into_iter().enumerate() {
                f[i + 9 * j] = f0 * w * 2f64.powf(o / (2.0 * q).max(0.7));
            }
        }
        for (f, v) in f[18..].iter_mut().zip([1.0, 0.96, 0.9, 0.83, 0.75, 0.63, 0.5, 0.35, 0.2]) {
            *f = v * RATE / 2.0;
        }
        // Points above Nyquist go as far below it.
        let f = f.map(|f| if f > RATE / 2.0 { (RATE / 2.0).powi(2) / f } else { f });
        let want = f.map(|f| a.power((f / f0).powi(2)));
        // The most it's off at the points, in dB, not counting what's above 20 kHz or below -40 dB.
        let worst = |s: &Self| f.iter().zip(&want).filter(|(f, w)| **f < 20e3 && **w > 1e-4).map(|(f, w)| (10.0 * (s.power(*f) / w).log10()).abs()).fold(0.0, f64::max);
        let mut best = (worst(&plain), plain);
        // Weighed by the analogue denominator first, then by the one the last pass found.
        let first = f.map(|f| {
            let u2 = (f / f0).powi(2);
            (((a.d[0] - a.d[2] * u2).powi(2) + a.d[1] * a.d[1] * u2) / (a.d[0] * a.d[0])).max(1e-3)
        });
        for (ridge, nyquist, pin) in [(1e-7, 1.0, 0.0), (1e-7, 0.2, 0.0), (1e-7, 4.0, 0.0), (1e-7, 16.0, 0.0), (1e-7, 4.0, 0.01), (1e-7, 4.0, 0.05), (1e-7, 4.0, 0.2), (1e-2, 4.0, 0.0)] {
            let mut d = first;
            for pass in 0..2 {
                let (s, next) = Self::fit(a, f0, &plain, &f, &want, &d, (ridge, nyquist, pin));
                if let Some(s) = s {
                    let e = worst(&s);
                    if e < best.0 {
                        best = (e, s);
                    }
                }
                if pass > 0 && best.0 < 0.3 {
                    return best.1;
                }
                if next.iter().any(|d| *d <= 0.0) {
                    break;
                }
                d = next;
            }
        }
        best.1
    }

    /// Fits n and d of `from_power` to |H|^2 = `want` at `f`, pulled towards `prior` by `ridge` where
    /// the points leave them open.
    fn fit(a: &Analog, f0: f64, prior: &Self, f: &[f64; 27], want: &[f64; 27], d: &[f64; 27], (ridge, nyquist, pin): (f64, f64, f64)) -> (Option<Self>, [f64; 27]) {
        let x0 = warp(f0.min(TOP));
        let x = f.map(|f| warp(f) / x0);
        // The prior in the same form: s^2 -> -x / (1 / x0 - x) / g^2.
        let poly = |c: [f64; 3]| {
            let g2 = prior.g * prior.g;
            let (k0, k1, k2) = (c[0] * c[0], (c[1] * c[1] - 2.0 * c[0] * c[2]) / g2, (c[2] / g2).powi(2));
            [k0, (k1 - 2.0 * k0) * x0, (k0 - k1 + k2) * x0 * x0]
        };
        let (pn, pd) = (poly(prior.n), poly([1.0, prior.k, 1.0]));
        // What the numerator may be: a low cut keeps its zeros at 0 Hz, a notch its hole at f0, and
        // all their gain at 0 Hz (a band pass's is zero).
        let zeros = |c: f64| c.abs() < 1e-12;
        let t0 = a.power(0.0);
        let (cols, fixed): (&[[f64; 3]], [f64; 3]) = match a.n {
            [n0, n1, _] if zeros(n0) && zeros(n1) => (&[[0.0, 0.0, 1.0]], [0.0; 3]),
            [_, n1, n2] if zeros(n1) && n2 > 0.0 => (&[], [t0, -2.0 * t0, t0]),
            _ => (&[[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [t0, 0.0, 0.0]),
        };
        let m = cols.len();
        let mut start = [0.0; 4];
        for (s, c) in start.iter_mut().zip(cols) {
            *s = if c[2] == 1.0 { pn[2] } else { pn[1] };
        }
        start[m..m + 2].copy_from_slice(&pd[1..]);
        let (mut at, mut b) = ([[0.0; 4]; 4], [0.0; 4]);
        for i in 0..27 {
            let (x, t) = (x[i], want[i]);
            let w = if t > 1e-5 { 1.0 } else { 0.1 } * if i == 18 { nyquist } else { 1.0 } / (t.max(1e-7) * d[i]);
            let mut row = [0.0; 4];
            for (r, c) in row.iter_mut().zip(cols) {
                *r = w * (c[0] + (c[1] + c[2] * x) * x);
            }
            (row[m], row[m + 1]) = (-w * t * x, -w * t * x * x);
            for j in 0..m + 2 {
                b[j] += row[j] * w * (t - fixed[0] - (fixed[1] + fixed[2] * x) * x);
                for k in 0..=j {
                    at[j][k] += row[j] * row[k];
                }
            }
        }
        if pin > 0.0 {
            let xm = 1.0 / x0;
            let row = [100.0 * xm, 100.0 * xm * xm];
            for j in 0..2 {
                b[m + j] += row[j] * 100.0 * (pin - 1.0);
                for k in 0..=j {
                    at[m + j][m + k] += row[j] * row[k];
                }
            }
        }
        for j in 0..m + 2 {
            let r = at[j][j] * ridge + 1e-30;
            at[j][j] += r;
            b[j] += r * start[j];
        }
        let v = solve(at, b, m + 2);
        let mut n = fixed;
        for (c, v) in cols.iter().zip(v) {
            (0..3).for_each(|i| n[i] += c[i] * v);
        }
        (Self::from_power(n, [v[m], v[m + 1]], x0), x.map(|x| 1.0 + (v[m] + v[m + 1] * x) * x))
    }
}

/// Solves the symmetric system a v = b of size `n` (Cholesky; only the lower half of `a` is read).
pub fn solve(mut a: [[f64; 4]; 4], mut b: [f64; 4], n: usize) -> [f64; 4] {
    // Scaled to ones on the diagonal: the columns run over many powers of ten.
    let s: [f64; 4] = std::array::from_fn(|i| if i < n { 1.0 / a[i][i].sqrt() } else { 0.0 });
    for i in 0..n {
        b[i] *= s[i];
        for j in 0..=i {
            a[i][j] *= s[i] * s[j];
        }
    }
    for i in 0..n {
        for j in 0..=i {
            let sum = a[i][j] - (0..j).map(|k| a[i][k] * a[j][k]).sum::<f64>();
            a[i][j] = if i == j { sum.max(1e-18).sqrt() } else { sum / a[j][j] };
        }
        b[i] = (b[i] - (0..i).map(|k| a[i][k] * b[k]).sum::<f64>()) / a[i][i];
    }
    for i in (0..n).rev() {
        b[i] = (b[i] - (i + 1..n).map(|k| a[k][i] * b[k]).sum::<f64>()) / a[i][i];
    }
    std::array::from_fn(|i| b[i] * s[i])
}

impl Biquad {
    /// `run` over a slice, eight samples at a time: each comes straight from the two states and
    /// the inputs before it instead of waiting for the sample before, so they're worked out side
    /// by side (about four times faster). Same sound, to float rounding.
    pub fn run_slice(&mut self, x: &mut [f32]) {
        let ([b0, b1, b2], [a1, a2]) = (self.b, self.a);
        // What a 1 in the first state turns into (from g[2] on); the second state does the same a
        // sample later. h: what a 1 at the input turns into.
        // In f64, or the rounding adds up on low frequencies.
        let mut g = [0.0f64; 10];
        g[2] = 1.0;
        for i in 3..10 {
            g[i] = -(a1 as f64) * g[i - 1] - a2 as f64 * g[i - 2];
        }
        let h: [f32; 8] = std::array::from_fn(|i| (b0 as f64 * g[i + 2] + b1 as f64 * g[i + 1] + b2 as f64 * g[i]) as f32);
        let col: [[f32; 8]; 8] = std::array::from_fn(|j| std::array::from_fn(|i| if i < j { 0.0 } else { h[i - j] }));
        let (g0, g1): ([f32; 8], [f32; 8]) = (std::array::from_fn(|i| g[i + 2] as f32), std::array::from_fn(|i| g[i + 1] as f32));
        let [mut z0, mut z1] = self.z;
        let (blocks, rest) = x.as_chunks_mut::<8>();
        for c in blocks {
            let mut y = [0.0f32; 8];
            for (col, s) in col.iter().zip(c.iter()) {
                for (y, k) in y.iter_mut().zip(col) {
                    *y += k * s;
                }
            }
            for i in 0..8 {
                y[i] += g0[i] * z0 + g1[i] * z1;
            }
            z0 = b1 * c[7] - a1 * y[7] + b2 * c[6] - a2 * y[6];
            z1 = b2 * c[7] - a2 * y[7];
            *c = y;
        }
        self.z = [z0, z1];
        rest.iter_mut().for_each(|s| *s = self.run(*s));
        self.z = self.z.map(settle);
    }
}

/// How many samples apart `Moving` takes a new gain (0.7 ms).
pub const STEP: usize = 32;

/// A shelf or bell whose gain an effect moves all the time.
#[derive(Clone)]
pub struct Moving {
    kind: BandKind,
    f: f32,
    q: f32,
    db: f32,
    bq: Biquad,
}

impl Moving {
    pub fn new(kind: BandKind, f: f32, q: f32) -> Self {
        Self { kind, f, q, db: 0.0, bq: Biquad::new(kind, f, q, 0.0) }
    }

    /// Another shape, at the gain it has now.
    pub fn reshape(&mut self, kind: BandKind, f: f32, q: f32) {
        (self.kind, self.f, self.q) = (kind, f, q);
        self.bq.set(kind, f, q, self.db);
    }

    fn set(&mut self, db: f32) {
        self.db = db;
        self.bq.set(self.kind, self.f, self.q, db);
    }

    /// Over a frame, with the gain it should have at the end of every STEP samples. Glides there,
    /// or with `stepped` jumps there, as 0.13 did.
    pub fn run(&mut self, x: &mut [f32], db: &[f32], stepped: bool) {
        let mut from = 0;
        for (k, &db) in db.iter().enumerate() {
            if stepped {
                if (db - self.db).abs() > 0.05 {
                    let at = (k + 1) * STEP - 1;
                    self.hold(&mut x[from..at]);
                    self.set(db);
                    from = at;
                }
            } else if (db - self.db).abs() > 0.02 || (db == 0.0 && self.db != 0.0) {
                self.hold(&mut x[from..k * STEP]);
                from = (k + 1) * STEP;
                self.glide(&mut x[k * STEP..from], db);
            }
        }
        self.hold(&mut x[from..]);
    }

    fn hold(&mut self, x: &mut [f32]) {
        // At 0 dB it passes the sound as it is, once what it was doing has rung out.
        if !x.is_empty() && !(self.db == 0.0 && self.bq.z == [0.0; 2]) {
            self.bq.run_slice(x);
        }
    }

    /// The coefficients move in a straight line. Every filter on the way is stable: the stable
    /// (a1, a2) form a triangle, so a line between two of them stays inside.
    fn glide(&mut self, x: &mut [f32], db: f32) {
        let was = self.bq;
        self.set(db);
        let (to, step) = (self.bq, 1.0 / x.len() as f32);
        for (i, s) in x.iter_mut().enumerate() {
            let t = (i + 1) as f32 * step;
            for j in 0..3 {
                self.bq.b[j] = was.b[j] + (to.b[j] - was.b[j]) * t;
            }
            for j in 0..2 {
                self.bq.a[j] = was.a[j] + (to.a[j] - was.a[j]) * t;
            }
            *s = self.bq.run(*s);
        }
        (self.bq.b, self.bq.a) = (to.b, to.a);
        self.bq.z = self.bq.z.map(settle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slice_runs_like_its_samples() {
        for (kind, f, g) in [(BandKind::LowCut, 20.0, 0.0), (BandKind::HighCut, 6000.0, 0.0), (BandKind::HighShelf, 9000.0, 8.0), (BandKind::Bell, 300.0, -12.0)] {
            let (mut a, mut b) = (Biquad::new(kind, f, 0.707, g), Biquad::new(kind, f, 0.707, g));
            let x: Vec<f32> = (0..4803).map(|i| (i as f32 * i as f32 * 1e-4).sin() * 0.5).collect();
            // Both against the same filter in f64.
            let ([b0, b1, b2], [a1, a2], mut z) = (a.b.map(f64::from), a.a.map(f64::from), [0.0; 2]);
            let exact = x.iter().map(|s| {
                let s = f64::from(*s);
                let y = b0 * s + z[0];
                z = [b1 * s - a1 * y + z[1], b2 * s - a2 * y];
                y
            });
            let exact: Vec<f64> = exact.collect();
            let off = |y: &[f32]| y.iter().zip(&exact).fold(0.0, |m, (y, e)| (f64::from(*y) - e).abs().max(m));
            let one: Vec<f32> = x.iter().map(|s| a.run(*s)).collect();
            let mut slice = x.clone();
            slice.chunks_mut(97).for_each(|c| b.run_slice(c));
            assert!(off(&slice) < 3.0 * off(&one), "{kind:?}: {} off, one by one {}", off(&slice), off(&one));
        }
    }
}
