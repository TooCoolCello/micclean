//! Graphs and meters shared by the pages and the effects' panels.
//! They only run while their page is on screen.

use crate::dsp::Meters;
use crate::panels::graph::{self, BESIDE, UNDER, number, signed};
use crate::ui;
use eframe::egui::{self, Align2, Color32, Mesh, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use std::time::{Duration, Instant};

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
    ui.painter().rect_filled(rect, 4.0, pal.track);
    let f = ui::eased(ui, resp.id.with("m"), frac(value), 0.25);
    if f > 0.005 {
        ui.painter().rect_filled(Rect::from_min_size(rect.min, Vec2::new((rect.width() * f).max(8.0), rect.height())), 4.0, color);
    }
    if let Some(m) = mark {
        let x = rect.left() + rect.width() * frac(m);
        ui.painter().vline(x, rect.y_range().expand(3.0), Stroke::new(2.0, pal.warn));
    }
}

/// Its background, `height` high, with room beside and under it for its numbers.
fn plot(ui: &mut egui::Ui, height: f32) -> (Rect, Painter) {
    let (room, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let rect = Rect::from_min_max(room.min, room.max - Vec2::new(BESIDE, UNDER));
    (rect, graph::plot(ui, rect))
}

/// Line graph of a history, oldest on the left. `zero` draws a reference line there.
pub fn history_graph<const N: usize>(ui: &mut egui::Ui, h: &History<f32, N>, lo: f32, hi: f32, zero: Option<f32>, color: Color32, span: &str) {
    let pal = ui::pal(ui);
    let (rect, painter) = plot(ui, 96.0);
    let y = |v: f32| rect.bottom() - rect.height() * ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    let beside = |v: f32| number(ui, Pos2::new(rect.right() + BESIDE, y(v).clamp(rect.top() + 6.0, rect.bottom() - 6.0)), Align2::RIGHT_CENTER, signed(v, 0));
    if let Some(z) = zero {
        painter.hline(rect.x_range(), y(z), Stroke::new(1.0, pal.grid));
        // Not on top of the one at the end next to it.
        if y(lo) - y(z) > 20.0 && y(z) - y(hi) > 20.0 {
            beside(z);
        }
    }
    let pts: Vec<Pos2> = h.iter().enumerate().map(|(k, v)| Pos2::new(rect.left() + rect.width() * k as f32 / (N - 1) as f32, y(v))).collect();
    painter.add(Shape::line(pts, Stroke::new(2.0, if ui.is_enabled() { color } else { pal.text2 })));
    beside(hi);
    beside(lo);
    number(ui, rect.left_bottom() + Vec2::new(0.0, 11.0), Align2::LEFT_CENTER, span);
}

/// "A3 +12 cents" for a frequency.
pub fn note_name(f: f32) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let midi = 69.0 + 12.0 * (f / 440.0).log2();
    let n = midi.round() as i32;
    format!("{}{} {:+.0}¢", NAMES[n.rem_euclid(12) as usize], n.div_euclid(12) - 1, (midi - n as f32) * 100.0).replace('-', "−")
}

/// The detected pitch over the last few seconds on a note grid. Green while the gate was open.
pub fn pitch_view<const N: usize>(ui: &mut egui::Ui, h: &History<(f32, bool), N>, m: &Meters, span: &str) {
    let pal = ui::pal(ui);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(110.0);
            let note = |text: String, color| RichText::new(text).font(ui::semibold(22.0)).color(color);
            let Some(f) = m.pitch_hz else {
                ui.label(note("No note".into(), pal.text2));
                return;
            };
            ui.label(note(note_name(f), pal.text));
            ui.label(RichText::new(format!("{f:.0} Hz")).small().color(pal.text2));
            let state = match m.reason {
                "singing" => "holding your note",
                "voice" | "learned voice" => "voice",
                "not voice" | "learned noise" => "pitched, not voice",
                _ => "pitched",
            };
            ui.label(RichText::new(state).small().color(if m.gate_open { pal.good } else { pal.text2 }));
        });
        let (rect, painter) = plot(ui, 124.0);
        let (lo, hi) = (65.0f32.log2(), 1100.0f32.log2());
        let y = |f: f32| rect.bottom() - rect.height() * ((f.log2() - lo) / (hi - lo));
        for (octave, f) in [(2, 65.41f32), (3, 130.81), (4, 261.63), (5, 523.25), (6, 1046.5)] {
            painter.hline(rect.x_range(), y(f), Stroke::new(1.0, pal.divider));
            number(ui, Pos2::new(rect.right() + BESIDE, y(f).clamp(rect.top() + 6.0, rect.bottom() - 6.0)), Align2::RIGHT_CENTER, format!("C{octave}"));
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
        number(ui, rect.left_bottom() + Vec2::new(0.0, 11.0), Align2::LEFT_CENTER, span);
        number(ui, rect.right_bottom() + Vec2::new(0.0, 11.0), Align2::RIGHT_CENTER, "now");
    });
}
