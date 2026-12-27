//! Soften S sounds' controls.

use super::Cx;
use crate::dsp::Deess;
use crate::{graphs, ui};
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, d: &mut Deess, cx: &mut Cx) {
    let p = ui::pal(ui);
    let cut = -cx.fx.change_db;
    ui.label(RichText::new("Dynamic sibilance control targeting sharp 5 kHz+ S sounds.").color(p.text_mu));
    ui.add_space(6.0);
    ui::faceplate_bay(ui, "SIBILANCE METERS", |ui| {
        let (lvl, thr) = (cx.fx.level_db, d.threshold_db);
        let hot = if lvl > thr { p.warn } else { p.accent };
        graphs::meter_row(ui, "S band (5 kHz+)", lvl, -60.0, 0.0, Some(thr), hot, &format!("{lvl:.0} dB").replace('-', "−"));
        graphs::meter_row(ui, "Gain reduction", cut, 0.0, 12.0, None, p.warn, &format!("−{cut:.1} dB"));
    });
    ui.add_space(8.0);
    ui::faceplate_bay(ui, "DETECTOR", |ui| {
        ui.horizontal(|ui| {
            ui::Knob::new("Threshold", &mut d.threshold_db, -50.0, 0.0, 1.0, -24.0, "dB")
                .size(ui::KnobSize::Large)
                .decimals(0)
                .show(ui);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(18.0);
                ui.label(RichText::new("Lower threshold catches softer S sounds.").small().color(p.text2));
                ui.label(RichText::new("Drag up/down or click a side to nudge.").small().color(p.text2));
            });
        });
    });
}
