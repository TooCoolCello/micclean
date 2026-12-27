//! The Fourier transforms rnn.rs takes: 15 * C points, real and imaginary parts apart. 15 points down
//! each of C columns, a turn, then C points down each of 15, so that every step works on whole
//! vectors. No closures around the vectors: std calls them from functions compiled for any CPU,
//! where each vector operation stays a call.

use crate::dfn::Al;
use crate::dfn::simd::Simd;
use std::f64::consts::TAU;

/// The tables for one length, and room to work in. C is 64 or 32.
pub struct Fft<const C: usize> {
    /// e^(-2 pi i row col / (15 C))
    big: Al<[[[f32; C]; 2]; 16]>,
    /// e^(-2 pi i row col / C)
    small: [[[f32; 2]; 8]; 8],
    cols: Al<[[[f32; 16]; 2]; C]>,
}

type Cx<S> = (<S as Simd>::V, <S as Simd>::V);

#[inline(always)]
fn add<S: Simd>(a: Cx<S>, b: Cx<S>) -> Cx<S> {
    (S::add(a.0, b.0), S::add(a.1, b.1))
}
#[inline(always)]
fn sub<S: Simd>(a: Cx<S>, b: Cx<S>) -> Cx<S> {
    (S::sub(a.0, b.0), S::sub(a.1, b.1))
}
/// a - ib and a + ib
#[inline(always)]
fn quarter<S: Simd>(a: Cx<S>, b: Cx<S>) -> [Cx<S>; 2] {
    [(S::add(a.0, b.1), S::sub(a.1, b.0)), (S::sub(a.0, b.1), S::add(a.1, b.0))]
}
/// a * x + b
#[inline(always)]
fn scaled<S: Simd>(a: Cx<S>, x: f32, b: Cx<S>) -> Cx<S> {
    let x = S::splat(x);
    (S::fma(a.0, x, b.0), S::fma(a.1, x, b.1))
}
#[inline(always)]
fn times<S: Simd>(a: Cx<S>, b: Cx<S>) -> Cx<S> {
    (S::fnma(a.1, b.1, S::mul(a.0, b.0)), S::fma(a.0, b.1, S::mul(a.1, b.0)))
}

#[inline(always)]
fn dft3<S: Simd>(x: [Cx<S>; 3]) -> [Cx<S>; 3] {
    let (t, d) = (add::<S>(x[1], x[2]), sub::<S>(x[1], x[2]));
    let s = S::splat(0.866_025_4);
    let [a, b] = quarter::<S>(scaled::<S>(t, -0.5, x[0]), (S::mul(d.0, s), S::mul(d.1, s)));
    [add::<S>(x[0], t), a, b]
}

#[inline(always)]
fn dft4<S: Simd>(x: [Cx<S>; 4]) -> [Cx<S>; 4] {
    let (a, b, c, d) = (add::<S>(x[0], x[2]), sub::<S>(x[0], x[2]), add::<S>(x[1], x[3]), sub::<S>(x[1], x[3]));
    let [e, f] = quarter::<S>(b, d);
    [add::<S>(a, c), e, sub::<S>(a, c), f]
}

#[inline(always)]
fn dft5<S: Simd>(x: [Cx<S>; 5]) -> [Cx<S>; 5] {
    let (c1, c2, s1, s2) = (0.309_017, -0.809_017, S::splat(0.951_056_5), S::splat(0.587_785_25));
    let (t1, t2, t3, t4) = (add::<S>(x[1], x[4]), add::<S>(x[2], x[3]), sub::<S>(x[1], x[4]), sub::<S>(x[2], x[3]));
    let a = (S::fma(t3.0, s1, S::mul(t4.0, s2)), S::fma(t3.1, s1, S::mul(t4.1, s2)));
    let b = (S::fnma(t4.0, s1, S::mul(t3.0, s2)), S::fnma(t4.1, s1, S::mul(t3.1, s2)));
    let [y1, y4] = quarter::<S>(scaled::<S>(t2, c2, scaled::<S>(t1, c1, x[0])), a);
    let [y2, y3] = quarter::<S>(scaled::<S>(t2, c1, scaled::<S>(t1, c2, x[0])), b);
    [add::<S>(x[0], add::<S>(t1, t2)), y1, y2, y3, y4]
}

#[inline(always)]
fn dft8<S: Simd>(x: [Cx<S>; 8]) -> [Cx<S>; 8] {
    let e = dft4::<S>([x[0], x[2], x[4], x[6]]);
    let o = dft4::<S>([x[1], x[3], x[5], x[7]]);
    let r = S::splat(std::f32::consts::FRAC_1_SQRT_2);
    // times (1 - i) / sqrt 2, and (-1 - i) / sqrt 2 with its sign left for the sums
    let a = (S::mul(S::add(o[1].0, o[1].1), r), S::mul(S::sub(o[1].1, o[1].0), r));
    let b = (S::mul(S::sub(o[3].0, o[3].1), r), S::mul(S::add(o[3].0, o[3].1), r));
    let [y2, y6] = quarter::<S>(e[2], o[2]);
    [add::<S>(e[0], o[0]), add::<S>(e[1], a), y2, sub::<S>(e[3], b), sub::<S>(e[0], o[0]), sub::<S>(e[1], a), y6, add::<S>(e[3], b)]
}

impl<const C: usize> Fft<C> {
    pub fn new() -> Self {
        let w = |k: usize, n: usize| [(TAU * k as f64 / n as f64).cos() as f32, -(TAU * k as f64 / n as f64).sin() as f32];
        Fft {
            big: Al(std::array::from_fn(|k| std::array::from_fn(|p| std::array::from_fn(|n| w(n * k, 15 * C)[p])))),
            small: std::array::from_fn(|q| std::array::from_fn(|k| w(q * k, C))),
            cols: Al([[[0.0; 16]; 2]; C]),
        }
    }

    /// `x` and `y` are (real, imaginary); `y` gets one more number, the first again. With the two
    /// swapped on both sides it's the way back, times 15 * C.
    #[inline(always)]
    pub fn run<S: Simd>(&mut self, x: (&[f32], &[f32]), y: (&mut [f32], &mut [f32])) {
        let (x0, x1, y0, y1) = (&x.0[..15 * C], &x.1[..15 * C], &mut y.0[..15 * C + 1], &mut y.1[..15 * C + 1]);
        let (big, cols) = (&self.big.0, &mut self.cols.0);
        let zero = (S::splat(0.0), S::splat(0.0));
        for c in (0..C).step_by(S::N) {
            assert!(c <= C - S::N); // once, instead of at every load
            // 15 = 3 * 5 without twiddles (Good): input (5a + 3b) % 15, output k with k % 3 and k % 5
            let mut threes = [[zero; 3]; 5];
            for (b, three) in threes.iter_mut().enumerate() {
                for (a, v) in three.iter_mut().enumerate() {
                    let at = (5 * a + 3 * b) % 15 * C + c;
                    *v = (S::load(&x0[at..]), S::load(&x1[at..]));
                }
                *three = dft3::<S>(*three);
            }
            // a 16th, which is the first of the next 15, makes them whole vectors
            let mut rows = [zero; 16];
            for a in 0..3 {
                let five = dft5::<S>([threes[0][a], threes[1][a], threes[2][a], threes[3][a], threes[4][a]]);
                for b in 0..5 {
                    rows[(10 * a + 6 * b) % 15] = five[b];
                }
            }
            rows[15] = rows[0];
            for k in 1..16 {
                rows[k] = times::<S>(rows[k], (S::load(&big[k][0][c..]), S::load(&big[k][1][c..])));
            }
            for r in (0..16).step_by(4) {
                S::turn([rows[r].0, rows[r + 1].0, rows[r + 2].0, rows[r + 3].0], &mut cols[c..], 0, r);
                S::turn([rows[r].1, rows[r + 1].1, rows[r + 2].1, rows[r + 3].1], &mut cols[c..], 1, r);
            }
        }
        let second = C / 8;
        for l in (0..16).step_by(S::N) {
            assert!(l <= 16 - S::N);
            for q in 0..second {
                let mut v = [zero; 8];
                for j in 0..8 {
                    let col = &cols[q + second * j];
                    v[j] = (S::load(&col[0][l..]), S::load(&col[1][l..]));
                }
                v = dft8::<S>(v);
                for k in 0..8 {
                    let [a, b] = self.small[q][k];
                    let v = if q * k == 0 { v[k] } else { times::<S>(v[k], (S::splat(a), S::splat(b))) };
                    let col = &mut cols[q + second * k];
                    S::store(v.0, &mut col[0][l..]);
                    S::store(v.1, &mut col[1][l..]);
                }
            }
            for k in 0..8 {
                let mut v = [zero; 8];
                for q in 0..second {
                    let col = &cols[q + second * k];
                    v[q] = (S::load(&col[0][l..]), S::load(&col[1][l..]));
                }
                if second == 8 {
                    v = dft8::<S>(v);
                } else {
                    [v[0], v[1], v[2], v[3]] = dft4::<S>([v[0], v[1], v[2], v[3]]);
                }
                for (i, v) in v[..second].iter().enumerate() {
                    let at = (k + 8 * i) * 15 + l;
                    S::store(v.0, &mut y0[at..]);
                    S::store(v.1, &mut y1[at..]);
                }
            }
        }
    }
}
