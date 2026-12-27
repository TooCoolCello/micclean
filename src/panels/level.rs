//! Auto level's controls.

use super::Cx;
use crate::dsp::Params;
use crate::graphs::{self, History};
use crate::ui;
use eframe::egui::{self, RichText};

pub fn show<const N: usize>(ui: &mut egui::Ui, pr: &mut Params, gain: &History<f32, N>, _cx: &mut Cx) {
    let p = ui::pal(ui);
    ui.label(RichText::new("Automatic gain control: lifts quiet phrases and calms loud ones smoothly.").color(p.text_mu));
    ui.add_space(6.0);
    graphs::history_graph(
        ui,
        gain,
        -12.0,
        pr.agc_max_gain_db.max(1.0),
        Some(0.0),
        p.accent,
        "gain applied, last 30 s",
    );
    ui.add_space(10.0);
    ui::faceplate_bay(ui, "LEVELER", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(18.0, 10.0);
            ui::Knob::new("Target level", &mut pr.agc_target_db, -36.0, -10.0, 0.5, -18.0, "dB")
                .size(ui::KnobSize::Large)
                .show(ui);
            ui::Knob::new("Max boost", &mut pr.agc_max_gain_db, 0.0, 30.0, 1.0, 15.0, "dB")
                .size(ui::KnobSize::Medium)
                .decimals(0)
                .show(ui);
        });
    });
}
