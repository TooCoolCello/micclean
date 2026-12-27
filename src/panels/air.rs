//! Air's controls.

use super::Cx;
use crate::dsp::{self, Air};
use crate::{graphs, ui};
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, a: &mut Air, cx: &mut Cx) {
    let p = ui::pal(ui);
    let lift = if cx.on { format!("+{:.1} dB", cx.fx.change_db) } else { "off".into() };
    ui.label(RichText::new("Opens up top-end presence while automatically backing off on S sounds.").color(p.text_mu));
    ui.add_space(6.0);
    ui::faceplate_bay(ui, "PRESENCE LIFT", |ui| {
        graphs::meter_row(ui, "Top end lifted", cx.fx.change_db, 0.0, dsp::AIR_MAX_DB, None, p.accent, &lift);
    });
    ui.add_space(8.0);
    ui::faceplate_bay(ui, "SHELF EXCITER", |ui| {
        ui.horizontal(|ui| {
            ui::Knob::new("Air", &mut a.amount, 0.0, 1.0, 0.05, 0.35, "%")
                .size(ui::KnobSize::Large)
                .percent()
                .show(ui);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(18.0);
                ui.label(RichText::new(format!("Dynamic high shelf up to +{:.0} dB.", dsp::AIR_MAX_DB)).small().color(p.text2));
            });
        });
    });
}
