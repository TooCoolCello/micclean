//! Noise removal's controls.

use super::Cx;
use super::{graph, tone};
use crate::dsp::{Denoiser, GateMode, Listen, NOISE_BANDS, NoiseProfile, Params, SPEC_BINS, SPEC_LO, Spec};
use crate::graphs::band_fill;
use crate::ui::{self, Mark, Slider};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Shape, Stroke};

/// True once the button that teaches a sound is clicked.
pub fn show(ui: &mut egui::Ui, pr: &mut Params, noises: &mut [NoiseProfile], cx: &mut Cx) -> bool {
    let (p, m) = (ui::pal(ui), cx.m);
    let room = graph::room(ui);
    spectrum(ui, room.with_max_y(room.bottom() - graph::UNDER), cx);
    let (mic, stays) = graph::before_after(ui, cx.on);
    let keeps = cx.on && pr.denoise_guard > 0.0;
    let note = if tone::steady(ui, "a held note", keeps && m.holding, 1.0) && keeps { "Keeping your note" } else { "" };
    let taken = if cx.on { format!("{:.0} dB", cx.slow.denoise_db.abs()) } else { "−".into() };
    let keys = [(Mark::Fill, mic, "From your mic"), (Mark::Fill, stays, "What stays"), (Mark::Dash, p.text2, "Your room")];
    // Off, only your mic is drawn.
    graph::legend(ui, if cx.on { &keys } else { &keys[..1] }, &[("", 110.0, note.into()), ("Taken away", 44.0, taken)]);
    graph::controls(ui, |ui| {
        ui::columns(ui, &["How much", "How much of it where", "Engine"], 230.0, |ui, i| match i {
            0 => amounts(ui, pr),
            1 => bands(ui, pr),
            _ => engine(ui, pr, cx),
        });
        learned(ui, pr, noises)
    })
}

fn amounts(ui: &mut egui::Ui, pr: &mut Params) {
    Slider::new("Strength", &mut pr.denoise_strength, 0.0, 1.0, 0.05, 1.0, "%").percent().show(ui);
    Slider::new("At most", &mut pr.denoise_limit_db, 6.0, 60.0, 1.0, 60.0, "dB")
        .top("No limit")
        .show(ui)
        .on_hover_text("The most it takes away, so some of the room stays. Around 24 dB helps when the rest of the noise sounds watery");
    Slider::new("Keep notes", &mut pr.denoise_guard, 0.0, 1.0, 0.05, 1.0, "%")
        .percent()
        .show(ui)
        .on_hover_text("Keeps held notes and whispers when the engine takes them for noise. Turn it down if music in the room comes through");
    Slider::new("Between words", &mut pr.denoise_strict, 0.0, 1.0, 0.05, 0.0, "%")
        .percent()
        .show(ui)
        .on_hover_text("Takes away more while nobody talks or sings");
}

fn bands(ui: &mut egui::Ui, pr: &mut Params) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let part = ui.available_width() / NOISE_BANDS.len() as f32;
        for ((amount, name), hz) in pr.denoise_bands.iter_mut().zip(["Rumble", "Lows", "Mids", "Presence", "Hiss"]).zip(NOISE_BANDS) {
            let at = if hz < 1000.0 { format!("Around {hz:.0} Hz") } else { format!("Around {:.0} kHz", hz / 1000.0) };
            let slider = Slider::new(name, amount, 0.0, 1.0, 0.05, 1.0, "%").percent();
            ui.allocate_ui(egui::vec2(part, 152.0), |ui| ui.vertical_centered(|ui| slider.vertical(ui).on_hover_text(at)));
        }
    });
}

fn engine(ui: &mut egui::Ui, pr: &mut Params, cx: &mut Cx) {
    ui::caption_line(ui, if pr.denoiser == Denoiser::DeepFilterNet { "Cleaner in loud rooms, for more of the processor" } else { "Light on the processor" });
    ui::choice_with(ui, &mut pr.denoiser, &[(Denoiser::DeepFilterNet, "DeepFilterNet", ""), (Denoiser::RNNoise, "RNNoise", "")], true);
    let deep = pr.denoiser == Denoiser::DeepFilterNet;
    let only = "Only DeepFilterNet needs this";
    ui.add_enabled_ui(deep, |ui| {
        graph::check(ui, &mut pr.denoise_auto_level, "Find my level by itself", "")
            .on_hover_text("How loud DeepFilterNet hears you. What comes out keeps its level")
            .on_disabled_hover_text(only);
    });
    // Found by itself, the slider shows what it found.
    let mut found = cx.m.denoise_level_db;
    let by_hand = !pr.denoise_auto_level;
    let level = if by_hand { &mut pr.denoise_level_db } else { &mut found };
    ui.add_enabled_ui(deep && by_hand, |ui| {
        Slider::new("Hears you", level, -10.0, 40.0, 1.0, 16.0, "dB")
            .show(ui)
            .on_hover_text("How much louder than you are DeepFilterNet hears you")
            .on_disabled_hover_text(if deep { "How much louder than you are it hears you, found by itself" } else { only });
    });
    graph::line(ui, |ui| cx.hold(ui, "Hear what it takes away", "Hold to hear only the noise it removes", Listen::Denoise));
}

/// The sounds that were taught, which the gate mutes.
fn learned(ui: &mut egui::Ui, pr: &Params, noises: &mut [NoiseProfile]) -> bool {
    let about = match pr.gate_mode {
        _ if !pr.gate => "The gate mutes the sounds you teach it, and it's off",
        GateMode::Level => "The gate mutes the sounds you teach it, once it goes by voice",
        GateMode::Voice if noises.is_empty() => "Teach the gate sounds to mute, like a keyboard or a chair",
        GateMode::Voice => "The gate mutes the ones that are ticked",
    };
    let mut teach = false;
    let button = |ui: &mut egui::Ui| teach = ui::icon_button(ui, true, ui::icon::ADD, "Learn a sound").clicked();
    if noises.is_empty() {
        ui::setting(ui, ui::icon::LEARN, "Learned sounds", about, button);
    } else {
        ui::group(ui, ui::icon::LEARN, "Learned sounds", about, button, |ui| {
            ui.add_space(4.0);
            ui::bare_columns(ui, &vec![""; noises.len()], 180.0, |ui, i| {
                let n = &mut noises[i];
                let about = if n.profile.outdated() { crate::pages::OUTDATED } else { "Off lets this sound through for now" };
                ui::check(ui, &mut n.enabled, &n.name).on_hover_text(format!("{}\n{about}", n.name));
            });
        });
    }
    teach
}

/// Your mic over frequency, what noise removal leaves of it, and the room's noise as it knows it.
fn spectrum(ui: &egui::Ui, rect: Rect, cx: &Cx) {
    let (p, m) = (ui::pal(ui), cx.m);
    let painter = graph::plot(ui, rect);
    graph::hz_lines(ui, &painter, rect, SPEC_LO);
    // The outer bins go on to the edges.
    let line = |of: &Spec| -> Vec<Pos2> {
        let at = |k: usize| ((k as f32 - 0.5) / SPEC_BINS as f32).clamp(0.0, 1.0);
        let y = |db: f32| rect.bottom() - rect.height() * ((db + 90.0) / 90.0).clamp(0.0, 1.0);
        (0..SPEC_BINS + 2).map(|k| Pos2::new(rect.left() + rect.width() * at(k), y(of.0[k.clamp(1, SPEC_BINS) - 1]))).collect()
    };
    let fill = |of: &Spec, color: Color32| painter.add(band_fill(line(of).into_iter().map(|p| (p, Pos2::new(p.x, rect.bottom()))), color));
    let (mic, stays) = graph::fills(ui, cx.on);
    fill(&m.spec_in, mic);
    if cx.on {
        fill(&m.spec_clean, stays);
        painter.extend(Shape::dashed_line(&line(&m.room), Stroke::new(1.5, p.text2), 4.0, 3.0));
    }
    ui.interact(rect, ui.scope_id().with("noise"), Sense::hover())
        .on_hover_text("Your sound right now, low tones left and high ones right. The grey above the colour is what it takes away. The dashed line is the noise of your room, as it knows it.");
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests::{all_in_reach, open, slide};
    use super::super::tone::tests::at;
    use super::*;
    use crate::{Page, dsp};

    fn click(s: &mut crate::shot::Shot, text: &str, by: f32) {
        let p = at(s, text);
        s.act(&format!("click {},{}", p.x + by, p.y));
    }

    #[test]
    fn noise_removal_fits_a_small_window() {
        let texts = [
            "What stays", "Taken away", "Strength", "At most", "Keep notes", "Between words", "Rumble", "Hiss", "DeepFilterNet", "RNNoise",
            "Find my level by itself", "Hears you", "Hear what it takes away", "Learned sounds", "Learn a sound",
        ];
        all_in_reach(Page::Noise, &texts);
    }

    #[test]
    fn it_only_says_it_keeps_a_note_when_it_does() {
        let note = |i: usize| {
            let ph = std::f32::consts::TAU * 420.0 * i as f32 / dsp::SR;
            0.02 * (ph.sin() + 0.15 * (2.0 * ph).sin())
        };
        for guard in [1.0, 0.0] {
            let pr = Params { denoiser: Denoiser::RNNoise, denoise_guard: guard, ..Params::default() };
            let mut s = open(Page::Noise, pr, (0..4 * dsp::FRAME * 100).map(note).collect(), [1320, 820]);
            s.run(2.0, vec![]);
            assert!(s.app.meters.holding, "there's a note");
            assert_eq!(s.find("Keeping your note").is_some(), guard > 0.0, "Keep notes at {guard}");
        }
    }

    #[test]
    fn its_controls_do_what_they_say() {
        let mut s = open(Page::Noise, Params::default(), Vec::new(), [1320, 820]);
        // At its top "At most" is no limit, and it says so.
        assert!(s.find("No limit").is_some() && s.find("60 dB").is_none());
        slide(&mut s, "At most", -100.0);
        assert!((6.0..60.0).contains(&s.app.saved.params.denoise_limit_db) && s.find("No limit").is_none());
        // Each band's slider is its own.
        for (i, name) in ["Rumble", "Lows", "Mids", "Presence", "Hiss"].into_iter().enumerate() {
            let p = at(&s, name);
            s.act(&format!("drag {},{} {},{}", p.x, p.y + 30.0, p.x, p.y + 90.0));
            let bands = s.app.saved.params.denoise_bands;
            assert!(bands[i] < 0.9 && bands[i + 1..].iter().all(|b| *b == 1.0), "{name}: {bands:?}");
        }
    }

    /// Another engine, or a level by hand, moves nothing on the page.
    #[test]
    fn the_engine_and_the_level_it_hears() {
        let mut s = open(Page::Noise, Params { denoiser: Denoiser::DeepFilterNet, denoise_auto_level: true, ..Params::default() }, Vec::new(), [1320, 820]);
        let places = |s: &crate::shot::Shot| ["RNNoise", "Find my level by itself", "Hears you", "Hear what it takes away", "Learned sounds"].map(|t| at(s, t));
        let before = places(&s);
        let was = s.app.saved.params.denoise_level_db;
        slide(&mut s, "Hears you", 60.0);
        assert_eq!(s.app.saved.params.denoise_level_db, was, "it finds the level by itself");
        click(&mut s, "Find my level by itself", 0.0);
        slide(&mut s, "Hears you", 60.0);
        assert!(!s.app.saved.params.denoise_auto_level && s.app.saved.params.denoise_level_db != was);
        click(&mut s, "RNNoise", 0.0);
        assert!(s.app.saved.params.denoiser == Denoiser::RNNoise && s.find("Light on the processor").is_some());
        click(&mut s, "Find my level by itself", 0.0);
        assert!(!s.app.saved.params.denoise_auto_level, "RNNoise has no use for it");
        assert_eq!(before, places(&s), "nothing moves");
    }

    #[test]
    fn learned_sounds_are_ticked_here_and_taught_on_their_page() {
        let mut s = open(Page::Noise, Params::default(), Vec::new(), [1320, 820]);
        assert!(s.find("Teach the gate sounds to mute").is_some());
        let profile = dsp::Profile { mean: [0.0; dsp::NB], var: [4.0; dsp::NB], floor_raw_db: Some(-60.0), floor_db: None };
        for name in ["Keyboard", "Chair"] {
            s.app.saved.profiles.noises.push(NoiseProfile { name: name.into(), enabled: true, profile: profile.clone() });
        }
        s.run(0.1, vec![]);
        click(&mut s, "Chair", 0.0);
        assert_eq!(s.app.saved.profiles.noises.iter().map(|n| n.enabled).collect::<Vec<_>>(), [true, false]);
        // It says so where the gate that mutes them doesn't.
        s.app.saved.params.gate_mode = GateMode::Level;
        s.run(0.1, vec![]);
        assert!(s.find("once it goes by voice").is_some());
        s.app.saved.params.gate = false;
        s.run(0.1, vec![]);
        assert!(s.find("and it's off").is_some());
        click(&mut s, "Learn a sound", 0.0);
        assert_eq!(s.app.page, Page::Learn);
    }
}
