//! What the pages with a graph over their controls have in common: room for the graph, the live
//! sound over frequency to draw a filter on, the last seconds, handles to drag, legends, and curves
//! that are only worked out once.

use super::spectrum::{self, Spectrum};
use super::{Cx, TRACE, Trace};
use crate::frame::{self, Fit};
use crate::graphs::band_fill;
use crate::ui::{self, Mark};
use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align2, Color32, FontId, Painter, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke, Vec2};
use std::sync::{Arc, Mutex};

/// Room for the numbers at the right of a graph and under it. None stand on a line.
pub const BESIDE: f32 = 34.0;
pub const UNDER: f32 = 20.0;

/// How low the graph's lower edge was, and what everything under it needs.
#[derive(Clone, Copy)]
struct Room {
    bottom: f32,
    needs: f32,
}

fn room_id() -> egui::Id {
    egui::Id::unique("tone room")
}

/// The place for a page's graph and its numbers: as high as what's under it leaves.
pub fn room(ui: &mut egui::Ui) -> Rect {
    let fit = Fit::of(ui);
    ui.spacing_mut().item_spacing.y = fit.gap();
    let needs = ui.data(|d| d.get_temp::<Room>(room_id())).map_or(300.0, |r| r.needs);
    let left = ui.available_height();
    let height = (left - needs).min(left * 0.7).max(if fit.low { 128.0 } else { 150.0 }).floor();
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    ui.data_mut(|d| d.insert_temp(room_id(), Room { bottom: all.bottom(), needs }));
    all
}

/// The controls under the graph. They scroll where the window is too low for all of them, and the
/// graph stays.
pub fn controls<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let top = ui.cursor().top();
    let (content, r) = frame::scroll(ui, |ui| {
        let r = add(ui);
        (ui.min_rect().height(), r)
    });
    if let Some(old) = ui.data(|d| d.get_temp::<Room>(room_id())) {
        let needs = top + content - old.bottom;
        if (needs - old.needs).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(room_id(), Room { needs, ..old }));
            ui.ctx().request_discard("the graph takes what the controls leave");
        }
    }
    r
}

/// Two graphs side by side, the left one `width` wide.
pub fn split(room: Rect, width: f32) -> (Rect, Rect) {
    (room.with_max_x(room.left() + width), room.with_min_x(room.left() + width + GAP))
}

pub const GAP: f32 = 16.0;

/// What the colours mean, and at the right end live numbers: a name and a slot this wide with its
/// value at the right, so nothing moves as they change. Without a name the text starts at the left
/// of its slot. In a narrow window the numbers get a line of their own.
pub fn legend(ui: &mut egui::Ui, keys: &[(Mark, Color32, &str)], live: &[(&str, f32, String)]) {
    let p = ui::pal(ui);
    let font = FontId::proportional(12.0);
    let painter = ui.painter().clone();
    let long = |text: &str| painter.layout_no_wrap(text.into(), font.clone(), p.text2).size().x;
    let name = |n: &str| if n.is_empty() { 0.0 } else { long(n) + 6.0 };
    let marks: f32 = keys.iter().map(|k| 22.0 + long(k.2) + GAP).sum();
    let numbers = live.iter().map(|l| name(l.0) + l.1 + GAP).sum::<f32>() - GAP;
    ui.add_space(-4.0);
    let (top, width) = (ui.cursor().top(), ui.available_width());
    ui::legend(ui, keys);
    if live.is_empty() {
        return;
    }
    let line = if marks + numbers <= width {
        Rect::from_min_size(Pos2::new(ui.min_rect().left() + width - numbers, top), Vec2::new(numbers, 18.0))
    } else {
        ui.add_space(4.0 - ui.spacing().item_spacing.y);
        ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover()).0
    };
    let mut x = line.left();
    for (n, slot, value) in live {
        ui::line_at(ui, line.with_min_x(x), Align2::LEFT_CENTER, *n, font.clone(), p.text2);
        let of = Rect::from_x_y_ranges(x + name(n)..=x + name(n) + slot, line.y_range());
        ui::line_at(ui, of, if n.is_empty() { Align2::LEFT_CENTER } else { Align2::RIGHT_CENTER }, value, font.clone(), p.text);
        x = of.right() + GAP;
    }
}

/// A choice, and beside it what the picked one does, which `add` returns. It has room for two lines,
/// so nothing moves with another pick.
pub fn explained(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> &'static str) {
    ui.spacing_mut().item_spacing.y = Fit::of(ui).gap();
    ui.horizontal(|ui| {
        let text = add(ui);
        ui.add_space(8.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
        let mut job = LayoutJob::simple(text.into(), FontId::proportional(12.0), ui::pal(ui).text2, rect.width());
        job.wrap.max_rows = 2;
        let text = ui.painter().layout_job(job);
        ui.painter().galley(Pos2::new(rect.left(), rect.center().y - text.size().y / 2.0), text, ui::pal(ui).text2);
    });
}

/// A row as high as a slider, for a check box or a button between them.
pub fn line<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
    frame::inside(ui, rect, add)
}

/// The colours of the sound before and after a step, on or off. They cover what's under them, so a
/// graph shows them just as its legend does.
pub fn before_after(ui: &egui::Ui, on: bool) -> (Color32, Color32) {
    let p = ui::pal(ui);
    let (before, after) = if on { (p.text4, p.accent.gamma_multiply(0.6)) } else { (p.text4.gamma_multiply(0.5), p.text4) };
    (p.graph.blend(before), p.graph.blend(after))
}

/// Something a page keeps from frame to frame while the app runs.
pub fn keep<T: Default + Send + 'static>(ui: &egui::Ui, name: &str) -> Arc<Mutex<T>> {
    ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<T>>>(egui::Id::unique(name)).clone())
}

/// What `make` made for `key`, made again only when the key changes.
pub fn once<K, V>(ui: &egui::Ui, name: &str, key: K, make: impl FnOnce() -> V) -> Arc<V>
where
    K: PartialEq + Clone + Send + Sync + 'static,
    V: Send + Sync + 'static,
{
    let id = egui::Id::unique(name);
    if let Some((k, v)) = ui.data(|d| d.get_temp::<(K, Arc<V>)>(id))
        && k == key
    {
        return v;
    }
    let v = Arc::new(make());
    ui.data_mut(|d| d.insert_temp(id, (key, v.clone())));
    v
}

/// An empty graph, to paint on.
pub fn plot(ui: &egui::Ui, rect: Rect) -> Painter {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, ui::pal(ui).graph);
    painter
}

/// A number on a graph's axis, outside it.
pub fn number(ui: &egui::Ui, at: Pos2, align: Align2, text: impl ToString) {
    ui.painter().text(at, align, text, FontId::proportional(11.0), ui::pal(ui).text2);
}

/// A line across a graph for each of these dB, and the number beside it.
pub fn db_lines(ui: &egui::Ui, painter: &Painter, rect: Rect, ticks: impl Iterator<Item = (f32, f32)>) {
    let p = ui::pal(ui);
    for (y, db) in ticks {
        painter.hline(rect.x_range(), y, Stroke::new(1.0, p.grid));
        number(ui, Pos2::new(rect.right() + BESIDE, y.clamp(rect.top() + 6.0, rect.bottom() - 6.0)), Align2::RIGHT_CENTER, signed(db, 0));
    }
}

/// The lines of a graph over frequency that starts at `lo` Hz, and their numbers under it.
pub fn hz_lines(ui: &egui::Ui, painter: &Painter, rect: Rect, lo: f32) {
    const HZ: [(f32, &str); 8] = [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")];
    for (hz, text) in HZ {
        let x = rect.left() + rect.width() * (hz / lo).ln() / (spectrum::HI / lo).ln();
        painter.vline(x, rect.y_range(), Stroke::new(1.0, ui::pal(ui).grid));
        number(ui, Pos2::new(x, rect.bottom() + 11.0), Align2::CENTER_CENTER, text);
    }
}

/// What something on a picture is at, above it or else below.
pub fn tag(painter: &Painter, rect: Rect, pal: &ui::Palette, at: Pos2, text: String) {
    let text = painter.layout_no_wrap(text, FontId::proportional(12.0), pal.text);
    let half = text.size() / 2.0 + Vec2::new(6.0, 3.0);
    let x = at.x.min(rect.right() - half.x - 2.0).max(rect.left() + half.x + 2.0);
    let y = if at.y - 14.0 - 2.0 * half.y > rect.top() { at.y - 14.0 - half.y } else { at.y + 14.0 + half.y };
    let r = Rect::from_center_size(Pos2::new(x, y), 2.0 * half);
    painter.rect(r, 4.0, pal.card, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
    painter.galley(r.min + Vec2::new(6.0, 3.0), text, pal.text);
}

/// The live sound over frequency, and a dB scale from `top` down to `bottom` for a filter's curve.
pub struct Freq {
    pub rect: Rect,
    pub resp: Response,
    pub painter: Painter,
    top: f32,
    bottom: f32,
}

impl Freq {
    /// In this room, with a line every `step` dB.
    pub fn show(ui: &mut egui::Ui, cx: &Cx, room: Rect, top: f32, bottom: f32, step: f32) -> Self {
        let p = ui::pal(ui);
        let rect = Rect::from_min_max(room.min, room.max - Vec2::new(BESIDE, UNDER));
        let resp = ui.interact(rect, ui.scope_id().with("frequencies"), Sense::drag());
        let g = Self { rect, resp, painter: plot(ui, rect), top, bottom };
        hz_lines(ui, &g.painter, rect, spectrum::LO);
        let step = if step / (top - bottom) * rect.height() < 14.0 { 2.0 * step } else { step };
        let ticks = ((bottom / step).ceil() as i32..=(top / step).floor() as i32).map(|k| step * k as f32);
        db_lines(ui, &g.painter, rect, ticks.map(|db| (g.y(db), db)));
        g.painter.hline(rect.x_range(), g.y(0.0), Stroke::new(1.0, p.text4));

        // The sound itself has its own scale, -90..0 dBFS over the whole height, as on the EQ's page.
        let kept = keep::<Spectrum>(ui, "tone pages' spectrum");
        let mut s = kept.lock().unwrap();
        s.update(cx.scope, cx.id, ui.input(|i| i.stable_dt));
        let step = rect.width() / (spectrum::POINTS - 1) as f32;
        let line = |v: &[f32]| -> Vec<Pos2> {
            let y = |db: f32| rect.bottom() - rect.height() * ((db + 90.0) / 90.0).clamp(0.0, 1.0);
            v.iter().enumerate().map(|(i, &db)| Pos2::new(rect.left() + i as f32 * step, y(db))).collect()
        };
        let (before, after) = (line(&s.before().unwrap_or_default()), line(&s.after().unwrap_or_default()));
        g.painter.add(band_fill(after.iter().map(|&p| (p, Pos2::new(p.x, rect.bottom()))), Self::voice(ui)));
        g.painter.add(Shape::line(before, Stroke::new(1.0, p.text3)));
        g
    }

    /// The colour of the live sound.
    pub fn voice(ui: &egui::Ui) -> Color32 {
        ui::pal(ui).text4.gamma_multiply(0.5)
    }

    pub fn x(&self, hz: f32) -> f32 {
        self.rect.left() + self.rect.width() * ((hz / spectrum::LO).ln() / (spectrum::HI / spectrum::LO).ln()).clamp(0.0, 1.0)
    }

    /// How many times higher `dx` further right is.
    pub fn times(&self, dx: f32) -> f32 {
        (spectrum::HI / spectrum::LO).powf(dx / self.rect.width())
    }

    pub fn y(&self, db: f32) -> f32 {
        self.rect.top() + self.rect.height() * ((self.top - db) / (self.top - self.bottom)).clamp(0.0, 1.0)
    }

    /// How many dB `dy` further down takes off.
    pub fn less(&self, dy: f32) -> f32 {
        dy / self.rect.height() * (self.top - self.bottom)
    }

    /// The line of a filter's `response`.
    pub fn line(&self, response: &[f32]) -> Vec<Pos2> {
        let step = self.rect.width() / (response.len() - 1) as f32;
        response.iter().enumerate().map(|(i, &db)| Pos2::new(self.rect.left() + i as f32 * step, self.y(db))).collect()
    }

    /// What a filter does at most as a line, and as much of it as it does right now filled.
    pub fn filter(&self, most: &[f32], now: &[f32], color: Color32) {
        let zero = self.y(0.0);
        self.painter.add(band_fill(self.line(now).into_iter().map(|p| (p, Pos2::new(p.x, zero))), color.gamma_multiply(0.3)));
        self.painter.add(Shape::line(self.line(most), Stroke::new(2.0, color)));
    }

    /// A round handle, and next to it what it's at while the mouse is on it.
    pub fn handle(&self, pal: &ui::Palette, at: Pos2, color: Color32, hot: bool, text: String) {
        self.painter.circle(at, if hot { 8.0 } else { 6.5 }, color, Stroke::new(2.0, if hot { pal.text } else { pal.graph }));
        if hot {
            tag(&self.painter, self.rect, pal, at, text);
        }
    }
}

/// A filter's response over the graph.
pub fn response(of: impl Fn(f32) -> f32) -> Vec<f32> {
    const N: usize = 160;
    (0..N).map(|i| of(spectrum::LO * (spectrum::HI / spectrum::LO).powf(i as f32 / (N - 1) as f32))).collect()
}

/// The last seconds of a step: levels from `lo` up to 0 dB over time, and in a lane of its own on
/// top how far they were turned down.
pub struct Past<'a> {
    pub plot: Rect,
    /// The part of it for the levels.
    pub levels: Rect,
    pub painter: Painter,
    trace: &'a Trace,
    lo: f32,
    /// How many dB down the lane goes. There is none at 0.
    deep: f32,
}

impl<'a> Past<'a> {
    pub fn new(ui: &egui::Ui, room: Rect, trace: &'a Trace, lo: f32, deep: f32) -> Self {
        let plot = Rect::from_min_max(room.min, room.max - Vec2::new(BESIDE, UNDER));
        let lane = if deep > 0.0 { (plot.height() * 0.24).round() } else { 0.0 };
        let s = Self { plot, levels: plot.with_min_y(plot.top() + lane), painter: self::plot(ui, plot), trace, lo, deep };
        let big = plot.height() > 190.0;
        let step = if big { 12.0 } else { 24.0 };
        db_lines(ui, &s.painter, plot, (1..).map(|k| -step * k as f32).take_while(|db| *db > lo + 1.0).map(|db| (s.y(db), db)));
        if deep > 0.0 {
            let ticks: &[f32] = if big { &[0.0, 0.5, 1.0] } else { &[0.0, 1.0] };
            db_lines(ui, &s.painter, plot, ticks.iter().map(|k| (s.hang(-deep * k), -deep * k)));
            s.painter.hline(plot.x_range(), s.levels.top(), Stroke::new(1.0, ui::pal(ui).text4));
        }
        for (part, text, align) in [(0.0, "6 s ago", Align2::LEFT_CENTER), (1.0 / 3.0, "4 s", Align2::CENTER_CENTER), (2.0 / 3.0, "2 s", Align2::CENTER_CENTER), (1.0, "now", Align2::RIGHT_CENTER)] {
            number(ui, Pos2::new(plot.left() + plot.width() * part, plot.bottom() + 11.0), align, text);
        }
        s
    }

    pub fn x(&self, frame: u64) -> f32 {
        let now = self.trace.v.back().map_or(frame, |v| v.0);
        self.plot.right() - self.plot.width() * now.saturating_sub(frame) as f32 / TRACE as f32
    }

    /// A level under the scale lies just under the graph, so silence draws no line along its edge.
    pub fn y(&self, db: f32) -> f32 {
        self.levels.bottom() + if db > self.lo { -self.levels.height() * (1.0 - db / self.lo).min(1.0) } else { 2.0 }
    }

    /// Where the lane has this change.
    fn hang(&self, db: f32) -> f32 {
        self.plot.top() + 1.0 + (self.levels.top() - self.plot.top() - 1.0) * (-db / self.deep).clamp(0.0, 1.0)
    }

    fn points(&self, y: impl Fn(f32, f32) -> f32) -> impl Iterator<Item = Pos2> {
        self.trace.v.iter().map(move |&(frame, level, change)| Pos2::new(self.x(frame), y(level, change)))
    }

    /// The level `of` gives for the level and the change at each moment, filled up to it.
    pub fn fill(&self, of: impl Fn(f32, f32) -> f32, color: Color32) {
        self.painter.add(band_fill(self.points(|l, c| self.y(of(l, c))).map(|p| (p, Pos2::new(p.x, self.plot.bottom()))), color));
    }

    /// The same as a line.
    pub fn line(&self, of: impl Fn(f32, f32) -> f32, color: Color32) {
        self.painter.add(Shape::line(self.points(|l, c| self.y(of(l, c))).collect(), Stroke::new(1.5, color)));
    }

    /// The change in its lane.
    pub fn changes(&self, color: Color32) {
        self.painter.add(Shape::line(self.points(|_, c| self.hang(c)).collect(), Stroke::new(2.0, color)));
    }
}

/// Where something is set that can be dragged: thicker while the mouse can move it.
pub fn dashes(painter: &Painter, line: &[Pos2], color: Color32, hot: bool) {
    painter.extend(Shape::dashed_line(line, Stroke::new(if hot { 2.5 } else { 1.5 }, color), 5.0, 4.0));
}

/// What the mouse does to a handle on a picture.
pub enum Act<T, S> {
    Nothing,
    /// The settings when it was pressed, and how far it's from there now.
    Move(T, S, Vec2),
    /// A double click puts it back to its default, as on a slider.
    Reset(T),
}

/// What the mouse is on or holds, and what it does to it. Held from the press on, so a quick move
/// can't slip off it or take something else along, and counted from there, so a handle that was
/// stopped at its limit is under the pointer again when that comes back. Shift moves it finely.
pub fn grab<T, S>(ui: &egui::Ui, resp: &Response, now: S, hit: impl Fn(Pos2) -> Option<T>) -> (Option<T>, Act<T, S>)
where
    T: Copy + Send + Sync + 'static,
    S: Copy + Send + Sync + 'static,
{
    let id = resp.id.with("held");
    let (at, origin, fine, twice) = ui.input(|i| {
        let p = &i.pointer;
        (p.interact_pos(), p.press_origin(), i.modifiers.shift, p.button_double_clicked(PointerButton::Primary))
    });
    if resp.drag_started_by(PointerButton::Primary)
        && let Some(p) = origin
    {
        ui.data_mut(|d| d.insert_temp(id, (hit(p), now, p, Vec2::ZERO)));
    }
    if resp.dragged_by(PointerButton::Primary)
        && let Some((Some(what), was, from, by)) = ui.data(|d| d.get_temp::<(Option<T>, S, Pos2, Vec2)>(id))
    {
        let at = at.unwrap_or(from);
        let by = by + (at - from) * if fine { 0.25 } else { 1.0 };
        ui.data_mut(|d| d.insert_temp(id, (Some(what), was, at, by)));
        return (Some(what), Act::Move(what, was, by));
    }
    let on = resp.hover_pos().and_then(hit);
    (on, on.filter(|_| twice).map_or(Act::Nothing, Act::Reset))
}

/// `v` moved `by` this much, between `lo` and `hi` in steps of 0.1. Left as it is if it wasn't.
pub fn moved(v: f32, by: f32, lo: f32, hi: f32) -> f32 {
    if by == 0.0 { v } else { (((v + by) * 10.0).round() / 10.0).clamp(lo, hi) }
}

/// The engines keep `hi` at least 1.2 times `lo`: the one that was moved pushes the other along.
pub fn apart(lo: &mut f32, hi: &mut f32, lo_moved: bool, hi_moved: bool) {
    if lo_moved {
        *hi = hi.max(*lo * 1.2);
    } else if hi_moved {
        *lo = lo.min(*hi / 1.2);
    }
}

/// "+3.0" or "−3.0".
pub fn signed(v: f32, digits: usize) -> String {
    let t = format!("{:.digits$}", v.abs());
    let zero = t.chars().all(|c| "0.".contains(c));
    format!("{}{t}", if zero { "" } else if v < 0.0 { "−" } else { "+" })
}


#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::dsp::{self, Fx, Listen, Params, Part, Slot};
    use crate::{Devices, Page, Saved, shot::Shot};

    /// The window with just this effect in it, open, and noise playing.
    pub fn open(fx: Fx, size: [usize; 2]) -> Shot {
        // Nothing before it that would take the noise away.
        let mut params = Params { denoise: false, gate: false, ..Params::default() };
        params.rack = Default::default();
        params.rack[0] = Some(Slot { id: 7, on: true, fx });
        let devices = Devices { input: "Microphone".into(), output: "CABLE Input".into(), monitor: Some("Headphones".into()), ..Default::default() };
        let saved = Saved { params, devices, ..Saved::default() };
        let mut s = Shot::new(saved, dsp::tests::read_wav("tests/fixtures/pink.wav"), size, true);
        s.app.goto(Page::Fx(7));
        s.run(1.0, vec![]);
        s
    }

    pub fn fx(s: &Shot) -> Fx {
        s.app.saved.params.rack[0].unwrap().fx
    }

    /// Where the middle of this text is.
    pub fn at(s: &Shot, text: &str) -> Pos2 {
        s.find(text).unwrap_or_else(|| panic!("no {text} in view")).center()
    }

    /// Presses at `from` and lets go `by` further on.
    pub fn drag(s: &mut Shot, from: Pos2, by: Vec2) {
        let to = from + by;
        s.act(&format!("drag {},{} {},{}", from.x, from.y, to.x, to.y));
    }

    /// The middle of the leftmost text on the page that is just this: a number on a graph.
    pub fn exactly(s: &Shot, text: &str) -> Pos2 {
        let on_page = s.page();
        let all = s.texts().filter(|t| t.0 == text && on_page.contains(t.1.center()));
        all.map(|t| t.1.center()).min_by(|a, b| a.x.total_cmp(&b.x)).unwrap_or_else(|| panic!("no {text} on a graph"))
    }

    /// The frequency graph on the page and how many points a dB is on it, found by the numbers
    /// beside and under it: `top` is the dB at its upper edge, `tick` a number there is.
    pub fn graph(s: &Shot, top: f32, (tick, db): (&str, f32)) -> (Rect, f32) {
        let (a, b, zero) = (exactly(s, "5k"), exactly(s, "10k"), exactly(s, "0"));
        let width = (b.x - a.x) / 2f32.ln() * 1000f32.ln();
        let left = a.x - width * (5000.0 / spectrum::LO).ln() / 1000f32.ln();
        let per_db = (exactly(s, tick).y - zero.y) / -db;
        (Rect::from_min_max(Pos2::new(left, zero.y - top * per_db), Pos2::new(left + width, a.y - 11.0)), per_db)
    }

    /// Looking at the page, moving the mouse over it, scrolling it and pressing on its graph
    /// without a move leave every setting as it was, at the smallest, a middling and the usual
    /// window. `under` is a number under the graph.
    pub fn looking_changes_nothing(f: Fx, under: &str) {
        let ron = |p: &Params| ron::to_string(p).unwrap();
        for size in [[720, 520], [1000, 700], [1320, 820]] {
            let mut s = open(f, size);
            let was = ron(&s.app.saved.params);
            assert_eq!(fx(&s), f, "{size:?}");
            let (left, y) = (s.page().left() + 20.0, exactly(&s, under).y - 60.0);
            for x in [0.1, 0.3, 0.5, 0.7, 0.9] {
                let x = left + x * (size[0] as f32 - 60.0 - left);
                s.act(&format!("press {x},{y}; wait 0.2; release {x},{y}"));
            }
            for y in (100..size[1]).step_by(40) {
                s.act(&format!("move {},{y}", size[0] * 3 / 5));
            }
            s.act(&format!("move {0},300; scroll {0},300 -6; scroll {0},300 -40", size[0] - 5));
            assert_eq!(ron(&s.app.saved.params), was, "{size:?}");
        }
    }

    /// In a low window the controls scroll, and the graph above them keeps still.
    #[test]
    fn nothing_is_left_to_scroll_at_the_usual_size() {
        let late = dsp::Deess { relative: true, lookahead_ms: 5.0, ..Default::default() };
        let smooth = dsp::Warmth { smooth: true, ..Default::default() };
        for f in [Fx::Deess(late), Fx::Warmth(smooth), Fx::Air(Default::default())] {
            for size in [[1320, 820], [1600, 900], [1920, 1080]] {
                let mut s = open(f, size);
                // The words alone: readings change.
                let words = |s: &Shot| s.texts().filter(|t| s.page().contains(t.1.center()) && !t.0.contains(char::is_numeric)).cloned().collect::<Vec<_>>();
                let was = words(&s);
                // On the scroll bar, where no tooltip opens.
                let at = s.page().right() - 14.0;
                s.act(&format!("move {at},650; scroll {at},650 -40; wait 0.5"));
                assert_eq!(words(&s), was, "{f:?} {size:?}");
            }
            let mut s = open(f, [720, 520]);
            let tick = if matches!(f, Fx::Warmth(_)) { "2nd" } else { "1k" };
            let (graph, controls) = (exactly(&s, tick), at(&s, "How much"));
            let bar = s.page().right() - 14.0;
            s.act(&format!("move {bar},400; scroll {bar},400 -2; wait 0.5"));
            assert_eq!(exactly(&s, tick), graph, "{f:?}");
            assert!(s.find("How much").is_none_or(|r| r.center().y < controls.y - 20.0), "{f:?}: the controls didn't scroll");
        }
    }

    #[test]
    fn the_buttons_play_their_part_only_while_held() {
        let pages = [
            (Fx::Deess(Default::default()), ["Hear S sounds", "Hear what's cut"]),
            (Fx::Warmth(Default::default()), ["Hear what's driven", "Hear what's added"]),
            (Fx::Air(Default::default()), ["Hear the top end", "Hear what's added"]),
        ];
        for (f, buttons) in pages {
            let mut s = open(f, [1320, 820]);
            for (button, part) in buttons.into_iter().zip([Part::Detector, Part::Removed]) {
                let p = at(&s, button);
                s.act(&format!("press {},{}", p.x, p.y));
                assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Fx(7, part), "{button}");
                s.act(&format!("release {},{}", p.x, p.y));
                assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Off, "{button}");
            }
        }
    }
}
