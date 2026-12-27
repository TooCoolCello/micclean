//! The few vector operations dfn.rs is written in, once per instruction set. `Dfn::new` picks one
//! with runtime detection, so a set's functions only ever run on a CPU that has it.

use super::Al;

/// Rows of a GRU weight column: 512 each for two gates and the new state's share.
pub const ROWS: usize = 1536;
/// 512 columns of either half of the 12-bit weights: the upper 8 bits, one signed byte a row
/// (`B` = ROWS), or the 4 below them plus 8 (`B` = ROWS / 2): 32 bytes are 64 rows, the first 32
/// in the low halves.
pub type Cols<const B: usize> = [[u8; B]; 512];
/// A column to add, and above bit 16 how many times: 1 to 255. A bigger move is several entries, up
/// to `MOST` in one list.
type Entry = u32;
pub const MOST: i16 = 4 * 255;
/// From the front the columns to add, from the back those to take away.
#[repr(C, align(64))]
pub struct List(pub [Entry; 2050]);

pub trait Simd {
    /// Floats in a vector.
    const N: usize;
    type V: Copy;
    fn splat(x: f32) -> Self::V;
    /// The first N of `x`.
    fn load(x: &[f32]) -> Self::V;
    fn store(v: Self::V, y: &mut [f32]);
    fn load_i32(x: &[i32]) -> Self::V;
    /// a * b + c
    fn fma(a: Self::V, b: Self::V, c: Self::V) -> Self::V;
    /// c - a * b
    fn fnma(a: Self::V, b: Self::V, c: Self::V) -> Self::V;
    fn add(a: Self::V, b: Self::V) -> Self::V;
    fn sub(a: Self::V, b: Self::V) -> Self::V;
    fn mul(a: Self::V, b: Self::V) -> Self::V;
    fn div(a: Self::V, b: Self::V) -> Self::V;
    fn min(a: Self::V, b: Self::V) -> Self::V;
    fn max(a: Self::V, b: Self::V) -> Self::V;
    /// Back to front.
    fn rev(a: Self::V) -> Self::V;

    /// Turns 4 rows of N into N columns: `cols[i][part]` gets what they have at i, from `r` on.
    #[inline(always)]
    fn turn(rows: [Self::V; 4], cols: &mut [[[f32; 16]; 2]], part: usize, r: usize) {
        let mut a = [[0.0; 16]; 4];
        for j in 0..4 {
            Self::store(rows[j], &mut a[j]);
        }
        for (i, col) in cols[..Self::N].iter_mut().enumerate() {
            col[part][r..][..4].copy_from_slice(&[a[0][i], a[1][i], a[2][i], a[3][i]]);
        }
    }

    /// sums = start + x * w, for weights of one byte with 128 on top, 0 to 255. Two inputs at a time,
    /// each with `R` * 32 rows of weights: 4 bytes are row k's for both inputs (the low bytes of
    /// their 16 bits) and row k + 8's (the high ones), 8 times, and then the same for rows 16 on.
    #[inline(always)]
    fn bytes<const R: usize>(w: &[[Al<[u8; 64]>; R]], x: &[[i16; 2]], start: i32, sums: &mut [[i32; 32]; R]) {
        *sums = [[start; 32]; R];
        for (w, x) in w.iter().zip(x) {
            for (w, sums) in w.iter().zip(sums.iter_mut()) {
                for (r, s) in sums.iter_mut().enumerate() {
                    let at = byte(r);
                    *s += w.0[at] as i32 * x[0] as i32 + w.0[at + 2] as i32 * x[1] as i32;
                }
            }
        }
    }

    /// sums = x * w, two inputs at a time. They must start at 0: not every set adds to them.
    #[inline(always)]
    fn pairs<const H: usize, const O: usize>(w: &[[[i16; 2]; O]; H], x: &[[i16; 2]; H], sums: &mut [i32; O]) {
        for (w, x) in w.iter().zip(x) {
            for (s, w) in sums.iter_mut().zip(w) {
                *s += w[0] as i32 * x[0] as i32 + w[1] as i32 * x[1] as i32;
            }
        }
    }

    /// Lists what isn't 0: (where the first part ends, where the last starts).
    #[inline(always)]
    fn list(by: &[i16; 512], list: &mut List) -> (usize, usize) {
        let (mut up, mut down) = (0, list.0.len());
        for (i, &by) in by.iter().enumerate() {
            let mut left = by.unsigned_abs() as u32;
            loop {
                // both ends written every time, and kept or not: nothing for the CPU to guess wrong
                let e = i as u32 | left.min(255) << 16;
                list.0[up] = e;
                list.0[down - 1] = e;
                up += (by > 0) as usize;
                down -= (by < 0) as usize;
                if left <= 255 {
                    break;
                }
                left -= 255;
            }
        }
        (up, down)
    }

    /// acc += every listed column times its number, or minus with `NEG`.
    #[inline(always)]
    fn columns<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
        let mut rest = list;
        while !rest.is_empty() {
            let (now, later) = rest.split_at(budget::<B>(rest));
            // the lower bits' 8, times everything in this round
            let eights: i32 = if B == ROWS { 0 } else { now.iter().map(|e| (e >> 16) as i32 * 8).sum() };
            for (r, acc) in acc.as_chunks_mut::<16>().0.iter_mut().enumerate() {
                let mut sum = [0i16; 16];
                for &e in now {
                    let (w, d) = (&w[e as u16 as usize], (e >> 16) as i16);
                    if B == ROWS {
                        for (s, w) in sum.iter_mut().zip(&w[r * 16..][..16]) {
                            *s += *w as i8 as i16 * d;
                        }
                    } else {
                        let half = r / 2 % 2 * 4;
                        for (s, w) in sum.iter_mut().zip(&w[r / 4 * 32 + r % 2 * 16..][..16]) {
                            *s += (*w >> half & 15) as i16 * d;
                        }
                    }
                }
                for (a, s) in acc.iter_mut().zip(sum) {
                    let s = (s as i32 - eights) << shift(B);
                    *a = if NEG { *a - s } else { *a + s };
                }
            }
            rest = later;
        }
    }
}

/// Where `Simd::bytes` has a row's weight for the first input. The second's is 2 further.
pub const fn byte(row: usize) -> usize {
    row / 16 * 32 + row % 8 * 4 + row / 8 % 2
}

/// What the upper bits count for in the sums.
const fn shift(b: usize) -> u32 {
    if b == ROWS { 4 } else { 0 }
}

/// How many entries from the front fit 16-bit sums: an i16 holds 127 * 258, and 15 * 2184.
#[inline(always)]
fn budget<const B: usize>(list: &[Entry]) -> usize {
    let (mut n, mut sum) = (0, 0);
    while n < list.len() && sum + (list[n] >> 16) <= if B == ROWS { 258 } else { 2184 } {
        sum += list[n] >> 16;
        n += 1;
    }
    n
}

/// Any CPU: arrays the compiler turns into whatever the target has.
pub struct Plain;

#[inline(always)]
fn each(f: impl Fn(usize) -> f32) -> [f32; 4] {
    [f(0), f(1), f(2), f(3)]
}

impl Simd for Plain {
    const N: usize = 4;
    type V = [f32; 4];
    #[inline(always)]
    fn splat(x: f32) -> [f32; 4] {
        [x; 4]
    }
    #[inline(always)]
    fn load(x: &[f32]) -> [f32; 4] {
        x[..4].try_into().unwrap()
    }
    #[inline(always)]
    fn store(v: [f32; 4], y: &mut [f32]) {
        y[..4].copy_from_slice(&v)
    }
    #[inline(always)]
    fn load_i32(x: &[i32]) -> [f32; 4] {
        each(|i| x[i] as f32)
    }
    #[inline(always)]
    fn fma(a: [f32; 4], b: [f32; 4], c: [f32; 4]) -> [f32; 4] {
        each(|i| a[i] * b[i] + c[i])
    }
    #[inline(always)]
    fn fnma(a: [f32; 4], b: [f32; 4], c: [f32; 4]) -> [f32; 4] {
        each(|i| c[i] - a[i] * b[i])
    }
    #[inline(always)]
    fn add(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        each(|i| a[i] + b[i])
    }
    #[inline(always)]
    fn sub(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        each(|i| a[i] - b[i])
    }
    #[inline(always)]
    fn mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        each(|i| a[i] * b[i])
    }
    #[inline(always)]
    fn div(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        each(|i| a[i] / b[i])
    }
    #[inline(always)]
    fn min(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        each(|i| if a[i] < b[i] { a[i] } else { b[i] })
    }
    #[inline(always)]
    fn max(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        each(|i| if a[i] > b[i] { a[i] } else { b[i] })
    }
    #[inline(always)]
    fn rev(a: [f32; 4]) -> [f32; 4] {
        [a[3], a[2], a[1], a[0]]
    }
    // the compiler finds no good way itself, and SSE2 is there on every 64-bit one
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn bytes<const R: usize>(w: &[[Al<[u8; 64]>; R]], x: &[[i16; 2]], start: i32, sums: &mut [[i32; 32]; R]) {
        x86::bytes_sse2(w, x, start, sums)
    }
}

/// The float operations of one instruction set, from its intrinsics.
macro_rules! floats {
    ($n:literal, $v:ty, $splat:ident, $load:ident, $store:ident, |$x:ident| $cvt:expr, |$a:ident, $b:ident, $c:ident| $fma:expr, $fnma:expr, $add:ident, $sub:ident, $mul:ident, $div:ident, $min:ident, $max:ident, |$r:ident| $rev:expr) => {
        const N: usize = $n;
        type V = $v;
        // SAFETY, all of these: only called by the nets of this instruction set (see the top),
        // and the slices are cut to N first.
        #[inline(always)]
        fn splat(x: f32) -> $v {
            unsafe { $splat(x) }
        }
        #[inline(always)]
        fn load(x: &[f32]) -> $v {
            unsafe { $load(x[..$n].as_ptr()) }
        }
        #[inline(always)]
        fn store(v: $v, y: &mut [f32]) {
            unsafe { $store(y[..$n].as_mut_ptr(), v) }
        }
        #[inline(always)]
        fn load_i32(x: &[i32]) -> $v {
            let $x = x[..$n].as_ptr();
            unsafe { $cvt }
        }
        #[inline(always)]
        fn fma($a: $v, $b: $v, $c: $v) -> $v {
            unsafe { $fma }
        }
        #[inline(always)]
        fn fnma($a: $v, $b: $v, $c: $v) -> $v {
            unsafe { $fnma }
        }
        #[inline(always)]
        fn add(a: $v, b: $v) -> $v {
            unsafe { $add(a, b) }
        }
        #[inline(always)]
        fn sub(a: $v, b: $v) -> $v {
            unsafe { $sub(a, b) }
        }
        #[inline(always)]
        fn mul(a: $v, b: $v) -> $v {
            unsafe { $mul(a, b) }
        }
        #[inline(always)]
        fn div(a: $v, b: $v) -> $v {
            unsafe { $div(a, b) }
        }
        #[inline(always)]
        fn min(a: $v, b: $v) -> $v {
            unsafe { $min(a, b) }
        }
        #[inline(always)]
        fn max(a: $v, b: $v) -> $v {
            unsafe { $max(a, b) }
        }
        #[inline(always)]
        fn rev($r: $v) -> $v {
            unsafe { $rev }
        }
    };
}

/// NEON, which every 64-bit Arm CPU has. Its column sums are the plain ones: the compiler makes
/// them smlal.
#[cfg(target_arch = "aarch64")]
pub struct Neon;

#[cfg(target_arch = "aarch64")]
mod neon {
    use super::*;
    use std::arch::aarch64::*;

    impl Simd for Neon {
        floats!(4, float32x4_t, vdupq_n_f32, vld1q_f32, vst1q_f32, |x| vcvtq_f32_s32(vld1q_s32(x)), |a, b, c| vfmaq_f32(c, a, b), vfmsq_f32(c, a, b), vaddq_f32, vsubq_f32, vmulq_f32, vdivq_f32, vminq_f32, vmaxq_f32, |a| {
            let a = vrev64q_f32(a);
            vextq_f32::<2>(a, a)
        });

        /// The two inputs' sums stay apart until the end: 2 instructions for 8 weights.
        #[inline(always)]
        fn bytes<const R: usize>(w: &[[Al<[u8; 64]>; R]], x: &[[i16; 2]], start: i32, sums: &mut [[i32; 32]; R]) {
            for (r, sums) in sums.as_flattened_mut().as_chunks_mut::<16>().0.iter_mut().enumerate() {
                // SAFETY: NEON is always there; w has 32 bytes for these 16 rows, x is 4, each store 4 i32
                unsafe {
                    let mut s = [vdupq_n_s32(0); 8];
                    for (w, x) in w.iter().zip(x) {
                        let x = vreinterpretq_s16_s32(vdupq_n_s32(x.as_ptr().cast::<i32>().read_unaligned()));
                        for k in 0..2 {
                            let w = vreinterpretq_u16_u8(vld1q_u8(w[r / 2].0.as_ptr().add(r % 2 * 32 + k * 16)));
                            let low = vreinterpretq_s16_u16(vandq_u16(w, vdupq_n_u16(255)));
                            let high = vreinterpretq_s16_u16(vshrq_n_u16::<8>(w));
                            s[2 * k] = vmlal_s16(s[2 * k], vget_low_s16(low), vget_low_s16(x));
                            s[2 * k + 1] = vmlal_high_s16(s[2 * k + 1], low, x);
                            s[2 * k + 4] = vmlal_s16(s[2 * k + 4], vget_low_s16(high), vget_low_s16(x));
                            s[2 * k + 5] = vmlal_high_s16(s[2 * k + 5], high, x);
                        }
                    }
                    for (s, y) in s.as_chunks::<2>().0.iter().zip(sums.as_chunks_mut::<4>().0) {
                        vst1q_s32(y.as_mut_ptr(), vaddq_s32(vpaddq_s32(s[0], s[1]), vdupq_n_s32(start)));
                    }
                }
            }
        }
    }
}

/// AVX2 with FMA.
#[cfg(target_arch = "x86_64")]
pub struct Avx2;
/// AVX-512 F, BW, DQ, VL and VNNI.
#[cfg(target_arch = "x86_64")]
pub struct Avx512;

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::*;
    use std::arch::x86_64::*;

    impl Simd for Avx2 {
        floats!(8, __m256, _mm256_set1_ps, _mm256_loadu_ps, _mm256_storeu_ps, |x| _mm256_cvtepi32_ps(_mm256_loadu_si256(x.cast())), |a, b, c| _mm256_fmadd_ps(a, b, c), _mm256_fnmadd_ps(a, b, c), _mm256_add_ps, _mm256_sub_ps, _mm256_mul_ps, _mm256_div_ps, _mm256_min_ps, _mm256_max_ps, |a| {
            _mm256_permutevar8x32_ps(a, _mm256_setr_epi32(7, 6, 5, 4, 3, 2, 1, 0))
        });

        #[inline(always)]
        fn turn(rows: [__m256; 4], cols: &mut [[[f32; 16]; 2]], part: usize, r: usize) {
            // SAFETY: see the top
            unsafe {
                let ([a, b, c, d], cols) = (rows, &mut cols[..8]);
                let (e, f, g, h) = (_mm256_unpacklo_ps(a, c), _mm256_unpackhi_ps(a, c), _mm256_unpacklo_ps(b, d), _mm256_unpackhi_ps(b, d));
                let v = [_mm256_unpacklo_ps(e, g), _mm256_unpackhi_ps(e, g), _mm256_unpacklo_ps(f, h), _mm256_unpackhi_ps(f, h)];
                for i in 0..4 {
                    _mm_storeu_ps(cols[i][part][r..][..4].as_mut_ptr(), _mm256_castps256_ps128(v[i]));
                    _mm_storeu_ps(cols[4 + i][part][r..][..4].as_mut_ptr(), _mm256_extractf128_ps::<1>(v[i]));
                }
            }
        }

        #[inline(always)]
        fn bytes<const R: usize>(w: &[[Al<[u8; 64]>; R]], x: &[[i16; 2]], start: i32, sums: &mut [[i32; 32]; R]) {
            // SAFETY: see the top
            unsafe { bytes_avx2(w, x, start, sums) }
        }
        #[inline(always)]
        fn pairs<const H: usize, const O: usize>(w: &[[[i16; 2]; O]; H], x: &[[i16; 2]; H], sums: &mut [i32; O]) {
            // SAFETY: see the top
            unsafe { pairs_avx2(w, x, sums) }
        }
        #[inline(always)]
        fn columns<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
            // SAFETY: see the top
            unsafe { columns_avx2::<B, NEG>(w, acc, list) }
        }
    }

    impl Simd for Avx512 {
        floats!(16, __m512, _mm512_set1_ps, _mm512_loadu_ps, _mm512_storeu_ps, |x| _mm512_cvtepi32_ps(_mm512_loadu_si512(x.cast())), |a, b, c| _mm512_fmadd_ps(a, b, c), _mm512_fnmadd_ps(a, b, c), _mm512_add_ps, _mm512_sub_ps, _mm512_mul_ps, _mm512_div_ps, _mm512_min_ps, _mm512_max_ps, |a| {
            _mm512_permutexvar_ps(_mm512_setr_epi32(15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0), a)
        });

        #[inline(always)]
        fn turn(rows: [__m512; 4], cols: &mut [[[f32; 16]; 2]], part: usize, r: usize) {
            // SAFETY: see the top
            unsafe {
                let ([a, b, c, d], cols) = (rows, &mut cols[..16]);
                let (e, f, g, h) = (_mm512_unpacklo_ps(a, c), _mm512_unpackhi_ps(a, c), _mm512_unpacklo_ps(b, d), _mm512_unpackhi_ps(b, d));
                let v = [_mm512_unpacklo_ps(e, g), _mm512_unpackhi_ps(e, g), _mm512_unpacklo_ps(f, h), _mm512_unpackhi_ps(f, h)];
                for i in 0..4 {
                    _mm_storeu_ps(cols[i][part][r..][..4].as_mut_ptr(), _mm512_castps512_ps128(v[i]));
                    _mm_storeu_ps(cols[4 + i][part][r..][..4].as_mut_ptr(), _mm512_extractf32x4_ps::<1>(v[i]));
                    _mm_storeu_ps(cols[8 + i][part][r..][..4].as_mut_ptr(), _mm512_extractf32x4_ps::<2>(v[i]));
                    _mm_storeu_ps(cols[12 + i][part][r..][..4].as_mut_ptr(), _mm512_extractf32x4_ps::<3>(v[i]));
                }
            }
        }

        #[inline(always)]
        fn bytes<const R: usize>(w: &[[Al<[u8; 64]>; R]], x: &[[i16; 2]], start: i32, sums: &mut [[i32; 32]; R]) {
            // SAFETY: see the top
            unsafe { bytes_avx512(w, x, start, sums) }
        }
        #[inline(always)]
        fn pairs<const H: usize, const O: usize>(w: &[[[i16; 2]; O]; H], x: &[[i16; 2]; H], sums: &mut [i32; O]) {
            // SAFETY: see the top
            unsafe { pairs_avx512(w, x, sums) }
        }
        #[inline(always)]
        fn columns<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
            // SAFETY: see the top
            unsafe { columns_avx512::<B, NEG>(w, acc, list) }
        }
    }

    /// Masks and shifts to split the bytes: turning them into 16 bits by vpmovsxbw is one a cycle at most.
    pub(super) fn bytes_sse2<const R: usize>(w: &[[Al<[u8; 64]>; R]], x: &[[i16; 2]], start: i32, sums: &mut [[i32; 32]; R]) {
        for (r, sums) in sums.as_flattened_mut().as_chunks_mut::<16>().0.iter_mut().enumerate() {
            // SAFETY: SSE2 is always there; w has 32 bytes for these 16 rows, x is 4, each store 4 i32
            unsafe {
                let mut s = [_mm_set1_epi32(start); 4];
                for (w, x) in w.iter().zip(x) {
                    let x = _mm_set1_epi32(x.as_ptr().cast::<i32>().read_unaligned());
                    for k in 0..2 {
                        let w = _mm_loadu_si128(w[r / 2].0.as_ptr().add(r % 2 * 32 + k * 16).cast());
                        s[k] = _mm_add_epi32(s[k], _mm_madd_epi16(x, _mm_and_si128(w, _mm_set1_epi16(255))));
                        s[k + 2] = _mm_add_epi32(s[k + 2], _mm_madd_epi16(x, _mm_srli_epi16::<8>(w)));
                    }
                }
                for (s, y) in s.iter().zip(sums.as_chunks_mut::<4>().0) {
                    _mm_storeu_si128(y.as_mut_ptr().cast(), *s);
                }
            }
        }
    }
    #[target_feature(enable = "avx2")]
    fn bytes_avx2<const R: usize>(w: &[[Al<[u8; 64]>; R]], x: &[[i16; 2]], start: i32, sums: &mut [[i32; 32]; R]) {
        let mut s = [[[_mm256_set1_epi32(start); 2]; 2]; R];
        for (w, x) in w.iter().zip(x) {
            // SAFETY: x is 4 bytes
            let x = _mm256_set1_epi32(unsafe { x.as_ptr().cast::<i32>().read_unaligned() });
            for (s, w) in s.iter_mut().zip(w) {
                for (s, w) in s.iter_mut().zip(w.0.as_chunks::<32>().0) {
                    // SAFETY: w is 32 bytes
                    let w = unsafe { _mm256_loadu_si256(w.as_ptr().cast()) };
                    s[0] = _mm256_add_epi32(s[0], _mm256_madd_epi16(x, _mm256_and_si256(w, _mm256_set1_epi16(255))));
                    s[1] = _mm256_add_epi32(s[1], _mm256_madd_epi16(x, _mm256_srli_epi16::<8>(w)));
                }
            }
        }
        for (s, y) in s.as_flattened().as_flattened().iter().zip(sums.as_flattened_mut().as_chunks_mut::<8>().0) {
            // SAFETY: y is 8 i32
            unsafe { _mm256_storeu_si256(y.as_mut_ptr().cast(), *s) };
        }
    }
    /// In two sets of sums, as in `pairs_avx512`.
    #[target_feature(enable = "avx512f,avx512bw,avx512vnni")]
    fn bytes_avx512<const R: usize>(w: &[[Al<[u8; 64]>; R]], x: &[[i16; 2]], start: i32, sums: &mut [[i32; 32]; R]) {
        let mut s = [[[_mm512_set1_epi32(start); 2], [_mm512_setzero_si512(); 2]]; R];
        for (w, x) in w.chunks(2).zip(x.chunks(2)) {
            for (i, (w, x)) in w.iter().zip(x).enumerate() {
                // SAFETY: x is 4 bytes
                let x = _mm512_set1_epi32(unsafe { x.as_ptr().cast::<i32>().read_unaligned() });
                for (s, w) in s.iter_mut().zip(w) {
                    // SAFETY: w is 64 bytes
                    let w = unsafe { _mm512_loadu_si512(w.0.as_ptr().cast()) };
                    s[i][0] = _mm512_dpwssd_epi32(s[i][0], x, _mm512_and_si512(w, _mm512_set1_epi16(255)));
                    s[i][1] = _mm512_dpwssd_epi32(s[i][1], x, _mm512_srli_epi16::<8>(w));
                }
            }
        }
        for (s, y) in s.iter().zip(sums) {
            let (low, high) = (_mm512_add_epi32(s[0][0], s[1][0]), _mm512_add_epi32(s[0][1], s[1][1]));
            let parts = [_mm512_castsi512_si256(low), _mm512_castsi512_si256(high), _mm512_extracti64x4_epi64::<1>(low), _mm512_extracti64x4_epi64::<1>(high)];
            for (p, y) in parts.iter().zip(y.as_chunks_mut::<8>().0) {
                // SAFETY: y is 8 i32
                unsafe { _mm256_storeu_si256(y.as_mut_ptr().cast(), *p) };
            }
        }
    }

    #[target_feature(enable = "avx2")]
    fn pairs_avx2<const H: usize, const O: usize>(w: &[[[i16; 2]; O]; H], x: &[[i16; 2]; H], sums: &mut [i32; O]) {
        let mut s = [_mm256_setzero_si256(); 8];
        for (w, x) in w.iter().zip(x) {
            // SAFETY: x is 4 bytes, and w O times 4
            unsafe {
                let x = _mm256_set1_epi32(x.as_ptr().cast::<i32>().read_unaligned());
                for k in 0..O / 8 {
                    s[k] = _mm256_add_epi32(s[k], _mm256_madd_epi16(x, _mm256_loadu_si256(w[k * 8..].as_ptr().cast())));
                }
            }
        }
        for (s, y) in s.iter().zip(sums.as_chunks_mut::<8>().0) {
            // SAFETY: y is 8 i32
            unsafe { _mm256_storeu_si256(y.as_mut_ptr().cast(), *s) };
        }
    }

    /// Through vpdpwssd, in four sets of sums: it takes 4 cycles, and two can start in each.
    #[target_feature(enable = "avx512f,avx512bw,avx512vnni")]
    fn pairs_avx512<const H: usize, const O: usize>(w: &[[[i16; 2]; O]; H], x: &[[i16; 2]; H], sums: &mut [i32; O]) {
        let mut s = [[_mm512_setzero_si512(); 4]; 4];
        for (w, x) in w.chunks(4).zip(x.chunks(4)) {
            for ((w, x), s) in w.iter().zip(x).zip(&mut s) {
                // SAFETY: x is 4 bytes, and w O times 4
                unsafe {
                    let x = _mm512_set1_epi32(x.as_ptr().cast::<i32>().read_unaligned());
                    for k in 0..O / 16 {
                        s[k] = _mm512_dpwssd_epi32(s[k], x, _mm512_loadu_si512(w[k * 16..].as_ptr().cast()));
                    }
                }
            }
        }
        for (k, y) in sums.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            let s = _mm512_add_epi32(_mm512_add_epi32(s[0][k], s[1][k]), _mm512_add_epi32(s[2][k], s[3][k]));
            // SAFETY: y is 16 i32
            unsafe { _mm512_storeu_si512(y.as_mut_ptr().cast(), s) };
        }
    }

    /// 32 rows from `r` on: signed bytes, or the lower bits with their 8 still on. `col` must have them.
    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn rows_avx2<const B: usize>(col: *const u8, r: usize) -> __m256i {
        // SAFETY: the caller's
        unsafe {
            if B == ROWS {
                return _mm256_loadu_si256(col.add(r).cast());
            }
            let v = _mm256_loadu_si256(col.add(r / 64 * 32).cast());
            _mm256_and_si256(if r.is_multiple_of(64) { v } else { _mm256_srli_epi16::<4>(v) }, _mm256_set1_epi8(15))
        }
    }
    /// The same, 64 rows.
    #[target_feature(enable = "avx512f,avx512bw")]
    #[inline]
    unsafe fn rows_avx512<const B: usize>(col: *const u8, r: usize) -> __m512i {
        // SAFETY: the caller's
        unsafe {
            if B == ROWS {
                return _mm512_loadu_si512(col.add(r).cast());
            }
            let v = _mm512_broadcast_i64x4(_mm256_loadu_si256(col.add(r / 2).cast()));
            _mm512_and_si512(_mm512_srlv_epi64(v, _mm512_setr_epi64(0, 0, 0, 0, 4, 4, 4, 4)), _mm512_set1_epi8(15))
        }
    }
    /// What the 8 on top of the lower bits made of a list's sums.
    fn eights<const B: usize>(list: &[Entry]) -> i32 {
        if B == ROWS { 0 } else { list.iter().map(|e| (e >> 16) as i32 * 8).sum() }
    }

    /// Two columns at a time through vpmaddubsw, summed in 16 bits for as long as that's safe.
    #[target_feature(enable = "avx2")]
    fn columns_avx2<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
        let up = _mm_cvtsi32_si128(shift(B) as i32);
        let mut rest = list;
        while !rest.is_empty() {
            let (now, later) = rest.split_at(budget::<B>(rest).min(32));
            let mut cols = [(w[0].as_ptr(), w[0].as_ptr(), _mm256_setzero_si256()); 16];
            for (o, p) in cols.iter_mut().zip(now.chunks(2)) {
                let (a, b) = (p[0], p.get(1).copied().unwrap_or(p[0] & 0xFFFF)); // odd one out: beside itself, times 0
                *o = (w[a as u16 as usize].as_ptr(), w[b as u16 as usize].as_ptr(), _mm256_set1_epi16((a >> 16 | b >> 16 << 8) as i16));
            }
            let cols = &cols[..now.len().div_ceil(2)];
            let eights = _mm256_set1_epi32(eights::<B>(now));
            for (r, acc) in acc.as_chunks_mut::<32>().0.iter_mut().enumerate() {
                let (mut lo, mut hi) = (_mm256_setzero_si256(), _mm256_setzero_si256());
                for &(a, b, d) in cols {
                    // SAFETY: both point at ROWS weights, and r * 32 + 32 <= ROWS
                    let (a, b) = unsafe { (rows_avx2::<B>(a, r * 32), rows_avx2::<B>(b, r * 32)) };
                    lo = _mm256_add_epi16(lo, _mm256_maddubs_epi16(d, _mm256_unpacklo_epi8(a, b)));
                    hi = _mm256_add_epi16(hi, _mm256_maddubs_epi16(d, _mm256_unpackhi_epi8(a, b)));
                }
                // unpack works in 16-byte halves: rows 0-7 and 16-23 are in lo, the rest in hi
                let parts = [_mm256_castsi256_si128(lo), _mm256_castsi256_si128(hi), _mm256_extracti128_si256::<1>(lo), _mm256_extracti128_si256::<1>(hi)];
                for (acc, p) in acc.as_chunks_mut::<8>().0.iter_mut().zip(parts) {
                    let p = _mm256_sll_epi32(_mm256_sub_epi32(_mm256_cvtepi16_epi32(p), eights), up);
                    // SAFETY: acc is 8 i32
                    unsafe {
                        let a = _mm256_loadu_si256(acc.as_ptr().cast());
                        _mm256_storeu_si256(acc.as_mut_ptr().cast(), if NEG { _mm256_sub_epi32(a, p) } else { _mm256_add_epi32(a, p) });
                    }
                }
            }
            rest = later;
        }
    }

    /// Four columns at a time through vpdpbusd.
    #[target_feature(enable = "avx512f,avx512bw,avx512vnni")]
    fn columns_avx512<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
        let up = _mm_cvtsi32_si128(shift(B) as i32);
        for now in list.chunks(16) {
            let mut cols = [([w[0].as_ptr(); 4], _mm512_setzero_si512()); 4];
            for (o, four) in cols.iter_mut().zip(now.chunks(4)) {
                let mut d = [0u8; 4];
                for (i, e) in four.iter().enumerate() {
                    (o.0[i], d[i]) = (w[*e as u16 as usize].as_ptr(), (e >> 16) as u8);
                }
                o.1 = _mm512_set1_epi32(i32::from_le_bytes(d));
            }
            let cols = &cols[..now.len().div_ceil(4)];
            let start = _mm512_set1_epi32(-eights::<B>(now));
            for (r, acc) in acc.as_chunks_mut::<64>().0.iter_mut().enumerate() {
                let mut s = [start; 4];
                for (p, d) in cols {
                    // SAFETY: each points at ROWS weights, and r * 64 + 64 <= ROWS
                    let [a, b, c, e] = unsafe { [rows_avx512::<B>(p[0], r * 64), rows_avx512::<B>(p[1], r * 64), rows_avx512::<B>(p[2], r * 64), rows_avx512::<B>(p[3], r * 64)] };
                    let (ab, cd) = (_mm512_unpacklo_epi8(a, b), _mm512_unpacklo_epi8(c, e));
                    s[0] = _mm512_dpbusd_epi32(s[0], *d, _mm512_unpacklo_epi16(ab, cd));
                    s[1] = _mm512_dpbusd_epi32(s[1], *d, _mm512_unpackhi_epi16(ab, cd));
                    let (ab, cd) = (_mm512_unpackhi_epi8(a, b), _mm512_unpackhi_epi8(c, e));
                    s[2] = _mm512_dpbusd_epi32(s[2], *d, _mm512_unpacklo_epi16(ab, cd));
                    s[3] = _mm512_dpbusd_epi32(s[3], *d, _mm512_unpackhi_epi16(ab, cd));
                }
                // s[k]'s quarter q is rows 16q + 4k on: turn that 4 by 4 around
                let (a, b) = (_mm512_shuffle_i32x4::<0x88>(s[0], s[1]), _mm512_shuffle_i32x4::<0x88>(s[2], s[3]));
                let (c, e) = (_mm512_shuffle_i32x4::<0xdd>(s[0], s[1]), _mm512_shuffle_i32x4::<0xdd>(s[2], s[3]));
                let parts = [_mm512_shuffle_i32x4::<0x88>(a, b), _mm512_shuffle_i32x4::<0x88>(c, e), _mm512_shuffle_i32x4::<0xdd>(a, b), _mm512_shuffle_i32x4::<0xdd>(c, e)];
                for (acc, p) in acc.as_chunks_mut::<16>().0.iter_mut().zip(parts) {
                    let p = _mm512_sll_epi32(p, up);
                    // SAFETY: acc is 16 i32
                    unsafe {
                        let a = _mm512_loadu_si512(acc.as_ptr().cast());
                        _mm512_storeu_si512(acc.as_mut_ptr().cast(), if NEG { _mm512_sub_epi32(a, p) } else { _mm512_add_epi32(a, p) });
                    }
                }
            }
        }
    }
}
