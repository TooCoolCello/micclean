//! The clip guard's meters and controls.

use super::Cx;
use crate::dsp::Limiter;
use crate::{graphs, ui};
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, l: &mut Limiter, cx: &mut Cx) {
    let p = ui::pal(ui);
    let m = cx.m;
    let limiting = m.lim_db > 0.1;
    ui.label(
        RichText::new("Brickwall limiter fixed at −0.26 dBFS. Catches sudden peaks so nothing you send can ever clip.")
            .color(p.text_mu),
    );
    ui.add_space(10.0);
    let ceil = l.ceiling_db;
    let peak_txt = if m.out_db <= -59.0 {
        "−∞ dB".into()
    } else {
        format!("{:.1} dB", m.out_db).replace('-', "−")
    };
    let lim_txt = if limiting {
        format!("−{:.1} dB", m.lim_db)
    } else {
        "Idle".into()
    };
    ui::faceplate_bay(ui, "LIVE CEILING & REDUCTION", |ui| {
        let col = if limiting { p.warn } else { p.accent };
        graphs::meter_row(ui, "Output peak", m.out_db, -60.0, 0.0, Some(ceil), col, &peak_txt);
        graphs::meter_row(ui, "Gain reduction", m.lim_db, 0.0, 12.0, None, p.warn, &lim_txt);
    });
    ui.add_space(8.0);

    ui::faceplate_bay(ui, "HARDWARE SPEC", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(20.0, 8.0);
            for (k, v, hi) in [
                ("CEILING", format!("{ceil:.2} dBFS").replace('-', "−"), false),
                ("STATUS", if limiting { "Catching peaks".into() } else { "Clear".into() }, limiting),
                ("MODE", "Always on (even in bypass)".into(), false),
            ] {
                ui.vertical(|ui| {
                    ui.label(RichText::new(k).size(11.0).color(p.text2));
                    ui.label(RichText::new(v).font(ui::semibold(13.0)).color(if hi { p.warn } else { p.text }));
                });
            }
        });
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new("No controls here — it looks after itself. If it works on every word, turn Loudness down in the top strip or Output tab.")
            .small()
            .color(p.text2),
    );
}
