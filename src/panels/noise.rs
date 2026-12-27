//! Noise removal's controls.

use super::{Cx, knobs, switch};
use crate::dsp::{Denoiser, Listen, Meters, NOISE_BANDS, Params, SPEC_BINS, SPEC_LO, SPEC_SPAN};
use crate::graphs::band_fill;
use crate::ui;
use eframe::egui::{self, Align2, FontId, Pos2, RichText, Sense, Shape, Stroke, Vec2};

pub fn show(ui: &mut egui::Ui, pr: &mut Params, cx: &mut Cx) {
    let p = ui::pal(ui);
    ui.label(RichText::new("Removes fans, keyboard clicks, and room noise while preserving voice.").color(p.text_mu));
    ui.add_space(6.0);
    denoise_view(ui, cx.m);
    ui.add_space(10.0);

    ui::faceplate_bay(ui, "SUPPRESSION", |ui| {
        knobs(ui, |ui| {
            ui::Knob::new("Strength", &mut pr.denoise_strength, 0.0, 1.0, 0.05, 1.0, "%").size(ui::KnobSize::Large).percent().show(ui);
            ui::Knob::new("At most", &mut pr.denoise_limit_db, 6.0, 60.0, 1.0, 60.0, "dB")
                .show(ui)
                .on_hover_text("The most it takes away, so some of the room stays. 60 dB = no limit. Around 24 dB helps when the rest of the noise sounds watery");
            ui::Knob::new("Keep notes", &mut pr.denoise_guard, 0.0, 1.0, 0.05, 1.0, "%")
                .percent()
                .show(ui)
                .on_hover_text("Keeps held notes and whispers when the engine takes them for noise. Turn it down if music in the room comes through");
            ui::Knob::new("Between words", &mut pr.denoise_strict, 0.0, 1.0, 0.05, 0.0, "%")
                .percent()
                .show(ui)
                .on_hover_text("Takes away more while nobody talks or sings");
        });
    });
    ui.add_space(8.0);

    ui::faceplate_bay(ui, "HOW MUCH OF IT WHERE", |ui| {
        knobs(ui, |ui| {
            for ((amount, name), hz) in pr.denoise_bands.iter_mut().zip(["Rumble", "Lows", "Mids", "Presence", "Hiss"]).zip(NOISE_BANDS) {
                let at = if hz < 1000.0 { format!("Around {hz:.0} Hz") } else { format!("Around {:.0} kHz", hz / 1000.0) };
                ui::Knob::new(name, amount, 0.0, 1.0, 0.05, 1.0, "%").size(ui::KnobSize::Small).percent().show(ui).on_hover_text(at);
            }
        });
    });
    ui.add_space(8.0);

    ui::faceplate_bay(ui, "ENGINE", |ui| {
        ui::seg_choice(ui, &mut pr.denoiser, &[(Denoiser::DeepFilterNet, "DeepFilterNet"), (Denoiser::RNNoise, "RNNoise")]);
        ui.add_space(6.0);
        let note = match pr.denoiser {
            Denoiser::RNNoise => "Light on CPU.",
            Denoiser::DeepFilterNet => "Cleaner voice in loud rooms, for more CPU.",
        };
        ui.label(RichText::new(note).small().color(p.text2));
        if pr.denoiser == Denoiser::DeepFilterNet {
            ui.add_space(6.0);
            switch(ui, &mut pr.denoise_auto_level, "Find my level by itself").on_hover_text("How loud DeepFilterNet hears you. What comes out keeps its level");
            if pr.denoise_auto_level {
                ui.label(RichText::new(format!("It hears you {:+.0} dB", cx.m.denoise_level_db)).small().color(p.text2));
            } else {
                ui::Knob::new("Hears you", &mut pr.denoise_level_db, -10.0, 40.0, 1.0, 16.0, "dB").size(ui::KnobSize::Small).show(ui);
            }
        }
    });
    ui.add_space(8.0);
    cx.hold(ui, "Hear what it takes away", Listen::Denoise);
}

/// Mic spectrum against the denoised one, with what noise removal took out shaded amber and the
/// room's noise as it knows it dashed.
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
    if live {
        let room: Vec<_> = (0..SPEC_BINS).map(|i| Pos2::new(x(i), y(m.room.0[i]))).collect();
        painter.extend(Shape::dashed_line(&room, Stroke::new(1.0, pal.warn), 4.0, 3.0));
    }
    for (f, label) in [(100.0, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
        let fx = rect.left() + rect.width() * (f / SPEC_LO).ln() / SPEC_SPAN.ln();
        painter.vline(fx, rect.y_range(), Stroke::new(1.0, pal.divider));
        painter.text(Pos2::new(fx + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, label, FontId::proportional(10.0), pal.text2);
    }
    let text = match live {
        true if m.holding => format!("Removing −{:.0} dB · keeping your note", m.denoise_db),
        true => format!("Removing −{:.0} dB", m.denoise_db),
        false => "Off".into(),
    };
    painter.text(rect.left_top() + Vec2::new(8.0, 6.0), Align2::LEFT_TOP, text, ui::semibold(12.0), pal.accent);
    painter.text(rect.right_top() + Vec2::new(-8.0, 6.0), Align2::RIGHT_TOP, "grey: mic · mint: kept · amber: removed · dashed: your room", FontId::proportional(10.0), pal.text2);
}
