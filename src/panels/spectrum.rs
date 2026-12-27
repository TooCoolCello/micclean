//! The live spectrum behind an effect's curve: what goes in and what comes out.

use crate::dsp::{Analyzer, Scope, Side};

/// Points across the picture, log-spaced from LO to HI Hz.
pub const POINTS: usize = 400;
pub const LO: f32 = 20.0;
pub const HI: f32 = 20_000.0;
/// Voices and music fall off towards the top; tilting the picture around 1 kHz evens that out.
const TILT_DB_PER_OCT: f32 = 4.5;
/// How fast it falls back, in dB per second.
const FALL: f32 = 40.0;

pub fn freq(i: usize) -> f32 {
    LO * (HI / LO).powf(i as f32 / (POINTS - 1) as f32)
}

pub struct Spectrum {
    an: Analyzer,
    /// The effect it was last drawn for, so another one's sound doesn't fade out of its picture.
    id: u32,
    /// dB at `freq(i)`, before and after the effect.
    pub before: Vec<f32>,
    pub after: Vec<f32>,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self { an: Analyzer::sized(8192), id: 0, before: vec![-120.0; POINTS], after: vec![-120.0; POINTS] }
    }
}

impl Spectrum {
    /// Once per painted frame; `dt` is how long ago the last one was.
    pub fn update(&mut self, scope: &Scope, id: u32, dt: f32) {
        if self.id != id {
            self.id = id;
            self.before.fill(-120.0);
            self.after.fill(-120.0);
        }
        let half = (HI / LO).powf(0.5 / (POINTS - 1) as f32);
        for (side, out) in [(Side::In, &mut self.before), (Side::Out, &mut self.after)] {
            self.an.load(scope, side);
            self.an.run();
            for (i, v) in out.iter_mut().enumerate() {
                let f = freq(i);
                *v = (self.an.level(f / half, f * half) + TILT_DB_PER_OCT * (f / 1000.0).log2()).max(*v - FALL * dt);
            }
        }
    }
}
