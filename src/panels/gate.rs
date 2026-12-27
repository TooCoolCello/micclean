//! The voice gate's controls, and the level graph it shares with the clip guard.

use super::{Cx, bays, fold, knobs};
use crate::dsp::{GateMode, Listen, Params, Part, gate_curve_db};
use crate::graphs::{self, History};
use crate::ui::{self, Knob, KnobSize};
use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Layout, Pos2, Rangef, Rect, Response, RichText, Sense, Shape, Stroke, Vec2};
use std::sync::Arc;

pub fn show<const N: usize>(ui: &mut egui::Ui, pr: &mut Params, pitch: &History<(f32, bool), N>, cx: &mut Cx) {
    let p = ui::pal(ui);
    let w = ui.available_width();
    let beside = w >= 480.0;
    let size = match w {
        700.0.. => Vec2::splat(200.0),
        _ if beside => Vec2::new(170.0, 222.0),
        _ => Vec2::new(w, 160.0),
    };
    let layout = if beside { Layout::left_to_right(Align::TOP) } else { Layout::top_down(Align::LEFT) };
    ui.allocate_ui_with_layout(Vec2::new(w, 0.0), layout, |ui| {
        if beside {
            gate_graph(ui, pr, cx, size);
        }
        ui.vertical(|ui| {
            let top = ui.cursor().top();
            ui.horizontal(|ui| {
                ui::seg_choice(ui, &mut pr.gate_mode, &[(GateMode::Voice, "Voice"), (GateMode::Level, "Level")]);
                let what = match pr.gate_mode {
                    GateMode::Voice => "Opens for talking and singing, and mutes everything else.",
                    GateMode::Level => "Opens for anything loud enough, voice or not.",
                };
                ui.add(egui::Label::new(RichText::new(what).small().color(p.text_mu)).wrap());
            });
            if !beside {
                gate_graph(ui, pr, cx, size);
            }
            live(ui, pr, cx, beside.then_some(top + size.y));
        });
    });

    let d = Params::default();
    let voice = pr.gate_mode == GateMode::Voice;
    let of = [("When it opens", 230.0), ("How far", 208.0), ("How fast", 304.0), ("Shape", 208.0), ("What it goes by", 400.0)];
    bays(ui, &of, |ui, i| match i {
        0 => knobs(ui, |ui| {
            Knob::new("Threshold", &mut pr.gate_threshold_db, -80.0, -10.0, 1.0, d.gate_threshold_db, "dB")
                .size(KnobSize::Large)
                .decimals(1)
                .show(ui)
                .on_hover_text("Louder than this opens the gate. Set it between the noise in your room and your quietest words.");
            small("Hysteresis", &mut pr.gate_hysteresis_db, 0.0, 20.0, 0.5, d.gate_hysteresis_db, "dB")
                .show(ui)
                .on_hover_text("How far under the threshold it has to get before it closes. More keeps the ends of words and fading notes, less closes sooner.");
        }),
        1 => {
            knobs(ui, |ui| {
                small("Floor", &mut pr.gate_floor_db, -90.0, 0.0, 1.0, d.gate_floor_db, "dB")
                    .show(ui)
                    .on_hover_text("The most it turns the sound down while closed. −90 is silence, around −20 leaves a bit of room so it's less obvious.");
                let digits = usize::from(pr.gate_ratio < 10.0);
                small("Ratio", &mut pr.gate_ratio, 1.0, 100.0, 1.0, d.gate_ratio, ":1")
                    .log()
                    .decimals(digits)
                    .show(ui)
                    .on_hover_text("How steeply it turns down what's under the threshold. All the way up is a gate: straight to the floor. Around 2 is a gentle expander.");
            });
            ui.label(RichText::new(ratio_words(pr.gate_ratio)).small().color(p.text2));
        }
        2 => knobs(ui, |ui| {
            let digits = if pr.gate_attack_ms < 1.0 { 2 } else { 1 };
            small("Attack", &mut pr.gate_attack_ms, 0.05, 50.0, 0.1, d.gate_attack_ms, "ms")
                .log()
                .decimals(digits)
                .show(ui)
                .on_hover_text("How fast it opens. Short keeps the start of a word, longer avoids a click.");
            small("Hold", &mut pr.gate_hold_ms, 0.0, 2000.0, 10.0, d.gate_hold_ms, "ms")
                .show(ui)
                .on_hover_text("How long it stays open after the last sound. Raise it if it closes between words.");
            small("Release", &mut pr.gate_release_ms, 5.0, 2000.0, 1.0, d.gate_release_ms, "ms")
                .log()
                .show(ui)
                .on_hover_text("How slowly it closes after the hold. Longer sounds more natural, shorter hides more of the room.");
        }),
        3 => {
            knobs(ui, |ui| {
                small("Knee", &mut pr.gate_knee_db, 0.0, 30.0, 1.0, d.gate_knee_db, "dB")
                    .show(ui)
                    .on_hover_text("Rounds off the corner under the threshold, so quiet words are turned down less.");
                small("Lookahead", &mut pr.gate_lookahead_ms, 0.0, 10.0, 0.5, d.gate_lookahead_ms, "ms")
                    .show(ui)
                    .on_hover_text("Starts to open this long before a word, so its first sound isn't cut. Delays your voice by as much.");
            });
            if pr.gate {
                delay_line(ui, (pr.gate_lookahead_ms * 48.0).round() / 48.0);
            } else {
                ui.label(RichText::new("No delay while it's off").small().color(p.text2));
            }
        }
        _ => knobs(ui, |ui| {
            let voice_only = |ui: &mut egui::Ui, knob: Knob, tip: &str| {
                // What's greyed starts where the line is, so it can't wrap once it's in there.
                if ui.available_size_before_wrap().x < KnobSize::Small.col_width() {
                    ui.end_row();
                }
                ui.add_enabled_ui(voice, |ui| knob.show(ui).on_hover_text(tip).on_disabled_hover_text("Only in Voice mode: Level goes by loudness alone"));
            };
            voice_only(
                ui,
                small("Confidence", &mut pr.vad_threshold, 0.0, 1.0, 0.05, d.vad_threshold, "%").percent(),
                "Voice confidence: how sure it has to be that this is a voice. Higher keeps out more other sounds, too high misses soft words.",
            );
            let lo = small("Low cut", &mut pr.gate_sc_lo_hz, 20.0, 2000.0, 1.0, d.gate_sc_lo_hz, "Hz")
                .log()
                .show(ui)
                .on_hover_text("It ignores sound under this when it judges how loud you are, like rumble or bumps on the desk. You still hear that sound while it's open.");
            let hi = small("High cut", &mut pr.gate_sc_hi_hz, 1000.0, 20_000.0, 1.0, d.gate_sc_hi_hz, "Hz")
                .log()
                .show(ui)
                .on_hover_text("It ignores sound over this when it judges how loud you are, like hiss or keyboard clicks. You still hear that sound while it's open.");
            // Kept apart the way sanitize() does.
            if lo.changed() {
                pr.gate_sc_hi_hz = pr.gate_sc_hi_hz.max(pr.gate_sc_lo_hz * 1.2);
            } else if hi.changed() {
                pr.gate_sc_lo_hz = pr.gate_sc_lo_hz.min(pr.gate_sc_hi_hz / 1.2);
            }
            voice_only(
                ui,
                small("Looseness", &mut pr.learn_match, 1.0, 8.0, 0.1, d.learn_match, ""),
                "For the sounds you taught it (F7): higher counts more sounds as those.",
            );
        }),
    });
    fold(ui, "Singing detector", false, |ui| {
        ui.label(RichText::new("In Voice mode a held note keeps the gate open. This is the pitch it hears.").small().color(p.text2));
        graphs::pitch_view(ui, pitch, cx.m, "last 6 s");
    });
}

fn small<'a>(label: &'a str, v: &'a mut f32, min: f32, max: f32, step: f32, default: f32, unit: &'static str) -> Knob<'a> {
    Knob::new(label, v, min, max, step, default, unit).size(KnobSize::Small)
}

fn ratio_words(ratio: f32) -> String {
    let kind = match ratio {
        r if r >= 100.0 => return "A gate: straight down to the floor.".into(),
        r if r < 1.05 => return "1:1 leaves quiet sound as it is.".into(),
        r if r <= 4.0 => "Gentle expander",
        _ => "Expander",
    };
    format!("{kind}: 1 dB under becomes {ratio:.1} dB.")
}

/// "Adds 5.0 ms of delay" under the controls that do.
pub(super) fn delay_line(ui: &mut egui::Ui, ms: f32) {
    let p = ui::pal(ui);
    let digits = if ms < 1.0 { 2 } else { 1 };
    let (text, color) = if ms > 0.0 { (format!("Adds {ms:.digits$} ms of delay"), p.warn) } else { ("Adds no delay".into(), p.text2) };
    ui.label(RichText::new(text).small().color(color));
}

/// Open or not and why, the last seconds, and the two listen buttons, down to `bottom`.
fn live(ui: &mut egui::Ui, pr: &Params, cx: &mut Cx, bottom: Option<f32>) {
    let p = ui::pal(ui);
    let m = cx.m;
    let (state, why, color) = match m.reason {
        "no audio" => ("Not running", "no sound comes in", p.text2),
        "bypassed" => ("Bypassed", "everything goes through", p.text2),
        "gate off" => ("Off", "everything goes through", p.text2),
        why => {
            let why = match why {
                "voice" => "you're talking",
                "singing" => "you're singing",
                "learned voice" => "sounds like you",
                "hold" => "holding on for a moment",
                "quiet" => "under the threshold",
                "learned noise" => "a noise you taught it",
                "not voice" => "loud, but not a voice",
                other => other,
            };
            match (m.gate_open, m.gate_gain_db) {
                (true, _) => ("Open", why, p.good),
                (_, g) if g > -20.0 => ("Turned down", why, p.text),
                _ => ("Muted", why, p.text2),
            }
        }
    };
    let numbers = if matches!(m.reason, "bypassed" | "no audio") {
        String::new()
    } else {
        let gain = if m.gate_gain_db > -0.05 { 0.0 } else { m.gate_gain_db };
        let sure = if pr.gate_mode == GateMode::Voice { format!("   voice {:>4}", format!("{:.0}%", m.vad * 100.0)) } else { String::new() };
        format!("level {:>8}   gain {:>8}{sure}", db(m.gate_level_db), db(gain))
    };
    let numbers = RichText::new(numbers).small().color(p.text2);
    let wide = ui.available_width() >= 530.0;
    ui.horizontal(|ui| {
        ui.label(RichText::new(state).font(ui::semibold(20.0)).color(color));
        ui.label(RichText::new(why).small().color(p.text2));
        if wide {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(numbers.clone()));
        }
    });
    if !wide {
        ui.label(numbers);
    }
    let height = bottom.map_or(90.0, |b| (b - ui.cursor().top() - 36.0).max(74.0));
    cx.trace
        .graph(ui, height, -84.0, (-pr.gate_floor_db).max(12.0) * 1.1, Some(pr.gate_threshold_db))
        .on_hover_text("Grey: what comes in. Mint: what it lets through. The amber line hanging from the top is how far it turns it down.");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        cx.hold(ui, "Hear what it goes by", Listen::Gate(Part::Detector)).on_hover_text("This is your sound after Low cut and High cut");
        cx.hold(ui, "Hear what's muted", Listen::Gate(Part::Removed));
    });
}

/// "−12.3 dB"
pub(super) fn db(v: f32) -> String {
    format!("{v:.1} dB").replace('-', "−")
}

/// The curve while closed, with where it opens and closes to drag, and the sound on it.
fn gate_graph(ui: &mut egui::Ui, pr: &mut Params, cx: &Cx, size: Vec2) {
    let (p, m) = (ui::pal(ui), cx.m);
    let range = Rangef::new(-90.0, 0.0);
    let key = [pr.gate_threshold_db, pr.gate_floor_db, pr.gate_ratio, pr.gate_knee_db];
    let bypassed = m.reason == "bypassed";
    let (plot, resp) = Plot::show(ui, size, range, range, 20.0, pr.gate && !bypassed, &key, |i| gate_curve_db(pr, i));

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
    let hot = resp.hovered() || resp.dragged();
    let (open, close) = (pr.gate_threshold_db, pr.gate_threshold_db - pr.gate_hysteresis_db);
    plot.vline(ui, close, p.text2, hot && closing);
    plot.vline(ui, open, p.warn, hot && !closing);
    plot.legend(ui, &[(format!("opens at {}", db(open)), p.warn), (format!("closes at {}", db(close)), p.text2)]);
    // In bypass its meters stay as they were.
    if m.gate_level_db > range.min && !bypassed {
        plot.dot(ui, m.gate_level_db, m.gate_level_db + m.gate_gain_db, if pr.gate && m.gate_open { p.good } else { p.text2 });
    }
    resp.on_hover_cursor(CursorIcon::ResizeHorizontal)
        .on_hover_text("Drag to move where it opens. Start left of that line to move where it closes. Shift is finer.");
}

/// A graph of level in (across) to level out (up), dB.
pub(super) struct Plot {
    pub rect: Rect,
    x: Rangef,
    y: Rangef,
}

type Drawn = Arc<(Rect, Vec<f32>, Vec<Pos2>)>;

impl Plot {
    /// With its grid and `curve`, which is worked out again when `key` (the settings it comes
    /// from) changes or the graph moves. Dim while not `on`.
    #[allow(clippy::too_many_arguments)]
    pub fn show(ui: &mut egui::Ui, size: Vec2, x: Rangef, y: Rangef, step: f32, on: bool, key: &[f32], curve: impl Fn(f32) -> f32) -> (Self, Response) {
        let p = ui::pal(ui);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::drag());
        let plot = Self { rect, x, y };
        let painter = ui.painter_at(rect);
        painter.rect(rect, 6.0, p.bg, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
        let (font, line) = (FontId::proportional(10.0), Stroke::new(1.0, p.divider));
        let mut g = (x.min / step).ceil() * step;
        while g < x.max {
            let at = plot.at(g, g);
            let text = format!("{g:.0}").replace('-', "−");
            if at.x > rect.left() + 20.0 {
                painter.vline(at.x, rect.y_range(), line);
                painter.text(Pos2::new(at.x + 2.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, &text, font.clone(), p.text2);
            }
            if g > y.min && g <= y.max {
                painter.hline(rect.x_range(), at.y, line);
                painter.text(Pos2::new(rect.right() - 3.0, at.y - 1.0), Align2::RIGHT_BOTTOM, text, font.clone(), p.text2);
            }
            g += step;
        }
        // Unchanged sound.
        painter.extend(Shape::dashed_line(&[plot.at(x.min, x.min), plot.at(y.max.min(x.max), y.max.min(x.max))], Stroke::new(1.0, p.seg), 3.0, 3.0));
        let id = resp.id.with("curve");
        let old = ui.data(|d| d.get_temp::<Drawn>(id)).filter(|c| c.0 == rect && c.1 == key);
        let drawn = old.unwrap_or_else(|| {
            let points = (0..=size.x as usize).map(|k| x.min + x.span() * k as f32 / size.x).map(|i| plot.at(i, curve(i))).collect();
            let new = Arc::new((rect, key.to_vec(), points));
            ui.data_mut(|d| d.insert_temp(id, new.clone()));
            new
        });
        painter.add(Shape::line(drawn.2.clone(), Stroke::new(2.5, if on { p.accent } else { p.accent.gamma_multiply(0.3) })));
        (plot, resp)
    }

    pub fn at(&self, i: f32, o: f32) -> Pos2 {
        let f = |v: f32, r: Rangef| ((v - r.min) / r.span()).clamp(0.0, 1.0);
        Pos2::new(self.rect.left() + self.rect.width() * f(i, self.x), self.rect.bottom() - self.rect.height() * f(o, self.y))
    }

    /// Between a legend of two lines and the numbers along the bottom.
    fn vline(&self, ui: &egui::Ui, i: f32, color: Color32, hot: bool) {
        let x = self.at(i, 0.0).x;
        self.dashes(ui, [Pos2::new(x, self.rect.top() + 40.0), Pos2::new(x, self.rect.bottom() - 14.0)], color, hot);
    }

    pub fn dashes(&self, ui: &egui::Ui, ends: [Pos2; 2], color: Color32, hot: bool) {
        ui.painter_at(self.rect).extend(Shape::dashed_line(&ends, Stroke::new(if hot { 2.5 } else { 1.5 }, color), 5.0, 4.0));
    }

    /// Lines of text in the corner a curve that only turns down never reaches.
    pub fn legend(&self, ui: &egui::Ui, lines: &[(String, Color32)]) {
        for (k, (text, color)) in lines.iter().enumerate() {
            let at = self.rect.left_top() + Vec2::new(8.0, 6.0 + 15.0 * k as f32);
            let painter = ui.painter_at(self.rect);
            let words = painter.layout_no_wrap(text.clone(), FontId::proportional(11.0), *color);
            painter.rect_filled(Rect::from_min_size(at, words.size()).expand2(Vec2::new(3.0, 0.0)), 2.0, ui::pal(ui).bg);
            painter.galley(at, words, *color);
        }
    }

    pub fn dot(&self, ui: &egui::Ui, i: f32, o: f32, color: Color32) {
        ui.painter_at(self.rect).circle(self.at(i, o), 5.0, color, Stroke::new(1.5, ui::pal(ui).bg));
    }
}

/// Moves a setting by as far as the pointer went since the press (Shift: finer), wherever that
/// was, so it never jumps. `along` picks the direction, `per_px` is how much a point is.
pub(super) fn pull(ui: &egui::Ui, resp: &Response, along: impl Fn(Vec2) -> f32, per_px: f32, value: &mut f32, min: f32, max: f32) {
    let Some(went) = resp.total_drag_delta().map(along) else { return };
    let id = resp.id.with("pull");
    let (mut exact, last) = ui.data(|d| d.get_temp(id)).filter(|_| !resp.drag_started()).unwrap_or((*value, 0.0));
    if went != last {
        exact += (went - last) * per_px * if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
        *value = ((exact * 10.0).round() / 10.0).clamp(min, max);
    }
    ui.data_mut(|d| d.insert_temp(id, (exact, went)));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{Saved, Tab, dsp, shot::Shot};

    /// The window on one step, with these settings and a bit of sound playing.
    pub fn open(tab: Tab, step: usize, params: Params, clip: Vec<f32>, size: [usize; 2]) -> Shot {
        let mut s = Shot::new(Saved { params, ..Saved::default() }, clip, size, true);
        (s.app.tab, s.app.sel_cleanup) = (tab, step);
        s.run(1.0, vec![]);
        std::thread::sleep(std::time::Duration::from_millis(250)); // the page slides in by the clock
        s.run(0.1, vec![]);
        s
    }

    /// Looking at a step, moving the mouse over it and a press without a move leave every
    /// setting as it was, at the smallest, usual and a large window.
    pub fn looking_changes_nothing(tab: Tab, step: usize, params: Params, grab: &str) {
        let ron = |p: &Params| ron::to_string(p).unwrap();
        for (size, text) in [([720, 520], None), ([1320, 820], Some(grab)), ([2200, 1300], Some(grab))] {
            let clip = dsp::tests::read_wav("tests/fixtures/steps.wav");
            let mut s = open(tab, step, params.clone(), clip, size);
            for y in (100..size[1]).step_by(60) {
                s.act(&format!("move {},{y}", size[0] * 3 / 5));
            }
            s.act(&format!("scroll {},400 -40", size[0] * 3 / 5));
            if let Some(text) = text {
                s.act(&format!("scroll {},400 80", size[0] * 3 / 5));
                let at = s.find(text).unwrap_or_else(|| panic!("no {text} at {size:?}")).center();
                s.act(&format!("press {0},{1}; wait 0.3; release {0},{1}", at.x, at.y));
            }
            assert_eq!(ron(&s.app.saved.params), ron(&params), "{size:?}");
        }
    }

    /// Each of these texts is somewhere on the page, whole, at the smallest window and the next.
    /// A page wider than the window cuts them off.
    pub fn all_in_reach(tab: Tab, step: usize, texts: &[&str]) {
        for size in [[720, 520], [1000, 700]] {
            let mut s = open(tab, step, loaded(), dsp::tests::read_wav("tests/fixtures/steps.wav"), size);
            let mut missing = texts.to_vec();
            for _ in 0..40 {
                missing.retain(|t| s.find(t).is_none());
                s.act(&format!("scroll {},400 -1", size[0] * 3 / 5));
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
            looking_changes_nothing(Tab::CleanUp, 2, Params { gate_mode, ..loaded() }, "opens at");
        }
    }

    #[test]
    fn the_gate_fits_a_small_window() {
        let first = ["opens at", "closes at", "Voice", "level ", "Hear what it goes by", "Hear what's muted", "THRESHOLD", "HYSTERESIS", "FLOOR", "RATIO"];
        let rest = ["ATTACK", "HOLD", "RELEASE", "KNEE", "LOOKAHEAD", "Adds 3.3 ms of delay", "CONFIDENCE", "LOW CUT", "HIGH CUT", "LOOSENESS", "Singing detector"];
        all_in_reach(Tab::CleanUp, 2, &[&first[..], &rest].concat());
    }

    /// In bypass the engine leaves the meters of these two as they were.
    #[test]
    fn bypass_shows_no_old_sound() {
        for (step, live) in [(2, "level −"), (3, "turning you up")] {
            let clip = dsp::tests::read_wav("tests/fixtures/pink.wav");
            let mut s = open(Tab::CleanUp, step, Params { gate: true, gate_mode: GateMode::Level, agc: true, ..Params::default() }, clip, [1320, 820]);
            s.run(2.0, vec![]);
            assert!(s.find(live).is_some(), "{live}");
            s.app.saved.params.bypass = true;
            s.run(1.0, vec![]);
            assert!(s.find(live).is_none() && s.find("bypassed").is_some(), "{step}");
        }
    }

    fn tall(gate_mode: GateMode) -> Shot {
        open(Tab::CleanUp, 2, Params { gate: true, gate_mode, ..Params::default() }, Vec::new(), [1320, 1400])
    }

    #[test]
    fn its_lines_move_by_as_far_as_the_mouse() {
        let mut s = tall(GateMode::Level);
        let corner = s.find("opens at").unwrap().min - Vec2::new(8.0, 6.0);
        // 90 dB across 200 points.
        let db_px = 200.0 / 90.0;
        let x = |db: f32| corner.x + (db + 90.0) * db_px;
        let y = corner.y + 120.0;
        s.act(&format!("drag {},{y} {},{y}", x(-20.0), x(-20.0) + 15.0 * db_px));
        let p = &s.app.saved.params;
        assert_eq!((p.gate_threshold_db, p.gate_hysteresis_db), (-35.0, 6.0), "from anywhere, by 15 dB");
        s.act(&format!("drag {},{y} {},{y}", x(-41.0) - 1.0, x(-41.0) - 1.0 - 6.0 * db_px));
        let p = &s.app.saved.params;
        assert_eq!((p.gate_threshold_db, p.gate_hysteresis_db), (-35.0, 12.0), "the closing line by itself");
        s.act(&format!("drag {},{y} {},{y}", x(-20.0), x(-20.0) - 600.0));
        assert_eq!(s.app.saved.params.gate_threshold_db, -80.0, "stops at the end of its range");
    }

    /// The dial under a label.
    fn dial(s: &Shot, label: &str) -> egui::Pos2 {
        s.find(label).unwrap_or_else(|| panic!("no {label}")).center_bottom() + Vec2::new(0.0, 40.0)
    }

    #[test]
    fn the_mode_greys_what_it_does_not_use() {
        let mut s = tall(GateMode::Voice);
        let nudge = |s: &mut Shot| {
            for label in ["CONFIDENCE", "LOOSENESS"] {
                let at = dial(s, label);
                s.act(&format!("drag {0},{1} {0},{2}", at.x, at.y, at.y - 30.0));
            }
            (s.app.saved.params.vad_threshold, s.app.saved.params.learn_match)
        };
        let old = (s.app.saved.params.vad_threshold, s.app.saved.params.learn_match);
        let new = nudge(&mut s);
        assert!(new.0 > old.0 && new.1 > old.1, "{old:?} {new:?}");
        let at = s.find("Level").unwrap().center();
        s.act(&format!("click {},{}", at.x, at.y));
        assert!(s.app.saved.params.gate_mode == GateMode::Level);
        assert_eq!(nudge(&mut s), new, "greyed in Level mode");
    }

    #[test]
    fn the_detector_cuts_stay_apart() {
        let mut s = tall(GateMode::Level);
        s.app.saved.params.gate_sc_hi_hz = 1500.0;
        let at = dial(&s, "LOW CUT");
        s.act(&format!("drag {0},{1} {0},{2}", at.x, at.y, at.y - 300.0));
        let p = &s.app.saved.params;
        assert_eq!((p.gate_sc_lo_hz, p.gate_sc_hi_hz), (2000.0, 2400.0));
        let at = dial(&s, "HIGH CUT");
        s.act(&format!("drag {0},{1} {0},{2}", at.x, at.y, at.y + 300.0));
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
        for (name, tab, step) in [("gate", Tab::CleanUp, 2), ("auto level", Tab::CleanUp, 3), ("clip guard", Tab::Protect, 0)] {
            let p = Params { gate: true, agc: true, output_gain_db: 12.0, ..Params::default() };
            let clip = dsp::tests::read_wav("tests/fixtures/pink.wav");
            let mut s = open(tab, step, p, clip, [1320, 820]);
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
