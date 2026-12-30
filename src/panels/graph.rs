//! What the pages with a graph over their controls share: room for the graph, its scales and
//! colours, the curve from level in to level out, the last seconds, the legend under it, and rows
//! for the controls, which scroll by themselves.

use super::{Heard, TRACE, Trace, spectrum};
use crate::frame::{self, Fit};
use crate::graphs::band_fill;
use crate::ui::{self, Mark};
use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rangef, Rect, Response, Sense, Shape, Stroke, Vec2};
use std::sync::Arc;

/// Room for the numbers at the right of a graph and under it. None stand on a line.
pub const BESIDE: f32 = 34.0;
pub const UNDER: f32 = 20.0;
/// Between two graphs side by side.
pub const GAP: f32 = 16.0;

/// How low the graph's lower edge was, and what everything under it needs with its folding parts closed.
#[derive(Clone, Copy)]
struct Room {
    bottom: f32,
    needs: f32,
}

fn room_id() -> Id {
    Id::unique("graph room")
}

/// The place for a page's graph and its numbers: as high as what's under it leaves.
pub fn room(ui: &mut egui::Ui) -> Rect {
    let fit = Fit::of(ui);
    ui.spacing_mut().item_spacing.y = fit.gap();
    let needs = ui.data(|d| d.get_temp::<Room>(room_id())).map_or(300.0, |r| r.needs);
    let height = (ui.available_height() - needs).max(if fit.low { 128.0 } else { 150.0 }).floor();
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    ui.data_mut(|d| d.insert_temp(room_id(), Room { bottom: all.bottom(), needs }));
    all
}

/// The controls under the graph. They scroll where the window is too low for all of them, or where
/// one folds out, and the graph stays.
pub fn controls<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let top = ui.cursor().top();
    ui.data_mut(|d| d.insert_temp(ui::folded_out(), 0.0f32));
    let (content, r) = frame::scroll(ui, |ui| {
        let r = add(ui);
        (ui.min_rect().height(), r)
    });
    if let Some(old) = ui.data(|d| d.get_temp::<Room>(room_id())) {
        let needs = top + content - ui.data(|d| d.get_temp(ui::folded_out())).unwrap_or(0.0) - old.bottom;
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

/// The left one square, for a curve.
pub fn square(room: Rect) -> (Rect, Rect) {
    split(room, (room.height() - UNDER).min(room.width() * 0.45))
}

/// What the colours mean, and at the right end live numbers: a name and a slot this wide with its
/// value at the right, so nothing moves as they change. An empty value leaves its place empty.
/// Where they don't fit beside the last of the names they get a line of their own. What has no name
/// is a text, at the left of its slot, or of that line.
pub fn legend(ui: &mut egui::Ui, keys: &[(Mark, Color32, &str)], live: &[(&str, f32, String)]) {
    let p = ui::pal(ui);
    let font = FontId::proportional(12.0);
    let painter = ui.painter().clone();
    let long = |text: &str| painter.layout_no_wrap(text.into(), font.clone(), p.text2).size().x;
    let name = |n: &str| if n.is_empty() { 0.0 } else { long(n) + 6.0 };
    let numbers = live.iter().map(|l| name(l.0) + l.1 + GAP).sum::<f32>() - GAP;
    ui.add_space(-4.0);
    let width = ui.available_width();
    // How far the last row of names goes: they wrap one by one.
    let marks = keys.iter().fold(0.0, |x, k| {
        let long = if k.0 == Mark::Fill { 18.0 } else { 22.0 } + long(k.2);
        if x + long > width { long + GAP } else { x + long + GAP }
    });
    ui::legend(ui, keys);
    if live.is_empty() {
        return;
    }
    let under = marks + numbers > width;
    let line = if under {
        ui.add_space(4.0 - ui.spacing().item_spacing.y);
        ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover()).0
    } else {
        let end = Pos2::new(ui.min_rect().left() + width, ui.min_rect().bottom());
        Rect::from_min_max(end - Vec2::new(width, 18.0), end)
    };
    let mut x = (line.right() - numbers).max(line.left());
    for (n, slot, value) in live {
        let of = Rect::from_x_y_ranges(x + name(n)..=x + name(n) + slot, line.y_range());
        if n.is_empty() {
            ui::line_at(ui, if under { of.with_min_x(line.left()) } else { of }, Align2::LEFT_CENTER, value, font.clone(), p.text);
        } else if !value.is_empty() {
            ui::line_at(ui, line.with_min_x(x), Align2::LEFT_CENTER, *n, font.clone(), p.text2);
            ui::line_at(ui, of, Align2::RIGHT_CENTER, value, font.clone(), p.text);
        }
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

/// A check box in such a row, with what it does in numbers at the right end.
pub fn check(ui: &mut egui::Ui, on: &mut bool, label: &str, value: &str) -> Response {
    line(ui, |ui| {
        let row = ui.max_rect();
        let resp = ui::check(ui, on, label);
        let (font, color) = (FontId::proportional(14.0), ui::pal(ui).text2);
        // Left out where the column is too narrow for both.
        if resp.rect.right() + 8.0 + ui.painter().layout_no_wrap(value.into(), font.clone(), color).size().x <= row.right() {
            ui::line_at(ui, row, Align2::RIGHT_CENTER, value, font, color);
        }
        resp
    })
}

/// One choice of a few under its name, as wide as the column.
pub fn choice<T: Copy + PartialEq>(ui: &mut egui::Ui, name: &str, val: &mut T, choices: &[(T, &str, &str)]) {
    let top = ui.cursor().min;
    ui.label(name);
    ui::choice_with(ui, val, choices, true);
    ui::spot(ui, name, Rect::from_min_max(top, Pos2::new(ui.max_rect().right(), ui.min_rect().bottom())));
}

/// The colours of the sound before and after a step, on or off, for a legend or a line.
pub fn before_after(ui: &egui::Ui, on: bool) -> (Color32, Color32) {
    let p = ui::pal(ui);
    (p.text4, if on { p.accent } else { p.text3 })
}

/// The same two as large as a graph fills them: calmer, and covering what's under them.
pub fn fills(ui: &egui::Ui, on: bool) -> (Color32, Color32) {
    let p = ui::pal(ui);
    let before = p.graph.blend(p.text4.gamma_multiply(0.5));
    (before, before.blend(if on { p.accent.gamma_multiply(0.6) } else { p.text4.gamma_multiply(0.7) }))
}

/// The colour of a line that shows what a step does.
pub fn acts(ui: &egui::Ui, on: bool) -> Color32 {
    let p = ui::pal(ui);
    if on { p.accent } else { p.text3 }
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
    for (y, db) in ticks {
        painter.hline(rect.x_range(), y, Stroke::new(1.0, ui::pal(ui).grid));
        beside(ui, rect, y, db);
    }
}

fn beside(ui: &egui::Ui, rect: Rect, y: f32, db: f32) {
    number(ui, Pos2::new(rect.right() + BESIDE, y.clamp(rect.top() + 6.0, rect.bottom() - 6.0)), Align2::RIGHT_CENTER, signed(db, 0));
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
    painter.rect(r, 4.0, pal.flyout, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
    painter.galley(r.min + Vec2::new(6.0, 3.0), text, pal.text);
}

/// Where something is set that can be dragged: thicker while the mouse can move it.
pub fn dashes(painter: &Painter, line: &[Pos2], color: Color32, hot: bool) {
    painter.extend(Shape::dashed_line(line, Stroke::new(if hot { 2.5 } else { 1.5 }, color), 5.0, 4.0));
}

/// "+3.0" or "−3.0".
pub fn signed(v: f32, digits: usize) -> String {
    let t = format!("{:.digits$}", v.abs());
    let zero = t.chars().all(|c| "0.".contains(c));
    format!("{}{t}", if zero { "" } else if v < 0.0 { "−" } else { "+" })
}

/// Moves a setting by as far as the pointer went since the press (Shift: finer), wherever that
/// was, so it never jumps. `along` picks the direction, `per_px` is how much a point is.
pub fn pull(ui: &egui::Ui, resp: &Response, along: impl Fn(Vec2) -> f32, per_px: f32, value: &mut f32, min: f32, max: f32) {
    let Some(went) = resp.total_drag_delta().map(along) else { return };
    let id = resp.id.with("pull");
    let (mut exact, last) = ui.data(|d| d.get_temp(id)).filter(|_| !resp.drag_started()).unwrap_or((*value, 0.0));
    if went != last {
        exact += (went - last) * per_px * if ui.input(|i| i.modifiers.shift) { 0.25 } else { 1.0 };
        *value = ((exact * 10.0).round() / 10.0).clamp(min, max);
    }
    ui.data_mut(|d| d.insert_temp(id, (exact, went)));
}

/// A graph of level in (across) to level out (up), both on the same scale, dB.
pub struct Plot {
    pub rect: Rect,
    range: Rangef,
}

impl Plot {
    /// In this room, with some of it for the numbers.
    pub fn new(room: Rect, range: Rangef) -> Self {
        Self { rect: room.with_max_y(room.bottom() - UNDER), range }
    }

    /// Its grid and `curve`, which is worked out again when `key` (the settings it comes from)
    /// changes or the graph moves. Grey while not `on`.
    pub fn paint<K>(&self, ui: &egui::Ui, step: f32, on: bool, key: K, curve: impl Fn(f32) -> f32)
    where
        K: PartialEq + Clone + Send + Sync + 'static,
    {
        let (p, r, range) = (ui::pal(ui), self.rect, self.range);
        let painter = plot(ui, r);
        let every = if step / range.span() * r.width() < 34.0 { 2 } else { 1 };
        let first = (range.min / step).floor() as i32 + 1;
        for k in (first..).take_while(|k| step * (*k as f32) < range.max) {
            let at = self.at(step * k as f32, step * k as f32);
            painter.vline(at.x, r.y_range(), Stroke::new(1.0, p.grid));
            painter.hline(r.x_range(), at.y, Stroke::new(1.0, p.grid));
            if k % every == 0 {
                number(ui, Pos2::new(at.x, r.bottom() + 11.0), Align2::CENTER_CENTER, signed(step * k as f32, 0));
            }
        }
        // Unchanged sound.
        painter.extend(Shape::dashed_line(&[r.left_bottom(), r.right_top()], Stroke::new(1.0, p.text4), 3.0, 3.0));
        let line = once(ui, "level in to level out", (r, key), || {
            (0..=r.width() as usize).map(|k| range.min + range.span() * k as f32 / r.width()).map(|i| self.at(i, curve(i))).collect::<Vec<_>>()
        });
        painter.add(Shape::line(line.to_vec(), Stroke::new(2.0, acts(ui, on))));
    }

    pub fn at(&self, i: f32, o: f32) -> Pos2 {
        let part = |v: f32| ((v - self.range.min) / self.range.span()).clamp(0.0, 1.0);
        Pos2::new(self.rect.left() + self.rect.width() * part(i), self.rect.bottom() - self.rect.height() * part(o))
    }

    /// The level in at this place.
    pub fn level(&self, at: Pos2) -> f32 {
        self.range.min + self.range.span() * (at.x - self.rect.left()) / self.rect.width()
    }

    pub fn vline(&self, ui: &egui::Ui, i: f32, color: Color32, hot: bool) {
        let x = self.at(i, 0.0).x;
        dashes(&ui.painter_at(self.rect), &[Pos2::new(x, self.rect.top()), Pos2::new(x, self.rect.bottom())], color, hot);
    }

    /// The sound right now. Small, or it looks like something to drag.
    pub fn dot(&self, ui: &egui::Ui, i: f32, o: f32, color: Color32) {
        ui.painter_at(self.rect).circle_filled(self.at(i, o), 4.0, color);
    }

    /// Something to drag, over everything else.
    pub fn handle(&self, ui: &egui::Ui, at: Pos2, on: bool, hot: bool) {
        let p = ui::pal(ui);
        ui.painter_at(self.rect).circle(at, if hot { 6.5 } else { 5.0 }, if on { p.accent } else { p.text3 }, Stroke::new(2.0, p.text));
    }
}

/// The last seconds of a step: levels from `lo` up to 0 dB over time, and in a lane of its own on
/// top how far they were turned up or down.
pub struct Past<'a> {
    trace: &'a Trace,
    pub plot: Rect,
    /// The part of it for the levels.
    pub levels: Rect,
    lo: f32,
    /// The lane ends here, a bit over the levels, or a line at their 0 dB would lie on its end. It
    /// goes from this far up to this far down, dB. There is none if both are 0.
    lane: f32,
    up: f32,
    down: f32,
}

impl<'a> Past<'a> {
    pub fn new(room: Rect, trace: &'a Trace, lo: f32, up: f32, down: f32) -> Self {
        let plot = Rect::from_min_max(room.min, room.max - Vec2::new(BESIDE, UNDER));
        let (lane, gap) = if up + down > 0.0 { ((plot.height() * 0.24).round(), 8.0) } else { (0.0, 0.0) };
        Self { trace, plot, levels: plot.with_min_y(plot.top() + lane + gap), lo, lane: plot.top() + lane, up, down }
    }

    /// The graph without any sound yet: its scales, and the time under it.
    pub fn paint(&self, ui: &egui::Ui) -> Painter {
        let (p, r) = (ui::pal(ui), self.plot);
        let painter = plot(ui, r);
        for (ago, text, align) in [(6, "6 s ago", Align2::LEFT_CENTER), (4, "4 s", Align2::CENTER_CENTER), (2, "2 s", Align2::CENTER_CENTER), (0, "now", Align2::RIGHT_CENTER)] {
            let x = r.right() - r.width() * (100 * ago) as f32 / TRACE as f32;
            if align == Align2::CENTER_CENTER {
                painter.vline(x, r.y_range(), Stroke::new(1.0, p.grid));
            }
            number(ui, Pos2::new(x, r.bottom() + 11.0), align, text);
        }
        let step = if r.height() > 190.0 { 12.0 } else { 24.0 };
        db_lines(ui, &painter, r, (1..).map(|k| -step * k as f32).take_while(|db| *db > self.lo + 1.0).map(|db| (self.y(db), db)));
        if self.up + self.down > 0.0 {
            painter.hline(r.x_range(), self.lane, Stroke::new(1.0, p.text4));
            for (y, db) in self.lane_marks() {
                painter.hline(r.x_range(), self.hang(db), Stroke::new(1.0, p.grid));
                beside(ui, r, y, db);
            }
        }
        painter
    }

    /// The lane's numbers and where they stand, those that say the most first and none on another:
    /// where nothing is turned up or down, its end, and what else there's room for.
    fn lane_marks(&self) -> Vec<(f32, f32)> {
        let mut marks: Vec<(f32, f32)> = Vec::new();
        for db in [0.0, -self.down, self.up, -self.down / 2.0] {
            let y = self.hang(db).clamp(self.plot.top() + 6.0, self.lane - 4.0);
            if marks.iter().all(|m| (m.0 - y).abs() > 11.0) {
                marks.push((y, db));
            }
        }
        marks
    }

    pub fn x(&self, frame: u64) -> f32 {
        let now = self.trace.v.back().map_or(frame, |h| h.frame);
        self.plot.right() - self.plot.width() * now.saturating_sub(frame) as f32 / TRACE as f32
    }

    /// A level under the scale lies just under the graph, so silence draws no line along its edge.
    pub fn y(&self, db: f32) -> f32 {
        self.levels.bottom() + if db > self.lo { -self.levels.height() * (1.0 - db / self.lo).min(1.0) } else { 2.0 }
    }

    /// Where the lane has this change.
    fn hang(&self, db: f32) -> f32 {
        self.plot.top() + 1.0 + (self.lane - self.plot.top() - 1.0) * ((self.up - db) / (self.up + self.down)).clamp(0.0, 1.0)
    }

    /// A line for each stretch without a gap: while the page wasn't on screen nobody measured.
    fn runs(&self, y: impl Fn(&Heard) -> f32) -> Vec<Vec<Pos2>> {
        let (mut runs, mut last) = (vec![], None);
        for h in &self.trace.v {
            if last.is_none_or(|l| h.frame > l + 20) {
                runs.push(vec![]);
            }
            last = Some(h.frame);
            runs.last_mut().unwrap().push(Pos2::new(self.x(h.frame), y(h)));
        }
        runs
    }

    /// One of the levels at each moment, filled up to it.
    pub fn fill(&self, painter: &Painter, of: impl Fn(&Heard) -> f32, color: Color32) {
        for edge in self.runs(|h| self.y(of(h))) {
            painter.add(band_fill(edge.iter().map(|&p| (p, Pos2::new(p.x, self.plot.bottom()))), color));
            painter.add(Shape::line(edge, Stroke::new(1.0, color))); // smooths it
        }
    }

    /// The same as a line.
    pub fn line(&self, painter: &Painter, of: impl Fn(&Heard) -> f32, color: Color32) {
        painter.extend(self.runs(|h| self.y(of(h))).into_iter().map(|run| Shape::line(run, Stroke::new(1.5, color))));
    }

    /// All of a step that turns sound down: the level before and after, and the change between them
    /// in its lane. Grey while it's off.
    pub fn sound(&self, ui: &egui::Ui) -> Painter {
        let (p, painter, on) = (ui::pal(ui), self.paint(ui), !self.trace.off);
        let (before, after) = fills(ui, on);
        self.fill(&painter, |h| h.level, before);
        self.fill(&painter, |h| h.after, after);
        let color = if on { p.text } else { p.text4 };
        painter.extend(self.runs(|h| self.hang(h.change)).into_iter().map(|run| Shape::line(run, Stroke::new(2.0, color))));
        painter
    }

    /// A drag up or down anywhere on it moves `value`, a level that is a dashed line across it.
    /// True while the mouse can.
    pub fn pull(&self, ui: &egui::Ui, value: &mut f32, min: f32, max: f32, about: &str) -> bool {
        let resp = ui.interact(self.plot, ui.scope_id().with("past"), Sense::drag()).on_hover_cursor(CursorIcon::ResizeVertical);
        pull(ui, &resp, |v| v.y, self.lo / self.levels.height(), value, min, max);
        spot(ui, "past", self.levels);
        let hot = resp.hovered() || resp.dragged();
        // On the line its level is written, the help would lie on it.
        if resp.hover_pos().is_none_or(|at| (at.y - self.y(*value)).abs() > 8.0) {
            resp.on_hover_text(about);
        }
        hot
    }

    /// That line, with what it's at while the mouse can move it.
    pub fn level_line(&self, ui: &egui::Ui, painter: &Painter, db: f32, hot: bool, text: impl FnOnce() -> String) {
        let (p, y) = (ui::pal(ui), self.y(db).min(self.plot.bottom() - 1.0));
        dashes(painter, &[Pos2::new(self.plot.left(), y), Pos2::new(self.plot.right(), y)], if self.trace.off { p.text3 } else { p.text }, hot);
        if hot {
            tag(painter, self.levels, p, Pos2::new(self.levels.center().x, y), text());
        }
    }
}

/// Where something is on screen, for the tests' mouse.
pub fn spot(_ui: &egui::Ui, _name: &'static str, _r: Rect) {
    #[cfg(test)]
    _ui.data_mut(|d| d.insert_temp(Id::unique(("graph spot", _name)), _r));
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::dsp::{self, FxKind, Params, Slot};
    use crate::{Page, shot::Shot};

    pub fn spot(s: &Shot, name: &str) -> Rect {
        s.ctx.data(|d| d.get_temp(Id::unique(("graph spot", name)))).unwrap_or_else(|| panic!("no {name} on screen"))
    }

    fn pages(size: [usize; 2]) -> impl Iterator<Item = (Page, &'static str, Shot)> {
        [(Page::Gate, "More"), (Page::Fx(1), "More"), (Page::Limiter, "Working on every word")].into_iter().map(move |(page, last)| {
            let mut p = Params { gate: true, ..Params::default() };
            p.rack = Default::default();
            p.rack[0] = Some(Slot { id: 1, on: true, fx: FxKind::Comp.new() });
            let mut s = crate::panels::gate::tests::open(page, p, dsp::tests::read_wav("tests/fixtures/pink.wav"), size);
            // Set up, or a card above the page asks for it.
            s.app.saved.devices.input = "Microphone".into();
            s.app.saved.devices.output = "CABLE Input".into();
            s.run(0.5, vec![]);
            (page, last, s)
        })
    }

    #[test]
    fn the_graphs_take_the_room_the_controls_leave() {
        for (page, last, mut s) in pages([1320, 820]) {
            let (all, before) = (s.page(), spot(&s, "curve"));
            let end = s.find(last).unwrap_or_else(|| panic!("{page:?} has to be scrolled"));
            assert!(before.height() > 200.0, "{page:?}: {before:?}");
            assert!(all.bottom() - end.bottom() < 60.0, "{page:?} leaves a hole: {end:?} of {all:?}");
            if last == "More" {
                s.act(&format!("click {},{}; wait 0.6", end.center().x, end.center().y));
                assert_ne!(s.find(last), Some(end), "{page:?}: it opens and scrolls into view");
                assert_eq!(spot(&s, "curve"), before, "{page:?} moves under the mouse");
            }
        }
    }

    /// Off there are no numbers, but nothing takes their place.
    #[test]
    fn switching_a_step_off_moves_nothing() {
        for size in [[1320, 820], [1000, 700]] {
            for (page, _, mut s) in pages(size) {
                let was = spot(&s, "curve");
                s.app.saved.params.gate = false;
                s.app.saved.params.rack[0].as_mut().unwrap().on = false;
                s.run(0.5, vec![]);
                assert_eq!(spot(&s, "curve"), was, "{page:?} at {size:?}");
            }
        }
    }

    /// While the page wasn't on screen nobody measured: a gap, not a slope over it.
    #[test]
    fn a_gap_in_the_history_stays_one() {
        let mut t = Trace::default();
        for f in (0..100).step_by(3).chain((140..200).step_by(3)) {
            t.push(1, f, -20.0, -3.0, -23.0);
        }
        let past = Past::new(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 300.0)), &t, -60.0, 0.0, 12.0);
        assert_eq!(past.runs(|h| past.y(h.level)).iter().map(Vec::len).collect::<Vec<_>>(), [34, 20]);
    }

    /// An effect that's compared has an empty meter, and that's not a sound at 0 dB.
    #[test]
    fn comparing_leaves_no_block_in_the_history() {
        for kind in [FxKind::Deess, FxKind::Comp] {
            let mut p = Params { rack: Default::default(), ..Params::default() };
            p.rack[0] = Some(Slot { id: 1, on: true, fx: kind.new() });
            let mut s = crate::panels::gate::tests::open(Page::Fx(1), p, dsp::tests::read_wav("tests/fixtures/pink.wav"), [1320, 820]);
            let first = s.app.trace.v[0].frame;
            let at = s.find("Hold to compare").unwrap().center();
            s.act(&format!("press {0},{1}; wait 1; release {0},{1}; wait 0.3", at.x, at.y));
            let v = &s.app.trace.v;
            assert!(v[0].frame == first && v.iter().any(|h| h.level == -120.0) && v.iter().all(|h| h.level < -1.0), "{kind:?}");
        }
    }

    /// The lane says where nothing is turned up or down, and no number stands on another.
    #[test]
    fn the_lanes_numbers_stay_apart() {
        let t = Trace::default();
        for (up, down) in [(0.0, 6.0), (0.0, 24.0), (6.0, 12.0), (24.0, 12.0), (60.0, 12.0), (6.0, 60.0)] {
            for height in [120.0, 200.0, 360.0, 800.0] {
                let past = Past::new(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, height)), &t, -60.0, up, down);
                let marks = past.lane_marks();
                assert!(marks[0].1 == 0.0 && marks.iter().all(|m| m.0 < past.levels.top() - 8.0), "{up} {down} {height}: {marks:?}");
                assert!(marks.iter().enumerate().all(|(i, a)| marks[..i].iter().all(|b| (a.0 - b.0).abs() > 11.0)), "{marks:?}");
            }
        }
    }

    /// Beside the last of the names where they fit, else on a line of their own.
    #[test]
    fn the_numbers_use_the_room_beside_the_names() {
        let rows = |width: f32| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 200.0))), ..Default::default() };
            let keys = [(Mark::Fill, Color32::RED, "The first name"), (Mark::Line, Color32::RED, "The second name")];
            let mut out = egui::Context::default().run_ui(input, |ui| legend(ui, &keys, &[("Now", 52.0, "1 dB".into())]));
            out.textures_delta.clear(); // nothing paints here; dropped unread it panics in a debug build
            let y = |text: &str| {
                let of = |s: &egui::epaint::ClippedShape| if let Shape::Text(t) = &s.shape { (t.galley.text() == text).then_some(t.pos.y) } else { None };
                out.shapes.iter().find_map(of).unwrap()
            };
            let (first, second, now) = (y("The first name"), y("The second name"), y("Now"));
            (second > first + 9.0, now > second + 9.0)
        };
        assert_eq!([600.0, 220.0, 130.0].map(rows), [(false, false), (true, false), (true, true)]);
    }

    #[test]
    fn the_graphs_stay_while_the_controls_scroll() {
        for (page, last, mut s) in pages([720, 520]) {
            let (all, curve, first) = (s.page(), spot(&s, "curve"), s.find("Before").unwrap());
            assert!(s.find(last).is_none() && curve.height() > 100.0, "{page:?}: {curve:?}");
            for _ in 0..30 {
                s.act(&format!("scroll {},{} -1", all.center().x, all.bottom() - 30.0));
            }
            assert!(s.find(last).is_some(), "{page:?} has no end");
            assert_eq!((spot(&s, "curve"), s.find("Before").unwrap()), (curve, first), "{page:?}");
        }
    }
}
