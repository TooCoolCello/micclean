//! Auto level's controls.

use super::gate::pull;
use super::tone::{self, Past};
use super::Cx;
use crate::dsp::Params;
use crate::graphs::{self, History};
use crate::ui::{self, Mark, Slider};
use eframe::egui::{self, Align, CursorIcon, Layout, Pos2, Rect, Sense};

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
    tone::explained(ui, |ui| {
        let mut style = (pr.agc_speed_db_s, pr.agc_tolerance_db, pr.agc_max_gain_db, pr.agc_max_cut_db, pr.agc_loudness);
        if ui::choice_with(ui, &mut style, &STYLES, false) {
            (pr.agc_speed_db_s, pr.agc_tolerance_db, pr.agc_max_gain_db, pr.agc_max_cut_db, pr.agc_loudness) = style;
        }
        STYLES.iter().find(|s| s.0 == style).map_or("Quick starts: they set everything but the target.", |s| s.2)
    });

    // Over pauses it shows the last it heard of you, as the engine keeps that too. In bypass its
    // meters stay as they were, so there's nothing to show.
    let idle = matches!(m.reason, "bypassed" | "no audio");
    let id = ui.scope_id().with("voice");
    let voice = m.agc_voice_db.or_else(|| ui.data(|d| d.get_temp(id))).filter(|_| !idle).map(|v| ui::eased(ui, id, v, 0.2));
    let off = voice.map(|v| pr.agc_target_db - v - m.agc_db);
    let near = pr.agc_tolerance_db + 1.0;
    let state = match off {
        _ if m.reason == "no audio" => "Not running",
        _ if idle => "Bypassed",
        // The header says so.
        _ if !pr.agc => "",
        None => "Waiting for your voice",
        _ if !m.gate_open => "Waiting for you to go on",
        Some(o) if o > near && m.agc_db > pr.agc_max_gain_db - 0.1 => "As far up as it may go",
        Some(o) if o < -near && m.agc_db < 0.1 - pr.agc_max_cut_db => "As far down as it may go",
        Some(o) if o > near => "Turning you up",
        Some(o) if o < -near => "Turning you down",
        _ => "On target",
    };
    let room = tone::room(ui);
    past(ui, room, pr, cx);
    let after = tone::before_after(ui, cx.on).1;
    let now = if idle { 0.0 } else { m.agc_db };
    // Off, it reads the plain level: the loudness is only worked out when it's used.
    let level = |db: Option<f32>| db.map_or("−".into(), |db| format!("{} {}", tone::signed(db, 1), unit(pr.agc && pr.agc_loudness)));
    tone::legend(
        ui,
        &[(Mark::Line, line(p, cx), "As it comes in"), (Mark::Fill, after, "After"), (Mark::Dash, p.text, "Target")],
        &[
            ("", 200.0, state.into()),
            ("In", 76.0, level(voice)),
            ("Gain", 54.0, format!("{} dB", tone::signed(now, 1))),
            ("Out", 76.0, level(voice.map(|v| v + if pr.agc { m.agc_db } else { 0.0 }))),
        ],
    );

    let d = Params::default();
    let unit = unit(pr.agc_loudness);
    tone::controls(ui, |ui| {
        ui::columns(ui, &["How loud", "How far", "How it moves"], 220.0, |ui, i| match i {
            0 => {
                Slider::new("Target", &mut pr.agc_target_db, -36.0, -10.0, 0.5, d.agc_target_db, unit)
                    .show(ui)
                    .on_hover_text("The level it brings your voice to. The effects after it work best when this stays put; use Loudness for how loud you are to others.");
                Slider::new("Tolerance", &mut pr.agc_tolerance_db, 0.0, 6.0, 0.5, d.agc_tolerance_db, "dB")
                    .show(ui)
                    .on_hover_text("Leaves you alone while you're this close to the target. More keeps your own louds and softs.");
            }
            1 => {
                Slider::new("Max boost", &mut pr.agc_max_gain_db, 0.0, 30.0, 1.0, d.agc_max_gain_db, "dB")
                    .show(ui)
                    .on_hover_text("The most it turns quiet phrases up. Lower it if you hear the room come up with them.");
                Slider::new("Max cut", &mut pr.agc_max_cut_db, 0.0, 30.0, 1.0, d.agc_max_cut_db, "dB")
                    .show(ui)
                    .on_hover_text("The most it turns loud phrases down.");
            }
            _ => {
                Slider::new("Speed", &mut pr.agc_speed_db_s, 0.5, 100.0, 0.5, d.agc_speed_db_s, "dB/s")
                    .log()
                    .show(ui)
                    .on_hover_text("The fastest it moves. Slow keeps the shape of what you sing. Fast evens out words, or going by the ear, phrases.");
                tone::line(ui, |ui| {
                    ui::check(ui, &mut pr.agc_loudness, "Measure like the ear does").on_hover_text(
                        "On: how loud the ear hears your voice (LUFS), over its last 3 seconds. Levels phrases, not each word. When you get much louder or quieter, it starts over from there. Off: your level right now. Follows each word; loudness is steadier.",
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui::caption_line(ui, "LUFS"));
                });
            }
        });
        ui::more(ui, "What it did", "How far it turned you up or down over the last 30 seconds", |ui| {
            let (lo, hi) = (-pr.agc_max_cut_db.max(1.0), pr.agc_max_gain_db.max(1.0));
            graphs::history_graph(ui, gain, lo, hi, Some(0.0), p.accent, "gain, last 30 s");
        });
    });
}

fn unit(loudness: bool) -> &'static str {
    if loudness { "LUFS" } else { "dB" }
}

fn line(p: &ui::Palette, cx: &Cx) -> egui::Color32 {
    if cx.on { p.text } else { p.text4 }
}

/// Your voice before and after over the last seconds, with the target to drag and how far from it
/// a voice can be and still get there.
fn past(ui: &mut egui::Ui, room: Rect, pr: &mut Params, cx: &Cx) {
    const LO: f32 = -60.0;
    let p = ui::pal(ui);
    let g = Past::new(ui, room, cx.trace, LO, 0.0);
    let resp = ui.interact(g.plot, ui.scope_id().with("target"), Sense::drag()).on_hover_cursor(CursorIcon::ResizeVertical);
    pull(ui, &resp, |v| v.y, LO / g.levels.height(), &mut pr.agc_target_db, -36.0, -10.0);
    let hot = resp.hovered() || resp.dragged();

    let t = pr.agc_target_db;
    let band = |a: f32, b: f32| g.painter.rect_filled(Rect::from_x_y_ranges(g.plot.x_range(), g.y(b)..=g.y(a)), 0.0, p.subtle);
    if hot {
        band(t - pr.agc_max_gain_db, t + pr.agc_max_cut_db);
    }
    if pr.agc_tolerance_db > 0.0 {
        band(t - pr.agc_tolerance_db, t + pr.agc_tolerance_db);
    }
    g.fill(|level, change| level + change, tone::before_after(ui, cx.on).1);
    g.line(|level, _| level, line(p, cx));
    let at = [Pos2::new(g.plot.left(), g.y(t)), Pos2::new(g.plot.right(), g.y(t))];
    tone::dashes(&g.painter, &at, if cx.on { p.text } else { p.text3 }, hot);
    if hot {
        tone::tag(&g.painter, g.plot, p, Pos2::new(g.plot.center().x, g.y(t)), format!("target {} {}", tone::signed(t, 1), unit(pr.agc_loudness)));
    }
    resp.on_hover_text("Your voice, with pauses left out. Drag to move the target, Shift is finer. The lighter stretch is how far from it you can be and still be brought there.");
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests::{all_in_reach, loaded, looking_changes_nothing, open};
    use super::super::tone::tests::{at, exactly};
    use super::*;
    use crate::{Page, dsp};

    #[test]
    fn looking_at_auto_level_changes_nothing() {
        looking_changes_nothing(Page::Level, loaded(), "As it comes in");
        // And a press on its graph, which can move the target.
        let mut s = open(Page::Level, loaded(), Vec::new(), [1320, 820]);
        let (x, y) = (at(&s, "2 s").x, exactly(&s, "−36").y);
        s.act(&format!("press {x},{y}; wait 0.3; release {x},{y}"));
        assert!(s.find("target −23").is_some(), "the press was on it");
        assert_eq!(ron::to_string(&s.app.saved.params).unwrap(), ron::to_string(&loaded()).unwrap());
    }

    #[test]
    fn auto_level_fits_a_small_window() {
        let texts = ["Strong", "Out", "Target", "Tolerance", "Max boost", "Max cut", "Speed", "Measure like the ear does", "What it did"];
        all_in_reach(Page::Level, &texts);
    }

    #[test]
    fn off_it_still_says_how_loud_you_are() {
        let clip = dsp::tests::read_wav("tests/fixtures/pink.wav");
        let pr = Params { agc: false, agc_loudness: true, gate_mode: dsp::GateMode::Level, ..Params::default() };
        let mut s = open(Page::Level, pr, clip, [1320, 820]);
        s.run(2.0, vec![]);
        assert!(s.find("Off. Your voice").is_some());
        // The first number right of a name.
        let value = |name: &str| {
            let name = s.texts().filter(|t| t.0 == name).max_by(|a, b| a.1.right().total_cmp(&b.1.right())).unwrap().1;
            let right = s.texts().filter(|t| t.1.left() > name.right() && (t.1.center().y - name.center().y).abs() < 3.0);
            right.min_by(|a, b| a.1.left().total_cmp(&b.1.left())).unwrap().0.clone()
        };
        assert!(value("In").ends_with(" dB") && value("In") == value("Out"), "in dB, with no gain on it: {} {}", value("In"), value("Out"));
    }

    #[test]
    fn the_target_moves_by_as_far_as_the_mouse() {
        let mut s = open(Page::Level, Params { agc: true, ..Params::default() }, Vec::new(), [1320, 820]);
        let per_db = (exactly(&s, "−48").y - exactly(&s, "−24").y) / 24.0;
        let (x, y) = (at(&s, "2 s").x, exactly(&s, "−48").y);
        s.act(&format!("drag {x},{y} {x},{}", y - 6.0 * per_db));
        assert_eq!(s.app.saved.params.agc_target_db, -16.0, "from anywhere, by 6 dB");
    }

    #[test]
    fn a_quick_start_leaves_the_target() {
        let mut s = open(Page::Level, Params { agc: true, agc_target_db: -19.5, ..Params::default() }, Vec::new(), [1320, 820]);
        for (style, name, what) in STYLES {
            let place = at(&s, name);
            s.act(&format!("click {},{}", place.x, place.y));
            let p = &s.app.saved.params;
            assert!(style == (p.agc_speed_db_s, p.agc_tolerance_db, p.agc_max_gain_db, p.agc_max_cut_db, p.agc_loudness), "{name}");
            assert_eq!(p.agc_target_db, -19.5);
            assert!(s.texts().any(|t| t.0 == what) && at(&s, name) == place, "{name} says what it does and nothing moves");
        }
    }

    #[test]
    fn its_past_opens_and_closes() {
        let mut s = open(Page::Level, Params { agc: true, ..Params::default() }, Vec::new(), [1320, 820]);
        assert!(s.find("gain, last 30 s").is_none());
        for open in [true, false] {
            let p = at(&s, "What it did");
            s.act(&format!("click {},{}", p.x, p.y));
            s.run(0.5, vec![]);
            assert_eq!(s.find("gain, last 30 s").is_some(), open);
        }
    }

    #[test]
    fn steady_is_how_it_comes() {
        let d = Params::default();
        assert!(STYLES[1].0 == (d.agc_speed_db_s, d.agc_tolerance_db, d.agc_max_gain_db, d.agc_max_cut_db, d.agc_loudness));
    }
}
