//! Noise removal's controls.

use super::Cx;
use crate::dsp::{Denoiser, Meters, Params, SPEC_BINS, SPEC_LO, SPEC_SPAN};
use crate::graphs::band_fill;
use crate::ui;
use eframe::egui::{self, Align, Align2, FontId, Layout, Pos2, RichText, Sense, Shape, Stroke, Vec2};

/// `deep`: DeepFilterNet is loaded, or why it isn't.
pub fn show(ui: &mut egui::Ui, pr: &mut Params, deep: (bool, Option<&str>), cx: &mut Cx) {
    let p = ui::pal(ui);
    ui.label(RichText::new("Removes fans, keyboard clicks, and room noise while preserving voice.").color(p.text_mu));
    ui.add_space(6.0);
    denoise_view(ui, cx.m);
    ui.add_space(10.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let half = ((ui.available_width() - 12.0) * 0.56).max(210.0);
        let rest = (ui.available_width() - 12.0 - half).max(180.0);

        ui.allocate_ui_with_layout(egui::vec2(half, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.set_width(half);
            ui::faceplate_bay(ui, "SUPPRESSION", |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    ui::Knob::new("Strength", &mut pr.denoise_strength, 0.0, 1.0, 0.05, 1.0, "%")
                        .size(ui::KnobSize::Large)
                        .percent()
                        .show(ui);
                    ui::Knob::new("Sing protect", &mut pr.sing_protect, 0.0, 1.0, 0.05, 0.3, "%")
                        .size(ui::KnobSize::Medium)
                        .percent()
                        .show(ui)
                        .on_hover_text("Back off noise removal on held sung notes if they sound thin");
                });
            });
        });

        ui.allocate_ui_with_layout(egui::vec2(rest, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.set_width(rest);
            ui::faceplate_bay(ui, "MODEL ENGINE", |ui| {
                ui::seg_choice(
                    ui,
                    &mut pr.denoiser,
                    &[(Denoiser::DeepFilterNet, "DeepFilterNet"), (Denoiser::RNNoise, "RNNoise")],
                );
                ui.add_space(6.0);
                let note = match (pr.denoiser, deep) {
                    (Denoiser::RNNoise, _) => "Light on CPU and gentle on held sung notes.".to_string(),
                    (Denoiser::DeepFilterNet, (true, _)) => "Cleaner voice in loud rooms (~10% of one CPU core).".to_string(),
                    (Denoiser::DeepFilterNet, (_, Some(e))) => format!("DeepFilterNet failed ({e}); running RNNoise."),
                    (Denoiser::DeepFilterNet, _) => "Loading DeepFilterNet… RNNoise runs until ready.".to_string(),
                };
                ui.label(RichText::new(note).small().color(p.text2));
            });
        });
    });
}

/// Mic spectrum against the denoised one, with what noise removal took out shaded amber.
fn denoise_view(ui: &mut egui::Ui, m: &Meters) {
    let pal = ui::pal(ui);
    let live = ui.is_enabled();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 120.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
    let x = |i: usize| rect.left() + rect.width() * (i as f32 + 0.5) / SPEC_BINS as f32;
    let y = |db: f32| rect.bottom() - rect.height() * ((db + 90.0) / 90.0).clamp(0.0, 1.0);
    let clean = |i: usize| if live { m.spec_clean.0[i] } else { m.spec_in.0[i] };
    let removed = (0..SPEC_BINS).map(|i| (Pos2::new(x(i), y(m.spec_in.0[i].max(clean(i)))), Pos2::new(x(i), y(clean(i)))));
    painter.add(band_fill(removed, pal.warn.gamma_multiply(0.35)));
    let floor = (0..SPEC_BINS).map(|i| (Pos2::new(x(i), y(clean(i))), Pos2::new(x(i), rect.bottom())));
    painter.add(band_fill(floor, pal.accent.gamma_multiply(0.28)));
    painter.add(Shape::line((0..SPEC_BINS).map(|i| Pos2::new(x(i), y(m.spec_in.0[i]))).collect(), Stroke::new(1.0, pal.text2)));
    painter.add(Shape::line((0..SPEC_BINS).map(|i| Pos2::new(x(i), y(clean(i)))).collect(), Stroke::new(2.0, pal.accent)));
    for (f, label) in [(100.0, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
        let fx = rect.left() + rect.width() * (f / SPEC_LO).ln() / SPEC_SPAN.ln();
        painter.vline(fx, rect.y_range(), Stroke::new(1.0, pal.divider));
        painter.text(Pos2::new(fx + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, label, FontId::proportional(10.0), pal.text2);
    }
    let text = if live { format!("Removing −{:.0} dB", m.denoise_db) } else { "Off".into() };
    painter.text(rect.left_top() + Vec2::new(8.0, 6.0), Align2::LEFT_TOP, text, ui::semibold(12.0), pal.accent);
    painter.text(rect.right_top() + Vec2::new(-8.0, 6.0), Align2::RIGHT_TOP, "grey: mic · mint: kept · amber: removed", FontId::proportional(10.0), pal.text2);
}
