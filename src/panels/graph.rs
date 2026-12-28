//! What the pages that turn sound down share: the curve and the last seconds side by side, with
//! their numbers beside and under them, over controls that scroll by themselves.

use super::TRACE;
use crate::frame::{self, Fit};
use crate::graphs::band_fill;
use crate::ui::{self, Mark};
use eframe::egui::{self, Align2, Color32, FontId, Id, Painter, Pos2, Rangef, Rect, Response, Sense, Shape, Stroke, Vec2};
use std::sync::Arc;

/// Room for the numbers at the right of a graph and under it. None stand on a line.
pub const BESIDE: f32 = 34.0;
pub const UNDER: f32 = 20.0;

/// How low the graphs' lower edge was, and what everything under it needs.
#[derive(Clone, Copy)]
struct Room {
    bottom: f32,
    needs: f32,
}

fn room() -> Id {
    Id::unique("graph room")
}

/// Where the two graphs go: a square and the rest beside it, as high as the controls leave them,
/// and no higher than `most`.
pub fn pair(ui: &mut egui::Ui, most: f32) -> (Rect, Rect) {
    let fit = Fit::of(ui);
    ui.spacing_mut().item_spacing.y = fit.gap();
    let needs = ui.data(|d| d.get_temp::<Room>(room())).map_or(300.0, |r| r.needs);
    let height = (ui.available_height() - needs).min(most).max(if fit.low { 128.0 } else { 150.0 }).floor();
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    ui.data_mut(|d| d.insert_temp(room(), Room { bottom: all.bottom(), needs }));
    let side = (height - UNDER).min(all.width() * 0.45);
    (all.with_max_x(all.left() + side), all.with_min_x(all.left() + side + 16.0))
}

/// What the colours mean, and at the right end live numbers: a name and a slot with its value at
/// the right, so nothing moves as they change. Without a name the text starts at the left of its
/// slot. In a narrow window the numbers get a line of their own.
pub fn legend(ui: &mut egui::Ui, keys: &[(Mark, Color32, &str)], live: &[(&str, f32, String)]) {
    const GAP: f32 = 16.0;
    let p = ui::pal(ui);
    let font = FontId::proportional(12.0);
    let painter = ui.painter().clone();
    let long = |text: &str| painter.layout_no_wrap(text.into(), font.clone(), p.text2).size().x;
    let name = |n: &str| if n.is_empty() { 0.0 } else { long(n) + 6.0 };
    let marks: f32 = keys.iter().map(|k| 22.0 + long(k.2) + GAP).sum();
    let numbers = live.iter().map(|l| name(l.0) + l.1 + GAP).sum::<f32>() - GAP;
    ui.add_space(-4.0);
    let top = ui.cursor().top();
    ui::legend(ui, keys);
    if live.is_empty() {
        return;
    }
    let width = ui.available_width();
    let line = if marks + numbers <= width {
        let left = ui.min_rect().left();
        Rect::from_min_size(Pos2::new(left + width - numbers, top), Vec2::new(numbers, 18.0))
    } else {
        ui.add_space(4.0 - ui.spacing().item_spacing.y);
        ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover()).0
    };
    let mut x = line.left();
    for (n, slot, value) in live {
        let of = line.with_min_x(x);
        ui::line_at(ui, of, Align2::LEFT_CENTER, *n, font.clone(), p.text2);
        let of = Rect::from_x_y_ranges(x + name(n)..=x + name(n) + slot, line.y_range());
        ui::line_at(ui, of, if n.is_empty() { Align2::LEFT_CENTER } else { Align2::RIGHT_CENTER }, value, font.clone(), p.text);
        x = of.right() + GAP;
    }
}

/// The controls under the graphs. They scroll where the window is too low for all of them.
pub fn controls(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let top = ui.cursor().top();
    let content = frame::scroll(ui, |ui| {
        add(ui);
        ui.min_rect().height()
    });
    let Some(old) = ui.data(|d| d.get_temp::<Room>(room())) else { return };
    let needs = top + content - old.bottom;
    if (needs - old.needs).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(room(), Room { needs, ..old }));
        ui.ctx().request_discard("the graphs take what the controls leave");
    }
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
        ui::line_at(ui, row, Align2::RIGHT_CENTER, value, FontId::proportional(14.0), ui::pal(ui).text2);
        resp
    })
}

/// One choice of a few under its name, as wide as the column.
pub fn choice<T: Copy + PartialEq>(ui: &mut egui::Ui, name: &str, val: &mut T, choices: &[(T, &str, &str)]) {
    let top = ui.cursor().min;
    ui::caption(ui, name);
    ui::choice_with(ui, val, choices, true);
    ui::spot(ui, name, Rect::from_min_max(top, Pos2::new(ui.max_rect().right(), ui.min_rect().bottom())));
}

/// "−12", "0", "+6"
pub fn tick(db: f32) -> String {
    let sign = if db < 0.0 { "−" } else if db > 0.0 { "+" } else { "" };
    format!("{sign}{:.0}", db.abs())
}

pub fn number(ui: &egui::Ui, at: Pos2, align: Align2, text: impl ToString) {
    ui.painter().text(at, align, text, FontId::proportional(11.0), ui::pal(ui).text2);
}

/// What a drag here changes, on a scrap of background, off the edge it's near.
pub fn tag(ui: &egui::Ui, area: Rect, at: Pos2, text: String) {
    let p = ui::pal(ui);
    let painter = ui.painter_at(area);
    let words = painter.layout_no_wrap(text, FontId::proportional(12.0), p.text);
    let (dx, align) = if at.x > area.center().x { (-12.0, Align2::RIGHT_BOTTOM) } else { (12.0, Align2::LEFT_BOTTOM) };
    let r = align.anchor_size(Pos2::new(at.x + dx, (at.y - 8.0).max(area.top() + 20.0)), words.size());
    painter.rect_filled(r.expand2(Vec2::new(4.0, 1.0)), 3.0, p.graph.gamma_multiply(0.85));
    painter.galley(r.min, words, p.text);
}

/// Where something is set, which can be dragged: thicker while the mouse can move it.
pub fn dashes(painter: &Painter, ends: [Pos2; 2], color: Color32, hot: bool) {
    painter.extend(Shape::dashed_line(&ends, Stroke::new(if hot { 2.5 } else { 1.5 }, color), 5.0, 4.0));
}

/// The colours of the sound before and after, on or off.
pub fn before_after(ui: &egui::Ui, on: bool) -> (Color32, Color32) {
    let p = ui::pal(ui);
    (p.text4, if on { p.accent } else { p.text3 })
}

/// A graph of level in (across) to level out (up), both on the same scale, dB.
pub struct Plot {
    pub rect: Rect,
    range: Rangef,
}

type Drawn = Arc<(Rect, Vec<f32>, Vec<Pos2>)>;

impl Plot {
    /// In this room, with some of it for the numbers.
    pub fn new(room: Rect, range: Rangef) -> Self {
        Self { rect: room.with_max_y(room.bottom() - UNDER), range }
    }

    /// Its grid and `curve`, which is worked out again when `key` (the settings it comes from)
    /// changes or the graph moves. Grey while not `on`.
    pub fn paint(&self, ui: &egui::Ui, step: f32, on: bool, key: &[f32], curve: impl Fn(f32) -> f32) {
        let (p, r, range) = (ui::pal(ui), self.rect, self.range);
        let painter = ui.painter_at(r);
        painter.rect_filled(r, 4.0, p.graph);
        let every = if step / range.span() * r.width() < 34.0 { 2 } else { 1 };
        let first = (range.min / step).floor() as i32 + 1;
        for k in (first..).take_while(|k| step * (*k as f32) < range.max) {
            let at = self.at(step * k as f32, step * k as f32);
            painter.vline(at.x, r.y_range(), Stroke::new(1.0, p.grid));
            painter.hline(r.x_range(), at.y, Stroke::new(1.0, p.grid));
            if k % every == 0 {
                number(ui, Pos2::new(at.x, r.bottom() + 11.0), Align2::CENTER_CENTER, tick(step * k as f32));
            }
        }
        number(ui, r.right_bottom() + Vec2::new(0.0, 11.0), Align2::RIGHT_CENTER, "in");
        // Unchanged sound.
        painter.extend(Shape::dashed_line(&[r.left_bottom(), r.right_top()], Stroke::new(1.0, p.text4), 3.0, 3.0));
        let id = ui.scope_id().with("drawn curve");
        let old = ui.data(|d| d.get_temp::<Drawn>(id)).filter(|c| c.0 == r && c.1 == key);
        let drawn = old.unwrap_or_else(|| {
            let points = (0..=r.width() as usize).map(|k| range.min + range.span() * k as f32 / r.width()).map(|i| self.at(i, curve(i))).collect();
            let new = Arc::new((r, key.to_vec(), points));
            ui.data_mut(|d| d.insert_temp(id, new.clone()));
            new
        });
        painter.add(Shape::line(drawn.2.clone(), Stroke::new(2.5, before_after(ui, on).1)));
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
        dashes(&ui.painter_at(self.rect), [Pos2::new(x, self.rect.top()), Pos2::new(x, self.rect.bottom())], color, hot);
    }

    /// The sound right now.
    pub fn dot(&self, ui: &egui::Ui, i: f32, o: f32, color: Color32) {
        ui.painter_at(self.rect).circle(self.at(i, o), 5.0, color, Stroke::new(2.0, ui::pal(ui).text));
    }
}

/// The last seconds: the level before and after, and in a lane of its own on top how far it was
/// turned down between them.
pub struct Past {
    room: Rect,
    pub plot: Rect,
    /// The part of it that goes from `lo` up to 0 dB.
    pub levels: Rect,
    lo: f32,
    /// The lane goes from this far up to this far down, dB; no lane if both are 0.
    up: f32,
    down: f32,
}

impl Past {
    pub fn new(room: Rect, lo: f32, up: f32, down: f32) -> Self {
        let plot = Rect::from_min_max(room.min, room.max - Vec2::new(BESIDE, UNDER));
        let lane = if up + down > 0.0 { (plot.height() * 0.24).round() } else { 0.0 };
        Self { room, plot, levels: plot.with_min_y(plot.top() + lane), lo, up, down }
    }

    pub fn y(&self, db: f32) -> f32 {
        self.levels.bottom() - self.levels.height() * (1.0 - db / self.lo).clamp(0.0, 1.0)
    }

    /// Where the lane has this change.
    fn hang(&self, db: f32) -> f32 {
        self.plot.top() + (self.levels.top() - self.plot.top()) * ((self.up - db) / (self.up + self.down)).clamp(0.0, 1.0)
    }

    /// `sound`: audio frame, level before, change and level after. `line` is a threshold on the
    /// levels, and whether the mouse can move it now.
    pub fn paint(&self, ui: &egui::Ui, sound: impl Iterator<Item = (u64, f32, f32, f32)> + Clone, line: Option<(f32, bool)>, on: bool) {
        let (p, r) = (ui::pal(ui), self.plot);
        let painter = ui.painter_at(r);
        let grid = Stroke::new(1.0, p.grid);
        painter.rect_filled(r, 4.0, p.graph);
        let big = r.height() > 190.0;
        let beside = |y: f32, db: f32| {
            painter.hline(r.x_range(), y, grid);
            number(ui, Pos2::new(self.room.right(), y.max(r.top() + 6.0)), Align2::RIGHT_CENTER, tick(db));
        };
        let step = if big { 12.0 } else { 24.0 };
        for db in (1..).map(|k| -step * k as f32).take_while(|db| *db > self.lo + 1.0) {
            beside(self.y(db), db);
        }
        for (part, word, align) in [(0.0, "6 s ago", Align2::LEFT_CENTER), (1.0 / 3.0, "4 s", Align2::CENTER_CENTER), (2.0 / 3.0, "2 s", Align2::CENTER_CENTER), (1.0, "now", Align2::RIGHT_CENTER)] {
            number(ui, Pos2::new(r.left() + r.width() * part, r.bottom() + 11.0), align, word);
        }
        let lane = self.up + self.down > 0.0;
        if lane {
            beside(r.top(), self.up);
            beside(self.levels.top(), -self.down);
            let half = if self.up > 0.0 { 0.0 } else { -self.down / 2.0 };
            let y = self.hang(half);
            // Its number only where it stands clear of the other two.
            if (y - r.top() - 6.0).min(self.levels.top() - y) > 11.0 {
                beside(y, half);
            } else {
                painter.hline(r.x_range(), y, grid);
            }
            painter.hline(r.x_range(), self.levels.top(), Stroke::new(1.0, p.text4));
        }
        if let Some((now, ..)) = sound.clone().last() {
            let x = |t: u64| r.right() - r.width() * (now - t) as f32 / TRACE as f32;
            let (before, after) = before_after(ui, on);
            painter.add(band_fill(sound.clone().map(|(t, i, ..)| (Pos2::new(x(t), self.y(i)), Pos2::new(x(t), r.bottom()))), before.gamma_multiply(0.5)));
            painter.add(band_fill(sound.clone().map(|(t, .., o)| (Pos2::new(x(t), self.y(o)), Pos2::new(x(t), r.bottom()))), after.gamma_multiply(0.55)));
            if lane {
                painter.add(Shape::line(sound.map(|(t, _, c, _)| Pos2::new(x(t), self.hang(c).max(r.top() + 1.0))).collect(), Stroke::new(2.0, p.text)));
            }
        }
        if let Some((db, hot)) = line {
            dashes(&painter, [Pos2::new(r.left(), self.y(db)), Pos2::new(r.right(), self.y(db))], p.text, hot);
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
            assert!(all.bottom() - end.bottom() < 60.0 || page == Page::Limiter, "{page:?} leaves a hole: {end:?} of {all:?}");
            if last == "More" {
                s.act(&format!("click {},{}; wait 0.6", end.center().x, end.center().y));
                let after = spot(&s, "curve");
                assert!(after.height() < before.height() && after.top() == before.top(), "{page:?}: {before:?} to {after:?}");
            }
        }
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
