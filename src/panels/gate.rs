//! The voice gate's controls.

use super::Cx;
use crate::dsp::{Meters, Params};
use crate::graphs::{self, History, level_graph};
use crate::ui;
use eframe::egui::{self, RichText};

pub fn show<const N: usize>(ui: &mut egui::Ui, pr: &mut Params, pitch: &History<(f32, bool), N>, cx: &mut Cx) {
    let p = ui::pal(ui);
    ui.label(RichText::new("Mutes background noise between words while holding open for speech and singing.").color(p.text_mu));
    ui.add_space(6.0);
    if let Some(t) = gate_graph(ui, pr, cx.m) {
        pr.gate_threshold_db = t.clamp(-80.0, -10.0);
    }
    ui.add_space(8.0);

    // Trigger bay + Envelope & Depth bay
    ui::faceplate_bay(ui, "TRIGGER & VOICE DETECTOR", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(14.0, 10.0);
            ui::Knob::new("Threshold", &mut pr.gate_threshold_db, -80.0, -10.0, 1.0, -45.0, "dB")
                .size(ui::KnobSize::Large)
                .show(ui);
            ui::Knob::new("Hysteresis", &mut pr.gate_hysteresis_db, 0.0, 20.0, 0.5, 6.0, "dB")
                .size(ui::KnobSize::Small)
                .show(ui)
                .on_hover_text("How much quieter the signal must drop before closing");
            ui::Knob::new("Voice conf", &mut pr.vad_threshold, 0.05, 0.95, 0.05, 0.5, "%")
                .size(ui::KnobSize::Small)
                .percent()
                .show(ui)
                .on_hover_text("Higher rejects more non-voice sounds");
        });
    });
    ui.add_space(8.0);

    ui::faceplate_bay(ui, "ENVELOPE & FLOOR", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(14.0, 10.0);
            ui::Knob::new("Hold", &mut pr.gate_hold_ms, 0.0, 2000.0, 25.0, 400.0, "ms")
                .size(ui::KnobSize::Medium)
                .decimals(0)
                .show(ui);
            ui::Knob::new("Attack", &mut pr.gate_attack_ms, 0.5, 50.0, 0.5, 3.0, "ms")
                .size(ui::KnobSize::Small)
                .show(ui);
            ui::Knob::new("Release", &mut pr.gate_release_ms, 10.0, 500.0, 10.0, 60.0, "ms")
                .size(ui::KnobSize::Small)
                .decimals(0)
                .show(ui);
            ui::Knob::new("Floor", &mut pr.gate_floor_db, -90.0, 0.0, 1.0, -60.0, "dB")
                .size(ui::KnobSize::Medium)
                .decimals(0)
                .show(ui)
                .on_hover_text("Attenuation when closed (−90 dB = silent)");
        });
    });
    ui.add_space(8.0);

    ui::faceplate_bay(ui, "SINGING DETECTOR (LAST 6 S)", |ui| {
        graphs::pitch_view(ui, pitch, cx.m, "held notes keep gate open");
    });
}

/// Gate curve (open above the threshold, "volume while muted" below) with the live level, which
/// turns green while the gate is open. Returns a dragged threshold.
fn gate_graph(ui: &mut egui::Ui, p: &Params, m: &Meters) -> Option<f32> {
    let pal = ui::pal(ui);
    ui.horizontal(|ui| {
        let thr = p.gate_threshold_db;
        let color = if m.gate_open { pal.good } else { pal.text2 };
        let dot = (m.gate_level_db, m.gate_level_db + m.gate_gain_db, color);
        let close = (p.gate_hysteresis_db > 0.0).then_some(thr - p.gate_hysteresis_db);
        let curve = |i: f32| if i >= thr { i } else { i + p.gate_floor_db };
        let t = level_graph(ui, -80.0, 20.0, thr, close, curve, Some(dot));
        ui.vertical(|ui| {
            let state = if m.gate_open { "Open" } else { "Muted" };
            ui.label(RichText::new(state).font(ui::semibold(20.0)).color(color));
            ui.label(RichText::new(m.reason).small().color(pal.text2));
            ui.add_space(8.0);
            ui.label(RichText::new("Yellow dashes: opens above. Grey dashes: closes below.").small().color(pal.text2));
            ui.label(RichText::new("Drag across the graph to move the threshold.").small().color(pal.text2));
        });
        t
    })
    .inner
}
