//! Auto level, and the clip guard at the end of the chain.

use super::FRAME;
use super::math::{coef, db2lin};
use super::params::{Limiter, Params};

/// Auto level: own leveler rather than sonora's AGC2, because that one sits before the
/// denoiser and would pump the noise up.
#[derive(Default)]
pub struct Leveler {
    pub gain_db: f32,
}

impl Leveler {
    /// Where the last chain was (audio restarted), so it picks up there.
    pub fn set(&mut self, db: f32) {
        self.gain_db = if db.is_finite() { db.clamp(-12.0, 30.0) } else { 0.0 };
    }

    /// Adapts only on frames that are your voice (`voice`), `level_db` loud before this.
    pub fn run(&mut self, p: &Params, voice: bool, level_db: f32, x: &mut [f32]) {
        let before = self.gain_db;
        if voice {
            let err = p.agc_target_db - (level_db + self.gain_db);
            self.gain_db = (self.gain_db + (err * 0.01).clamp(-0.05, 0.05)).clamp(-12.0, p.agc_max_gain_db);
        }
        for (i, s) in x.iter_mut().enumerate() {
            *s *= db2lin(before + (self.gain_db - before) * i as f32 / FRAME as f32);
        }
    }
}

/// The clip guard's running state.
#[derive(Default)]
pub struct LimitState {
    env: f32,
}

impl LimitState {
    /// Output gain, then the limiter: instant attack, so output never exceeds the ceiling.
    /// Returns the most it took off, dB.
    pub fn run(&mut self, l: &Limiter, gain_db: f32, x: &mut [f32]) -> f32 {
        let (out_g, ceil) = (db2lin(gain_db), db2lin(l.ceiling_db));
        let rel = coef(l.release_ms);
        let mut worst = 1.0f32;
        for s in x.iter_mut() {
            *s *= out_g;
            self.env = s.abs().max(self.env * rel);
            if self.env > ceil {
                worst = worst.max(self.env / ceil);
                *s *= ceil / self.env;
            }
        }
        20.0 * worst.log10()
    }
}
