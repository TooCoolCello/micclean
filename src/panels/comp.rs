//! Tame loud parts' controls.

use super::Cx;
use crate::dsp::{self, Comp};
use crate::graphs::level_graph;
use crate::ui;
use eframe::egui::{self, Rect, RichText, Sense, Stroke, Vec2};

pub fn show(ui: &mut egui::Ui, c: &mut Comp, cx: &mut Cx) {
    let p = ui::pal(ui);
    ui.label(RichText::new("Dynamics processor keeping loud and quiet words balanced.").color(p.text_mu));
    ui.add_space(6.0);
    if let Some(t) = comp_graph(ui, &{ *c }, &cx.fx) {
        c.threshold_db = t.clamp(-50.0, 0.0);
    }
    ui.add_space(8.0);
    ui::faceplate_bay(ui, "DYNAMICS", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(16.0, 10.0);
            ui::Knob::new("Threshold", &mut c.threshold_db, -50.0, 0.0, 1.0, -24.0, "dB")
                .size(ui::KnobSize::Large)
                .decimals(0)
                .show(ui);
            ui::Knob::new("Ratio", &mut c.ratio, 1.0, 20.0, 0.5, 3.0, ":1")
                .size(ui::KnobSize::Medium)
                .log()
                .show(ui);
        });
    });
    ui.add_space(8.0);
    ui::faceplate_bay(ui, "ENVELOPE & OUTPUT", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(14.0, 10.0);
            ui::Knob::new("Attack", &mut c.attack_ms, 0.5, 50.0, 0.5, 5.0, "ms")
                .size(ui::KnobSize::Small)
                .show(ui);
            ui::Knob::new("Release", &mut c.release_ms, 20.0, 1000.0, 10.0, 120.0, "ms")
                .size(ui::KnobSize::Small)
                .decimals(0)
                .show(ui);
            ui::Knob::new("Makeup", &mut c.makeup_db, 0.0, 24.0, 0.5, 4.0, "dB")
                .size(ui::KnobSize::Medium)
                .show(ui);
        });
    });
}

/// Compressor curve with the live level, plus an eased gain-reduction bar. Returns a dragged threshold.
fn comp_graph(ui: &mut egui::Ui, c: &dsp::Comp, m: &dsp::FxMeter) -> Option<f32> {
    let pal = ui::pal(ui);
    let gr = -m.change_db;
    ui.horizontal(|ui| {
        let dot = (m.level_db, m.level_db - gr + c.makeup_db, pal.accent);
        let t = level_graph(ui, -60.0, 12.0, c.threshold_db, None, |i| dsp::comp_curve_db(c, i), Some(dot));
        let (bar, resp) = ui.allocate_exact_size(Vec2::new(12.0, 200.0), Sense::hover());
        ui.painter().rect(bar, 4.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
        let frac = (gr / 24.0).clamp(0.0, 1.0);
        let eased = if ui::reduced_motion() {
            frac
        } else {
            ui.ctx().animate_value_with_time(resp.id.with("gr"), frac, 0.25)
        };
        let h = bar.height() * eased;
        if h > 0.5 {
            ui.painter().rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width(), h)), 3.0, pal.warn);
        }
        ui.vertical(|ui| {
            ui.label(RichText::new(format!("−{gr:.1} dB")).font(ui::semibold(20.0)).color(if gr > 0.5 { pal.warn } else { pal.accent }));
            ui.label(RichText::new("gain reduction").small().color(pal.text2));
            ui.add_space(8.0);
            ui.label(RichText::new("Mint: curve · Amber: threshold").small().color(pal.text2));
            ui.label(RichText::new("Drag graph to move threshold.").small().color(pal.text2));
        });
        t
    })
    .inner
}
