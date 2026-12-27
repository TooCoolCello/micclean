//! The voice gate and expander.

use super::analysis::Match;
use super::math::{coef, db2lin, rms_db};
use super::params::Params;
use super::Meters;

/// The gate's running state.
pub struct GateState {
    /// Frames left before it closes.
    hold: u32,
    gain: f32,
}

impl Default for GateState {
    fn default() -> Self {
        Self { hold: 0, gain: 1.0 }
    }
}

impl GateState {
    /// Bypass: open, and it starts over when that's switched off.
    pub fn bypass(&mut self) {
        self.hold = 0;
    }

    /// Judges the frame and turns it down. True when it counts as your voice, with the hold
    /// left out: what auto level goes by.
    pub fn run(&mut self, p: &Params, class: Option<Match>, vad: f32, singing: bool, x: &mut [f32], m: &mut Meters) -> bool {
        let level = rms_db(x);
        // Hysteresis: a note fading out stays open until it's clearly below the threshold.
        // meters.gate_open still holds last frame's state here.
        let thresh = p.gate_threshold_db - if m.gate_open { p.gate_hysteresis_db } else { 0.0 };
        let (want, reason) = match class {
            _ if level <= thresh => (false, "quiet"),
            Some(Match::Noise(_)) => (false, "learned noise"),
            Some(Match::Keep) => (true, "learned voice"),
            None if vad >= p.vad_threshold => (true, "voice"),
            None if singing => (true, "singing"),
            None => (false, "not voice"),
        };
        if want {
            self.hold = (p.gate_hold_ms / 10.0) as u32;
        } else if matches!(class, Some(Match::Noise(_))) && vad < p.vad_threshold {
            // A learned noise right after you stop talking (typing, say) doesn't ride the hold.
            self.hold = 0;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        let open = want || self.hold > 0;
        m.gate_open = open || !p.gate;
        m.reason = if !p.gate { "gate off" } else if !want && open { "hold" } else { reason };
        let target = if m.gate_open { 1.0 } else { db2lin(p.gate_floor_db) };
        let (open_c, close_c) = (coef(p.gate_attack_ms), coef(p.gate_release_ms));
        for s in x.iter_mut() {
            let c = if target > self.gain { open_c } else { close_c };
            self.gain = target + c * (self.gain - target);
            *s *= self.gain;
        }
        m.gate_level_db = level;
        m.gate_gain_db = 20.0 * self.gain.max(1e-6).log10();
        want
    }
}
