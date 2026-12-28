//! The gate's graphs and controls.

use super::Cx;
use super::graph::{self, Past, Plot, pull};
use crate::dsp::{GateMode, Listen, Meters, Params, Part, gate_curve_db};
use crate::graphs::{self, History};
use crate::ui::{self, Mark, Slider};
use eframe::egui::{self, CursorIcon, Pos2, Rangef, Rect, Sense};

pub fn show<const N: usize>(ui: &mut egui::Ui, pr: &mut Params, pitch: &History<(f32, bool), N>, cx: &mut Cx) {
    let p = ui::pal(ui);
    let (left, right) = graph::square(graph::room(ui));
    gate_graph(ui, pr, cx, left);
    let scale = [12.0, 24.0, 60.0].into_iter().find(|s| *s >= -pr.gate_floor_db).unwrap_or(90.0);
    let past = Past::new(right, cx.trace, -84.0, 0.0, scale);
    let about = "Grey: what comes in. Coloured: what it lets through. The line on top is how far it turns it down. Drag up or down to move where it opens. Shift is finer.";
    let hot = past.pull(ui, &mut pr.gate_threshold_db, -80.0, -10.0, about);
    let painter = past.sound(ui);
    past.level_line(ui, &painter, pr.gate_threshold_db, hot, || format!("opens at {}", db(pr.gate_threshold_db)));
    let (before, after) = graph::before_after(ui, cx.on);
    let (opens, closes) = (format!("Opens at {}", db(pr.gate_threshold_db)), format!("Closes at {}", db(pr.gate_threshold_db - pr.gate_hysteresis_db)));
    let keys = [
        (Mark::Fill, before, "Before"),
        (Mark::Fill, after, "After"),
        (Mark::Line, p.text, "Turned down, top scale"),
        (Mark::Dash, p.text, opens.as_str()),
        (Mark::Dash, p.text3, closes.as_str()),
    ];
    graph::legend(ui, &keys, &live(cx.slow, pr.gate_mode));
    graph::controls(ui, |ui| ui::sheet(ui, |ui| controls(ui, pr, pitch, cx)));
}

fn controls<const N: usize>(ui: &mut egui::Ui, pr: &mut Params, pitch: &History<(f32, bool), N>, cx: &mut Cx) {
    let d = Params::default();
    let voice = pr.gate_mode == GateMode::Voice;
    let voice_only = |ui: &mut egui::Ui, s: Slider, tip: &str| {
        ui.add_enabled_ui(voice, |ui| s.show(ui).on_hover_text(tip).on_disabled_hover_text("Only when it goes by voice: Level goes by loudness alone"));
    };
    ui::padded_columns(ui, &["When it opens", "How far", "How fast", "What it goes by"], 200.0, |ui, i| match i {
        0 => {
            let by = [
                (GateMode::Voice, "Voice", "Opens for talking and singing, and mutes everything else."),
                (GateMode::Level, "Level", "Opens for anything loud enough, voice or not."),
            ];
            graph::choice(ui, "Goes by", &mut pr.gate_mode, &by);
            Slider::new("Threshold", &mut pr.gate_threshold_db, -80.0, -10.0, 1.0, d.gate_threshold_db, "dB")
                .decimals(1)
                .show(ui)
                .on_hover_text("Louder than this opens the gate. Set it between the noise in your room and your quietest words.");
            Slider::new("Closes lower by", &mut pr.gate_hysteresis_db, 0.0, 20.0, 0.5, d.gate_hysteresis_db, "dB")
                .show(ui)
                .on_hover_text("How far under the threshold it has to get before it closes. More keeps the ends of words and fading notes, less closes sooner.");
            voice_only(
                ui,
                Slider::new("Voice confidence", &mut pr.vad_threshold, 0.0, 1.0, 0.05, d.vad_threshold, "%").percent(),
                "How sure it has to be that this is a voice. Higher keeps out more other sounds, too high misses soft words.",
            );
        }
        1 => {
            Slider::new("Floor", &mut pr.gate_floor_db, -90.0, 0.0, 1.0, d.gate_floor_db, "dB")
                .show(ui)
                .on_hover_text("The most it turns the sound down while closed. −90 is silence, around −20 leaves a bit of room so it's less obvious.");
            let digits = usize::from(pr.gate_ratio < 10.0);
            Slider::new("Ratio", &mut pr.gate_ratio, 1.0, 100.0, 1.0, d.gate_ratio, ":1")
                .log()
                .decimals(digits)
                .show(ui)
                .on_hover_text("How steeply it turns down what's under the threshold. All the way up is a gate: straight to the floor. Around 2 is a gentle expander.");
            Slider::new("Knee", &mut pr.gate_knee_db, 0.0, 30.0, 1.0, d.gate_knee_db, "dB")
                .show(ui)
                .on_hover_text("Rounds off the corner under the threshold, so quiet words are turned down less.");
            graph::line(ui, |ui| cx.hold(ui, "Hear what's muted", "Hold to hear only what it takes away", Listen::Gate(Part::Removed)));
            ui::caption_line(ui, ratio_words(pr.gate_ratio));
        }
        2 => {
            let digits = if pr.gate_attack_ms < 1.0 { 2 } else { 1 };
            Slider::new("Attack", &mut pr.gate_attack_ms, 0.05, 50.0, 0.1, d.gate_attack_ms, "ms")
                .log()
                .decimals(digits)
                .show(ui)
                .on_hover_text("How fast it opens. Short keeps the start of a word, longer avoids a click.");
            Slider::new("Hold", &mut pr.gate_hold_ms, 0.0, 2000.0, 10.0, d.gate_hold_ms, "ms")
                .show(ui)
                .on_hover_text("How long it stays open after the last sound. Raise it if it closes between words.");
            Slider::new("Release", &mut pr.gate_release_ms, 5.0, 2000.0, 1.0, d.gate_release_ms, "ms")
                .log()
                .show(ui)
                .on_hover_text("How slowly it closes after the hold. Longer sounds more natural, shorter hides more of the room.");
            Slider::new("Look ahead", &mut pr.gate_lookahead_ms, 0.0, 10.0, 0.5, d.gate_lookahead_ms, "ms")
                .show(ui)
                .on_hover_text("Starts to open this long before a word, so its first sound isn't cut. Delays your voice by as much.");
            if pr.gate {
                delay_line(ui, (pr.gate_lookahead_ms * 48.0).round() / 48.0);
            } else {
                ui::caption(ui, "No delay while it's off");
            }
        }
        _ => {
            let lo = Slider::new("Low cut", &mut pr.gate_sc_lo_hz, 20.0, 2000.0, 1.0, d.gate_sc_lo_hz, "Hz")
                .log()
                .show(ui)
                .on_hover_text("It ignores sound under this when it judges how loud you are, like rumble or bumps on the desk. You still hear that sound while it's open.");
            let hi = Slider::new("High cut", &mut pr.gate_sc_hi_hz, 1000.0, 20_000.0, 1.0, d.gate_sc_hi_hz, "Hz")
                .log()
                .show(ui)
                .on_hover_text("It ignores sound over this when it judges how loud you are, like hiss or keyboard clicks. You still hear that sound while it's open.");
            // Kept apart the way sanitize() does.
            if lo.changed() {
                pr.gate_sc_hi_hz = pr.gate_sc_hi_hz.max(pr.gate_sc_lo_hz * 1.2);
            } else if hi.changed() {
                pr.gate_sc_lo_hz = pr.gate_sc_lo_hz.min(pr.gate_sc_hi_hz / 1.2);
            }
            graph::line(ui, |ui| cx.hold(ui, "Hear what it goes by", "Hold to hear your sound after Low cut and High cut", Listen::Gate(Part::Detector)));
            ui::caption(ui, "This only changes what opens the gate, not your sound.");
        }
    });
    ui::more_row(ui, "More", "Sounds you taught it, and the notes it hears", |ui| {
        ui::bare_columns(ui, &["Sounds you taught it", "Singing detector"], 280.0, |ui, i| match i {
            0 => {
                voice_only(
                    ui,
                    Slider::new("Looseness", &mut pr.learn_match, 1.0, 8.0, 0.1, d.learn_match, ""),
                    "For the sounds you taught it (F7): higher counts more sounds as those.",
                );
                ui::caption(ui, "Higher counts more sounds as the ones you taught it on Learn sounds (F7).");
            }
            _ => {
                ui::caption(ui, "When it goes by voice, a held note keeps the gate open. This is the pitch it hears.");
                graphs::pitch_view(ui, pitch, cx.m, "6 s ago");
            }
        });
    });
}

fn ratio_words(ratio: f32) -> String {
    match ratio {
        r if r >= 100.0 => "A gate: straight down to the floor".into(),
        r if r < 1.05 => "1:1 leaves quiet sound as it is".into(),
        r => format!("{}: 1 dB under gets {r:.1} dB", if r <= 4.0 { "Gentle" } else { "Expander" }),
    }
}

/// "Adds 5.0 ms of delay" under the controls that do.
pub(super) fn delay_line(ui: &mut egui::Ui, ms: f32) {
    let digits = if ms < 1.0 { 2 } else { 1 };
    ui::caption(ui, if ms > 0.0 { format!("Adds {ms:.digits$} ms of delay") } else { "Adds no delay".into() });
}

/// Why it's open or not, from the reason of this audio frame. Between two syllables it's held open
/// for a moment all the time: only after 0.3 s of that is it more than talking. `last`: the latest
/// other reason, and when.
pub(super) fn steady(last: &mut (&'static str, u64), reason: &'static str, frame: u64) -> &'static str {
    if reason != "hold" {
        *last = (reason, frame);
    }
    let open = matches!(last.0, "voice" | "singing" | "learned voice" | "loud enough");
    if open && frame.wrapping_sub(last.1) < 30 { last.0 } else { reason }
}

/// Open or not and why, and what it goes by. While there's nothing to say their places stay, empty.
fn live(m: &Meters, mode: GateMode) -> [(&'static str, f32, String); 4] {
    let all = |state: String, voice, level, gain| [("", 210.0, state), ("Voice", 34.0, voice), ("Level", 52.0, level), ("Gain", 52.0, gain)];
    let only = |state: &str| all(state.into(), String::new(), String::new(), String::new());
    let why = match m.reason {
        "no audio" => return only("Not running, no sound comes in"),
        "bypassed" => return only("Bypassed, everything goes through"),
        "gate off" => return only(""), // the page's header says so
        "voice" => "you're talking",
        "singing" => "you're singing",
        "learned voice" => "sounds like you",
        "hold" => "holding on for a moment",
        "quiet" => "under the threshold",
        "learned noise" => "a noise you taught it",
        "not voice" => "loud, but not a voice",
        other => other,
    };
    let gain = if m.gate_gain_db > -0.05 { 0.0 } else { m.gate_gain_db };
    let voice = if mode == GateMode::Voice { format!("{:.0}%", m.vad * 100.0) } else { String::new() };
    // The graph ends there too, and a longer number wouldn't fit.
    let level = if m.gate_level_db < -90.0 { "Silent".into() } else { db(m.gate_level_db) };
    all(format!("{}, {why}", state(m)), voice, level, db(gain))
}

/// What the gate does, in a word or two.
pub fn state(m: &Meters) -> &'static str {
    match (m.gate_open, m.gate_gain_db) {
        (true, _) => "Open",
        (_, g) if g > crate::SHUT_DB => "Turned down",
        _ => "Muted",
    }
}

/// "−12.3 dB"
pub(super) fn db(v: f32) -> String {
    format!("{v:.1} dB").replace('-', "−")
}

/// The curve while closed, with where it opens and closes to drag, and the sound on it.
fn gate_graph(ui: &egui::Ui, pr: &mut Params, cx: &Cx, room: Rect) {
    let (p, m) = (ui::pal(ui), cx.m);
    let range = Rangef::new(-90.0, 0.0);
    let plot = Plot::new(room, range);
    let resp = ui.interact(plot.rect, ui.scope_id().with("curve"), Sense::drag());

    // The closing line from halfway between the two, or just left of both when they meet.
    let (open, close) = (pr.gate_threshold_db, pr.gate_threshold_db - pr.gate_hysteresis_db);
    let grabs = |at: Pos2| at.x < plot.at((open + close) / 2.0, 0.0).x && at.x > plot.at(close, 0.0).x - 10.0;
    let held = resp.id.with("closing");
    if resp.drag_started() {
        let on = ui.input(|i| i.pointer.press_origin()).is_some_and(grabs);
        ui.data_mut(|d| d.insert_temp(held, on));
    }
    let closing = if resp.dragged() { ui.data(|d| d.get_temp(held)).unwrap_or(false) } else { resp.hover_pos().is_some_and(grabs) };
    let per_px = range.span() / plot.rect.width();
    if closing {
        pull(ui, &resp, |v| -v.x, per_px, &mut pr.gate_hysteresis_db, 0.0, 20.0);
    } else {
        pull(ui, &resp, |v| v.x, per_px, &mut pr.gate_threshold_db, -80.0, -10.0);
    }
    let bypassed = m.reason == "bypassed";
    let key = [pr.gate_threshold_db, pr.gate_floor_db, pr.gate_ratio, pr.gate_knee_db];
    plot.paint(ui, 20.0, pr.gate && !bypassed, key, |i| gate_curve_db(pr, i));
    let hot = resp.hovered() || resp.dragged();
    let (open, close) = (pr.gate_threshold_db, pr.gate_threshold_db - pr.gate_hysteresis_db);
    plot.vline(ui, close, p.text3, hot && closing);
    plot.vline(ui, open, p.text, hot && !closing);
    // In bypass its meters stay as they were.
    if m.gate_level_db > range.min && !bypassed {
        plot.dot(ui, m.gate_level_db, m.gate_level_db + m.gate_gain_db, if pr.gate && m.gate_open { p.accent } else { p.text3 });
    }
    plot.handle(ui, plot.at(open, open), pr.gate && !bypassed, hot && !closing);
    graph::spot(ui, "curve", plot.rect);
    resp.on_hover_cursor(CursorIcon::ResizeHorizontal)
        .on_hover_text("Level in to level out. Drag to move where it opens. Start left of that line to move where it closes. Shift is finer.");
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::graph::tests::spot;
    use super::*;
    use crate::{Page, Saved, dsp, shot::Shot};
    use eframe::egui::Vec2;

    /// The window on one page, with these settings and a bit of sound playing.
    pub fn open(page: Page, params: Params, clip: Vec<f32>, size: [usize; 2]) -> Shot {
        let mut s = Shot::new(Saved { params, ..Saved::default() }, clip, size, true);
        s.app.goto(page);
        s.run(1.0, vec![]);
        s
    }

    /// Looking at a step, moving the mouse over it and a press without a move leave every
    /// setting as it was, at the smallest, usual and a large window. `grab`: a text on its graph,
    /// or "" for one with a curve.
    pub fn looking_changes_nothing(page: Page, params: Params, grab: &str) {
        let ron = |p: &Params| ron::to_string(p).unwrap();
        for (size, text) in [([720, 520], None), ([1320, 820], Some(grab)), ([2200, 1300], Some(grab))] {
            let clip = dsp::tests::read_wav("tests/fixtures/steps.wav");
            let mut s = open(page, params.clone(), clip, size);
            for y in (100..size[1]).step_by(60) {
                s.act(&format!("move {},{y}", size[0] * 3 / 5));
            }
            // Beside the controls: over a slider the wheel turns it.
            let beside = s.page().right_bottom() - Vec2::new(14.0, 40.0);
            s.act(&format!("scroll {},{} -40", beside.x, beside.y));
            if let Some(text) = text {
                s.act(&format!("scroll {},{} 80", beside.x, beside.y));
                let at = if text.is_empty() { spot(&s, "curve") } else { s.find(text).unwrap_or_else(|| panic!("no {text} at {size:?}")) }.center();
                s.act(&format!("press {0},{1}; wait 0.3; release {0},{1}", at.x, at.y));
            }
            assert_eq!(ron(&s.app.saved.params), ron(&params), "{size:?}");
        }
    }

    /// Each of these texts is somewhere on the page, whole, at the smallest window and the next.
    /// A page wider than the window cuts them off. What's under "More" counts too.
    pub fn all_in_reach(page: Page, texts: &[&str]) {
        for size in [[720, 520], [1000, 700]] {
            let mut s = open(page, loaded(), dsp::tests::read_wav("tests/fixtures/steps.wav"), size);
            let (mut missing, mut more) = (texts.to_vec(), true);
            let beside = s.page().right_bottom() - Vec2::new(14.0, 40.0);
            for _ in 0..60 {
                missing.retain(|t| s.find(t).is_none());
                if let Some(at) = s.find("More").filter(|_| more) {
                    s.act(&format!("click {},{}; wait 0.3", at.center().x, at.center().y));
                    more = false;
                }
                s.act(&format!("scroll {},{} -1", beside.x, beside.y));
            }
            assert!(missing.is_empty(), "{missing:?} at {size:?}");
        }
    }

    /// Settings between the steps the knobs move in, where rounding would show.
    pub fn loaded() -> Params {
        Params {
            gate: true,
            agc: true,
            gate_threshold_db: -37.33,
            gate_hysteresis_db: 7.77,
            vad_threshold: 0.333,
            gate_hold_ms: 123.4,
            gate_floor_db: -33.3,
            gate_attack_ms: 0.077,
            gate_release_ms: 333.3,
            gate_ratio: 3.37,
            gate_knee_db: 11.1,
            gate_lookahead_ms: 3.33,
            gate_sc_lo_hz: 1777.7,
            gate_sc_hi_hz: 2222.2,
            learn_match: 3.9123,
            agc_target_db: -23.45,
            agc_max_gain_db: 17.7,
            agc_max_cut_db: 0.0,
            agc_speed_db_s: 7.77,
            agc_tolerance_db: 2.22,
            agc_loudness: true,
            limiter: crate::dsp::Limiter { ceiling_db: -1.234, release_ms: 77.7, lookahead_ms: 1.23, true_peak: true, auto_release: true, soft: 0.333 },
            ..Params::default()
        }
    }

    #[test]
    fn looking_at_the_gate_changes_nothing() {
        for gate_mode in [GateMode::Voice, GateMode::Level] {
            looking_changes_nothing(Page::Gate, Params { gate_mode, ..loaded() }, "");
        }
    }

    #[test]
    fn the_gate_fits_a_small_window() {
        let first = ["Opens at", "Closes at", "Goes by", "Voice", "Level", "Gain", "Hear what it goes by", "Hear what's muted", "Threshold", "Closes lower by", "Floor", "Ratio"];
        let rest = ["Attack", "Hold", "Release", "Knee", "Look ahead", "Adds 3.3 ms of delay", "Voice confidence", "Low cut", "High cut", "Looseness", "Singing detector"];
        all_in_reach(Page::Gate, &[&first[..], &rest].concat());
    }

    /// In bypass the engine leaves the meters of these two as they were.
    #[test]
    fn bypass_shows_no_old_sound() {
        for (page, live) in [(Page::Gate, "Gain"), (Page::Level, "Below the target")] {
            let clip = dsp::tests::read_wav("tests/fixtures/pink.wav");
            let mut s = open(page, Params { gate: true, gate_mode: GateMode::Level, agc: true, ..Params::default() }, clip, [1320, 820]);
            s.run(2.0, vec![]);
            assert!(s.find(live).is_some(), "{live}");
            s.app.saved.params.bypass = true;
            s.run(1.0, vec![]);
            assert!(s.find(live).is_none() && s.find("Bypassed").is_some(), "{page:?}");
        }
    }

    /// The widest each live value gets still fits its place beside the graph.
    #[test]
    fn the_live_values_fit() {
        let font = |ctx: &egui::Context, text: &str| ctx.fonts_mut(|f| f.layout_no_wrap(text.into(), egui::FontId::proportional(12.0), egui::Color32::WHITE).size().x);
        let s = open(Page::Gate, Params::default(), Vec::new(), [720, 520]);
        for (level, says) in [(-88.8, "−88.8 dB"), (-106.0, "Silent"), (-120.0, "Silent")] {
            for reason in ["voice", "singing", "learned voice", "hold", "quiet", "learned noise", "not voice", "loud enough", "no audio", "bypassed"] {
                let m = Meters { gate_level_db: level, gate_gain_db: -88.8, vad: 1.0, reason, ..Default::default() };
                let values = live(&m, GateMode::Voice);
                assert!(values[2].2 == says || values[2].2.is_empty());
                for (name, slot, value) in values {
                    assert!(font(&s.ctx, &value) <= slot, "{name} {value}");
                }
            }
        }
    }

    /// The gaps between syllables are no news, a longer one is. The engine's frames start over with it.
    #[test]
    fn it_says_holding_on_only_after_a_moment_of_it() {
        let mut last = Default::default();
        let mut at = |reason, frame| steady(&mut last, reason, frame);
        assert_eq!([at("hold", 0), at("voice", 100), at("hold", 101), at("hold", 129), at("hold", 130)], ["hold", "voice", "voice", "voice", "hold"]);
        assert_eq!([at("voice", 131), at("hold", 140), at("quiet", 150), at("hold", 151)], ["voice", "voice", "quiet", "hold"]);
        assert_eq!([at("singing", 900), at("hold", 5)], ["singing", "hold"]);
    }

    fn tall(gate_mode: GateMode) -> Shot {
        open(Page::Gate, Params { gate: true, gate_mode, ..Params::default() }, Vec::new(), [1320, 1400])
    }

    #[test]
    fn its_lines_move_by_as_far_as_the_mouse() {
        let mut s = tall(GateMode::Level);
        let curve = spot(&s, "curve");
        let db_px = curve.width() / 90.0;
        let x = |db: f32| curve.left() + (db + 90.0) * db_px;
        let y = curve.center().y;
        s.act(&format!("drag {},{y} {},{y}", x(-20.0), x(-20.0) + 15.0 * db_px));
        let p = &s.app.saved.params;
        assert_eq!((p.gate_threshold_db, p.gate_hysteresis_db), (-35.0, 6.0), "from anywhere, by 15 dB");
        s.act(&format!("drag {},{y} {},{y}", x(-41.0) - 1.0, x(-41.0) - 1.0 - 6.0 * db_px));
        let p = &s.app.saved.params;
        assert_eq!((p.gate_threshold_db, p.gate_hysteresis_db), (-35.0, 12.0), "the closing line by itself");
        s.act(&format!("drag {},{y} {},{y}", x(-20.0), x(-20.0) - 60.0 * db_px));
        assert_eq!(s.app.saved.params.gate_threshold_db, -80.0, "stops at the end of its range");
        let past = spot(&s, "past");
        let at = past.center();
        s.act(&format!("drag {0},{1} {0},{2}", at.x, at.y, at.y - 20.0 * past.height() / 84.0));
        assert_eq!(s.app.saved.params.gate_threshold_db, -60.0, "the graph beside it moves it too");
    }

    /// Drags the slider with this name from near its left end, `by` points along.
    pub fn slide(s: &mut Shot, label: &str, by: f32) {
        let name = s.find(label).unwrap_or_else(|| panic!("no {label}"));
        let (x, y) = (name.left() + 30.0, name.center().y + 24.0);
        s.act(&format!("drag {x},{y} {},{y}", x + by));
    }

    #[test]
    fn the_mode_greys_what_it_does_not_use() {
        let mut s = tall(GateMode::Voice);
        let more = s.find("More").unwrap().center();
        s.act(&format!("click {},{}; wait 0.6", more.x, more.y));
        let nudge = |s: &mut Shot, by: f32| {
            for label in ["Voice confidence", "Looseness"] {
                slide(s, label, by);
            }
            (s.app.saved.params.vad_threshold, s.app.saved.params.learn_match)
        };
        let old = (s.app.saved.params.vad_threshold, s.app.saved.params.learn_match);
        let new = nudge(&mut s, 600.0);
        assert!(new.0 > old.0 && new.1 > old.1, "{old:?} {new:?}");
        // The choice has scrolled under the graph to show what's under More.
        let beside = s.page().right_bottom() - Vec2::new(14.0, 40.0);
        s.act(&format!("scroll {},{} 40; wait 0.3", beside.x, beside.y));
        // The last one: the first is the name of a number over it.
        let at = s.texts().filter(|t| t.0 == "Level").last().unwrap().1.center();
        s.act(&format!("click {},{}", at.x, at.y));
        assert!(s.app.saved.params.gate_mode == GateMode::Level);
        s.act(&format!("scroll {},{} -40; wait 0.3", beside.x, beside.y));
        assert_eq!(nudge(&mut s, -600.0), new, "greyed in Level mode");
    }

    #[test]
    fn the_detector_cuts_stay_apart() {
        let mut s = tall(GateMode::Level);
        s.app.saved.params.gate_sc_hi_hz = 1500.0;
        slide(&mut s, "Low cut", 600.0);
        let p = &s.app.saved.params;
        assert_eq!((p.gate_sc_lo_hz, p.gate_sc_hi_hz), (2000.0, 2400.0));
        slide(&mut s, "High cut", -600.0);
        let p = &s.app.saved.params;
        assert!(p.gate_sc_hi_hz == 1000.0 && p.gate_sc_lo_hz * 1.2 <= 1000.1, "{}", p.gate_sc_lo_hz);
    }

    #[test]
    fn it_plays_what_it_mutes_while_the_button_is_held() {
        let mut s = tall(GateMode::Voice);
        s.app.saved.devices.monitor = Some("Headphones".into());
        for (label, part) in [("Hear what it goes by", Part::Detector), ("Hear what's muted", Part::Removed)] {
            let at = s.find(label).unwrap().center();
            s.act(&format!("press {},{}", at.x, at.y));
            assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Gate(part));
            s.act(&format!("release {},{}", at.x, at.y));
            assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Off);
        }
    }

    /// cargo test --release paint_time -- --ignored --nocapture
    #[test]
    #[ignore = "a measurement: median time App::ui takes on each of these panels"]
    fn paint_time() {
        for (name, page) in [("gate", Page::Gate), ("auto level", Page::Level), ("limiter", Page::Limiter)] {
            let p = Params { gate: true, agc: true, output_gain_db: 12.0, ..Params::default() };
            let clip = dsp::tests::read_wav("tests/fixtures/pink.wav");
            let mut s = open(page, p, clip, [1320, 820]);
            s.run(6.0, vec![]);
            s.ms.clear();
            s.run(10.0, vec![]);
            let sorted = |k: usize| {
                let mut v: Vec<f32> = s.ms.iter().map(|m| m[k]).collect();
                v.sort_by(f32::total_cmp);
                (v[150], v[285])
            };
            println!("{name}: App::ui median {:.3} ms, 95% {:.3} ms, triangles median {:.3} ms of {} frames", sorted(0).0, sorted(0).1, sorted(1).0, s.ms.len());
        }
    }
}
