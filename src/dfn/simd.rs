//! The few vector operations dfn.rs is written in, once per instruction set. `Dfn::new` picks one
//! with runtime detection, so a set's functions only ever run on a CPU that has it.

/// Rows of a GRU weight column: 512 each for two gates and the new state's share.
pub const ROWS: usize = 1536;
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
    fn add_i8<const NEG: bool>(w: &[[i8; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
        let mut rest = list;
        while !rest.is_empty() {
            let (now, later) = rest.split_at(budget(rest, usize::MAX));
            for r in (0..ROWS).step_by(16) {
                let mut sum = [0i16; 16];
                for &(c, d) in now {
                    let w: &[i8; 16] = w[c as usize][r..r + 16].try_into().unwrap();
                    for i in 0..16 {
                        sum[i] += w[i] as i16 * d;
                    }
                }
                for (a, s) in acc[r..r + 16].iter_mut().zip(sum) {
                    *a += if NEG { -(s as i32) } else { s as i32 };
                }
            }
            rest = later;
        }
    }

    /// The same with 16-bit weights and numbers up to i16::MAX.
    #[inline(always)]
    fn add_i16<const NEG: bool>(w: &[[i16; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
        for now in list.chunks(8) {
            for r in (0..ROWS).step_by(16) {
                let a: &mut [i32; 16] = (&mut acc[r..r + 16]).try_into().unwrap();
                for &(c, d) in now {
                    let w: &[i16; 16] = w[c as usize][r..r + 16].try_into().unwrap();
                    for i in 0..16 {
                        a[i] = a[i].wrapping_add(w[i] as i32 * if NEG { -(d as i32) } else { d as i32 });
                    }
                }
            }
        }
    }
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
        fn add_i8<const NEG: bool>(w: &[[i8; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
            // SAFETY: see the top
            unsafe { add_i8_avx2::<NEG>(w, acc, list) }
        }
        #[inline(always)]
        fn add_i16<const NEG: bool>(w: &[[i16; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
            // SAFETY: see the top
            unsafe { add_i16_avx2::<NEG>(w, acc, list) }
        }
    }

    impl Simd for Avx512 {
        floats!(16, __m512, _mm512_set1_ps, _mm512_loadu_ps, _mm512_storeu_ps, |x| _mm512_cvtepi32_ps(_mm512_loadu_si512(x.cast())), |a, b, c| _mm512_fmadd_ps(a, b, c), _mm512_add_ps, _mm512_mul_ps, _mm512_div_ps, _mm512_min_ps, _mm512_max_ps);

        #[inline(always)]
        fn add_i8<const NEG: bool>(w: &[[i8; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
            // SAFETY: see the top
            unsafe { add_i8_avx512::<NEG>(w, acc, list) }
        }
        #[inline(always)]
        fn add_i16<const NEG: bool>(w: &[[i16; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
            // SAFETY: see the top
            unsafe { add_i16_avx512::<NEG>(w, acc, list) }
        }
    }

    /// a + b, or a - b with `NEG`.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn plus<const NEG: bool>(a: __m256i, b: __m256i) -> __m256i {
        if NEG { _mm256_sub_epi32(a, b) } else { _mm256_add_epi32(a, b) }
    }
    #[target_feature(enable = "avx512f")]
    #[inline]
    fn plus_512<const NEG: bool>(a: __m512i, b: __m512i) -> __m512i {
        if NEG { _mm512_sub_epi32(a, b) } else { _mm512_add_epi32(a, b) }
    }

    /// Two columns at a time through vpmaddubsw, summed in 16 bits for as long as that's safe.
    #[target_feature(enable = "avx2")]
    fn add_i8_avx2<const NEG: bool>(w: &[[i8; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
        const MOST: usize = 32;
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
                    let (a, b) = unsafe { (_mm256_loadu_si256(a.add(r * 32).cast()), _mm256_loadu_si256(b.add(r * 32).cast())) };
                    lo = _mm256_add_epi16(lo, _mm256_maddubs_epi16(d, _mm256_unpacklo_epi8(a, b)));
                    hi = _mm256_add_epi16(hi, _mm256_maddubs_epi16(d, _mm256_unpackhi_epi8(a, b)));
                }
                // unpack works in 16-byte halves: rows 0-7 and 16-23 are in lo, the rest in hi
                let parts = [_mm256_castsi256_si128(lo), _mm256_castsi256_si128(hi), _mm256_extracti128_si256::<1>(lo), _mm256_extracti128_si256::<1>(hi)];
                for (acc, p) in acc.as_chunks_mut::<8>().0.iter_mut().zip(parts) {
                    let p = _mm256_cvtepi16_epi32(p);
                    // SAFETY: acc is 8 i32
                    unsafe { _mm256_storeu_si256(acc.as_mut_ptr().cast(), plus::<NEG>(_mm256_loadu_si256(acc.as_ptr().cast()), p)) };
                }
            }
            rest = later;
        }
    }

    /// Two columns at a time through vpmaddwd.
    #[target_feature(enable = "avx2")]
    fn add_i16_avx2<const NEG: bool>(w: &[[i16; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
        for now in list.chunks(8) {
            let mut cols = [(w[0].as_ptr(), w[0].as_ptr(), _mm256_setzero_si256()); 4];
            for (o, p) in cols.iter_mut().zip(now.chunks(2)) {
                let b = p.get(1).copied().unwrap_or((0, 0));
                *o = (w[p[0].0 as usize].as_ptr(), w[b.0 as usize].as_ptr(), _mm256_set1_epi32(p[0].1 as u16 as i32 | (b.1 as i32) << 16));
            }
            for (r, acc) in acc.as_chunks_mut::<16>().0.iter_mut().enumerate() {
                let (mut lo, mut hi) = (_mm256_setzero_si256(), _mm256_setzero_si256());
                for (a, b, d) in cols {
                    // SAFETY: both point at ROWS weights, and r * 16 + 16 <= ROWS
                    let (a, b) = unsafe { (_mm256_loadu_si256(a.add(r * 16).cast()), _mm256_loadu_si256(b.add(r * 16).cast())) };
                    lo = _mm256_add_epi32(lo, _mm256_madd_epi16(d, _mm256_unpacklo_epi16(a, b)));
                    hi = _mm256_add_epi32(hi, _mm256_madd_epi16(d, _mm256_unpackhi_epi16(a, b)));
                }
                let parts = [_mm256_permute2x128_si256::<0x20>(lo, hi), _mm256_permute2x128_si256::<0x31>(lo, hi)];
                for (acc, p) in acc.as_chunks_mut::<8>().0.iter_mut().zip(parts) {
                    // SAFETY: acc is 8 i32
                    unsafe { _mm256_storeu_si256(acc.as_mut_ptr().cast(), plus::<NEG>(_mm256_loadu_si256(acc.as_ptr().cast()), p)) };
                }
            }
        }
    }

    /// Four columns at a time through vpdpbusd.
    #[target_feature(enable = "avx512f,avx512bw,avx512vnni")]
    fn add_i8_avx512<const NEG: bool>(w: &[[i8; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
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
                    let [a, b, c, e] = unsafe { [_mm512_loadu_si512(p[0].add(r * 64).cast()), _mm512_loadu_si512(p[1].add(r * 64).cast()), _mm512_loadu_si512(p[2].add(r * 64).cast()), _mm512_loadu_si512(p[3].add(r * 64).cast())] };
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
                    // SAFETY: acc is 16 i32
                    unsafe { _mm512_storeu_si512(acc.as_mut_ptr().cast(), plus_512::<NEG>(_mm512_loadu_si512(acc.as_ptr().cast()), p)) };
                }
            }
        }
    }

    /// Two columns at a time through vpdpwssd.
    #[target_feature(enable = "avx512f,avx512bw,avx512vnni")]
    fn add_i16_avx512<const NEG: bool>(w: &[[i16; ROWS]; 512], acc: &mut [i32; ROWS], list: &[Entry]) {
        for now in list.chunks(8) {
            let mut cols = [(w[0].as_ptr(), w[0].as_ptr(), _mm512_setzero_si512()); 4];
            for (o, p) in cols.iter_mut().zip(now.chunks(2)) {
                let b = p.get(1).copied().unwrap_or((0, 0));
                *o = (w[p[0].0 as usize].as_ptr(), w[b.0 as usize].as_ptr(), _mm512_set1_epi32(p[0].1 as u16 as i32 | (b.1 as i32) << 16));
            }
            for (r, acc) in acc.as_chunks_mut::<32>().0.iter_mut().enumerate() {
                let (mut lo, mut hi) = (_mm512_setzero_si512(), _mm512_setzero_si512());
                for (a, b, d) in cols {
                    // SAFETY: both point at ROWS weights, and r * 32 + 32 <= ROWS
                    let (a, b) = unsafe { (_mm512_loadu_si512(a.add(r * 32).cast()), _mm512_loadu_si512(b.add(r * 32).cast())) };
                    lo = _mm512_dpwssd_epi32(lo, d, _mm512_unpacklo_epi16(a, b));
                    hi = _mm512_dpwssd_epi32(hi, d, _mm512_unpackhi_epi16(a, b));
                }
                // quarters of lo are rows 0, 8, 16, 24 on, hi's 4, 12, 20, 28
                let parts = [_mm512_permutex2var_epi64(lo, _mm512_setr_epi64(0, 1, 8, 9, 2, 3, 10, 11), hi), _mm512_permutex2var_epi64(lo, _mm512_setr_epi64(4, 5, 12, 13, 6, 7, 14, 15), hi)];
                for (acc, p) in acc.as_chunks_mut::<16>().0.iter_mut().zip(parts) {
                    // SAFETY: acc is 16 i32
                    unsafe { _mm512_storeu_si512(acc.as_mut_ptr().cast(), plus_512::<NEG>(_mm512_loadu_si512(acc.as_ptr().cast()), p)) };
                }
            }
        }
    }
}
