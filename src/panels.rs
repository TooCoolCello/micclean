//! The controls of the Clean up and Effects steps, one file per step, and what they share.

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
mod warmth;

pub use eq::EqEditor;
pub use gate::show as gate;
pub use level::show as level;
pub use limiter::show as limiter;
pub use noise::show as noise;

use crate::dsp::{Fx, FxMeter, Listen, Meters, Part, Scope};
use crate::ui;
use eframe::egui::{self, Align2, FontId, Pos2, RichText, Sense, Shape, Stroke, Vec2};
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
    pub fn listen_button(&mut self, ui: &mut egui::Ui, label: &str, part: Part) -> egui::Response {
        self.hold(ui, label, Listen::Fx(self.id, part))
    }

    pub fn hold(&mut self, ui: &mut egui::Ui, label: &str, what: Listen) -> egui::Response {
        let resp = ui::hold_button(ui, self.can_hear, self.heard == what, label)
            .on_hover_text("Hold to hear only this. Others hear silence meanwhile.")
            .on_disabled_hover_text("Turn on Hear myself in the top strip to listen");
        if resp.is_pointer_button_down_on() {
            *self.listen = what;
        }
        resp
    }
}

/// A rack effect's controls. Plugins have none of ours: main.rs shows their own window.
pub fn effect(ui: &mut egui::Ui, fx: &mut Fx, eq: &mut EqEditor, cx: &mut Cx) {
    match fx {
        Fx::Eq(t) => eq::show(ui, eq, t, cx),
        Fx::Deess(d) => deess::show(ui, d, cx),
        Fx::Warmth(w) => warmth::show(ui, w, cx),
        Fx::Air(a) => air::show(ui, a, cx),
        Fx::Comp(c) => comp::show(ui, c, cx),
        Fx::Plugin { .. } => {}
    }
}

/// A row of knobs that wraps when the window is narrow.
pub fn knobs<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(14.0, 10.0);
        add(ui)
    })
    .inner
}

/// Bays side by side, as many in a row as fit at their least widths, stretched to fill it and
/// equally tall. `add` gets the number of the bay to fill.
pub fn bays(ui: &mut egui::Ui, of: &[(&str, f32)], mut add: impl FnMut(&mut egui::Ui, usize)) {
    const GAP: f32 = 10.0;
    let width = ui.available_width();
    let mut i = 0;
    while i < of.len() {
        let (first, mut used) = (i, of[i].1);
        i += 1;
        while i < of.len() && used + GAP + of[i].1 <= width {
            used += GAP + of[i].1;
            i += 1;
        }
        let spare = (width - used).max(0.0) / (i - first) as f32;
        // The tallest bay of the row a frame ago; the row settles on its second frame.
        let id = ui.id().with((of[first].0, "row", first, i));
        let tall = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
        let mut next = 0.0_f32;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (k, &(title, least)) in of.iter().enumerate().take(i).skip(first) {
                let w = (least + spare).min(width);
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.set_width(w);
                    ui::faceplate_bay(ui, title, |ui| {
                        let top = ui.cursor().top();
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                        add(ui, k);
                        next = next.max(ui.min_rect().bottom() - top);
                        ui.add_space((tall - (ui.min_rect().bottom() - top)).max(0.0));
                    });
                });
            }
        });
        if next != tall {
            ui.data_mut(|d| d.insert_temp(id, next));
            ui.ctx().request_repaint();
        }
        ui.add_space(GAP);
    }
}

/// Controls most people never need, behind a line that opens them; stays as left while the app
/// runs. `changed`: something in there isn't at its default, said on the line while it's closed.
pub fn fold(ui: &mut egui::Ui, label: &str, changed: bool, add: impl FnOnce(&mut egui::Ui)) {
    let id = ui.id().with(label);
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let arrow = if open { ui::icon::CHEVRON_DOWN } else { ui::icon::CHEVRON_RIGHT };
    let note = if changed && !open { format!("{label} (in use)") } else { label.to_string() };
    if ui::icon_button(ui, true, arrow, &note).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    if open {
        ui.add_space(8.0);
        add(ui);
    }
}

/// A labelled switch, small enough to sit among knobs.
pub fn switch(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    ui.horizontal(|ui| {
        let r = ui::toggle(ui, on);
        ui.label(RichText::new(label).size(12.0));
        r
    })
    .inner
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

    /// Level in (grey) and out (mint) from `lo` dB up, and the gain hanging from the top line
    /// (amber down, green up) on a scale of `gain` dB. `thresh` is a dashed line.
    pub fn graph(&self, ui: &mut egui::Ui, height: f32, lo: f32, gain: f32, thresh: Option<f32>) {
        let pal = ui::pal(ui);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
        let y = |db: f32| rect.bottom() - rect.height() * ((db - lo) / -lo).clamp(0.0, 1.0);
        let mut db = lo + 12.0;
        while db < 0.0 {
            painter.hline(rect.x_range(), y(db), Stroke::new(1.0, pal.divider));
            painter.text(Pos2::new(rect.right() - 4.0, y(db)), Align2::RIGHT_BOTTOM, format!("{db:.0}"), FontId::proportional(10.0), pal.text2);
            db += 12.0;
        }
        let Some(&(now, ..)) = self.v.back() else { return };
        let x = |f: u64| rect.right() - rect.width() * (now - f) as f32 / TRACE as f32;
        let zero = rect.top() + 2.0;
        let line = |f: &dyn Fn(f32, f32) -> f32| self.v.iter().map(|&(t, l, c)| Pos2::new(x(t), f(l, c))).collect::<Vec<_>>();
        let (input, output) = (line(&|l, _| y(l)), line(&|l, c| y(l + c)));
        let floor = |p: &[Pos2]| p.iter().map(|&p| (p, Pos2::new(p.x, rect.bottom()))).collect::<Vec<_>>();
        painter.add(crate::graphs::band_fill(floor(&input).into_iter(), pal.seg.gamma_multiply(0.8)));
        painter.add(crate::graphs::band_fill(floor(&output).into_iter(), pal.accent.gamma_multiply(0.3)));
        painter.add(Shape::line(output, Stroke::new(1.5, pal.accent)));
        // Boosts and cuts both hang from the top, told apart by colour.
        let hang = |c: f32| zero + rect.height() * (c.abs() / gain).min(1.0);
        for (up, color) in [(false, pal.warn), (true, pal.good)] {
            let pts = line(&|_, c| if (c > 0.0) == up { hang(c) } else { zero });
            painter.add(Shape::line(pts, Stroke::new(2.0, color)));
        }
        if let Some(t) = thresh {
            painter.extend(Shape::dashed_line(&[Pos2::new(rect.left(), y(t)), Pos2::new(rect.right(), y(t))], Stroke::new(1.5, pal.warn), 5.0, 4.0));
        }
        let secs = format!("last {} s", TRACE / 100);
        painter.text(rect.left_bottom() + Vec2::new(6.0, -4.0), Align2::LEFT_BOTTOM, secs, FontId::proportional(10.0), pal.text2);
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
