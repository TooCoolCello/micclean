//! Tone's controls: the graph and the picked band's knobs.

use super::spectrum::{self, Spectrum};
use super::Cx;
use crate::dsp::{self, BANDS, Band, BandKind, Bands, Tone};
use crate::graphs::band_fill;
use crate::ui;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, PointerButton, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};

const F_LO: f32 = spectrum::LO;
const F_HI: f32 = spectrum::HI;
/// The EQ graph spans +-18 dB.
const RANGE: f32 = 18.0;
/// EQ curve resolution, log-spaced over F_LO..F_HI.
const POINTS: usize = 240;
/// One colour per band, like Pro-Q; they come round again after the last.
const COLORS: [Color32; 5] = [
    Color32::from_rgb(255, 122, 92),
    Color32::from_rgb(245, 190, 60),
    Color32::from_rgb(110, 205, 120),
    Color32::from_rgb(80, 170, 250),
    Color32::from_rgb(190, 125, 250),
];

fn color(band: usize) -> Color32 {
    COLORS[band % COLORS.len()]
}

fn hz(f: f32) -> String {
    if f >= 1000.0 { format!("{:.2} kHz", f / 1000.0) } else { format!("{f:.0} Hz") }
}

pub fn show(ui: &mut egui::Ui, editor: &mut EqEditor, t: &mut Tone, cx: &mut Cx) {
    let p = ui::pal(ui);
    ui.label(RichText::new("Parametric EQ over your live output spectrum. Drag dots directly or turn the band knobs.").color(p.text_mu));
    ui.add_space(4.0);
    editor.spectrum.update(cx.scope, cx.id, ui.input(|i| i.stable_dt));
    editor.show(ui, &mut t.bands);
}

/// Selection, drag and menu state of the EQ editor, plus its cached curves.
#[derive(Default)]
pub struct EqEditor {
    selected: Option<usize>,
    dragging: Option<usize>,
    menu: Option<usize>,
    menu_open: bool,
    menu_pos: Pos2,
    /// Band responses, rebuilt only when a band changes (not every frame).
    cache_key: Option<Bands>,
    curves: [Vec<f32>; BANDS],
    sum: Vec<f32>,
    spectrum: Spectrum,
}

impl EqEditor {
    fn rebuild(&mut self, bands: &Bands) {
        if self.cache_key.as_ref() == Some(bands) {
            return;
        }
        let freqs: Vec<f32> = (0..POINTS).map(|i| F_LO * (F_HI / F_LO).powf(i as f32 / (POINTS - 1) as f32)).collect();
        self.sum = vec![0.0; POINTS];
        for (c, b) in self.curves.iter_mut().zip(bands.iter()) {
            *c = b.map_or_else(Vec::new, |b| dsp::band_response(&b, &freqs));
            if b.is_some_and(|b| b.on) {
                self.sum.iter_mut().zip(c.iter()).for_each(|(s, g)| *s += g);
            }
        }
        self.cache_key = Some(*bands);
    }

    /// Right-click empty space: add a bell. Right-click a band: its menu. Drag: frequency and
    /// gain. Scroll on a band: Q. The selected band's controls sit under the graph.
    pub fn show(&mut self, ui: &mut egui::Ui, bands: &mut Bands) {
        let pal = ui::pal(ui);
        let live = ui.is_enabled();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 230.0), Sense::click_and_drag());
        let span = (F_HI / F_LO).ln();
        let x_of = |f: f32| rect.left() + rect.width() * ((f / F_LO).ln() / span).clamp(0.0, 1.0);
        let f_of = |x: f32| F_LO * (F_HI / F_LO).powf(((x - rect.left()) / rect.width()).clamp(0.0, 1.0));
        let y_of = |db: f32| rect.center().y - rect.height() * 0.5 * (db / RANGE).clamp(-1.0, 1.0);
        let db_of = |y: f32| ((rect.center().y - y) / (rect.height() * 0.5) * RANGE).clamp(-RANGE, RANGE);
        let node = |b: &Band| Pos2::new(x_of(b.freq), y_of(if b.kind.has_gain() { b.gain_db } else { 0.0 }));
        let hit = |p: Pos2| {
            bands
                .iter()
                .enumerate()
                .filter_map(|(i, b)| b.map(|b| (i, node(&b).distance(p))))
                .filter(|&(_, d)| d < 12.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };

        let hovered = resp.hover_pos().and_then(hit);
        if resp.drag_started_by(PointerButton::Primary) {
            self.dragging = ui.input(|i| i.pointer.press_origin()).and_then(hit);
            self.selected = self.dragging.or(self.selected);
        }
        if resp.drag_stopped() {
            self.dragging = None;
        }
        if resp.clicked() {
            self.selected = hovered;
        }
        if let (Some(b), true) = (self.dragging.and_then(|i| bands[i].as_mut()), resp.dragged_by(PointerButton::Primary)) {
            // Move by the pointer delta so grabbing a node off-centre doesn't make it jump.
            let d = resp.drag_delta();
            b.freq = f_of(x_of(b.freq) + d.x);
            if b.kind.has_gain() {
                b.gain_db = db_of(y_of(b.gain_db) + d.y);
            }
        }
        if let Some(b) = hovered.and_then(|i| bands[i].as_mut()) {
            let s = ui.input(|i| i.smooth_scroll_delta.y);
            if s != 0.0 {
                b.q = (b.q * (s * 0.004).exp()).clamp(0.1, 18.0);
                ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO); // don't scroll the page too
            }
        }
        if resp.secondary_clicked() {
            let pos = resp.hover_pos().unwrap_or(rect.center());
            match hovered {
                Some(i) => {
                    (self.menu, self.selected, self.menu_open, self.menu_pos) = (Some(i), Some(i), true, pos);
                }
                None => {
                    if let Some(slot) = bands.iter().position(Option::is_none) {
                        let gain_db = db_of(pos.y);
                        bands[slot] = Some(Band::new(BandKind::Bell, f_of(pos.x), 1.0, gain_db));
                        self.selected = Some(slot);
                    }
                }
            }
        }

        let mut remove = None;
        let menu = self.menu;
        egui::Popup::from_response(&resp)
            .kind(egui::PopupKind::Menu)
            .open_bool(&mut self.menu_open)
            .at_position(self.menu_pos)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(260.0);
                if let Some(i) = menu
                    && let Some(b) = bands[i].as_mut()
                    && band_controls(ui, i, b)
                {
                    remove = Some(i);
                    ui.close();
                }
            });
        if let Some(i) = remove {
            bands[i] = None;
            self.selected = None;
        }
        self.rebuild(bands);

        let hot = self.dragging.or(hovered);
        if hot.is_some() {
            ui.ctx().set_cursor_icon(if self.dragging.is_some() { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }

        let painter = ui.painter_at(rect);
        painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
        for (f, label) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")] {
            let x = x_of(f);
            painter.vline(x, rect.y_range(), Stroke::new(1.0, pal.divider));
            painter.text(Pos2::new(x + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, label, FontId::proportional(10.0), pal.text2);
        }
        for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
            let y = y_of(db);
            painter.hline(rect.x_range(), y, Stroke::new(1.0, if db == 0.0 { pal.stroke2.gamma_multiply(0.5) } else { pal.divider }));
            let t = if db == 0.0 { "0".to_string() } else { format!("{db:+.0}") };
            painter.text(Pos2::new(rect.right() - 4.0, y - 1.0), Align2::RIGHT_BOTTOM, t, FontId::proportional(10.0), pal.text2);
        }

        // The sound behind the curve, on its own -90..0 dBFS scale: filled what comes out, a thin
        // line what goes in.
        let y_spec = |db: f32| rect.bottom() - rect.height() * ((db + 90.0) / 90.0).clamp(0.0, 1.0);
        let line = |v: &[f32]| -> Vec<Pos2> {
            v.iter().enumerate().map(|(i, &db)| Pos2::new(rect.left() + rect.width() * i as f32 / (v.len() - 1) as f32, y_spec(db))).collect()
        };
        let (before, after) = (line(&self.spectrum.before), line(&self.spectrum.after));
        painter.add(band_fill(after.iter().map(|&p| (p, Pos2::new(p.x, rect.bottom()))), pal.seg.gamma_multiply(0.75)));
        painter.add(Shape::line(before, Stroke::new(1.0, pal.text2.gamma_multiply(0.4))));
        painter.add(Shape::line(after, Stroke::new(1.0, pal.accent.gamma_multiply(0.45))));

        let x_at = |k: usize| rect.left() + rect.width() * k as f32 / (POINTS - 1) as f32;
        if let Some(i) = self.selected.filter(|&i| bands[i].is_some()) {
            let zero = y_of(0.0);
            let area = self.curves[i].iter().enumerate().map(|(k, &g)| (Pos2::new(x_at(k), y_of(g)), Pos2::new(x_at(k), zero)));
            painter.add(band_fill(area, color(i).gamma_multiply(0.22)));
        }
        let total: Vec<Pos2> = self.sum.iter().enumerate().map(|(k, &g)| Pos2::new(x_at(k), y_of(g))).collect();
        painter.add(Shape::line(total, Stroke::new(2.5, if live { pal.accent } else { pal.text2.gamma_multiply(0.5) })));

        for (i, b) in bands.iter().enumerate() {
            let Some(b) = b else { continue };
            let lit = hot == Some(i) || self.selected == Some(i);
            let fill = if b.on { color(i) } else { color(i).gamma_multiply(0.35) };
            let p = node(b);
            painter.circle(p, if lit { 8.0 } else { 7.0 }, fill, Stroke::new(if lit { 2.0 } else { 0.0 }, pal.text));
            painter.text(p, Align2::CENTER_CENTER, (i + 1).to_string(), FontId::proportional(10.0), Color32::BLACK);
        }
        if let Some(b) = hot.and_then(|i| bands[i]) {
            let gain = if b.kind.has_gain() { format!(" · {:+.1} dB", b.gain_db) } else { String::new() };
            let text = format!("{} · {}{gain} · Q {:.2}", b.kind.name(), hz(b.freq), b.q);
            let galley = painter.layout_no_wrap(text, FontId::proportional(12.0), pal.text);
            let p = node(&b);
            let size = galley.size() + Vec2::new(12.0, 6.0);
            let x = p.x.clamp(rect.left() + size.x / 2.0, rect.right() - size.x / 2.0);
            let y = if p.y - 14.0 - size.y > rect.top() { p.y - 14.0 - size.y / 2.0 } else { p.y + 14.0 + size.y / 2.0 };
            let r = Rect::from_center_size(Pos2::new(x, y), size);
            painter.rect_filled(r, 4.0, pal.card);
            painter.galley(r.min + Vec2::new(6.0, 3.0), galley, pal.text);
        }

        ui.add_space(8.0);
        match self.selected {
            Some(i) if bands[i].is_some() => {
                if bands[i].as_mut().is_some_and(|b| band_controls(ui, i, b)) {
                    bands[i] = None;
                    self.selected = None;
                }
            }
            _ => {
                let used = bands.iter().flatten().count();
                let tip = if used < BANDS {
                    "Right-click the graph to add a band. Drag a band to move it, scroll on it for Q, right-click it for options."
                } else {
                    "All bands in use. Right-click one to change or remove it."
                };
                ui.label(RichText::new(tip).small().color(pal.text2));
            }
        }
    }
}

/// Shape, frequency, gain, Q and on/off of one band: hardware knobs + shape selector.
/// Returns true when Remove was clicked.
fn band_controls(ui: &mut egui::Ui, i: usize, b: &mut Band) -> bool {
    let mut remove = false;
    ui::faceplate_bay(ui, "", |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("● Band {}", i + 1)).color(color(i)).font(ui::semibold(13.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                remove = ui::button(ui, true, "Remove").clicked();
                ui::toggle(ui, &mut b.on).on_hover_text("Enable or bypass this band");
            });
        });
        ui.add_space(6.0);
        let choices: [(BandKind, &str); 6] = [
            (BandKind::Bell, "Bell"),
            (BandKind::LowShelf, "Low shelf"),
            (BandKind::HighShelf, "High shelf"),
            (BandKind::LowCut, "Low cut"),
            (BandKind::HighCut, "High cut"),
            (BandKind::Notch, "Notch"),
        ];
        ui::seg_choice(ui, &mut b.kind, &choices);
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(14.0, 8.0);
            ui::Knob::new("Frequency", &mut b.freq, F_LO, F_HI, 1.0, 1000.0, "Hz")
                .size(ui::KnobSize::Medium)
                .log()
                .show(ui);
            ui.add_enabled_ui(b.kind.has_gain(), |ui| {
                ui::Knob::new("Gain", &mut b.gain_db, -RANGE, RANGE, 0.5, 0.0, "dB")
                    .size(ui::KnobSize::Medium)
                    .decimals(1)
                    .show(ui);
            });
            ui::Knob::new("Width", &mut b.q, 0.1, 18.0, 0.1, 0.707, "Q")
                .size(ui::KnobSize::Small)
                .log()
                .decimals(2)
                .show(ui);
        });
    });
    remove
}
