//! The controls of the clean-up steps and the effects, one file per step, and what they share.

mod air;
mod comp;
mod deess;
mod echo;
mod eq;
mod eq_match;
mod gate;
pub mod graph;
mod level;
mod limiter;
mod noise;
mod spectrum;
mod tone;
mod warmth;

pub use air::show as air;
pub use comp::show as comp;
pub use deess::show as deess;
pub use echo::show as echo;
pub use eq::{EqEditor, show as eq};
pub use gate::{show as gate, state as gate_state};
pub use graph::controls;
pub use level::show as level;
pub use limiter::show as limiter;
pub use noise::show as noise;
pub use warmth::show as warmth;

use crate::dsp::{FxMeter, Listen, Meters, Part, Scope};
use crate::ui;
use eframe::egui;
use std::collections::VecDeque;

/// What a step's controls get besides its settings.
pub struct Cx<'a> {
    pub m: &'a Meters,
    /// The meters as the numbers show them: see `Slow`.
    pub slow: &'a Meters,
    /// A rack effect's own meters, live and as the numbers show them, its Slot::id (0 for the other
    /// steps) and whether it's on.
    pub fx: FxMeter,
    pub now: FxMeter,
    pub id: u32,
    pub on: bool,
    pub trace: &'a Trace,
    /// The sound around the open rack effect.
    pub scope: &'a Scope,
    /// What to do first to hear what the effects do: App::hear_first.
    pub hear_first: Option<&'static str>,
    /// What's being listened to, and what a held button asks for this frame.
    pub heard: Listen,
    pub listen: &'a mut Listen,
}

impl Cx<'_> {
    /// A button that plays one part of this effect by itself while it's held.
    pub fn listen_button(&mut self, ui: &mut egui::Ui, label: &str, part: Part) {
        self.hold(ui, label, "Hold to hear only this", Listen::Fx(self.id, part));
    }

    pub fn hold(&mut self, ui: &mut egui::Ui, label: &str, about: &str, what: Listen) {
        self.hold_as(ui, ui::Btn::new(label), about, what);
    }

    /// The same with a button that looks like this one.
    pub fn hold_as(&mut self, ui: &mut egui::Ui, btn: ui::Btn, about: &str, what: Listen) {
        let btn = btn.icon(ui::icon::HEADPHONE).on(self.heard == what);
        let btn = if self.hear_first.is_none() { btn } else { btn.enabled(false) };
        let tip = self.hear_first.map_or_else(|| format!("{about}. Others hear silence meanwhile."), |how| format!("{how} to listen"));
        if ui::hold_button(ui, btn, &tip) {
            *self.listen = what;
        }
    }
}

/// The meters as words and numbers show them: a copy that's renewed twice a second, so every place
/// says the same and nothing changes faster than it can be read. Curves and bars go by the live ones.
#[derive(Default)]
pub struct Slow {
    pub m: Meters,
    at: f64,
    /// What opened the gate last, and what the gate does and since when.
    opened: (&'static str, u64),
    gate: (&'static str, f64),
}

impl Slow {
    /// Takes in the live meters, at `t` seconds.
    pub fn look(&mut self, m: &Meters, t: f64) {
        let reason = gate::steady(&mut self.opened, m.reason, m.frames);
        if self.gate.0 != gate::state(m) {
            self.gate = (gate::state(m), t);
        }
        // That there is something to measure, or no longer, shows at once.
        let measures = |m: &Meters| (m.frames > 0, ["no audio", "bypassed", "gate off"].iter().position(|r| *r == m.reason), m.echo_erle_db.is_some());
        let other = measures(m) != measures(&self.m);
        if !other && t - self.at < 0.5 {
            return;
        }
        let mut m = Meters { reason, ..m.clone() };
        // What the gate does only for a moment isn't said: a pause would flash by as "Turned down".
        if !other && t - self.gate.1 < 0.3 {
            (m.gate_open, m.gate_gain_db, m.reason) = (self.m.gate_open, self.m.gate_gain_db, self.m.reason);
        }
        (self.m, self.at) = (m, t);
    }
}

/// How far back the moving graphs go, in 10 ms frames.
const TRACE: u64 = 600;

/// One moment of a step: its audio frame, the level in, the gain on it and the level out, dB.
#[derive(Clone, Copy)]
pub struct Heard {
    frame: u64,
    level: f32,
    change: f32,
    after: f32,
}

/// What the step on screen heard and did over the last seconds, for its moving graph. Filled
/// as the window paints, so it starts empty when another step is opened.
#[derive(Default)]
pub struct Trace {
    of: u32,
    /// The step is off: its graph is grey.
    pub off: bool,
    v: VecDeque<Heard>,
}

impl Trace {
    /// `of`: which step this is, any number that's its own.
    pub fn push(&mut self, of: u32, frame: u64, level: f32, change: f32, after: f32) {
        // A frame count that went back is audio that restarted, a gap a window that wasn't painted.
        if self.of != of || self.v.back().is_some_and(|b| b.frame > frame || b.frame + 50 < frame) {
            *self = Self { of, ..Self::default() };
        }
        if self.v.back().is_none_or(|b| b.frame < frame) {
            self.v.push_back(Heard { frame, level, change, after });
        }
        while self.v.front().is_some_and(|f| f.frame + TRACE < frame) {
            self.v.pop_front();
        }
    }

    /// The most it turned the sound down in there, dB (0 or less).
    pub fn most_down(&self) -> f32 {
        self.v.iter().map(|h| h.change).fold(0.0, f32::min)
    }

    /// Everything in there, for a graph of a page's own: seconds ago, level in and level out (dB).
    pub fn levels(&self) -> impl Iterator<Item = (f32, f32, f32)> {
        let now = self.v.back().map_or(0, |b| b.frame);
        self.v.iter().map(move |h| ((now - h.frame) as f32 / 100.0, h.level, h.after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every word on the gate stands for half a second or more, and what it does for a moment never shows.
    #[test]
    fn the_gate_is_said_slowly_enough_to_read() {
        // Seconds into each second that it mutes, after a release this long.
        let words = |release: f64, shut: f64| {
            let (mut slow, mut said) = (Slow::default(), Vec::<(&str, f64)>::new());
            for i in 0..600 {
                let t = i as f64 / 60.0;
                let (open, gain, reason) = match t % 2.0 {
                    into if into >= release + shut => (true, 0.0, "voice"),
                    into if into < release => (false, -10.0, "quiet"),
                    _ => (false, -90.0, "quiet"),
                };
                slow.look(&Meters { frames: 1 + (t * 100.0) as u64, gate_open: open, gate_gain_db: gain, reason, ..Default::default() }, t);
                let word = gate::state(&slow.m);
                if said.last().is_none_or(|s| s.0 != word) {
                    said.push((word, t));
                }
            }
            assert!(said[1..].windows(2).all(|w| w[1].1 - w[0].1 > 0.48), "{said:?}");
            // How it starts is known at once.
            said[1..].iter().map(|s| s.0).collect::<Vec<_>>()
        };
        assert!(!words(0.1, 0.9).contains(&"Turned down"), "a short release");
        assert_eq!(words(0.1, 0.1), ["Open"], "a short pause");
        assert!(words(1.0, 0.0).contains(&"Turned down"), "a long release");
    }

    #[test]
    fn what_is_not_measured_goes_at_once() {
        let mut slow = Slow::default();
        slow.look(&Meters { frames: 1, denoise_db: 3.0, reason: "voice", ..Default::default() }, 9.0);
        slow.look(&Meters { frames: 2, denoise_db: 5.0, reason: "quiet", ..Default::default() }, 9.1);
        assert_eq!((slow.m.denoise_db, slow.m.reason), (3.0, "voice"));
        slow.look(&Meters { frames: 3, reason: "bypassed", ..Default::default() }, 9.2);
        assert_eq!((slow.m.denoise_db, slow.m.reason), (0.0, "bypassed"));
    }

    #[test]
    fn the_trace_starts_over_for_another_step_and_after_a_restart() {
        let mut t = Trace::default();
        for f in 0..2000 {
            t.push(1, f, -20.0, -3.0, -23.0);
            t.push(1, f, -20.0, -3.0, -23.0); // painted twice within one audio frame
        }
        assert_eq!(t.v.len() as u64, TRACE + 1);
        t.push(2, 2000, -20.0, 0.0, -20.0);
        assert_eq!(t.v.len(), 1);
        t.push(2, 5, -20.0, 0.0, -20.0);
        assert_eq!(t.v.len(), 1);
    }
}
