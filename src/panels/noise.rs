//! Noise removal's controls.

use super::Cx;
use crate::dsp::{Denoiser, Listen, Meters, NOISE_BANDS, Params, SPEC_BINS, SPEC_LO, SPEC_SPAN};
use crate::graphs::band_fill;
use crate::ui::{self, Mark};
use eframe::egui::{self, Align2, FontId, Pos2, Sense, Shape, Stroke, Vec2};

pub fn show(ui: &mut egui::Ui, pr: &mut Params, cx: &mut Cx) {
    denoise_view(ui, cx.m);
    let live = ui.is_enabled();
    let p = ui::pal(ui);
    let removing = match (live, cx.m.holding) {
        (false, _) => "Off".into(),
        (_, true) => format!("Removing {:.0} dB, keeping your note", cx.m.denoise_db.abs()),
        _ => format!("Removing {:.0} dB", cx.m.denoise_db.abs()),
    };
    ui::legend(
        ui,
        &[
            (Mark::Line, p.text2, "From your mic"),
            (Mark::Fill, p.accent, "What stays"),
            (Mark::Fill, p.warn, "Taken away"),
            (Mark::Dash, p.warn, "Your room"),
            (Mark::Line, p.accent, &removing),
        ],
    );
    ui.add_space(8.0);

    ui::columns(ui, &["How much", "How much of it where", "Engine"], 260.0, |ui, i| match i {
        0 => {
            ui::Slider::new("Strength", &mut pr.denoise_strength, 0.0, 1.0, 0.05, 1.0, "%").percent().show(ui);
            ui::Slider::new("At most", &mut pr.denoise_limit_db, 6.0, 60.0, 1.0, 60.0, "dB")
                .show(ui)
                .on_hover_text("The most it takes away, so some of the room stays. 60 dB = no limit. Around 24 dB helps when the rest of the noise sounds watery");
            ui::Slider::new("Keep notes", &mut pr.denoise_guard, 0.0, 1.0, 0.05, 1.0, "%")
                .percent()
                .show(ui)
                .on_hover_text("Keeps held notes and whispers when the engine takes them for noise. Turn it down if music in the room comes through");
            ui::Slider::new("Between words", &mut pr.denoise_strict, 0.0, 1.0, 0.05, 0.0, "%")
                .percent()
                .show(ui)
                .on_hover_text("Takes away more while nobody talks or sings");
        }
        1 => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let width = ui.available_width() / NOISE_BANDS.len() as f32;
                for ((amount, name), hz) in pr.denoise_bands.iter_mut().zip(["Rumble", "Lows", "Mids", "Presence", "Hiss"]).zip(NOISE_BANDS) {
                    let at = if hz < 1000.0 { format!("Around {hz:.0} Hz") } else { format!("Around {:.0} kHz", hz / 1000.0) };
                    ui::Slider::new(name, amount, 0.0, 1.0, 0.05, 1.0, "%").percent().width(width).vertical(ui).on_hover_text(at);
                }
            });
        }
        _ => {
            ui::choice(ui, &mut pr.denoiser, &[(Denoiser::DeepFilterNet, "DeepFilterNet"), (Denoiser::RNNoise, "RNNoise")]);
            ui::caption(
                ui,
                match pr.denoiser {
                    Denoiser::RNNoise => "Light on the processor",
                    Denoiser::DeepFilterNet => "Cleaner in loud rooms, for more of the processor",
                },
            );
            if pr.denoiser == Denoiser::DeepFilterNet {
                ui::check(ui, &mut pr.denoise_auto_level, "Find my level by itself").on_hover_text("How loud DeepFilterNet hears you. What comes out keeps its level");
                if pr.denoise_auto_level {
                    ui::caption(ui, format!("It hears you {:+.0} dB", cx.m.denoise_level_db));
                } else {
                    ui::Slider::new("Hears you", &mut pr.denoise_level_db, -10.0, 40.0, 1.0, 16.0, "dB").show(ui);
                }
            }
            ui.add_space(4.0);
            cx.hold(ui, "Hear what it takes away", "Hold to hear only the noise it removes", Listen::Denoise);
        }
    });
}

/// Mic spectrum against the denoised one, with what noise removal took out shaded amber and the
/// room's noise as it knows it dashed.
fn denoise_view(ui: &mut egui::Ui, m: &Meters) {
    let pal = ui::pal(ui);
    let live = ui.is_enabled();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 120.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 6.0, pal.graph, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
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
        painter.text(Pos2::new(fx + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, label, FontId::proportional(11.0), pal.text2);
    }}