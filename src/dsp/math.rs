//! Small maths the whole chain shares.

use super::{FRAME, SR};

/// One-pole smoothing coefficient for a time constant in ms.
pub fn coef(ms: f32) -> f32 {
    (-1.0 / (ms.max(0.1) * 0.001 * SR)).exp()
}

pub fn db2lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn peak_db(x: &[f32]) -> f32 {
    20.0 * x.iter().fold(1e-6f32, |m, s| m.max(s.abs())).log10()
}

#[cfg(test)]
pub fn rms_db(x: &[f32]) -> f32 {
    let ms = x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32;
    10.0 * (ms + 1e-12).log10()
}

/// log2 to within 3e-6, for normal numbers over 0. Branch-free, so a loop of them runs four or
/// more at a time (SSE2, NEON), where `f32::log2` is a library call per sample.
#[inline(always)]
pub fn log2(x: f32) -> f32 {
    // Split at sqrt(0.5), so the mantissa runs 0.707..1.414 and the series stays short.
    let i = x.to_bits().wrapping_sub(0x3f35_04f3);
    let e = (i as i32 >> 23) as f32;
    let m = f32::from_bits((i & 0x007f_ffff).wrapping_add(0x3f35_04f3));
    // log2(m) = 2/ln2 * atanh((m-1)/(m+1)), |t| < 0.172.
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    e + t * (2.885_390_1 + t2 * (0.961_796_7 + t2 * (0.577_078 + t2 * 0.412_198_6)))
}

/// 2^x to within 3e-7 of its value, for -126..127 (clamped there). Branch-free like `log2`.
#[inline(always)]
pub fn exp2(x: f32) -> f32 {
    let x = x.clamp(-126.0, 126.99);
    // Adding 1.5 * 2^23 rounds to the nearest whole number, which lands in the low bits.
    let r = x + 12_582_912.0;
    let n = (r.to_bits() as i32).wrapping_sub(0x4b40_0000);
    let f = (x - (r - 12_582_912.0)) * std::f32::consts::LN_2;
    let p = 1.0 + f * (1.0 + f * (0.5 + f * (1.666_666_7e-1 + f * (4.166_666_8e-2 + f * (8.333_334e-3 + f * 1.388_889e-3)))));
    f32::from_bits((p.to_bits() as i32).wrapping_add(n << 23) as u32)
}

/// A level in dB, floored at -120. Fast: for per-sample use.
#[inline(always)]
pub fn lin2db(x: f32) -> f32 {
    6.020_6 * log2(x.max(1e-6))
}

/// `db2lin`, fast: for per-sample use.
#[inline(always)]
pub fn db2lin_fast(db: f32) -> f32 {
    exp2(db * 0.166_096_4)
}

/// A level follower: nears each sample's size, quickly when it's louder, slowly when it's quieter.
pub struct Follower {
    up: f32,
    down: f32,
    /// What eight falling steps in a row leave of the level, and add of each sample.
    left: f32,
    adds: [f32; 8],
}

impl Follower {
    pub fn new(up_ms: f32, down_ms: f32) -> Self {
        let (up, down) = (coef(up_ms), coef(down_ms));
        let mut adds = [1.0 - down; 8];
        for i in (0..7).rev() {
            adds[i] = adds[i + 1] * down;
        }
        Self { up, down, left: adds[0] / (1.0 - down) * down, adds }
    }

    #[inline(always)]
    fn step(&self, env: f32, v: f32) -> f32 {
        // Both are worked out and one kept: the same as asking which side `v` is on, without a
        // branch to mispredict.
        let (a, b) = (self.up * env + (1.0 - self.up) * v, self.down * env + (1.0 - self.down) * v);
        if (a > b) == (self.up <= self.down) { a } else { b }
    }

    /// From `env`, over the samples of `x`.
    #[inline(always)]
    pub fn run(&self, mut env: f32, x: &[f32]) -> f32 {
        let (blocks, rest) = x.as_chunks::<8>();
        for c in blocks {
            let v = c.map(f32::abs);
            // All eight under where it falls to: it only falls, which is one sum. Most are.
            let low = env * self.left;
            if v.iter().map(|v| (*v > low) as u32).sum::<u32>() == 0 {
                let p: [f32; 4] = std::array::from_fn(|i| v[i] * self.adds[i] + v[i + 4] * self.adds[i + 4]);
                env = low + ((p[0] + p[1]) + (p[2] + p[3]));
            } else {
                env = v.iter().fold(env, |e, v| self.step(e, *v));
            }
        }
        rest.iter().fold(env, |e, v| self.step(e, v.abs()))
    }
}

/// A filter's or follower's memory between frames: nothing left of it once it has faded to
/// where the CPU gets slow (denormals), and a fresh start after a NaN or infinity got in.
#[inline(always)]
pub fn settle(v: f32) -> f32 {
    if (1e-20..1e10).contains(&v.abs()) { v } else { 0.0 }
}

/// NaN, infinity and what can't be sound (60 dB over full scale) out of a frame, on its way into
/// an effect and out of it.
pub fn scrub(x: &mut [f32]) {
    // Counting needs no branch per sample, so it's done eight at a time.
    let bad = |s: &f32| s.is_nan() | (s.abs() >= 1e3);
    if x.iter().map(|s| bad(s) as u32).sum::<u32>() > 0 {
        x.iter_mut().filter(|s| bad(s)).for_each(|s| *s = 0.0);
    }
}

/// The frame turned round its first sample: stands in for the one before it, to run a filter over
/// that just got a new shape.
pub fn turned(x: &[f32]) -> [f32; FRAME] {
    std::array::from_fn(|i| 2.0 * x[0] - x[FRAME - 1 - i])
}

/// For the frame after a change of settings: the effect as it was and as it is now both run over
/// it, and the sound fades from one to the other, so no knob or switch clicks. The fade starts
/// flat: filters that just got a new shape swing for a moment, and that has to stay unheard.
pub fn fade_over(x: &mut [f32], old: impl FnOnce(&mut [f32]), new: impl FnOnce(&mut [f32])) {
    let mut was = [0.0; FRAME];
    let was = &mut was[..x.len()];
    was.copy_from_slice(x);
    old(was);
    new(x);
    let step = 1.0 / x.len() as f32;
    for (i, (s, o)) in x.iter_mut().zip(was).enumerate() {
        let t = (i + 1) as f32 * step;
        *s = *o + (*s - *o) * t * t * (3.0 - 2.0 * t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_maths_is_close() {
        for i in 0..200_000 {
            let db = -119.0 + i as f32 * 0.0008; // -119..41 dB
            let x = db2lin(db);
            assert!((lin2db(x) - 20.0 * x.log10()).abs() < 1e-4, "log at {db}: {} vs {}", lin2db(x), 20.0 * x.log10());
            assert!((db2lin_fast(db) / x - 1.0).abs() < 3e-6, "exp at {db}: {} vs {x}", db2lin_fast(db));
        }
        assert_eq!(lin2db(0.0), lin2db(1e-6));
        assert_eq!((exp2(0.0), exp2(3.0), exp2(-2.0)), (1.0, 8.0, 0.25));
    }
}
