//! Tame loud parts: the compressor.

use super::math::{coef, db2lin};
use super::params::Comp;
use super::{FxMeter, Part};

/// Tame loud parts' running state.
#[derive(Default)]
pub struct CompState {
    pub gr_db: f32,
}

impl CompState {
    pub fn run(&mut self, c: &Comp, _listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        let (att, rel) = (coef(c.attack_ms), coef(c.release_ms));
        let slope = comp_slope(c);
        let mut peak = 1e-6f32;
        for s in x.iter_mut() {
            peak = peak.max(s.abs());
            let target = comp_gr(20.0 * s.abs().max(1e-6).log10() - c.threshold_db, slope, c.knee_db);
            let k = if target > self.gr_db { att } else { rel };
            self.gr_db = target + k * (self.gr_db - target);
            *s *= db2lin(c.makeup_db - self.gr_db);
        }
        (m.change_db, m.level_db) = (-self.gr_db, 20.0 * peak.log10());
    }
}

/// Compressor output level for a steady input level, both dBFS, makeup included.
pub fn comp_curve_db(c: &Comp, in_db: f32) -> f32 {
    in_db - comp_gr(in_db - c.threshold_db, comp_slope(c), c.knee_db) + c.makeup_db
}

fn comp_slope(c: &Comp) -> f32 {
    1.0 - 1.0 / c.ratio.max(1.0)
}

/// Gain reduction in dB for a level `over` dB above the threshold, rounded over `knee` dB.
fn comp_gr(over: f32, slope: f32, knee: f32) -> f32 {
    if over <= -knee / 2.0 {
        0.0
    } else if over >= knee / 2.0 {
        over * slope
    } else {
        slope * (over + knee / 2.0).powi(2) / (2.0 * knee)
    }
}
