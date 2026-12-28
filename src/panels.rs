//! The controls of the clean-up steps and the effects, one file per step, and what they share.

mod air;
mod comp;
mod deess;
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

pub use comp::show as comp;
pub use eq::{EqEditor, show as eq};
pub use gate::show as gate;
pub use level::show as level;
pub use limiter::show as limiter;
pub use noise::show as noise;

use crate::dsp::{Fx, FxMeter, Listen, Meters, Part, Scope};
use crate::ui;
use eframe::egui::{self, Rect, Sense, Vec2};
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

/// The effects whose page scrolls as a whole. The EQ and the compressor scroll their controls
/// themselves, plugins have their own window.
pub fn effect(ui: &mut egui::Ui, fx: &mut Fx, cx: &mut Cx) {
    match fx {
        Fx::Deess(d) => deess::show(ui, d, cx),
        Fx::Warmth(w) => warmth::show(ui, w, cx),
        Fx::Air(a) => air::show(ui, a, cx),
        Fx::Eq(_) | Fx::Comp(_) | Fx::Plugin { .. } => {}
    }
}

/// How far back the moving graphs go, in 10 ms frames.
const TRACE: u64 = 600;

/// What the step on screen heard and did over the last seconds, for its moving graph. Filled
/// as the window paints, so it starts empty when another step is opened.
#[derive(Default)]
pub struct Trace {
    of: u32,
    /// The step is off: its graph is grey.
    pub off: bool,
    /// Frame number, level (dBFS) and the gain on it (dB).
    v: VecDeque<(u64, f32, f32)>,
}

impl Trace {
    /// `of`: which step this is, any number that's its own.
    pub fn push(&mut self, of: u32, frame: u64, level_db: f32, change_db: f32) {
        // A frame count that went back: audio restarted.
        if self.of != of || self.v.back().is_some_and(|b| b.0 > frame) {
            *self = Self { of, ..Self::default() };
        }
        if self.v.back().is_none_or(|b| b.0 < frame) {
            self.v.push_back((frame, level_db, change_db));
        }
        while self.v.front().is_some_and(|f| f.0 + TRACE < frame) {
            self.v.pop_front();
        }
    }

    /// The most it turned the sound down in there, dB (0 or less).
    pub fn most_down(&self) -> f32 {
        self.v.iter().map(|v| v.2).fold(0.0, f32::min)
    }

    /// Everything in there, for a graph of a page's own: seconds ago, level in and level out (dB).
    pub fn levels(&self) -> impl Iterator<Item = (f32, f32, f32)> {
        let now = self.v.back().map_or(0, |b| b.0);
        self.v.iter().map(move |&(t, level, change)| ((now - t) as f32 / 100.0, level, level + change))
    }

    /// Level before (grey) and after (accent) from `lo` dB up, with the numbers beside and under
    /// it, and how far it was turned down in a lane of its own on top, on a scale of `gain` dB, or
    /// left out at 0. `thresh` is a dashed line. The rect of the answer is the part from `lo` to 0 dB
    /// and from TRACE frames ago to now, for what is painted or dragged on it.
    pub fn graph(&self, ui: &mut egui::Ui, height: f32, lo: f32, gain: f32, thresh: Option<f32>) -> egui::Response {
        let (room, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
        self.graph_in(ui, room, lo, gain, thresh)
    }

    /// The same in a place of its own.
    fn graph_in(&self, ui: &egui::Ui, room: Rect, lo: f32, gain: f32, thresh: Option<f32>) -> egui::Response {
        let past = graph::Past::new(room, lo, 0.0, gain);
        graph::spot(ui, "trace", past.levels);
        past.paint(ui, self.v.iter().map(|&(t, l, c)| (t, l, c, l + c)), thresh.map(|t| (t, false)), !self.off);
        let mut resp = ui.interact(past.plot, ui.scope_id().with(("trace", room.min.x as i32, room.min.y as i32)), Sense::hover());
        resp.rect = past.levels;
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trace_starts_over_for_another_step_and_after_a_restart() {
        let mut t = Trace::default();
        for f in 0..2000 {
            t.push(1, f, -20.0, -3.0);
            t.push(1, f, -20.0, -3.0); // painted twice within one audio frame
        }
        assert_eq!(t.v.len() as u64, TRACE + 1);
        t.push(2, 2000, -20.0, 0.0);
        assert_eq!(t.v.len(), 1);
        t.push(2, 5, -20.0, 0.0);
        assert_eq!(t.v.len(), 1);
    }
}
