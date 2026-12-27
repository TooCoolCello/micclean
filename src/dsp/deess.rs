//! Soften S sounds: the de-esser.

use super::eq::BandKind;
use super::filter::Biquad;
use super::math::coef;
use super::params::Deess;
use super::{FxMeter, Part};

/// Dynamic high shelf: energy above 5 kHz over the threshold pulls a 4.5 kHz shelf down,
/// 4:1 up to 12 dB. (Splitting into x - HP(x) and HP(x) doesn't work: the HP's phase shift
/// leaves most of an 8 kHz "s" in the "low" part.)
pub struct DeessState {
    det: Biquad,
    shelf: Biquad,
    env: f32,
    gr_db: f32,
    shelf_db: f32,
    n: u32,
}

impl Default for DeessState {
    fn default() -> Self {
        Self {
            det: Biquad::new(BandKind::LowCut, 5000.0, 0.707, 0.0), // high-pass: only the "s" range
            shelf: Biquad::new(BandKind::HighShelf, 4500.0, 0.707, 0.0),
            env: 0.0,
            gr_db: 0.0,
            shelf_db: 0.0,
            n: 0,
        }
    }
}

impl DeessState {
    pub fn run(&mut self, p: &Deess, _listen: Option<Part>, x: &mut [f32], m: &mut FxMeter) {
        let (att, rel) = (coef(1.0), coef(60.0));
        for s in x.iter_mut() {
            let hi = self.det.run(*s).abs();
            let c = if hi > self.env { att } else { rel };
            self.env = hi + c * (self.env - hi);
            self.gr_db = ((20.0 * self.env.max(1e-6).log10() - p.threshold_db) * 0.75).clamp(0.0, 12.0);
            // Recomputing coefficients every 32 samples (0.7 ms) is smooth enough and cheap.
            self.n = self.n.wrapping_add(1);
            if self.n % 32 == 0 && (self.gr_db - self.shelf_db).abs() > 0.05 {
                self.shelf_db = self.gr_db;
                self.shelf.set(BandKind::HighShelf, 4500.0, 0.707, -self.shelf_db);
            }
            *s = self.shelf.run(*s);
        }
        (m.change_db, m.level_db) = (-self.gr_db, 20.0 * self.env.max(1e-6).log10());
    }
}
