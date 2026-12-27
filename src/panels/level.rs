//! Auto level's controls.

use super::gate::pull;
use super::{Cx, bays, knobs, switch};
use crate::dsp::Params;
use crate::graphs::{self, History};
use crate::ui::{self, Knob, KnobSize};
use eframe::egui::{self, Align2, CursorIcon, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};

/// The quick starts: speed, tolerance, most boost, most cut and whether it goes by loudness.
type Style = (f32, f32, f32, f32, bool);
const STYLES: [(Style, &str, &str); 4] = [
    ((3.0, 3.0, 10.0, 8.0, true), "Natural", "Only brings you back when you drift off. Keeps your own louds and softs."),
    ((5.0, 0.0, 15.0, 12.0, false), "Steady", "Slowly brings you to the target and holds you there."),
    ((60.0, 0.0, 20.0, 20.0, true), "Ride", "Evens out whole phrases, like a hand on the fader. For moving around the mic; too flat for a song with louds and softs."),
    ((15.0, 0.0, 24.0, 20.0, false), "Strong", "Evens out single words. The most you hear it work."),
];

pub fn show<const N: usize>(ui: &mut egui::Ui, pr: &mut Params, gain: &History<f32, N>, cx: &mut Cx) {
    let (p, m) = (ui::pal(ui), cx.m);
    ui.horizontal(|ui| {
        let mut style = (pr.agc_speed_db_s, pr.agc_tolerance_db, pr.agc_max_gain_db, pr.agc_max_cut_db, pr.agc_loudness);
        if ui::seg_choice_tips(ui, &mut style, &STYLES) {
            (pr.agc_speed_db_s, pr.agc_tolerance_db, pr.agc_max_gain_db, pr.agc_max_cut_db, pr.agc_loudness) = style;
        }
        let what = "Quick starts: they set everything but the target.";
        ui.add(egui::Label::new(RichText::new(what).small().color(p.text_mu)).wrap());
    });
    ui.add_space(6.0);

    // Over pauses it shows the last it heard of you, as the engine keeps that too. In bypass its
    // meters stay as they were, so there's nothing to show.
    let idle = matches!(m.reason, "bypassed" | "no audio");
    let id = ui.scope_id().with("voice");
    let voice = m.agc_voice_db.or_else(|| ui.data(|d| d.get_temp(id))).filter(|_| !idle).map(|v| ui::eased(ui, id, v, 0.2));
    let off = voice.map(|v| pr.agc_target_db - v - m.agc_db);
    let near = pr.agc_tolerance_db + 1.0;
    let state = match off {
        _ if m.reason == "no audio" => "not running",
        _ if idle => "bypassed",
        _ if !pr.agc => "off: your voice goes through as it is",
        None => "waiting for your voice",
        _ if !m.gate_open => "waiting for you to go on",
        Some(o) if o > near && m.agc_db > pr.agc_max_gain_db - 0.1 => "as far up as it may go",
        Some(o) if o < -near && m.agc_db < 0.1 - pr.agc_max_cut_db => "as far down as it may go",
        Some(o) if o > near => "turning you up",
        Some(o) if o < -near => "turning you down",
        _ => "on target",
    };
    ui.horizontal_wrapped(|ui| {
        let now = if idle || m.agc_db.abs() < 0.05 { "0.0 dB".into() } else { format!("{:+.1} dB", m.agc_db).replace('-', "−") };
        ui.label(RichText::new(now).font(ui::semibold(20.0)).color(if pr.agc && !idle { p.accent } else { p.text2 }));
        ui.label(RichText::new(state).small().color(p.text2));
    });
    scale(ui, pr, voice, m.agc_db);
    ui.add_space(4.0);
    let w = ui.available_width();
    let levels = |ui: &mut egui::Ui| {
        cx.trace
            .graph(ui, 96.0, -60.0, 0.0, Some(pr.agc_target_db))
            .on_hover_text("Your voice, with pauses left out. Grey: as it comes in. Mint: after this. Dashed: the target.");
    };
    let history = |ui: &mut egui::Ui| {
        let (lo, hi) = (-pr.agc_max_cut_db.max(1.0), pr.agc_max_gain_db.max(1.0));
        graphs::history_graph(ui, gain, lo, hi, Some(0.0), p.accent, "gain, last 30 s");
    };
    if w >= 480.0 {
        ui.columns(2, |c| {
            levels(&mut c[0]);
            history(&mut c[1]);
        });
    } else {
        levels(ui);
        history(ui);
    }

    let d = Params::default();
    let unit = unit(pr.agc_loudness);
    bays(ui, &[("Target", 230.0), ("How far and how fast", 336.0), ("What it measures", 188.0)], |ui, i| match i {
        0 => knobs(ui, |ui| {
            Knob::new("Target", &mut pr.agc_target_db, -36.0, -10.0, 0.5, d.agc_target_db, unit)
                .size(KnobSize::Large)
                .show(ui)
                .on_hover_text("The level it brings your voice to. The effects after it work best when this stays put; use Loudness for how loud you are to others.");
            Knob::new("Tolerance", &mut pr.agc_tolerance_db, 0.0, 6.0, 0.5, d.agc_tolerance_db, "dB")
                .size(KnobSize::Small)
                .show(ui)
                .on_hover_text("Leaves you alone while you're this close to the target. More keeps your own louds and softs.");
        }),
        1 => knobs(ui, |ui| {
            Knob::new("Max boost", &mut pr.agc_max_gain_db, 0.0, 30.0, 1.0, d.agc_max_gain_db, "dB")
                .show(ui)
                .on_hover_text("The most it turns quiet phrases up. Lower it if you hear the room come up with them.");
            Knob::new("Max cut", &mut pr.agc_max_cut_db, 0.0, 30.0, 1.0, d.agc_max_cut_db, "dB")
                .show(ui)
                .on_hover_text("The most it turns loud phrases down.");
            Knob::new("Speed", &mut pr.agc_speed_db_s, 0.5, 100.0, 0.5, d.agc_speed_db_s, "dB/s")
                .log()
                .show(ui)
                .on_hover_text("The fastest it moves. Slow keeps the shape of what you sing. Fast evens out words, or with Loudness on, phrases.");
        }),
        _ => {
            switch(ui, &mut pr.agc_loudness, "Loudness (LUFS)").on_hover_text("Measures like the ear does, over the last 3 seconds of voice. When you get much louder or quieter, it starts over from there.");
            let what = if pr.agc_loudness {
                "Your voice as the ear hears it, over 3 s. Levels phrases, not each word."
            } else {
                "Your level right now. Follows each word; loudness is steadier."
            };
            ui.add(egui::Label::new(RichText::new(what).small().color(p.text2)).wrap());
        }
    });
}

fn unit(loudness: bool) -> &'static str {
    if loudness { "LUFS" } else { "dB" }
}

/// Your voice before and after on one scale, with the target to drag and how far from it a voice
/// can be and still get there.
fn scale(ui: &mut egui::Ui, pr: &mut Params, voice: Option<f32>, gain: f32) {
    const LO: f32 = -60.0;
    let p = ui::pal(ui);
    let (all, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 74.0), Sense::drag());
    let resp = resp.on_hover_cursor(CursorIcon::ResizeHorizontal);
    let painter = ui.painter_at(all.expand(1.0));
    let bar = Rect::from_min_max(all.min + Vec2::new(50.0, 18.0), all.max - Vec2::new(80.0, 16.0));
    pull(ui, &resp, |v| v.x, -LO / bar.width(), &mut pr.agc_target_db, -36.0, -10.0);
    let x = |db: f32| bar.left() + bar.width() * ((db - LO) / -LO).clamp(0.0, 1.0);
    let span = |a: f32, b: f32, y: egui::Rangef| Rect::from_x_y_ranges(x(a)..=x(b), y);
    let lanes = [0.0, 1.0].map(|k| egui::Rangef::new(bar.top() + 2.0 + 20.0 * k, bar.top() + 16.0 + 20.0 * k));
    let font = FontId::proportional(11.0);

    let t = pr.agc_target_db;
    painter.rect_filled(bar, 4.0, p.bg);
    painter.rect_filled(span(t - pr.agc_max_gain_db, t + pr.agc_max_cut_db, lanes[0]), 3.0, p.control_hover);
    let near = pr.agc_tolerance_db;
    painter.rect_filled(span(t - near, t + near, lanes[1]), 0.0, p.warn.gamma_multiply(0.25));
    let mut tick = LO;
    while tick <= 0.0 {
        painter.vline(x(tick), bar.y_range(), Stroke::new(1.0, p.divider));
        painter.text(Pos2::new(x(tick), all.bottom()), Align2::CENTER_BOTTOM, format!("{tick:.0}").replace('-', "−"), FontId::proportional(10.0), p.text2);
        tick += 12.0;
    }
    // Off, it reads the plain level: the loudness is only worked out when it's used.
    let rows = [("you", voice, p.stroke2), ("after", voice.map(|v| v + if pr.agc { gain } else { 0.0 }), p.accent)];
    for ((name, level, color), y) in rows.into_iter().zip(lanes) {
        painter.text(Pos2::new(all.left(), y.center()), Align2::LEFT_CENTER, name, font.clone(), p.text2);
        if let Some(l) = level {
            painter.rect_filled(span(LO, l, y).shrink2(Vec2::new(0.0, 3.0)), 3.0, color);
        }
        let text = level.map_or("−".into(), |l| format!("{l:.1} {}", unit(pr.agc && pr.agc_loudness)).replace('-', "−"));
        painter.text(Pos2::new(all.right(), y.center()), Align2::RIGHT_CENTER, text, font.clone(), p.text);
    }
    let hot = resp.hovered() || resp.dragged();
    painter.vline(x(t), egui::Rangef::new(bar.top() - 3.0, bar.bottom()), Stroke::new(if hot { 3.0 } else { 2.0 }, p.warn));
    let name = format!("target {t:.1} {}", unit(pr.agc_loudness)).replace('-', "−");
    painter.text(Pos2::new(x(t), all.top()), Align2::CENTER_TOP, name, font, p.warn);
    resp.on_hover_text("Drag to move the target, Shift is finer. The lighter stretch is how far from it you can be and still be brought there.");
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests::{all_in_reach, loaded, looking_changes_nothing, open};
    use super::*;
    use crate::{Tab, dsp};

    #[test]
    fn looking_at_auto_level_changes_nothing() {
        looking_changes_nothing(Tab::CleanUp, 3, loaded(), "target ");
    }

    #[test]
    fn auto_level_fits_a_small_window() {
        let texts = ["Strong", "target ", "you", "after", "gain, last 30 s", "TARGET", "TOLERANCE", "MAX BOOST", "MAX CUT", "SPEED", "Loudness (LUFS)"];
        all_in_reach(Tab::CleanUp, 3, &texts);
    }

    #[test]
    fn off_it_still_says_how_loud_you_are() {
        let clip = dsp::tests::read_wav("tests/fixtures/pink.wav");
        let pr = Params { agc: false, agc_loudness: true, gate_mode: dsp::GateMode::Level, ..Params::default() };
        let mut s = open(Tab::CleanUp, 3, pr, clip, [1320, 820]);
        s.run(2.0, vec![]);
        assert!(s.find("off: your voice").is_some());
        let (you, after) = (s.find("you").unwrap().center().y, s.find("after").unwrap().center().y);
        let plain = |y: f32| s.texts().find(|t| (t.1.center().y - y).abs() < 3.0 && t.0.ends_with(" dB")).map(|t| t.0.clone());
        assert!(plain(you).is_some() && plain(you) == plain(after), "in dB, with no gain on it: {:?} {:?}", plain(you), plain(after));
    }

    #[test]
    fn the_target_moves_by_as_far_as_the_mouse() {
        let mut s = open(Tab::CleanUp, 3, Params { agc: true, ..Params::default() }, Vec::new(), [1320, 820]);
        let per_db = (s.find("−24").unwrap().center().x - s.find("−48").unwrap().center().x) / 24.0;
        let at = s.find("target −22.0").unwrap().center() + Vec2::new(-150.0, 30.0);
        s.act(&format!("drag {},{y} {},{y}", at.x, at.x + 6.0 * per_db, y = at.y));
        assert_eq!(s.app.saved.params.agc_target_db, -16.0, "from anywhere, by 6 dB");
    }

    #[test]
    fn a_quick_start_leaves_the_target() {
        let mut s = open(Tab::CleanUp, 3, Params { agc: true, agc_target_db: -19.5, ..Params::default() }, Vec::new(), [1320, 820]);
        for (style, name, _) in STYLES {
            let at = s.find(name).unwrap().center();
            s.act(&format!("click {},{}", at.x, at.y));
            let p = &s.app.saved.params;
            assert!(style == (p.agc_speed_db_s, p.agc_tolerance_db, p.agc_max_gain_db, p.agc_max_cut_db, p.agc_loudness), "{name}");
            assert_eq!(p.agc_target_db, -19.5);
        }
    }

    #[test]
    fn steady_is_how_it_comes() {
        let d = Params::default();
        assert!(STYLES[1].0 == (d.agc_speed_db_s, d.agc_tolerance_db, d.agc_max_gain_db, d.agc_max_cut_db, d.agc_loudness));
    }
}
