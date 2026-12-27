//! The filters the effects are built from.

use super::SR;
use super::eq::BandKind;
use super::math::db2lin;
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
