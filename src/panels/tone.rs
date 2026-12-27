//! What the pages of Soften S sounds, Warmth and Air have in common: the live sound over frequency
//! to draw a filter on, handles to drag, legends, and curves that are only worked out once.

use super::Cx;
use super::spectrum::{self, Spectrum};
use crate::graphs::band_fill;
use crate::ui;
use eframe::egui::{self, Align2, Color32, FontId, Painter, PointerButton, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, Vec2};
use std::sync::{Arc, Mutex};

/// The least height of the pictures.
pub const HEIGHT: f32 = 150.0;

/// How tall a page's pictures are: what a window this tall has left beside the `rest` of the
/// page, so a bigger window shows more of them and nothing has to be scrolled to.
pub fn height(window: f32, rest: f32) -> f32 {
    (window - rest).clamp(HEIGHT, 460.0)
}

pub fn height_here(ui: &egui::Ui, rest: f32) -> f32 {
    // The window grows to fit its first frame, which must not grow with it from start to start.
    if ui.ctx().cumulative_frame_nr() == 0 { HEIGHT } else { height(ui.ctx().content_rect().height(), rest) }
}

/// The graph starts here: S sounds and air are at the top, so that's where the room goes. It's
/// the first point of the spectrum it shows.
const LO: f32 = 200.0;
const FIRST: usize = (spectrum::POINTS - 1) / 3;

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

/// An empty picture as wide as there is room, to paint and drag on; `rest` as in `height`.
pub fn picture(ui: &mut egui::Ui, rest: f32) -> (Rect, Response, Painter) {
    let pal = ui::pal(ui);
    let size = Vec2::new(ui.available_width(), height_here(ui, rest));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::drag());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
    (rect, resp, painter)
}

/// A small label on a picture, with some of the background behind it to stay readable over the sound.
pub fn label(painter: &Painter, pal: &ui::Palette, at: Pos2, align: Align2, text: impl Into<String>) {
    let words = painter.layout_no_wrap(text.into(), FontId::proportional(10.0), pal.text2);
    let r = align.anchor_size(at, words.size());
    painter.rect_filled(r.expand2(Vec2::new(2.0, 0.0)), 2.0, pal.bg.gamma_multiply(0.7));
    painter.galley(r.min, words, pal.text2);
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
    pub fn show(ui: &mut egui::Ui, cx: &Cx, rest: f32, top: f32, bottom: f32, ticks: &[f32]) -> Self {
        const HZ: [(f32, &str); 5] = [(500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")];
        let pal = ui::pal(ui);
        let (rect, resp, painter) = picture(ui, rest);
        let g = Self { rect, resp, painter, top, bottom };
        if !ui.is_rect_visible(rect) {
            return g; // scrolled away, so no need to work the sound out
        }
        for (hz, _) in HZ {
            g.painter.vline(g.x(hz), rect.y_range(), Stroke::new(1.0, pal.divider));
        }
        for &db in ticks {
            let line = if db == 0.0 { pal.stroke2.gamma_multiply(0.5) } else { pal.divider };
            g.painter.hline(rect.x_range(), g.y(db), Stroke::new(1.0, line));
        }

        // The sound itself has its own scale, -90..0 dBFS over the whole height, as on Tone's page.
        let kept = keep::<Spectrum>(ui, "tone pages' spectrum");
        let mut s = kept.lock().unwrap();
        s.update(cx.scope, cx.id, ui.input(|i| i.stable_dt));
        let step = rect.width() / (spectrum::POINTS - 1 - FIRST) as f32;
        let line = |v: &[f32]| -> Vec<Pos2> {
            let y = |db: f32| rect.bottom() - rect.height() * ((db + 90.0) / 90.0).clamp(0.0, 1.0);
            v[FIRST..].iter().enumerate().map(|(i, &db)| Pos2::new(rect.left() + i as f32 * step, y(db))).collect()
        };
        let (before, after) = (line(&s.before().unwrap_or_default()), line(&s.after().unwrap_or_default()));
        g.painter.add(band_fill(after.iter().map(|&p| (p, Pos2::new(p.x, rect.bottom()))), pal.seg.gamma_multiply(0.75)));
        g.painter.add(Shape::line(before, Stroke::new(1.0, pal.text2.gamma_multiply(0.6))));
        g.painter.add(Shape::line(after, Stroke::new(1.0, pal.accent.gamma_multiply(0.6))));
        for (hz, text) in HZ {
            label(&g.painter, &pal, Pos2::new(g.x(hz) + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, text);
        }
        for &db in ticks {
            label(&g.painter, &pal, Pos2::new(rect.left() + 5.0, g.y(db) - 1.0), Align2::LEFT_BOTTOM, signed(db, 0));
        }
        g
    }

    pub fn x(&self, hz: f32) -> f32 {
        self.rect.left() + self.rect.width() * ((hz / LO).ln() / (spectrum::HI / LO).ln()).clamp(0.0, 1.0)
    }

    /// How many times higher `dx` further right is.
    pub fn times(&self, dx: f32) -> f32 {
        (spectrum::HI / LO).powf(dx / self.rect.width())
    }

    pub fn y(&self, db: f32) -> f32 {
        self.rect.top() + self.rect.height() * ((self.top - db) / (self.top - self.bottom)).clamp(0.0, 1.0)
    }

    /// How many dB `dy` further down takes off.
    pub fn less(&self, dy: f32) -> f32 {
        dy / self.rect.height() * (self.top - self.bottom)
    }

    /// The line of a filter's `response` (dB at `curve_hz`).
    pub fn line(&self, response: &[f32]) -> Vec<Pos2> {
        let step = self.rect.width() / (response.len() - 1) as f32;
        response.iter().enumerate().map(|(i, &db)| Pos2::new(self.rect.left() + i as f32 * step, self.y(db))).collect()
    }

    /// The area between a line and 0 dB, and the line.
    pub fn fill(&self, response: &[f32], color: Color32) {
        let (zero, line) = (self.y(0.0), self.line(response));
        self.painter.add(band_fill(line.iter().map(|&p| (p, Pos2::new(p.x, zero))), color.gamma_multiply(0.25)));
        self.painter.add(Shape::line(line, Stroke::new(2.0, color)));
    }

    /// A round handle, and next to it what it's at while the mouse is on it.
    pub fn handle(&self, pal: &ui::Palette, at: Pos2, color: Color32, hot: bool, text: String) {
        self.painter.circle(at, if hot { 8.0 } else { 6.5 }, color, Stroke::new(if hot { 2.0 } else { 0.0 }, pal.text));
        if hot {
            tag(&self.painter, self.rect, pal, at, text);
        }
    }
}

/// A filter's `response` over the graph.
pub fn response(of: impl Fn(f32) -> f32) -> Vec<f32> {
    const N: usize = 96;
    (0..N).map(|i| of(LO * (spectrum::HI / LO).powf(i as f32 / (N - 1) as f32))).collect()
}

/// What the mouse does to a handle on a picture.
pub enum Act<T, S> {
    Nothing,
    /// The settings when it was pressed, and how far it's from there now.
    Move(T, S, Vec2),
    /// A double click puts it back to its default, as on a knob.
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

/// What a picture's colours mean, under it.
pub fn legend(ui: &mut egui::Ui, of: &[(Color32, &str)]) {
    ui.spacing_mut().interact_size.y = 14.0; // or the row is as tall as a button
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
        let text2 = ui::pal(ui).text2;
        for &(color, text) in of {
            // One piece each, so a narrow window doesn't break them apart.
            let words = ui.painter().layout_no_wrap(text.into(), FontId::proportional(11.0), text2);
            let (r, _) = ui.allocate_exact_size(Vec2::new(words.size().x + 21.0, 14.0), Sense::hover());
            ui.painter().rect_filled(Rect::from_center_size(r.left_center() + Vec2::new(4.5, 0.0), Vec2::new(9.0, 3.0)), 1.5, color);
            ui.painter().galley(Pos2::new(r.left() + 13.0, r.center().y - words.size().y / 2.0), words, text2);
        }
    });
}

/// A column this wide beside a knob, starting at its dial.
pub fn beside(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    let fits = ui.available_size_before_wrap().x >= width;
    if !fits {
        ui.end_row();
    }
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.add_space(if fits { 24.0 } else { 0.0 });
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        add(ui);
    });
}

/// A line under a control that says what it's set to.
pub fn note(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).color(ui::pal(ui).text2));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::dsp::{self, Fx, Listen, Params, Part, Slot};
    use crate::{Devices, Saved, shot::Shot};

    /// The window with just this effect in it, open, and noise playing.
    pub fn open(fx: Fx, size: [usize; 2]) -> Shot {
        // Nothing before it that would take the noise away.
        let mut params = Params { denoise: false, gate: false, ..Params::default() };
        params.rack = Default::default();
        params.rack[0] = Some(Slot { id: 7, on: true, fx });
        let devices = Devices { input: "Microphone".into(), output: "CABLE Input".into(), monitor: Some("Headphones".into()), ..Default::default() };
        let saved = Saved { params, devices, ..Saved::default() };
        let mut s = Shot::new(saved, dsp::tests::read_wav("tests/fixtures/pink.wav"), size, true);
        s.run(1.0, vec![]);
        std::thread::sleep(std::time::Duration::from_millis(250)); // the page slides in by the clock
        s.run(0.1, vec![]);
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

    /// The frequency graph on the page in a window 820 tall, found by the labels on it.
    pub fn graph(s: &Shot, rest: f32) -> Rect {
        let (a, b) = (s.find("5k").unwrap(), s.find("10k").unwrap());
        let width = (b.left() - a.left()) / 2f32.ln() * (spectrum::HI / LO).ln();
        let left = a.left() - 3.0 - width * (5000.0 / LO).ln() / (spectrum::HI / LO).ln();
        Rect::from_min_max(Pos2::new(left, a.bottom() + 2.0 - height(820.0, rest)), Pos2::new(left + width, a.bottom() + 2.0))
    }

    /// Looking at the page, moving the mouse over it, scrolling it and pressing on its first
    /// picture without a move leave every setting as it was, at the smallest, a middling and the
    /// usual window.
    pub fn looking_changes_nothing(f: Fx, picture: &str) {
        let ron = |p: &Params| ron::to_string(p).unwrap();
        for size in [[720, 520], [1000, 700], [1320, 820]] {
            let mut s = open(f, size);
            let was = ron(&s.app.saved.params);
            assert_eq!(fx(&s), f, "{size:?}");
            let title = s.find(picture).unwrap();
            for x in [0.1, 0.3, 0.5, 0.7, 0.9] {
                let (x, y) = (title.left() + x * (size[0] as f32 - 60.0 - title.left()), title.bottom() + 60.0);
                s.act(&format!("press {x},{y}; wait 0.2; release {x},{y}"));
            }
            for y in (100..size[1]).step_by(40) {
                s.act(&format!("move {},{y}", size[0] * 3 / 5));
            }
            s.act(&format!("move {0},300; scroll {0},300 -6; scroll {0},300 -40", size[0] - 5));
            assert_eq!(ron(&s.app.saved.params), was, "{size:?}");
        }
    }

    #[test]
    fn the_graph_starts_where_its_spectrum_does() {
        assert!((spectrum::freq(FIRST) / LO - 1.0).abs() < 1e-3);
    }

    /// A page taller than the window would also make the window grow at every start.
    #[test]
    fn nothing_is_left_to_scroll_at_the_usual_size() {
        let late = dsp::Deess { relative: true, lookahead_ms: 5.0, ..Default::default() };
        let smooth = dsp::Warmth { smooth: true, ..Default::default() };
        for f in [Fx::Deess(late), Fx::Warmth(smooth), Fx::Air(Default::default())] {
            for size in [[1320, 820], [1600, 900], [1920, 1080]] {
                let mut s = open(f, size);
                let top = at(&s, "Hold to compare");
                s.act("move 200,650; scroll 200,650 -40; wait 0.5");
                assert_eq!(at(&s, "Hold to compare"), top, "{f:?} {size:?}");
            }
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
