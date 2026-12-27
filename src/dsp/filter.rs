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
