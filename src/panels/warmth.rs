//! Warmth's controls.

use super::Cx;
use crate::dsp::Warmth;
use crate::{graphs, ui};
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, w: &mut Warmth, cx: &mut Cx) {
    let p = ui::pal(ui);
    let added = if cx.on { format!("{:.0} dB", cx.fx.level_db).replace('-', "−") } else { "off".into() };
    ui.label(RichText::new("Soft tube/tape saturation adding warm even harmonics.").color(p.text_mu));
    ui.add_space(6.0);
    ui::faceplate_bay(ui, "HARMONICS", |ui| {
        graphs::meter_row(ui, "Harmonics added", cx.fx.level_db, -60.0, 0.0, None, p.accent, &added);
    });
    ui.add_space(8.0);
    ui::faceplate_bay(ui, "SATURATION STAGE", |ui| {
        ui.horizontal(|ui| {
            ui::Knob::new("Drive", &mut w.amount, 0.0, 1.0, 0.05, 0.3, "%")
                .size(ui::KnobSize::Large)
                .percent()
                .show(ui);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(18.0);
                ui.label(RichText::new("Adds subtle fullness without muddying clarity.").small().color(p.text2));
            });
        });
    });
}
