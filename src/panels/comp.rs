//! The compressor's controls: its curve and what it's doing to the sound, then every setting.

use super::graph::{self, Past, Plot};
use super::spectrum::{self, Spectrum};
use super::{Cx, TRACE};
use crate::dsp::{self, Character, Comp, CompStyle, Fx, FxMeter, Part};
use crate::frame::Fit;
use crate::graphs::band_fill;
use crate::ui::{self, Btn, Mark, Slider};
use eframe::egui::{self, Align, Align2, CursorIcon, FontId, Id, Layout, Pos2, Rangef, Rect, RichText, Sense, Shape, Stroke, Vec2};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Both graphs go from here up to 0 dBFS.
const LO: f32 = -60.0;
/// The side chain's graph shows this much up and down.
const HEARS: f32 = 24.0;

const STYLES: [(CompStyle, &str, &str); 8] = [
    (CompStyle::Clean, "Clean", "Does exactly what the sliders say and adds nothing of its own. A safe start for talking."),
    (CompStyle::Classic, "Classic", "Listens to its own output, so it starts gently and eases off by itself. Forgiving on any voice."),
    (CompStyle::Opto, "Opto", "Goes by average loudness with a wide, soft bend. Lets go quickly at first, then slowly: calm on held notes."),
    (CompStyle::Vocal, "Vocal", "Sets the ratio and the timing by itself: quick on consonants, slow on held notes. Turn the threshold and you're done."),
    (CompStyle::Mastering, "Mastering", "Follows quick peaks and slow swells separately, so you hear it least. For a finished mix, or a voice that should stay natural."),
    (CompStyle::Bus, "Bus", "Goes by average loudness and lets go in two stages, so several sounds move as one. For a voice together with music."),
    (CompStyle::Punch, "Punch", "Lets the start of each word or note through before it turns down. Keeps consonants and plucks lively."),
    (CompStyle::Pumping, "Pumping", "Works harder than the ratio says and breathes so you can hear it. An effect, not a clean-up."),
];

const CHARACTERS: [(Character, &str, &str); 3] = [
    (Character::Clean, "Clean", "Adds nothing."),
    (Character::Subtle, "Subtle", "A touch of a transformer's color, mostly in the lows."),
    (Character::Warm, "Warm", "Tube color: plainly warmer and thicker."),
];

/// Settings to start from, made on voices that peak around -10 dBFS and leaving them about as
/// loud. How much each takes off: the test quick_starts.
fn quick_starts() -> [(&'static str, &'static str, Comp); 6] {
    use CompStyle::*;
    let c = Comp { makeup_db: 0.0, auto_gain: true, ..Comp::default() };
    [
        ("Gentle voice", "Evens out talking a little. Hard to notice.", Comp { style: Opto, threshold_db: -14.0, ratio: 2.0, attack_ms: 10.0, release_ms: 150.0, makeup_db: 2.0, ..c }),
        ("Singing", "Follows soft and loud notes by itself.", Comp { style: Vocal, threshold_db: -10.0, makeup_db: 3.0, ..c }),
        (
            "Radio",
            "Up close and dense: far less between soft and loud.",
            Comp { style: Classic, threshold_db: -20.0, ratio: 5.0, attack_ms: 2.0, release_ms: 80.0, makeup_db: 4.5, sc_lo_hz: 100.0, character: Character::Subtle, ..c },
        ),
        ("Peaks only", "Leaves everything but shouts and pops alone.", Comp { threshold_db: -6.0, ratio: 10.0, knee_db: 3.0, attack_ms: 0.5, release_ms: 60.0, auto_gain: false, ..c }),
        (
            "Parallel thick",
            "Mixes a squashed copy under the voice: fuller, still lively.",
            Comp { style: Bus, threshold_db: -32.0, ratio: 8.0, attack_ms: 3.0, release_ms: 100.0, makeup_db: 3.0, mix: 0.4, character: Character::Warm, ..c },
        ),
        ("Quiet words up", "Lifts what's too soft and hardly touches the rest.", Comp { threshold_db: -12.0, ratio: 2.0, knee_db: 12.0, lift_db: 9.0, makeup_db: 1.0, ..c }),
    ]
}

/// What the panel remembers of one compressor while the app runs. None of it is a setting.
#[derive(Default)]
struct State {
    /// The settings the next three are of.
    of: Option<Comp>,
    /// The level out for a steady level in, every half dB from LO.
    curve: Vec<f32>,
    /// What the side chain makes of each spectrum::freq, dB.
    hears: Vec<f32>,
    /// What automatic make-up adds.
    auto_db: f32,
    /// Audio frame, level in, gain on it and level out, over the last seconds.
    past: VecDeque<(u64, f32, f32, f32)>,
    /// The settings quick starts replaced, the latest last.
    own: Vec<Comp>,
    /// What a drag has got to before rounding: the threshold, or the level out at `lean`, the
    /// level in it was started at to lean the curve over.
    grab: f32,
    lean: Option<f32>,
    /// The side chain's handle under the mouse: low cut, high cut, bell.
    handle: Option<usize>,
    spectrum: Spectrum,
}

impl State {
    fn curves(&mut self, c: &Comp) {
        if self.of == Some(*c) {
            return;
        }
        self.of = Some(*c);
        self.curve = (0..=120).map(|i| dsp::comp_curve_db(c, LO + 0.5 * i as f32)).collect();
        self.hears = dsp::comp_hears_db(c, &std::array::from_fn::<_, { spectrum::POINTS }, _>(spectrum::freq));
        let at = |auto_gain| dsp::comp_curve_db(&Comp { auto_gain, mix: 1.0, ..*c }, -20.0);
        self.auto_db = at(true) - at(false);
    }

    fn remember(&mut self, c: &Comp, cx: &Cx) {
        let now = cx.m.frames;
        // Sound that started over, or a window that wasn't painted for a while.
        if self.past.back().is_some_and(|b| now < b.0 || now > b.0 + 50) {
            self.past.clear();
        }
        if live(cx) && self.past.back().is_none_or(|b| b.0 < now) {
            self.past.push_back((now, cx.fx.level_db, cx.fx.change_db, dsp::comp_out_db(c, &cx.fx)));
        }
        while self.past.front().is_some_and(|f| f.0 + TRACE < now) {
            self.past.pop_front();
        }
    }
}

/// An effect that's off measures nothing.
fn live(cx: &Cx) -> bool {
    cx.on && cx.fx.level_db != 0.0
}

pub fn show(ui: &mut egui::Ui, c: &mut Comp, cx: &mut Cx) {
    let was = *c;
    let st: Arc<Mutex<State>> = ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<State>>>(Id::unique(("comp", cx.id))).clone());
    let st = &mut *st.lock().unwrap();
    ui.spacing_mut().item_spacing.y = Fit::of(ui).gap();
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
        quick_start(ui, c, &mut st.own);
        ui.add_space(4.0);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui::choice_with(ui, &mut c.style, &STYLES, false));
    });
    st.remember(c, cx);
    graphs(ui, c, cx, st);
    graph::controls(ui, |ui| {
        ui::sheet(ui, |ui| {
            controls(ui, c, cx, st);
            let (text, used) = filters(c);
            let about = format!("{}Range, lift, hold, look ahead, and what it listens to", if used { text.clone() + ". " } else { String::new() });
            ui::more_row(ui, "More", &about, |ui| more(ui, c, cx, st));
        });
    });

    // As sanitize() has it: the cuts never cross. Only after a change by hand.
    if *c != was {
        c.sc_hi_hz = c.sc_hi_hz.max(c.sc_lo_hz * 1.2);
    }
}

fn vocal(c: &Comp) -> Option<&'static str> {
    (c.style == CompStyle::Vocal).then_some("The Vocal style sets this by itself. Pick another style to use it.")
}

fn controls(ui: &mut egui::Ui, c: &mut Comp, cx: &mut Cx, st: &State) {
    let (d, vocal) = (Comp::default(), vocal(c));
    ui::padded_columns(ui, &["How much", "How fast", "How loud", "Sound"], 190.0, |ui, i| match i {
        0 => {
            let k = Slider::new("Threshold", &mut c.threshold_db, LO, 0.0, 0.5, d.threshold_db, "dB");
            knob(ui, None, k, "Sound louder than this gets turned down. Lower it until the loud words pull the line on top of the graph down.");
            let k = Slider::new("Ratio", &mut c.ratio, 1.0, 100.0, 0.1, d.ratio, ":1").log();
            knob(ui, vocal, k, "How firmly it turns down. At 4:1, sound 4 dB over the threshold comes out 1 dB over.");
            let k = Slider::new("Knee", &mut c.knee_db, 0.0, 40.0, 1.0, d.knee_db, "dB");
            knob(ui, vocal, k, "How gradually it sets in around the threshold. Wide is smoother, 0 is a hard corner. Opto is always 12 dB wider than this.");
        }
        1 => {
            let places = if c.attack_ms < 1.0 { 2 } else if c.attack_ms < 9.95 { 1 } else { 0 };
            let k = Slider::new("Attack", &mut c.attack_ms, 0.05, 250.0, 0.1, d.attack_ms, "ms").log().decimals(places);
            knob(ui, vocal, k, "How fast it turns down. Slower lets the start of words through and sounds livelier, faster catches peaks.");
            let k = Slider::new("Release", &mut c.release_ms, 5.0, 2500.0, 1.0, d.release_ms, "ms").log().decimals(0);
            knob(ui, vocal, k, "How fast it comes back up. Too fast flutters and brings up breaths, too slow keeps the next word quiet.");
            ui.add_enabled_ui(vocal.is_none(), |ui| {
                graph::check(ui, &mut c.auto_release, "Auto release", "")
                    .on_hover_text("Lets go quickly after a single peak and slowly after long loud parts. Release still sets the pace.")
                    .on_disabled_hover_text(vocal.unwrap_or_default());
            });
        }
        2 => {
            let k = Slider::new("Make-up", &mut c.makeup_db, -12.0, 24.0, 0.5, d.makeup_db, "dB");
            knob(ui, None, k, "Turns the result up again, to make up for what it took off.");
            let k = Slider::new("Mix", &mut c.mix, 0.0, 1.0, 0.01, d.mix, "%").percent();
            knob(ui, None, k, "How much of the compressed sound replaces the original. Half and half keeps it lively while the quiet parts fill in (parallel compression).");
            let adds = format!("{} dB", signed(st.auto_db));
            let now = if c.auto_gain { "Now it adds" } else { "It would add" };
            graph::check(ui, &mut c.auto_gain, "Auto gain", &adds)
                .on_hover_text(format!("Makes up for the usual cut at these settings by itself. Make-up comes on top. {now} {adds}."));
        }
        _ => {
            graph::choice(ui, "Character", &mut c.character, &CHARACTERS);
            graph::line(ui, |ui| cx.listen_button(ui, "Hear what's cut", Part::Removed));
            graph::line(ui, |ui| cx.listen_button(ui, "Hear what it goes by", Part::Detector));
        }
    });
}

/// What it listens to, and the settings few need.
fn more(ui: &mut egui::Ui, c: &mut Comp, cx: &Cx, st: &mut State) {
    let d = Comp::default();
    ui::bare_columns(ui, &["What it listens to", ""], 360.0, |ui, side| {
        if side == 0 {
            hears_graph(ui, c, cx, st);
            ui::caption(ui, "Drag the dots. This only changes what the compressor reacts to, not your sound.");
            let (text, used) = filters(c);
            let p = ui::pal(ui);
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(if used { p.accent } else { p.text2 })).truncate());
            return;
        }
        ui::bare_columns(ui, &["Filters", "Limits and timing"], 170.0, |ui, i| {
            if i == 0 {
                let lo = Slider::new("Low cut", &mut c.sc_lo_hz, 20.0, 2000.0, 1.0, d.sc_lo_hz, "Hz").log();
                knob(ui, None, lo, "Ignores what's below this, so pops and low notes don't turn the whole voice down. The sound itself isn't filtered.");
                let hi = Slider::new("High cut", &mut c.sc_hi_hz, 1000.0, 20_000.0, 1.0, d.sc_hi_hz, "Hz").log();
                knob(ui, None, hi, "Ignores what's above this, so S sounds and hiss don't set it off.");
                let hz = Slider::new("Bell frequency", &mut c.sc_bell_hz, 20.0, 20_000.0, 1.0, d.sc_bell_hz, "Hz").log();
                knob(ui, None, hz, "The middle of the range that counts more or less.");
                let db = Slider::new("Bell gain", &mut c.sc_bell_db, -HEARS, HEARS, 0.5, d.sc_bell_db, "dB");
                knob(ui, None, db, "Up reacts more to that range, for example a harsh 3 kHz. Down reacts less. 0 is off.");
                let q = Slider::new("Bell width", &mut c.sc_bell_q, 0.1, 18.0, 0.1, d.sc_bell_q, "Q").log();
                knob(ui, None, q, "How narrow the bell is: a higher Q is narrower.");
                return;
            }
            let k = Slider::new("Range", &mut c.range_db, 0.0, 60.0, 1.0, d.range_db, "dB");
            knob(ui, None, k, "The most it may ever turn down. Set it to a few dB to keep a sudden shout from being squashed.");
            let k = Slider::new("Lift", &mut c.lift_db, 0.0, 24.0, 0.5, d.lift_db, "dB");
            knob(ui, None, k, "Turns up quiet words that stay under the threshold, by up to this much. Room noise below about −60 dB is left alone.");
            let k = Slider::new("Hold", &mut c.hold_ms, 0.0, 500.0, 5.0, d.hold_ms, "ms");
            knob(ui, None, k, "Waits this long before it lets go. Stops the level from wobbling on low notes with a fast release.");
            let k = Slider::new("Look ahead", &mut c.lookahead_ms, 0.0, dsp::LOOKAHEAD_MAX_MS, 0.1, d.lookahead_ms, "ms");
            knob(ui, None, k, "Hears peaks this much early, so a fast attack is down before they arrive. Delays your voice by as much.");
            // What the engine uses, whatever the setting says.
            let least = if matches!(c.style, CompStyle::Opto | CompStyle::Bus) { 0.5 } else { 0.0 };
            let mut rms = c.rms.max(least);
            let k = Slider::new("Average", &mut rms, least, 1.0, 0.01, least, "%").percent();
            knob(ui, None, k, "0% goes by peaks, 100% by average loudness (RMS), which is closer to how loud it sounds. Opto and Bus use at least 50%.");
            if rms != c.rms.max(least) {
                c.rms = rms;
            }
            super::gate::delay_line(ui, Fx::Comp(*c).latency_ms());
        });
    });
}

/// What the side chain's filters let it hear, and whether they do anything.
fn filters(c: &Comp) -> (String, bool) {
    let (lo, hi) = (c.sc_lo_hz > 20.0, c.sc_hi_hz < 20_000.0);
    let mut text = match (lo, hi) {
        (true, true) => format!("Hears {} to {}", hz(c.sc_lo_hz), hz(c.sc_hi_hz)),
        (true, false) => format!("Hears above {}", hz(c.sc_lo_hz)),
        (false, true) => format!("Hears below {}", hz(c.sc_hi_hz)),
        (false, false) => "Hears everything".into(),
    };
    if c.sc_bell_db != 0.0 {
        text += &format!(", {} dB at {}", signed(c.sc_bell_db), hz(c.sc_bell_hz));
    }
    (text, lo || hi || c.sc_bell_db != 0.0)
}

/// One slider. With `off` it's greyed and says why.
fn knob(ui: &mut egui::Ui, off: Option<&str>, k: Slider, tip: &str) {
    ui.add_enabled_ui(off.is_none(), |ui| k.show(ui).on_hover_text(tip).on_disabled_hover_text(off.unwrap_or_default()));
}

fn quick_start(ui: &mut egui::Ui, c: &mut Comp, own: &mut Vec<Comp>) {
    let button = Btn::new("Quick start").chevron().show(ui).on_hover_text("Settings to start from. Turn the threshold afterwards to fit your voice. Yours can be put back from the same menu.");
    ui::spot(ui, "Quick start", button.rect);
    ui::flyout(&button, 380.0, |ui| {
        let p = ui::pal(ui);
        let entry = |ui: &mut egui::Ui, name: &str, what: &str, now: bool| {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::MenuItem, true, now, name));
            if resp.hovered() || resp.has_focus() || now {
                ui.painter().rect_filled(rect.shrink2(Vec2::new(0.0, 1.0)), 4.0, p.subtle);
            }
            if now {
                ui::accent_bar(ui, rect);
            }
            let line = |from, to| Rect::from_min_max(rect.min + Vec2::new(12.0, from), Pos2::new(rect.right() - 12.0, rect.top() + to));
            ui::line_at(ui, line(6.0, 25.0), Align2::LEFT_CENTER, name, FontId::proportional(14.0), p.text);
            ui::line_at(ui, line(25.0, 42.0), Align2::LEFT_CENTER, what, FontId::proportional(12.0), p.text2);
            resp.clicked()
        };
        let starts = quick_starts();
        for (name, what, to) in &starts {
            if entry(ui, name, what, c == to) {
                if starts.iter().all(|s| s.2 != *c) {
                    own.push(*c);
                }
                *c = *to;
                ui.close();
            }
        }
        if !own.is_empty() {
            ui::menu_line(ui);
            if entry(ui, "Back to my own", "The settings from before the quick start.", false) {
                *c = own.pop().unwrap();
                ui.close();
            }
        }
    });
}

/// The curve and the last seconds side by side, on the same scale.
fn graphs(ui: &mut egui::Ui, c: &mut Comp, cx: &Cx, st: &mut State) {
    let p = ui::pal(ui);
    let (left, right) = graph::pair(ui, f32::INFINITY);
    let plot = Plot::new(left, Rangef::new(LO, 0.0));
    let most = st.past.iter().map(|s| s.2).fold(0.0, f32::min);
    // The lane on top is as fine as what it has to show.
    let lane = |most: f32| [6.0, 12.0, 24.0, 48.0].into_iter().find(|s| *s >= most).unwrap_or(-LO);
    let past = Past::new(right, LO, if c.lift_db > 0.0 { lane(c.lift_db) } else { 0.0 }, lane(-most).max(12.0));
    let curve = ui.interact(plot.rect, ui.scope_id().with("curve"), Sense::drag());
    let moving = ui.interact(past.plot, ui.scope_id().with("past"), Sense::drag());
    graph::spot(ui, "curve", plot.rect);
    graph::spot(ui, "past", past.levels);

    // Right of the threshold a drag leans the curve over instead; Vocal's is fixed.
    let level_at = |c: &Comp, at: Pos2| Some(plot.level(at)).filter(|l| *l > c.threshold_db + 4.0 && c.style != CompStyle::Vocal);
    // Without automatic make-up, which moves the whole curve as it leans.
    let out = |c: &Comp, ratio, level| dsp::comp_curve_db(&Comp { ratio, auto_gain: false, ..*c }, level);
    let fine = if ui.input(|i| i.modifiers.shift) { 0.25 } else { 1.0 };
    for (r, size) in [(&curve, plot.rect.size()), (&moving, past.levels.size())] {
        if r.drag_started() {
            st.lean = r.interact_pointer_pos().filter(|_| r.id == curve.id).and_then(|p| level_at(c, p));
            st.grab = st.lean.map_or(c.threshold_db, |l| out(c, c.ratio, l));
        }
        let d = r.drag_delta() * fine * -LO / size;
        if let Some(l) = st.lean {
            // As far as the ratio can take it: nowhere with the mix or the range at 0.
            let (least, most) = (out(c, 100.0, l), out(c, 1.0, l));
            if d.y != 0.0 && most - least > 0.1 {
                st.grab = (st.grab - d.y).clamp(least, most);
                let (mut lo, mut hi) = (1.0f32, 100.0f32);
                for _ in 0..20 {
                    let mid = (lo * hi).sqrt();
                    if out(c, mid, l) > st.grab { lo = mid } else { hi = mid }
                }
                c.ratio = (hi * 100.0).round() / 100.0;
            }
        } else if d != Vec2::ZERO {
            st.grab = (st.grab + if r.id == curve.id { d.x } else { -d.y }).clamp(LO, 0.0);
            c.threshold_db = (st.grab * 10.0).round() / 10.0;
        }
    }
    // What the mouse can move: the threshold or (with a level) the curve above it.
    let hot = if curve.dragged() || moving.dragged() {
        Some(st.lean)
    } else {
        curve.hover_pos().map(|p| level_at(c, p)).or(moving.hovered().then_some(None))
    };
    let tip = if c.style == CompStyle::Vocal {
        "Level in to level out. Drag sideways to move the threshold. Shift is finer."
    } else {
        "Level in to level out. Drag sideways to move the threshold, or up and down right of it for the ratio. Shift is finer."
    };
    curve.on_hover_cursor(if hot.flatten().is_some() { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal }).on_hover_text(tip);
    let lifted = if c.lift_db > 0.0 { " or up" } else { "" };
    let tip = format!("Grey is the level it goes by, coloured the same after it. The line on top is how far it turned it down{lifted}. Drag up or down to move the threshold. Shift is finer.");
    moving.on_hover_cursor(CursorIcon::ResizeVertical).on_hover_text(tip);

    st.curves(c);
    // Off, it waits at the bottom, not at the 0 dB of an empty meter.
    let on = live(cx);
    let level = ui::eased(ui, Id::unique((cx.id, "level")), if on { cx.fx.level_db.max(LO) } else { LO }, 0.05);
    let change = ui::eased(ui, Id::unique((cx.id, "change")), if on { cx.fx.change_db } else { 0.0 }, 0.05);
    let now = dsp::comp_out_db(c, &FxMeter { level_db: level, change_db: change, ..cx.fx });

    let on_curve = |i: f32| plot.at(i, dsp::comp_curve_db(c, i));
    plot.paint(ui, 12.0, cx.on, &st.curve, |i| dsp::comp_curve_db(c, i));
    let painter = ui.painter_at(plot.rect);
    let knee = 0.5 * dsp::comp_knee_db(c);
    let bend = plot.at(c.threshold_db - knee, 0.0).x..=plot.at(c.threshold_db + knee, 0.0).x;
    painter.rect_filled(Rect::from_x_y_ranges(bend, plot.rect.y_range()), 0.0, p.text.gamma_multiply(0.06));
    let (_, after) = graph::before_after(ui, cx.on);
    if hot.flatten().is_some() {
        let line = (0..=60).map(|i| on_curve(c.threshold_db * (1.0 - i as f32 / 60.0))).collect();
        painter.add(Shape::line(line, Stroke::new(6.0, after.gamma_multiply(0.4))));
    }
    plot.vline(ui, c.threshold_db, p.text, hot == Some(None));
    painter.circle(on_curve(c.threshold_db), if hot == Some(None) { 6.0 } else { 4.0 }, p.text, Stroke::new(1.5, p.graph));
    if on && level > LO + 0.5 {
        plot.dot(ui, level, now, p.accent);
    }
    match hot {
        Some(Some(level)) => graph::tag(ui, plot.rect, on_curve(level), if c.ratio >= 99.95 { "∞:1".into() } else { format!("{:.1}:1", c.ratio) }),
        Some(None) => graph::tag(ui, plot.rect, on_curve(c.threshold_db), format!("{} dB", signed(c.threshold_db))),
        None => {}
    }
    past.paint(ui, st.past.iter().copied(), Some((c.threshold_db, hot == Some(None))), cx.on);

    let (before, after) = graph::before_after(ui, cx.on);
    let turned = if c.lift_db > 0.0 { "Turned up or down, top scale" } else { "Turned down, top scale" };
    let keys = [(Mark::Fill, before, "Before"), (Mark::Fill, after, "After"), (Mark::Line, p.text, turned), (Mark::Dash, p.text, "Threshold")];
    let numbers = [("Now", 52.0, format!("{} dB", signed(cx.fx.change_db))), ("Most in 6 s", 52.0, format!("{} dB", signed(most)))];
    graph::legend(ui, &keys, if cx.on { &numbers } else { &[] });
}

fn signed(db: f32) -> String {
    let sign = if db <= -0.05 { "−" } else if db >= 0.05 { "+" } else { "" };
    format!("{sign}{:.1}", db.abs())
}

/// The side chain's filters over the live spectrum, with a dot on each to drag.
fn hears_graph(ui: &mut egui::Ui, c: &mut Comp, cx: &Cx, st: &mut State) {
    const HANDLES: [&str; 3] = ["low", "high", "bell"];
    // As high as a small window shows of it at once.
    let height = (ui.clip_rect().height() - 40.0).clamp(110.0, 204.0);
    let (room, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let r = Rect::from_min_max(room.min, room.max - Vec2::new(graph::BESIDE, graph::UNDER));
    let resp = ui.interact(r, ui.scope_id().with("hears"), Sense::click_and_drag());
    let inner = r.shrink(10.0);
    let decades = (spectrum::HI / spectrum::LO).ln();
    let x = |hz: f32| inner.left() + inner.width() * (hz / spectrum::LO).ln() / decades;
    let y = |db: f32| r.center().y - inner.height() * 0.5 * (db / HEARS).clamp(-1.0, 1.0);
    st.curves(c);
    let handles = |c: &Comp, st: &State| {
        // The cuts' sit on the curve, the bell's at its own gain.
        let on_curve = |hz: f32| Pos2::new(x(hz), y(st.hears[((hz / spectrum::LO).ln() / decades * (spectrum::POINTS - 1) as f32).round() as usize]));
        [on_curve(c.sc_lo_hz), on_curve(c.sc_hi_hz), Pos2::new(x(c.sc_bell_hz), y(c.sc_bell_db))]
    };
    if !resp.dragged() && !resp.drag_stopped() {
        let at = handles(c, st);
        let near = |p: Pos2| (0..3).rev().min_by(|a, b| at[*a].distance(p).total_cmp(&at[*b].distance(p))).filter(|i| at[*i].distance(p) < 16.0);
        let (moved, scrolling) = ui.input(|i| (i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed(), i.smooth_scroll_delta.y != 0.0));
        st.handle = match resp.hover_pos() {
            Some(p) if moved && !scrolling => near(p),
            // Scrolling the page under a still mouse must not hand it the bell.
            Some(_) => st.handle.filter(|i| !scrolling || *i == 2),
            None => None,
        };
    }
    if let Some(i) = st.handle {
        if resp.dragged() {
            let fine = if ui.input(|i| i.modifiers.shift) { 0.25 } else { 1.0 };
            let d = resp.drag_delta() * fine;
            let turn = (d.x / inner.width() * decades).exp();
            match i {
                0 => c.sc_lo_hz = (c.sc_lo_hz * turn).clamp(20.0, 2000.0),
                1 => c.sc_hi_hz = (c.sc_hi_hz * turn).clamp(1000.0, 20_000.0),
                _ => {
                    c.sc_bell_hz = (c.sc_bell_hz * turn).clamp(20.0, 20_000.0);
                    c.sc_bell_db = (c.sc_bell_db - d.y / (inner.height() * 0.5) * HEARS).clamp(-HEARS, HEARS);
                }
            }
        }
        if resp.double_clicked() {
            let d = Comp::default();
            match i {
                0 => c.sc_lo_hz = d.sc_lo_hz,
                1 => c.sc_hi_hz = d.sc_hi_hz,
                _ => (c.sc_bell_hz, c.sc_bell_db, c.sc_bell_q) = (d.sc_bell_hz, d.sc_bell_db, d.sc_bell_q),
            }
        }
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if i == 2 && scroll != 0.0 {
            c.sc_bell_q = (c.sc_bell_q * (scroll * 0.004).exp()).clamp(0.1, 18.0);
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO); // don't scroll the page too
        }
        ui.ctx().set_cursor_icon(if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    st.curves(c);
    let at = handles(c, st);
    graph::spot(ui, "hears", r);
    at.iter().zip(HANDLES).for_each(|(p, name)| graph::spot(ui, name, Rect::from_center_size(*p, Vec2::ZERO)));
    ui::spot(ui, "What it listens to", r);
    if !ui.is_rect_visible(r) {
        return;
    }

    let p = ui::pal(ui);
    let painter = ui.painter_at(r);
    painter.rect_filled(r, 4.0, p.graph);
    const TICKS: [(f32, &str); 8] = [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")];
    for (hz, label) in TICKS {
        painter.vline(x(hz), r.y_range(), Stroke::new(1.0, p.grid));
        graph::number(ui, Pos2::new(x(hz), r.bottom() + 11.0), Align2::CENTER_CENTER, label);
    }
    for db in [-12.0, 0.0, 12.0] {
        painter.hline(r.x_range(), y(db), Stroke::new(1.0, p.grid));
        graph::number(ui, Pos2::new(room.right(), y(db)), Align2::RIGHT_CENTER, graph::tick(db));
    }
    if live(cx) {
        st.spectrum.update(cx.scope, cx.id, ui.input(|i| i.stable_dt));
        let before = st.spectrum.before().unwrap_or_default();
        let points = |extra: &dyn Fn(usize) -> f32| {
            let level = |i: usize| r.bottom() - r.height() * ((before[i] + extra(i) + 90.0) / 90.0).clamp(0.0, 1.0);
            (0..spectrum::POINTS).step_by(2).map(|i| (Pos2::new(x(spectrum::freq(i)), level(i)), Pos2::new(x(spectrum::freq(i)), r.bottom()))).collect::<Vec<_>>()
        };
        painter.add(band_fill(points(&|_| 0.0).into_iter(), p.text4));
        painter.add(band_fill(points(&|i| st.hears[i]).into_iter(), p.accent.gamma_multiply(0.4)));
    }
    // Not held inside, as y() does: a steep cut runs out of the picture.
    let line = st.hears.iter().enumerate().step_by(3).map(|(i, db)| Pos2::new(x(spectrum::freq(i)), r.center().y - inner.height() * 0.5 * db / HEARS)).collect();
    painter.add(Shape::line(line, Stroke::new(2.0, graph::before_after(ui, cx.on).1)));
    for (i, at) in at.into_iter().enumerate() {
        let hot = st.handle == Some(i);
        painter.circle(at, if hot { 7.0 } else { 5.0 }, p.text, Stroke::new(1.5, p.graph));
        if hot {
            let text = match i {
                0 => format!("low cut {}", hz(c.sc_lo_hz)),
                1 => format!("high cut {}", hz(c.sc_hi_hz)),
                _ => format!("bell {} {} dB Q {:.1}", hz(c.sc_bell_hz), signed(c.sc_bell_db), c.sc_bell_q),
            };
            graph::tag(ui, r, at, text);
        }
    }
    resp.on_hover_text("Drag the dots. Scroll on the bell's for its width, double click one to reset it.");
}

fn hz(f: f32) -> String {
    if f < 1000.0 { format!("{f:.0} Hz") } else { format!("{:.1} kHz", f / 1000.0) }
}

#[cfg(test)]
mod tests {
    use super::{Pos2, Rect};
    use super::super::graph::tests::spot;
    use crate::dsp::{self, Character, Comp, CompStyle, Fx, Listen, Part, Slot};
    use crate::{Page, Saved, shot::Shot};

    /// Everything set to something.
    const LOADED: Comp = Comp {
        style: CompStyle::Bus,
        threshold_db: -33.33,
        ratio: 100.0,
        knee_db: 17.7,
        range_db: 21.5,
        lift_db: 7.77,
        attack_ms: 0.123,
        release_ms: 1234.5,
        hold_ms: 33.3,
        lookahead_ms: 7.89,
        auto_release: true,
        makeup_db: -3.21,
        auto_gain: true,
        mix: 0.789,
        rms: 0.321,
        sc_lo_hz: 123.4,
        sc_hi_hz: 5678.9,
        sc_bell_hz: 987.6,
        sc_bell_db: 11.1,
        sc_bell_q: 3.33,
        character: Character::Warm,
    };

    /// The window with only this compressor in it, noise playing.
    fn window(c: Comp, size: [usize; 2]) -> Shot {
        let mut saved = Saved::default();
        saved.devices.input = "Microphone".into();
        saved.devices.output = "CABLE Input".into();
        saved.params.rack = Default::default();
        saved.params.rack[0] = Some(Slot { id: 1, on: true, fx: Fx::Comp(c) });
        let mut s = Shot::new(saved, dsp::tests::read_wav("tests/fixtures/pink.wav"), size, true);
        s.app.goto(Page::Fx(1));
        s.run(0.5, vec![]);
        s
    }

    fn comp(s: &Shot) -> Comp {
        let Some(Slot { fx: Fx::Comp(c), .. }) = s.app.saved.params.rack[0] else { panic!("no compressor") };
        c
    }

    fn at(p: Pos2) -> String {
        format!("{},{}", p.x, p.y)
    }

    fn drag(s: &mut Shot, from: Pos2, dx: f32, dy: f32) {
        s.act(&format!("drag {} {}", at(from), at(from + super::Vec2::new(dx, dy))));
    }

    /// Where a text is, scrolling the controls down to it.
    fn see(s: &mut Shot, text: &str) -> Rect {
        let from = Pos2::new(s.page().right() - 14.0, s.page().bottom() - 20.0);
        for _ in 0..40 {
            if let Some(r) = s.find(text) {
                return r;
            }
            s.act(&format!("scroll {} -1; wait 0.3", at(from)));
        }
        panic!("can't scroll to {text}");
    }

    fn click(s: &mut Shot, text: &str) {
        let p = at(see(s, text).center());
        s.act(&format!("click {p}; wait 0.3"));
    }

    /// Opening the filters brings them into view.
    fn open_filters(s: &mut Shot) {
        click(s, "More");
        s.run(0.5, vec![]);
        let (r, page) = (spot(s, "hears"), s.page());
        assert!(r.top() > spot(s, "curve").bottom() && r.bottom() < page.bottom(), "{r:?} on {page:?}");
    }

    #[test]
    fn looking_changes_nothing() {
        for size in [[720, 520], [1320, 820], [2200, 1300]] {
            for c in [LOADED, Comp { style: CompStyle::Vocal, ..LOADED }] {
                let mut s = window(c, size);
                let was = s.app.saved.params.clone();
                for name in ["curve", "past"] {
                    let p = at(spot(&s, name).center());
                    s.act(&format!("click {p}"));
                }
                // Into a value and out again, rounded as it's shown.
                click(&mut s, "−33.3 dB");
                open_filters(&mut s);
                for name in ["hears", "low", "high", "bell"] {
                    let p = at(spot(&s, name).center());
                    s.act(&format!("click {p}"));
                }
                click(&mut s, "7.8 dB");
                assert!(s.app.saved.params == was, "{size:?} changed a setting: {:?}", comp(&s));
            }
        }
    }

    #[test]
    fn the_choices_and_check_boxes_set_what_they_say() {
        let mut s = window(Comp::default(), [1320, 820]);
        for text in ["Opto", "Warm", "Auto release", "Auto gain"] {
            click(&mut s, text);
        }
        let now = Comp { style: CompStyle::Opto, character: Character::Warm, auto_release: true, auto_gain: true, ..Comp::default() };
        assert!(comp(&s) == now, "{:?}", comp(&s));
    }

    #[test]
    fn off_shows_no_numbers_of_now() {
        let mut s = window(LOADED, [1320, 820]);
        for on in [true, false] {
            s.app.saved.params.rack[0].as_mut().unwrap().on = on;
            s.run(0.2, vec![]);
            assert_eq!([s.find("Now").is_some(), s.find("Most in 6 s").is_some()], [on; 2]);
        }
    }

    #[test]
    fn dragging_the_graphs_moves_by_what_the_mouse_moved() {
        let start = Comp { threshold_db: -30.0, ratio: 2.0, ..Comp::default() };
        let mut s = window(start, [1320, 820]);
        let (curve, past) = (spot(&s, "curve"), spot(&s, "past"));
        let near = |a: f32, b: f32| (a - b).abs() < 0.11;
        // Left of the threshold, far from it: no jump there.
        let left = curve.left_center() + super::Vec2::new(10.0, 0.0);
        drag(&mut s, left, 40.0, 0.0);
        assert!(near(comp(&s).threshold_db, -30.0 + 40.0 * 60.0 / curve.width()), "{:?}", comp(&s));
        assert_eq!(comp(&s).ratio, 2.0);
        drag(&mut s, left, -400.0, 0.0);
        assert_eq!(comp(&s).threshold_db, -60.0, "stops at the edge");
        drag(&mut s, past.left_bottom() + super::Vec2::new(300.0, -50.0), 0.0, -80.0);
        assert!(near(comp(&s).threshold_db, -60.0 + 80.0 * 60.0 / past.height()), "{:?}", comp(&s));
        // Right of it a drag down turns the loud part down: the line follows the mouse.
        let was = comp(&s);
        let from = Pos2::new(curve.right() - 20.0, curve.center().y);
        let level = -60.0 * 20.0 / curve.width();
        drag(&mut s, from, 0.0, 16.0);
        let now = comp(&s);
        let moved = dsp::comp_curve_db(&was, level) - dsp::comp_curve_db(&now, level);
        assert!(now.threshold_db == was.threshold_db && near(moved, 16.0 * 60.0 / curve.height()), "{moved} {now:?}");
        // The same where the style, knee and mix bend the curve too.
        let bent = Comp { style: CompStyle::Pumping, ratio: 1.2, knee_db: 12.0, mix: 0.7, ..was };
        let mut s = window(bent, [1320, 820]);
        drag(&mut s, from, 0.0, 8.0);
        let moved = dsp::comp_curve_db(&bent, level) - dsp::comp_curve_db(&comp(&s), level);
        assert!(near(moved, 8.0 * 60.0 / curve.height()), "{moved} {:?}", comp(&s));
        // Vocal's ratio is its own: the same drag moves the threshold instead.
        let mut s = window(Comp { style: CompStyle::Vocal, ..was }, [1320, 820]);
        drag(&mut s, from, 20.0, 40.0);
        assert!(comp(&s).ratio == was.ratio && comp(&s).threshold_db > was.threshold_db, "{:?}", comp(&s));
    }

    #[test]
    fn side_chain_handles_drag_scroll_and_reset() {
        let mut s = window(Comp::default(), [1320, 820]);
        open_filters(&mut s);
        let graph = spot(&s, "hears");
        let decades = (20_000.0f32 / 20.0).log10();
        let turn = |px: f32| 10f32.powf(px * decades / (graph.width() - 20.0));
        let near = |a: f32, b: f32| (a / b - 1.0).abs() < 0.02;
        for (name, dx, get) in [("low", 160.0, (|c| c.sc_lo_hz) as fn(Comp) -> f32), ("high", -100.0, |c| c.sc_hi_hz), ("bell", 80.0, |c| c.sc_bell_hz)] {
            let (was, p) = (get(comp(&s)), spot(&s, name).center());
            drag(&mut s, p, dx, -30.0);
            assert!(near(get(comp(&s)), was * turn(dx)), "{name}: {was} to {:?}", comp(&s));
        }
        let bell = comp(&s).sc_bell_db;
        assert!(near(bell, 30.0 * 48.0 / (graph.height() - 20.0)), "{bell}");
        let p = at(spot(&s, "bell").center());
        s.act(&format!("scroll {p} 2; wait 0.3"));
        assert!(comp(&s).sc_bell_q > 1.2, "{:?}", comp(&s));
        assert_eq!(spot(&s, "hears"), graph, "the page scrolled too");
        s.act(&format!("dclick {p}"));
        let c = comp(&s);
        assert_eq!((c.sc_bell_hz, c.sc_bell_db, c.sc_bell_q), (1000.0, 0.0, 1.0));
        assert!(c.sc_lo_hz > 20.0 && c.sc_hi_hz < 20_000.0, "only that one: {c:?}");
        // Scrolling the page past a still mouse isn't scrolling on the handle.
        let below = at(spot(&s, "bell").center() + super::Vec2::new(0.0, 60.0));
        s.act(&format!("scroll {below} 2; wait 0.5"));
        assert!(spot(&s, "hears").top() > graph.top() + 70.0, "the page stopped");
        assert!(comp(&s) == c, "{:?}", comp(&s));
    }

    #[test]
    fn a_quick_start_can_be_taken_back() {
        let mut s = window(LOADED, [720, 520]);
        let pick = |s: &mut Shot, name: &str| {
            click(s, "Quick start");
            click(s, name);
        };
        for (name, _, to) in super::quick_starts() {
            pick(&mut s, name);
            assert!(comp(&s) == to, "{name}: {:?}", comp(&s));
            let mut p = s.app.saved.params.clone();
            p.sanitize();
            assert_eq!(p.rack[0].map(|s| s.fx), Some(Fx::Comp(to)), "{name} is outside what the knobs allow");
        }
        // A changed one is the user's own too, and doesn't push out what was there before.
        click(&mut s, "Punch");
        let changed = comp(&s);
        pick(&mut s, "Radio");
        pick(&mut s, "Back to my own");
        assert!(comp(&s) == changed, "{:?}", comp(&s));
        pick(&mut s, "Back to my own");
        assert!(comp(&s) == LOADED, "{:?}", comp(&s));
    }

    #[test]
    fn the_listen_buttons_ask_for_their_part() {
        let mut s = window(LOADED, [1320, 820]);
        s.app.saved.devices.monitor = Some("Headphones".into());
        s.run(0.1, vec![]);
        for (text, part) in [("Hear what's cut", Part::Removed), ("Hear what it goes by", Part::Detector)] {
            let p = at(see(&mut s, text).center());
            s.act(&format!("press {p}"));
            assert!(s.app.listen_hold == Listen::Fx(1, part), "{text}");
            s.act(&format!("release {p}"));
            s.app.listen_hold = Listen::Off; // as logic() does each frame
            s.run(0.1, vec![]);
            assert!(s.app.listen_hold == Listen::Off, "{text} stuck");
        }
    }

    /// What each quick start does to a recording's voice: MC_SET = the settings around it,
    /// MC_WAV = the recording.
    #[test]
    #[ignore = "a measurement"]
    fn quick_starts() {
        let var = |k: &str| std::env::var(k).unwrap();
        let mut params: dsp::Params = ron::from_str(&std::fs::read_to_string(var("MC_SET")).unwrap()).unwrap();
        let clip = dsp::tests::read_wav(&var("MC_WAV"));
        let at = params.rack.iter().position(|s| matches!(s, Some(s) if matches!(s.fx, Fx::Comp(_)))).unwrap();
        for (name, _, comp) in super::quick_starts() {
            params.rack[at].as_mut().unwrap().fx = Fx::Comp(comp);
            let (mut chain, mut buf) = (dsp::Chain::default(), vec![0.0; dsp::FRAME]);
            let mut seen = Vec::new(); // level in, change, level out
            for (i, frame) in clip.as_chunks::<{ dsp::FRAME }>().0.iter().enumerate() {
                buf.copy_from_slice(frame);
                chain.process(&params, &Default::default(), &mut buf);
                let m = &chain.meters.fx[at];
                if i > 100 && m.level_db > -40.0 && m.level_db != 0.0 {
                    seen.push([m.level_db, m.change_db, dsp::comp_out_db(&comp, m)]);
                }
            }
            let pick = |k: usize, part: f32| {
                let mut v: Vec<f32> = seen.iter().map(|s| s[k]).collect();
                v.sort_by(f32::total_cmp);
                v[((v.len() - 1) as f32 * part) as usize]
            };
            let mean = |k: usize| seen.iter().map(|s| s[k]).sum::<f32>() / seen.len() as f32;
            let spread = |k: usize| pick(k, 0.95) - pick(k, 0.05);
            println!(
                "{name:15} change: average {:+.1}, most {:+.1}, highest {:+.1} dB; level {:.1} in, {:.1} out; soft to loud {:.1} in, {:.1} out",
                mean(1), pick(1, 0.0), pick(1, 1.0), mean(0), mean(2), spread(0), spread(2)
            );
        }
    }

    /// 300 frames of the panel, the middle one's time.
    #[test]
    #[ignore = "a measurement: see the top of shot.rs"]
    fn comp_paint_time() {
        let var = |k: &str| std::env::var(k).unwrap();
        let params = ron::from_str(&std::fs::read_to_string(var("MC_SET")).unwrap()).unwrap();
        let clip = dsp::tests::read_wav(&var("MC_WAV"));
        let mut s = Shot::new(Saved { params, ..Default::default() }, clip, [1320, 820], true);
        let id = s.app.saved.params.rack[4].expect("its fifth effect is the compressor").id;
        s.app.goto(Page::Fx(id));
        for what in ["closed", "open"] {
            s.run(2.0, vec![]);
            s.ms.clear();
            s.run(10.0, vec![]);
            let mid = |k: usize| {
                let mut v: Vec<f32> = s.ms.iter().map(|m| m[k]).collect();
                v.sort_by(f32::total_cmp);
                v[v.len() / 2]
            };
            println!("{} frames, side chain {what}: layout {:.3} ms, triangles {:.3} ms", s.ms.len(), mid(0), mid(1));
            open_filters(&mut s);
        }
    }
}
