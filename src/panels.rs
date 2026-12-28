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
pub use gate::show as gate;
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
    /// A rack effect's own meters, its Slot::id (0 for the other steps) and whether it's on.
    pub fx: FxMeter,
    pub id: u32,
    pub on: bool,
    pub trace: &'a Trace,
    /// The sound around the open rack effect.
    pub scope: &'a Scope,
    /// "Hear myself" is on, so there's something to listen on.
    pub can_hear: bool,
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
        let btn = if self.can_hear { btn } else { btn.enabled(false) };
        let tip = if self.can_hear { format!("{about}. Others hear silence meanwhile.") } else { "Turn on Hear myself to listen".into() };
        if ui::hold_button(ui, btn, &tip) {
            *self.listen = what;
        }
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
