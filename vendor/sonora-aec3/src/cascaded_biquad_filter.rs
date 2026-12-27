//! Cascaded biquad (IIR) filter, direct form 1.
//!
//! MicClean patch: was a re-export of sonora-common-audio's filter. This is the same arithmetic
//! (same bits out) but built with FMA where the CPU has it, as every mul_add is a call into the C
//! library otherwise, and with each sample going through all the sections before the next one:
//! the sections then overlap in the CPU instead of waiting for each other.

pub use sonora_common_audio::cascaded_biquad_filter::BiQuadCoefficients;

#[derive(Debug)]
struct BiQuad {
    c: BiQuadCoefficients,
    x: [f32; 2],
    y: [f32; 2],
}

/// Cascaded biquad filter applying multiple second-order sections in series.
#[derive(Debug)]
pub struct CascadedBiQuadFilter {
    biquads: Vec<BiQuad>,
}

impl CascadedBiQuadFilter {
    pub fn new(coefficients: &[&[BiQuadCoefficients]]) -> Self {
        Self {
            biquads: coefficients
                .iter()
                .flat_map(|c| c.iter())
                .map(|c| BiQuad { c: *c, x: [0.0; 2], y: [0.0; 2] })
                .collect(),
        }
    }

    /// Filters `x` into `y`.
    pub(crate) fn process(&mut self, x: &[f32], y: &mut [f32]) {
        y.copy_from_slice(x);
        self.process_in_place(y);
    }

    /// Filters `y` in place.
    pub fn process_in_place(&mut self, y: &mut [f32]) {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("fma") {
            #[target_feature(enable = "fma")]
            fn fma(biquads: &mut [BiQuad], y: &mut [f32]) {
                run(biquads, y);
            }
            // SAFETY: the feature was just checked.
            return unsafe { fma(&mut self.biquads, y) };
        }
        run(&mut self.biquads, y);
    }
}

#[inline(always)]
fn run(biquads: &mut [BiQuad], y: &mut [f32]) {
    for y in y {
        let mut v = *y;
        for s in biquads.iter_mut() {
            let ([b0, b1, b2], [a0, a1]) = (s.c.b, s.c.a);
            let out = b0.mul_add(
                v,
                b1.mul_add(
                    s.x[0],
                    b2.mul_add(s.x[1], (-a0).mul_add(s.y[0], -a1 * s.y[1])),
                ),
            );
            s.x = [v, s.x[0]];
            s.y = [out, s.y[0]];
            v = out;
        }
        *y = v;
    }
}
