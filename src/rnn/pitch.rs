//! RNNoise's pitch search (Opus's, in floats): the lag at which the sound repeats best, 60 to 767
//! samples. Same steps and rules as the original, but the sums are added up in another order: where
//! two lags are as good as equal it can pick the other one.

use super::fft::Fft;
use super::{HISTORY, HOP, ends};
use crate::dfn::simd::Simd;
use crate::dfn::total;

// All at half the sample rate:
const HALF: usize = HISTORY / 2;
/// The newest `LEN` samples are compared with those up to `MAX` earlier.
const LEN: usize = HOP;
const MAX: usize = HALF - LEN;
/// The first search tries the `TRIED` longest lags.
const TRIED: usize = 294;
/// The shortest lag there is.
const MIN: usize = 30;

pub struct Pitch {
    /// In front of it zeros for the filter to run in from, behind it zeros for the lags to run out into.
    half: [f32; 5 + HALF + 19],
    white: [f32; HALF],
    lag: usize,
    gain: f32,
}

impl Pitch {
    pub fn new() -> Self {
        Pitch { half: [0.0; 5 + HALF + 19], white: [0.0; HALF], lag: 0, gain: 0.0 }
    }

    /// The lag in samples. `x` has moved on by 480 since the last call. The rest is room to work in.
    #[inline(always)]
    pub fn find<S: Simd>(&mut self, x: &[f32; HISTORY], fft: &mut Fft<32>, time: &mut [[f32; 2 * HOP]; 2], freq: &mut [[f32; 2 * HOP + 16]; 2]) -> usize {
        self.whiten::<S>(x);
        let lag = self.search::<S>(fft, time, freq);
        self.shorter::<S>(lag);
        self.lag
    }

    /// Down to half the sample rate, then flatter: a filter from 4 coefficients of linear prediction.
    #[inline(always)]
    fn whiten<S: Simd>(&mut self, x: &[f32; HISTORY]) {
        let half = &mut self.half[5..];
        half.copy_within(HOP / 2..HALF, 0);
        let (new, last) = (&mut half[HALF - HOP / 2..HALF], &x[HISTORY - HOP - 1..]);
        for (new, x) in new.iter_mut().zip(last.windows(3).step_by(2)) {
            *new = (x[0] + x[2]) * 0.25 + x[1] * 0.5;
        }
        // the oldest one has nothing before it (in the next frame another one is the oldest)
        half[0] = x[1] * 0.25 + x[0] * 0.5;

        let mut ac = [S::splat(0.0); 5];
        for i in (0..HALF).step_by(S::N) {
            let x = S::load(&half[i..]);
            for (k, ac) in ac.iter_mut().enumerate() {
                *ac = S::fma(x, S::load(&half[i + k..]), *ac);
            }
        }
        let mut ac = [total::<S>(ac[0]), total::<S>(ac[1]), total::<S>(ac[2]), total::<S>(ac[3]), total::<S>(ac[4])];
        ac[0] *= 1.0001;
        for (i, ac) in ac.iter_mut().enumerate() {
            *ac -= *ac * (0.008 * i as f32).powi(2);
        }
        let mut c = predict(&ac);
        let mut by = 1.0;
        for c in &mut c {
            by *= 0.9;
            *c *= by;
        }
        let c = [c[0] + 0.8, c[1] + 0.8 * c[0], c[2] + 0.8 * c[1], c[3] + 0.8 * c[2], 0.8 * c[3]];
        let mut by = [S::splat(0.0); 5];
        for k in 0..5 {
            by[k] = S::splat(c[k]);
        }
        for i in (0..HALF).step_by(S::N) {
            let mut y = S::load(&self.half[5 + i..]);
            for k in 0..5 {
                y = S::fma(by[k], S::load(&self.half[4 - k + i..]), y);
            }
            S::store(y, &mut self.white[i..]);
        }
    }

    /// The best of the long lags: every other one at a quarter of the sample rate, then the ones around the
    /// best two at half of it.
    #[inline(always)]
    fn search<S: Simd>(&self, fft: &mut Fft<32>, [x, y]: &mut [[f32; 2 * HOP]; 2], [zr, zi]: &mut [[f32; 2 * HOP + 16]; 2]) -> usize {
        const N: usize = LEN / 2;
        const LAGS: usize = TRIED / 2;
        // how the newest N go with all those before, through the spectra: room for 480 is enough for
        // the ends not to meet
        for (y, x) in y[..HALF / 2].iter_mut().zip(self.white.as_chunks::<2>().0) {
            *y = x[0];
        }
        y[HALF / 2..HOP].fill(0.0);
        x[..N].copy_from_slice(&y[MAX / 2..][..N]);
        x[N..HOP].fill(0.0);
        let mut energy = 1.0 + y[..N].iter().map(|x| x * x).sum::<f32>();
        let mut energies = [1.0; LAGS + 13];
        for (i, four) in energies[..LAGS + 1].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mut d = [0.0; 4];
            for (k, d) in d.iter_mut().enumerate() {
                *d = y[4 * i + k + N] * y[4 * i + k + N] - y[4 * i + k] * y[4 * i + k];
            }
            *four = [energy, energy + d[0], energy + (d[0] + d[1]), energy + (d[0] + d[1] + d[2])];
            energy = (energy + (d[0] + d[1] + (d[2] + d[3]))).max(1.0);
        }
        fft.run::<S>((x, y), (zr, zi));
        for k in (0..HOP).step_by(S::N) {
            let ((ar, br), (ai, bi)) = (ends::<S>(zr, k, HOP), ends::<S>(zi, k, HOP));
            // twice x's spectrum, and twice y's
            let (xr, xi, yr, yi) = (S::add(ar, br), S::sub(ai, bi), S::add(ai, bi), S::sub(br, ar));
            S::store(S::fma(xr, yr, S::mul(xi, yi)), &mut x[k..]);
            S::store(S::fnma(xi, yr, S::mul(xr, yi)), &mut y[k..]);
        }
        fft.run::<S>((y, x), (zi, zr));
        let mut fit = [-1.0; LAGS + 13];
        for i in 0..LAGS {
            fit[i] = if zr[i] > 0.0 { zr[i] * zr[i] / energies[i].max(1.0) } else { -1.0 };
        }
        let a = top::<S>(&fit);
        fit[a] = -2.0;
        let b = top::<S>(&fit);

        let (mut corr, mut best) = ([0.0; TRIED], (0, 0.0));
        for i in [a.min(b), a.max(b)] {
            let at: [usize; 5] = std::array::from_fn(|k| (2 * i + k).saturating_sub(2).min(TRIED - 1));
            for (i, (xy, yy)) in at.into_iter().zip(self.dots::<S>(at.map(|i| MAX - i))) {
                corr[i] = xy.max(-1.0);
                if xy > 0.0 && xy * xy / (yy + 1.0) > best.1 {
                    best = (i, xy * xy / (yy + 1.0));
                }
            }
        }
        let i = best.0;
        let off = if i > 0 && i < TRIED - 1 { lean([corr[i - 1], corr[i], corr[i + 1]]) } else { 0 };
        (2 * (MAX - i)).wrapping_add_signed(off)
    }

    /// Takes a whole fraction of `lag` instead if the sound repeats nearly as well at that.
    #[inline(always)]
    fn shorter<S: Simd>(&mut self, lag: usize) {
        /// For k = 2 on: the multiple of 1/k that has to fit as well.
        const SECOND: [usize; 14] = [3, 2, 3, 2, 5, 2, 3, 2, 3, 2, 5, 2, 3, 2];
        let whole = (lag / 2).min(MAX - 1);
        let (mut lags, mut n) = ([0; 30], 2);
        lags[1] = whole;
        for (k, second) in (2..).zip(SECOND) {
            let t = (2 * whole + k) / (2 * k);
            if t < MIN {
                break;
            }
            lags[n] = t;
            lags[n + 1] = match k {
                2 if whole + t > MAX => whole,
                2 => whole + t,
                _ => (2 * second * whole + k) / (2 * k),
            };
            n += 2;
        }
        let mut sums = [(0.0, 0.0); 30];
        for (sums, lags) in sums.as_chunks_mut().0.iter_mut().zip(lags.as_chunks().0).take(n.div_ceil(5)) {
            *sums = self.dots::<S>(*lags);
        }

        let xx = sums[0].0;
        let gain = |(xy, yy): (f32, f32)| xy / (1.0 + xx * yy).sqrt();
        let (mut t, mut top, whole_gain) = (whole, sums[1], gain(sums[1]));
        let mut g = whole_gain;
        for (k, (lags, sums)) in lags[2..n].as_chunks::<2>().0.iter().zip(sums[2..n].as_chunks::<2>().0).enumerate() {
            let k = k + 2;
            let both = ((sums[0].0 + sums[1].0) / 2.0, (sums[0].1 + sums[1].1) / 2.0);
            let keep = match lags[0].abs_diff(self.lag / 2) {
                0..=1 => self.gain,
                2 if 5 * k * k < whole => self.gain / 2.0,
                _ => 0.0,
            };
            // short lags need to fit better
            let least = if lags[0] < 3 * MIN { (0.85 * whole_gain - keep).max(0.4) } else { (0.7 * whole_gain - keep).max(0.3) };
            if gain(both) > least {
                (t, top, g) = (lags[0], both, gain(both));
            }
        }
        let xy = top.0.max(0.0);
        self.gain = if top.1 <= xy { 1.0 } else { xy / (top.1 + 1.0) }.min(g);
        let [a, b, c, ..] = self.dots::<S>([t - 1, t, t + 1, 0, 0]);
        self.lag = (2 * t).wrapping_add_signed(lean([a.0, b.0, c.0])).max(2 * MIN);
    }

    /// For 5 lags: how the newest samples go with the ones that much earlier, and the energy of those.
    #[inline(always)]
    fn dots<S: Simd>(&self, lags: [usize; 5]) -> [(f32, f32); 5] {
        let x = &self.white[MAX..];
        let w = &self.white;
        let y: [&[f32; LEN]; 5] = [at(w, lags[0]), at(w, lags[1]), at(w, lags[2]), at(w, lags[3]), at(w, lags[4])];
        let mut sum = [[S::splat(0.0); 2]; 5];
        for i in (0..LEN).step_by(S::N) {
            let x = S::load(&x[i..]);
            for (y, [xy, yy]) in y.iter().zip(&mut sum) {
                let y = S::load(&y[i..]);
                *xy = S::fma(x, y, *xy);
                *yy = S::fma(y, y, *yy);
            }
        }
        let mut out = [(0.0, 0.0); 5];
        for k in 0..5 {
            out[k] = (total::<S>(sum[k][0]), total::<S>(sum[k][1]));
        }
        out
    }
}

/// The `LEN` samples from `lag` before the newest ones.
#[inline(always)]
fn at(x: &[f32; HALF], lag: usize) -> &[f32; LEN] {
    x[MAX - lag..].first_chunk().unwrap()
}

/// Which side of the middle one the top is on.
#[inline(always)]
fn lean([a, b, c]: [f32; 3]) -> isize {
    if c - a > 0.7 * (b - a) {
        1
    } else if a - c > 0.7 * (b - c) {
        -1
    } else {
        0
    }
}

/// Where the largest is, the first of them.
#[inline(always)]
fn top<S: Simd>(x: &[f32]) -> usize {
    let mut top = S::load(x);
    for x in x.chunks_exact(S::N) {
        top = S::max(top, S::load(x));
    }
    let mut a = [f32::MIN; 16];
    S::store(top, &mut a);
    let top = a.into_iter().fold(f32::MIN, f32::max);
    x.iter().position(|x| *x == top).unwrap_or(0)
}

/// Linear prediction from autocorrelations (Levinson-Durbin). Stops at 30 dB of gain.
#[inline(always)]
fn predict(ac: &[f32; 5]) -> [f32; 4] {
    let mut c = [0.0; 4];
    let mut error = ac[0];
    if error == 0.0 {
        return c;
    }
    for i in 0..4 {
        let r = -((0..i).map(|j| c[j] * ac[i - j]).sum::<f32>() + ac[i + 1]) / error;
        c[i] = r;
        for j in 0..i.div_ceil(2) {
            let (a, b) = (c[j], c[i - 1 - j]);
            c[j] = a + r * b;
            c[i - 1 - j] = b + r * a;
        }
        error -= r * r * error;
        if error < 0.001 * ac[0] {
            break;
        }
    }
    c
}
