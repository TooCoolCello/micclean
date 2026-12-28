//! The controls of the clean-up steps and the effects, one file per step, and what they share.

mod air;
mod comp;
mod deess;
mod eq;
mod eq_match;
mod gate;
mod level;
mod limiter;
mod noise;
mod spectrum;
mod tone;
mod warmth;

pub use eq::{EqEditor, show as eq};
pub use gate::show as gate;
pub use level::show as level;
pub use limiter::show as limiter;
pub use noise::show as noise;

use crate::dsp::{Fx, FxMeter, Listen, Meters, Part, Scope};
use crate::ui;
use eframe::egui::{self, Align2, FontId, Pos2, Sense, Shape, Stroke, Vec2};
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

/// A rack effect's controls. The EQ has a page of its own and plugins have their own window.
pub fn effect(ui: &mut egui::Ui, fx: &mut Fx, cx: &mut Cx) {
    match fx {
        Fx::Deess(d) => deess::show(ui, d, cx),
        Fx::Warmth(w) => warmth::show(ui, w, cx),
        Fx::Air(a) => air::show(ui, a, cx),
        Fx::Comp(c) => comp::show(ui, c, cx),
        Fx::Eq(_) | Fx::Plugin { .. } => {}
    }
}

/// How far back the moving graphs go, in 10 ms frames.
const TRACE: u64 = 600;

/// What the step on screen heard and did over the last seconds, for its moving graph. Filled
/// as the window paints, so it starts empty when another step is opened.
#[derive(Default)]
pub struct Trace {
    of: u32,
    /// Frame number, level (dBFS) and the gain on it (dB).
    v: VecDeque<(u64, f32, f32)>,
}

impl Trace {
    /// `of`: which step this is, any number that's its own.
    pub fn push(&mut self, of: u32, frame: u64, level_db: f32, change_db: f32) {
        // A frame count that went back: audio restarted.
        if self.of != of || self.v.back().is_some_and(|b| b.0 > frame) {
            (self.of, self.v) = (of, VecDeque::new());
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

    /// Level in (grey) and out (accent) from `lo` dB up, and the gain hanging from the top line
    /// (amber down, green up) on a scale of `gain` dB, or left out at 0. `thresh` is a dashed line.
    pub fn graph(&self, ui: &mut egui::Ui, height: f32, lo: f32, gain: f32, thresh: Option<f32>) -> egui::Response {
        let pal = ui::pal(ui);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect(rect, 6.0, pal.graph, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
        let y = |db: f32| rect.bottom() - rect.height() * ((db - lo) / -lo).clamp(0.0, 1.0);
        let step = if y(-12.0) - y(0.0) < 16.0 { 24.0 } else { 12.0 };
        let ticks = || (1..).map(|k| (lo / step).floor() * step + step * k as f32).take_while(|db| *db < 0.0);
        for db in ticks() {
            painter.hline(rect.x_range(), y(db), Stroke::new(1.0, pal.divider));
        }
        if let Some(&(now, ..)) = self.v.back() {
            let x = |f: u64| rect.right() - rect.width() * (now - f) as f32 / TRACE as f32;
            let line = |f: &dyn Fn(f32, f32) -> f32| self.v.iter().map(|&(t, l, c)| Pos2::new(x(t), f(l, c))).collect::<Vec<_>>();
            let (input, output) = (line(&|l, _| y(l)), line(&|l, c| y(l + c)));
            let fill = |p: &[Pos2], color| painter.add(crate::graphs::band_fill(p.iter().map(|&p| (p, Pos2::new(p.x, rect.bottom()))), color));
            fill(&input, pal.track.gamma_multiply(0.8));
            fill(&output, pal.accent.gamma_multiply(0.3));
            painter.add(Shape::line(output, Stroke::new(1.5, pal.accent)));
            // Boosts and cuts both hang from the top, told apart by colour.
            let zero = rect.top() + 2.0;
            for (sign, color) in [(-1.0, pal.warn), (1.0, pal.good)] {
                if gain > 0.0 && self.v.iter().any(|v| v.2 * sign > 0.05) {
                    painter.add(Shape::line(line(&|_, c| zero + rect.height() * (c * sign / gain).clamp(0.0, 1.0)), Stroke::new(2.0, color)));
                }
            }
        }
        if let Some(t) = thresh {
            painter.extend(Shape::dashed_line(&[Pos2::new(rect.left(), y(t)), Pos2::new(rect.right(), y(t))], Stroke::new(1.5, pal.warn), 5.0, 4.0));
        }
        // Over the sound, or it hides them.
        let label = |at: Pos2, align: Align2, text: String| {
            let words = painter.layout_no_wrap(text, FontId::proportional(11.0), pal.text2);
            let r = align.anchor_size(at, words.size());
            painter.rect_filled(r.expand2(Vec2::new(2.0, 0.0)), 2.0, pal.graph);
            painter.galley(r.min, words, pal.text2);
        };
        for db in ticks() {
            label(Pos2::new(rect.right() - 4.0, y(db)), Align2::RIGHT_BOTTOM, format!("−{:.0}", -db));
        }
        label(rect.left_bottom() + Vec2::new(6.0, -4.0), Align2::LEFT_BOTTOM, format!("last {} s", TRACE / 100));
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
