//! The few vector operations dfn.rs is written in, once per instruction set. `Dfn::new` picks one
//! with runtime detection, so a set's functions only ever run on a CPU that has it.

/// Rows of a GRU weight column: 512 each for two gates and the new state's share.
pub const ROWS: usize = 1536;
/// 512 columns of either half of the 12-bit weights: the upper 8 bits, one signed byte a row
/// (`B` = ROWS), or the 4 below them plus 8, two rows a byte (`B` = ROWS / 2).
pub type Cols<const B: usize> = [[u8; B]; 512];
/// A column to add, times this.
pub type Entry = (u16, i16);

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
    fn add(a: Self::V, b: Self::V) -> Self::V;
    fn mul(a: Self::V, b: Self::V) -> Self::V;
    fn div(a: Self::V, b: Self::V) -> Self::V;
    fn min(a: Self::V, b: Self::V) -> Self::V;
    fn max(a: Self::V, b: Self::V) -> Self::V;

    /// acc += every listed column times its number, or minus with `NEG`. Numbers are 1..=255.
    #[inline(always)]
    fn columns<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
        let mut rest = list;
        while !rest.is_empty() {
            let (now, later) = rest.split_at(budget(rest, usize::MAX));
            for r in (0..ROWS).step_by(16) {
                let mut sum = [0i16; 16];
                for &(c, d) in now {
                    let w = &w[c as usize];
                    let w: [i8; 16] = std::array::from_fn(|i| if B == ROWS { w[r + i] as i8 } else { (w[(r + i) / 2] >> (i % 2 * 4) & 15) as i8 - 8 });
                    for i in 0..16 {
                        sum[i] += w[i] as i16 * d;
                    }
                }
                for (a, s) in acc[r..r + 16].iter_mut().zip(sum) {
                    let s = (s as i32) << shift(B);
                    *a = a.wrapping_add(if NEG { -s } else { s });
                }
            }
            rest = later;
        }
    }
}

/// What the upper bits count for in the sums.
const fn shift(b: usize) -> u32 {
    if b == ROWS { 4 } else { 0 }
}

/// How many entries from the front fit 16-bit sums: 127 * 258 is the most an i16 holds.
#[inline(always)]
fn budget(list: &[Entry], most: usize) -> usize {
    let (mut n, mut sum) = (0, 0);
    while n < list.len().min(most) && sum + list[n].1 <= 258 {
        sum += list[n].1;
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
    fn add(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        each(|i| a[i] + b[i])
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
}

/// The float operations of one instruction set, from its intrinsics.
macro_rules! floats {
    ($n:literal, $v:ty, $splat:ident, $load:ident, $store:ident, |$x:ident| $cvt:expr, |$a:ident, $b:ident, $c:ident| $fma:expr, $add:ident, $mul:ident, $div:ident, $min:ident, $max:ident) => {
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
        fn add(a: $v, b: $v) -> $v {
            unsafe { $add(a, b) }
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
        floats!(4, float32x4_t, vdupq_n_f32, vld1q_f32, vst1q_f32, |x| vcvtq_f32_s32(vld1q_s32(x)), |a, b, c| vfmaq_f32(c, a, b), vaddq_f32, vmulq_f32, vdivq_f32, vminq_f32, vmaxq_f32);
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
        floats!(8, __m256, _mm256_set1_ps, _mm256_loadu_ps, _mm256_storeu_ps, |x| _mm256_cvtepi32_ps(_mm256_loadu_si256(x.cast())), |a, b, c| _mm256_fmadd_ps(a, b, c), _mm256_add_ps, _mm256_mul_ps, _mm256_div_ps, _mm256_min_ps, _mm256_max_ps);

        #[inline(always)]
        fn columns<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
            // SAFETY: see the top
            unsafe { columns_avx2::<B, NEG>(w, acc, list) }
        }
    }

    impl Simd for Avx512 {
        floats!(16, __m512, _mm512_set1_ps, _mm512_loadu_ps, _mm512_storeu_ps, |x| _mm512_cvtepi32_ps(_mm512_loadu_si512(x.cast())), |a, b, c| _mm512_fmadd_ps(a, b, c), _mm512_add_ps, _mm512_mul_ps, _mm512_div_ps, _mm512_min_ps, _mm512_max_ps);

        #[inline(always)]
        fn columns<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
            // SAFETY: see the top
            unsafe { columns_avx512::<B, NEG>(w, acc, list) }
        }
    }

    /// 32 rows from `r` on, as signed bytes. `col` must have them.
    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn rows_avx2<const B: usize>(col: *const u8, r: usize) -> __m256i {
        // SAFETY: the caller's
        unsafe {
            if B == ROWS {
                return _mm256_loadu_si256(col.add(r).cast());
            }
            let v = _mm256_cvtepu8_epi16(_mm_loadu_si128(col.add(r / 2).cast()));
            _mm256_sub_epi8(_mm256_and_si256(_mm256_or_si256(v, _mm256_slli_epi16::<4>(v)), _mm256_set1_epi8(15)), _mm256_set1_epi8(8))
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
            let v = _mm512_cvtepu8_epi16(_mm256_loadu_si256(col.add(r / 2).cast()));
            _mm512_sub_epi8(_mm512_and_si512(_mm512_or_si512(v, _mm512_slli_epi16::<4>(v)), _mm512_set1_epi8(15)), _mm512_set1_epi8(8))
        }
    }

    /// Two columns at a time through vpmaddubsw, summed in 16 bits for as long as that's safe.
    #[target_feature(enable = "avx2")]
    fn columns_avx2<const B: usize, const NEG: bool>(w: &Cols<B>, acc: &mut [i32; ROWS], list: &[Entry]) {
        const MOST: usize = 32;
        let up = _mm_cvtsi32_si128(shift(B) as i32);
        let mut rest = list;
        while !rest.is_empty() {
            let (now, later) = rest.split_at(budget(rest, MOST));
            let mut cols = [(w[0].as_ptr(), w[0].as_ptr(), _mm256_setzero_si256()); MOST / 2];
            for (o, p) in cols.iter_mut().zip(now.chunks(2)) {
                let b = p.get(1).copied().unwrap_or((p[0].0, 0)); // odd one out: beside itself, times 0
                *o = (w[p[0].0 as usize].as_ptr(), w[b.0 as usize].as_ptr(), _mm256_set1_epi16(p[0].1 | b.1 << 8));
            }
            let cols = &cols[..now.len().div_ceil(2)];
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
                    let p = _mm256_sll_epi32(_mm256_cvtepi16_epi32(p), up);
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
                    (o.0[i], d[i]) = (w[e.0 as usize].as_ptr(), e.1 as u8);
                }
                o.1 = _mm512_set1_epi32(i32::from_le_bytes(d));
            }
            let cols = &cols[..now.len().div_ceil(4)];
            for (r, acc) in acc.as_chunks_mut::<64>().0.iter_mut().enumerate() {
                let mut s = [_mm512_setzero_si512(); 4];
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
