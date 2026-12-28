//! The sound over frequency with a filter to draw on it, for Air and the De-esser, and what moves
//! handles on a graph.

use super::Cx;
use super::graph::{self, BESIDE, UNDER};
use super::spectrum::{self, Spectrum};
use crate::graphs::band_fill;
use crate::ui;
use eframe::egui::{self, Color32, Painter, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke, Vec2};
use std::sync::{Arc, Mutex};

/// Something a page keeps from frame to frame while the app runs.
pub fn keep<T: Default + Send + 'static>(ui: &egui::Ui, name: &str) -> Arc<Mutex<T>> {
    ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<T>>>(egui::Id::unique(name)).clone())
}

/// `now` once it lasted for 0.3 seconds, and what it was before for `least` seconds or more, so that
/// words which say it don't blink.
pub fn steady<T: Copy + PartialEq + Send + Sync + 'static>(ui: &egui::Ui, name: &str, now: T, least: f64) -> T {
    let t = ui.input(|i| i.time);
    ui.data_mut(|d| settle(d.get_temp_mut_or(egui::Id::unique(name), (now, t, t)), now, t, least))
}

/// `kept`: what shows, since when, and when that was last so.
fn settle<T: Copy + PartialEq>(kept: &mut (T, f64, f64), now: T, t: f64, least: f64) -> T {
    let (shown, since, last) = *kept;
    if now == shown {
        kept.2 = t;
    } else if t - last >= 0.3 && t - since >= least {
        *kept = (now, t, t);
    }
    kept.0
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
    /// In this room, with a line every `step` dB. `about`: what it shows and what the mouse does.
    pub fn show(ui: &mut egui::Ui, cx: &Cx, room: Rect, top: f32, bottom: f32, step: f32, about: &str) -> Self {
        let p = ui::pal(ui);
        let rect = Rect::from_min_max(room.min, room.max - Vec2::new(BESIDE, UNDER));
        let resp = ui.interact(rect, ui.scope_id().with("frequencies"), Sense::drag()).on_hover_text(about);
        let g = Self { rect, resp, painter: graph::plot(ui, rect), top, bottom };
        graph::hz_lines(ui, &g.painter, rect, spectrum::LO);
        let step = if step / (top - bottom) * rect.height() < 20.0 { 2.0 * step } else { step };
        let ticks = ((bottom / step).ceil() as i32..=(top / step).floor() as i32).map(|k| step * k as f32);
        graph::db_lines(ui, &g.painter, rect, ticks.map(|db| (g.y(db), db)));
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
            graph::tag(&self.painter, self.rect, pal, at, text);
        }
    }
}

/// A filter's response over the graph.
pub fn response(of: impl Fn(f32) -> f32) -> Vec<f32> {
    const N: usize = 160;
    (0..N).map(|i| of(spectrum::LO * (spectrum::HI / spectrum::LO).powf(i as f32 / (N - 1) as f32))).collect()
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
            // Air's few controls are all in view there.
            let fits = matches!(f, Fx::Air(_));
            assert!(!fits || s.find("Hear the top end").is_some());
            assert_eq!(s.find("How much").is_none_or(|r| r.center().y < controls.y - 20.0), !fits, "{f:?}: the controls scroll");
        }
    }

    /// Also in the narrowest page beside the list, and in the smallest window.
    #[test]
    fn the_columns_stay_in_one_row() {
        for (f, names) in [(Fx::Air(Default::default()), ["How much", "Where and when", "Listen"]), (Fx::Deess(Default::default()), ["How much", "Where", "How fast"])] {
            for size in [[1008, 700], [720, 520]] {
                let s = open(f, size);
                let y = names.map(|n| exactly(&s, n).y);
                assert!(y.iter().all(|v| (v - y[0]).abs() < 2.0), "{f:?} at {size:?}: {y:?}");
            }
        }
    }

    #[test]
    fn words_settle_before_they_change() {
        let mut kept = ("a", 0.0, 0.0);
        let steps = [(2.0, "a", "a"), (2.1, "b", "a"), (2.2, "a", "a"), (2.4, "b", "a"), (2.51, "b", "b"), (2.6, "a", "b"), (3.0, "a", "b"), (3.52, "a", "a")];
        for (t, now, shown) in steps {
            assert_eq!(settle(&mut kept, now, t, 1.0), shown, "at {t} s");
        }
        // Back on its page after a while, it says what's true now.
        assert_eq!(settle(&mut kept, "c", 60.0, 1.0), "c");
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
