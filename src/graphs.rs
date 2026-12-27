//! Graphs and meters shared by the pages and the effects' panels, and the signal-chain rows.
//! They only run while their page is on screen.

use crate::dsp::Meters;
use crate::ui;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Mesh, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use std::time::{Duration, Instant};

#[allow(dead_code)]
pub const AMBER: Color32 = Color32::from_rgb(0xf2, 0xc6, 0x61);

/// Triangle strip between two polylines of the same length, for filled areas.
pub fn band_fill(top: impl Iterator<Item = (Pos2, Pos2)>, color: Color32) -> Shape {
    let mut mesh = Mesh::default();
    for (k, (a, b)) in top.enumerate() {
        mesh.colored_vertex(a, color);
        mesh.colored_vertex(b, color);
        if k > 0 {
            let v = 2 * k as u32;
            mesh.add_triangle(v - 2, v - 1, v);
            mesh.add_triangle(v - 1, v, v + 1);
        }
    }
    Shape::mesh(mesh)
}

/// Square input -> output level graph shared by the compressor and the gate. `curve` maps a
/// steady input level to the output, `dot` is the live (input, output) and `close` an extra
/// dashed threshold. Dragging across it moves the threshold, which is returned.
pub fn level_graph(
    ui: &mut egui::Ui,
    lo: f32,
    step: f32,
    thresh: f32,
    close: Option<f32>,
    curve: impl Fn(f32) -> f32,
    dot: Option<(f32, f32, Color32)>,
) -> Option<f32> {
    let pal = ui::pal(ui);
    let live = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(200.0), Sense::drag());
    let resp = resp.on_hover_cursor(CursorIcon::ResizeHorizontal);
    let x_of = |db: f32| rect.left() + rect.width() * ((db - lo) / -lo).clamp(0.0, 1.0);
    let y_of = |db: f32| rect.bottom() - rect.height() * ((db - lo) / -lo).clamp(0.0, 1.0);
    let painter = ui.painter_at(rect);
    painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
    let mut g = lo + step;
    while g < 0.0 {
        painter.vline(x_of(g), rect.y_range(), Stroke::new(1.0, pal.divider));
        painter.hline(rect.x_range(), y_of(g), Stroke::new(1.0, pal.divider));
        let t = format!("{g:.0}");
        painter.text(Pos2::new(x_of(g) + 2.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, &t, FontId::proportional(10.0), pal.text2);
        painter.text(Pos2::new(rect.left() + 3.0, y_of(g) - 1.0), Align2::LEFT_BOTTOM, t, FontId::proportional(10.0), pal.text2);
        g += step;
    }
    painter.text(rect.right_bottom() + Vec2::new(-4.0, -2.0), Align2::RIGHT_BOTTOM, "in", FontId::proportional(10.0), pal.text2);
    painter.text(rect.left_top() + Vec2::new(4.0, 2.0), Align2::LEFT_TOP, "out", FontId::proportional(10.0), pal.text2);
    let dash = |db: f32, color: Color32| {
        painter.extend(Shape::dashed_line(&[Pos2::new(x_of(db), rect.top()), Pos2::new(x_of(db), rect.bottom())], Stroke::new(1.5, color), 5.0, 4.0));
    };
    painter.extend(Shape::dashed_line(&[rect.left_bottom(), rect.right_top()], Stroke::new(1.0, pal.seg), 3.0, 3.0));
    if let Some(c) = close {
        dash(c, pal.text2);
    }
    dash(thresh, pal.warn);
    let pts: Vec<Pos2> = (0..=(-lo as i32)).map(|k| lo + k as f32).map(|i| Pos2::new(x_of(i), y_of(curve(i)))).collect();
    painter.add(Shape::line(pts, Stroke::new(2.5, if live { pal.accent } else { pal.accent.gamma_multiply(0.3) })));
    if let Some((i, o, color)) = dot.filter(|&(i, ..)| live && i > lo) {
        painter.circle(Pos2::new(x_of(i), y_of(o)), 5.0, color, Stroke::new(1.5, pal.bg));
    }
    let pos = resp.interact_pointer_pos().filter(|_| resp.dragged())?;
    Some((lo + (pos.x - rect.left()) / rect.width() * -lo).round())
}

/// Scrolling history sampled every `every`, kept GUI-side in a fixed array (no allocation, and
/// the audio thread never sees it).
pub struct History<T: Copy, const N: usize> {
    v: [T; N],
    pos: usize,
    next: Instant,
    every: Duration,
}

impl<T: Copy, const N: usize> History<T, N> {
    pub fn new(fill: T, every_ms: u64) -> Self {
        Self { v: [fill; N], pos: 0, next: Instant::now(), every: Duration::from_millis(every_ms) }
    }

    pub fn push(&mut self, x: T, now: Instant) {
        if now < self.next {
            return;
        }
        self.next = now + self.every;
        self.v[self.pos] = x;
        self.pos = (self.pos + 1) % N;
    }

    /// Oldest first.
    fn iter(&self) -> impl Iterator<Item = T> + '_ {
        self.v[self.pos..].iter().chain(&self.v[..self.pos]).copied()
    }
}

/// Horizontal bar from `lo` to `hi` with an optional marker line (a threshold or a ceiling).
pub fn meter(ui: &mut egui::Ui, width: f32, value: f32, lo: f32, hi: f32, mark: Option<f32>, color: Color32) {
    let pal = ui::pal(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 8.0), Sense::hover());
    let frac = |v: f32| ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    ui.painter().rect_filled(rect, 3.0, pal.control);
    let target = frac(value);
    let f = if ui::reduced_motion() {
        target
    } else {
        ui.ctx().animate_value_with_time(resp.id.with("m"), target, 0.25)
    };
    if f > 0.005 {
        ui.painter().rect_filled(Rect::from_min_size(rect.min, Vec2::new(rect.width() * f, rect.height())), 3.0, color);
    }
    if let Some(m) = mark {
        let x = rect.left() + rect.width() * frac(m);
        ui.painter().vline(x, rect.y_range().expand(3.0), Stroke::new(2.0, pal.warn));
    }
}

/// Full-width level bar over a shaded band for where it should sit, e.g. a good talking level.
pub fn zone_meter(ui: &mut egui::Ui, width: f32, value: f32, lo: f32, hi: f32, zone: (f32, f32), color: Color32) {
    let pal = ui::pal(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 12.0), Sense::hover());
    let x = |v: f32| rect.left() + rect.width() * ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, pal.control_stroke);
    painter.rect_filled(Rect::from_x_y_ranges(x(zone.0)..=x(zone.1), rect.y_range()), 0.0, pal.good.gamma_multiply(0.35));
    let y = rect.center().y;
    if value > lo {
        painter.rect_filled(Rect::from_x_y_ranges(rect.left()..=x(value), y - 3.0..=y + 3.0), 3.0, color);
    }
}

/// A row with a meter and a readout, e.g. "Sibilance  [=====|   ]  -18 dB".
#[allow(clippy::too_many_arguments)]
pub fn meter_row(ui: &mut egui::Ui, label: &str, value: f32, lo: f32, hi: f32, mark: Option<f32>, color: Color32, text: &str) {
    ui::row(ui, label, |ui| {
        ui.add_sized([72.0, 18.0], egui::Label::new(RichText::new(text).small()));
        let w = ui.available_width().min(260.0);
        meter(ui, w, value, lo, hi, mark, color);
    });
}

/// Line graph of a history, oldest on the left. `zero` draws a reference line there.
pub fn history_graph<const N: usize>(ui: &mut egui::Ui, h: &History<f32, N>, lo: f32, hi: f32, zero: Option<f32>, color: Color32, span: &str) {
    let pal = ui::pal(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 96.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
    let y = |v: f32| rect.bottom() - rect.height() * ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    if let Some(z) = zero {
        painter.hline(rect.x_range(), y(z), Stroke::new(1.0, pal.stroke2.gamma_multiply(0.5)));
    }
    let pts: Vec<Pos2> = h.iter().enumerate().map(|(k, v)| Pos2::new(rect.left() + rect.width() * k as f32 / (N - 1) as f32, y(v))).collect();
    painter.add(Shape::line(pts, Stroke::new(2.0, if ui.is_enabled() { color } else { pal.text2 })));
    let small = FontId::proportional(10.0);
    painter.text(rect.left_top() + Vec2::new(6.0, 4.0), Align2::LEFT_TOP, format!("{hi:+.0} dB"), small.clone(), pal.text2);
    painter.text(rect.left_bottom() + Vec2::new(6.0, -4.0), Align2::LEFT_BOTTOM, format!("{lo:+.0} dB"), small.clone(), pal.text2);
    painter.text(rect.right_bottom() + Vec2::new(-6.0, -4.0), Align2::RIGHT_BOTTOM, span, small, pal.text2);
}

/// "A3 +12 cents" for a frequency.
pub fn note_name(f: f32) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let midi = 69.0 + 12.0 * (f / 440.0).log2();
    let n = midi.round() as i32;
    format!("{}{} {:+.0}¢", NAMES[n.rem_euclid(12) as usize], n.div_euclid(12) - 1, (midi - n as f32) * 100.0)
}

/// The detected pitch over the last few seconds on a note grid. Green while the gate was open.
pub fn pitch_view<const N: usize>(ui: &mut egui::Ui, h: &History<(f32, bool), N>, m: &Meters, span: &str) {
    let pal = ui::pal(ui);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(110.0);
            let (note, hz) = m.pitch_hz.map_or(("-".to_string(), String::new()), |f| (note_name(f), format!("{f:.0} Hz")));
            ui.label(RichText::new(note).font(ui::semibold(22.0)));
            ui.label(RichText::new(hz).small().color(pal.text2));
            let state = match m.reason {
                "singing" => "holding your note",
                "voice" | "learned voice" => "voice",
                _ if m.pitch_hz.is_some() => "pitched, not voice",
                _ => "no pitch",
            };
            ui.label(RichText::new(state).small().color(if m.gate_open { pal.good } else { pal.text2 }));
        });
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 110.0), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
        let (lo, hi) = (65.0f32.log2(), 1100.0f32.log2());
        let y = |f: f32| rect.bottom() - rect.height() * ((f.log2() - lo) / (hi - lo));
        for (octave, f) in [(2, 65.41f32), (3, 130.81), (4, 261.63), (5, 523.25), (6, 1046.5)] {
            painter.hline(rect.x_range(), y(f), Stroke::new(1.0, pal.divider));
            painter.text(Pos2::new(rect.left() + 3.0, y(f) - 1.0), Align2::LEFT_BOTTOM, format!("C{octave}"), FontId::proportional(10.0), pal.text2);
        }
        let x = |k: usize| rect.left() + rect.width() * k as f32 / (N - 1) as f32;
        let mut prev: Option<(Pos2, bool)> = None;
        for (k, (f, open)) in h.iter().enumerate() {
            let p = (f.is_finite()).then(|| Pos2::new(x(k), y(f)));
            if let (Some((a, _)), Some(b)) = (prev, p) {
                // A jump of over half an octave is a new note, not a line to draw.
                if (a.y - b.y).abs() < rect.height() * 0.5 / (hi - lo) {
                    painter.line_segment([a, b], Stroke::new(2.5, if open { pal.good } else { pal.text2 }));
                }
            }
            prev = p.map(|p| (p, open));
        }
        painter.text(rect.right_bottom() + Vec2::new(-4.0, -2.0), Align2::RIGHT_BOTTOM, span, FontId::proportional(10.0), pal.text2);
    });
}

/// What a signal-chain row's bar shows.
#[allow(dead_code)]
pub enum RowBar {
    Empty,
    /// A level, filled from the left over -60..0 dB.
    Level(f32),
    /// What a step adds (right of the centre) or cuts (left), up to 12 dB each way.
    Change(f32),
    /// An EQ curve over 60 Hz..16 kHz, +-12 dB.
    Curve(Vec<f32>),
}

/// One step of the signal chain: its switch (or an icon), name, live bar, value and a
/// chevron. Clicking anywhere but the switch opens or closes its settings.
#[allow(dead_code)]
pub fn rack_row(ui: &mut egui::Ui, on: Option<&mut bool>, icon: &str, name: &str, bar: &RowBar, value: &str, open: bool) -> egui::Response {
    let pal = ui::pal(ui);
    ui.horizontal(|ui| {
        match on {
            Some(on) => {
                ui::toggle(ui, on);
            }
            None => {
                ui.add_sized([40.0, 20.0], egui::Label::new(RichText::new(icon).font(ui::icon_font(16.0))));
            }
        }
        ui.add_space(6.0);
        // Drag too: the rack's effects can be dragged to a new place.
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click_and_drag());
        let painter = ui.painter();
        if resp.hovered() {
            painter.rect_filled(rect.expand2(Vec2::new(4.0, 2.0)), 4.0, pal.control_hover);
        }
        let y = rect.center().y;
        let chevron = if open { ui::icon::CHEVRON_DOWN } else { ui::icon::CHEVRON_RIGHT };
        painter.text(Pos2::new(rect.right(), y), Align2::RIGHT_CENTER, chevron, ui::icon_font(10.0), pal.text2);
        let value_right = rect.right() - 22.0;
        painter.text(Pos2::new(value_right, y), Align2::RIGHT_CENTER, value, FontId::proportional(12.5), pal.text2);
        let name = painter.layout_no_wrap(name.to_string(), FontId::proportional(14.0), pal.text);
        let bar_right = value_right - 74.0;
        let bar_left = (rect.left() + name.size().x + 16.0).max(bar_right - 220.0);
        painter.galley(Pos2::new(rect.left(), y - name.size().y / 2.0), name, pal.text);
        if bar_right - bar_left >= 40.0 {
            row_bar(painter, Rect::from_x_y_ranges(bar_left..=bar_right, y - 4.0..=y + 4.0), bar, &pal);
        }
        resp.on_hover_cursor(CursorIcon::PointingHand)
    })
    .inner
}

#[allow(dead_code)]
fn row_bar(painter: &egui::Painter, r: Rect, bar: &RowBar, pal: &ui::Palette) {
    let x = |v: f32, lo: f32, hi: f32| r.left() + r.width() * ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    if !matches!(bar, RowBar::Curve(_)) {
        painter.rect_filled(r, 4.0, pal.control_stroke);
    }
    match bar {
        RowBar::Empty => {}
        RowBar::Level(db) => {
            let col = if *db > -1.0 { Color32::from_rgb(232, 72, 72) } else { pal.accent };
            painter.rect_filled(Rect::from_x_y_ranges(r.left()..=x(*db, -60.0, 0.0), r.y_range()), 4.0, col);
        }
        RowBar::Change(db) => {
            let (c, e) = (r.center().x, x(*db, -12.0, 12.0));
            if (e - c).abs() >= 1.0 {
                let col = if *db < 0.0 { AMBER } else { pal.good };
                painter.rect_filled(Rect::from_x_y_ranges(c.min(e)..=c.max(e), r.y_range()), 4.0, col);
            }
            painter.vline(c, r.y_range().expand(3.0), Stroke::new(1.0, pal.text2));
        }
        RowBar::Curve(g) => {
            // Taller than the bars: a curve needs the room.
            let (mid, half) = (r.center().y, 10.0);
            painter.hline(r.x_range(), mid, Stroke::new(1.0, pal.control_stroke));
            let step = r.width() / (g.len().max(2) - 1) as f32;
            let pts = g.iter().enumerate().map(|(i, v)| Pos2::new(r.left() + i as f32 * step, mid - (v / 12.0).clamp(-1.0, 1.0) * half)).collect();
            painter.add(Shape::line(pts, Stroke::new(2.0, pal.accent)));
        }
    }
}
