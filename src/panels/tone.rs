//! What the pages of Soften S sounds, Warmth and Air have in common: the live sound over frequency
//! to draw a filter on, handles to drag, legends, and curves that are only worked out once.

use super::Cx;
use super::spectrum::{self, Spectrum};
use crate::graphs::band_fill;
use crate::ui;
use eframe::egui::{self, Align2, Color32, FontId, Painter, PointerButton, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, Vec2};
use std::sync::{Arc, Mutex};

/// Height of the pictures.
pub const HEIGHT: f32 = 170.0;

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

/// An empty picture as wide as there is room, to paint and drag on.
pub fn picture(ui: &mut egui::Ui) -> (Rect, Response, Painter) {
    let pal = ui::pal(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), HEIGHT), Sense::drag());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
    (rect, resp, painter)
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
    pub fn show(ui: &mut egui::Ui, cx: &Cx, top: f32, bottom: f32, ticks: &[f32]) -> Self {
        let pal = ui::pal(ui);
        let (rect, resp, painter) = picture(ui);
        let g = Self { rect, resp, painter, top, bottom };
        let small = FontId::proportional(10.0);
        for (hz, label) in [(500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")] {
            g.painter.vline(g.x(hz), rect.y_range(), Stroke::new(1.0, pal.divider));
            g.painter.text(Pos2::new(g.x(hz) + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, label, small.clone(), pal.text2);
        }
        for &db in ticks {
            let line = if db == 0.0 { pal.stroke2.gamma_multiply(0.5) } else { pal.divider };
            g.painter.hline(rect.x_range(), g.y(db), Stroke::new(1.0, line));
            g.painter.text(Pos2::new(rect.left() + 5.0, g.y(db) - 1.0), Align2::LEFT_BOTTOM, signed(db, 0), small.clone(), pal.text2);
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
        let (before, after) = (line(&s.before), line(&s.after));
        g.painter.add(band_fill(after.iter().map(|&p| (p, Pos2::new(p.x, rect.bottom()))), pal.seg.gamma_multiply(0.75)));
        g.painter.add(Shape::line(before, Stroke::new(1.0, pal.text2.gamma_multiply(0.6))));
        g.painter.add(Shape::line(after, Stroke::new(1.0, pal.accent.gamma_multiply(0.6))));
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
            self.tag(pal, at, text);
        }
    }

    pub fn tag(&self, pal: &ui::Palette, at: Pos2, text: String) {
        let text = self.painter.layout_no_wrap(text, FontId::proportional(12.0), pal.text);
        let half = text.size() / 2.0 + Vec2::new(6.0, 3.0);
        let x = at.x.clamp(self.rect.left() + half.x + 2.0, self.rect.right() - half.x - 2.0);
        let y = if at.y - 14.0 - 2.0 * half.y > self.rect.top() { at.y - 14.0 - half.y } else { at.y + 14.0 + half.y };
        let r = Rect::from_center_size(Pos2::new(x, y), 2.0 * half);
        self.painter.rect_filled(r, 4.0, pal.card);
        self.painter.galley(r.min + Vec2::new(6.0, 3.0), text, pal.text);
    }
}

/// A filter's `response` over the graph.
pub fn response(of: impl Fn(f32) -> f32) -> Vec<f32> {
    const N: usize = 96;
    (0..N).map(|i| of(LO * (spectrum::HI / LO).powf(i as f32 / (N - 1) as f32))).collect()
}

/// What the mouse is on or holds, and how far it moved what it holds this frame. Held from the
/// press on, so a quick move can't slip off it or take something else along.
pub fn grab<T: Copy + Send + Sync + 'static>(ui: &egui::Ui, resp: &Response, hit: impl Fn(Pos2) -> Option<T>) -> (Option<T>, Option<(T, Vec2)>) {
    let id = resp.id.with("held");
    if resp.drag_started_by(PointerButton::Primary) {
        let on = ui.input(|i| i.pointer.press_origin()).and_then(&hit);
        ui.data_mut(|d| d.insert_temp(id, on));
    }
    let held = if resp.dragged_by(PointerButton::Primary) { ui.data(|d| d.get_temp::<Option<T>>(id)).flatten() } else { None };
    (held.or_else(|| resp.hover_pos().and_then(hit)), held.map(|t| (t, resp.drag_delta())))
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
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
        let text2 = ui::pal(ui).text2;
        for (color, text) in of {
            let (r, _) = ui.allocate_exact_size(Vec2::new(9.0, 14.0), Sense::hover());
            ui.painter().rect_filled(Rect::from_center_size(r.center(), Vec2::new(9.0, 3.0)), 1.5, *color);
            ui.label(RichText::new(*text).size(11.0).color(text2));
            ui.add_space(8.0);
        }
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

    /// The frequency graph on the page, found by the labels on it.
    pub fn graph(s: &Shot) -> Rect {
        let (a, b) = (s.find("5k").unwrap(), s.find("10k").unwrap());
        let width = (b.left() - a.left()) / 2f32.ln() * (spectrum::HI / LO).ln();
        let left = a.left() - 3.0 - width * (5000.0 / LO).ln() / (spectrum::HI / LO).ln();
        Rect::from_min_max(Pos2::new(left, a.bottom() + 2.0 - HEIGHT), Pos2::new(left + width, a.bottom() + 2.0))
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
