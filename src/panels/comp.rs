//! Tame loud parts' controls: its curve and what it's doing to the sound, then every setting.

use super::spectrum::{self, Spectrum};
use super::{Cx, TRACE};
use crate::dsp::{self, Character, Comp, CompStyle, Fx, FxMeter, Part};
use crate::graphs::band_fill;
use crate::ui::{self, Knob, KnobSize};
use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Id, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Both graphs go from here up to 0 dBFS.
const LO: f32 = -60.0;
/// The cut hangs from the top of the moving graph on a scale of this many dB.
const CUT: f32 = 24.0;
/// The side chain's graph shows this much up and down.
const HEARS: f32 = 24.0;

const STYLES: [(CompStyle, &str, &str); 8] = [
    (CompStyle::Clean, "Clean", "Does exactly what the knobs say and adds nothing of its own. A safe start for talking."),
    (CompStyle::Classic, "Classic", "Listens to its own output, so it starts gently and eases off by itself. Forgiving on any voice."),
    (CompStyle::Opto, "Opto", "Goes by average loudness with a wide, soft bend. Lets go quickly at first, then slowly: calm on held notes."),
    (CompStyle::Vocal, "Vocal", "Sets the ratio and the timing by itself: quick on consonants, slow on held notes. Turn the threshold and you're done."),
    (CompStyle::Mastering, "Mastering", "Follows quick peaks and slow swells separately, so you hear it least. For a finished mix, or a voice that should stay natural."),
    (CompStyle::Bus, "Bus", "Goes by average loudness and lets go in two stages, so several sounds move as one. For a voice together with music."),
    (CompStyle::Punch, "Punch", "Lets the start of each word or note through before it turns down. Keeps consonants and plucks lively."),
    (CompStyle::Pumping, "Pumping", "Works harder than the ratio says and breathes so you can hear it. An effect, not a clean-up."),
];

const VOCAL: &str = "The Vocal style sets this by itself. Pick another style to use it.";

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
    /// The settings a quick start replaced.
    own: Option<Comp>,
    /// What a drag has got to before rounding: the threshold, or (with over > 0) how far the
    /// curve leans over, dragged at a level that many dB past the threshold.
    grab: f32,
    over: f32,
    /// The side chain's handle under the mouse: low cut, high cut or bell.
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

/// An effect that's off measures nothing: its meters are all 0.
fn live(cx: &Cx) -> bool {
    cx.on && cx.fx.level_db != 0.0
}

pub fn show(ui: &mut egui::Ui, c: &mut Comp, cx: &mut Cx) {
    let was = *c;
    let st: Arc<Mutex<State>> = ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<State>>>(Id::unique(("comp", cx.id))).clone());
    let st = &mut *st.lock().unwrap();
    let mut top = |ui: &mut egui::Ui| {
        quick_start(ui, c, &mut st.own);
        ui::seg_choice_tips(ui, &mut c.style, &STYLES);
    };
    if ui.available_width() > 680.0 { ui.horizontal(top).inner } else { top(ui) }
    ui.add_space(4.0);
    st.remember(c, cx);
    graphs(ui, c, cx, st);
    ui.add_space(6.0);

    let d = Comp::default();
    let vocal = (c.style == CompStyle::Vocal).then_some(VOCAL);
    super::bays(ui, &[("Amount", 334.0), ("Timing", 226.0), ("Output", 206.0), ("Limits", 206.0), ("Fine timing", 206.0), ("Character", 206.0)], |ui, i| match i {
        0 => knobs(ui, |ui| {
            let k = Knob::new("Threshold", &mut c.threshold_db, LO, 0.0, 0.5, d.threshold_db, "dB");
            knob(ui, None, k.size(KnobSize::Large), "Sound louder than this gets turned down. Lower it until the loud words show an amber cut in the graph.");
            let k = Knob::new("Ratio", &mut c.ratio, 1.0, 100.0, 0.1, d.ratio, ":1").log();
            knob(ui, vocal, k, "How firmly it turns down. At 4:1, sound 4 dB over the threshold comes out 1 dB over.");
            let k = Knob::new("Knee", &mut c.knee_db, 0.0, 40.0, 1.0, d.knee_db, "dB");
            knob(ui, vocal, k.size(KnobSize::Small), "How gradually it sets in around the threshold. Wide is smoother, 0 is a hard corner. Opto is always 12 dB wider than this.");
        }),
        1 => {
            knobs(ui, |ui| {
                let places = if c.attack_ms < 1.0 { 2 } else if c.attack_ms < 9.95 { 1 } else { 0 };
                let k = Knob::new("Attack", &mut c.attack_ms, 0.05, 250.0, 0.1, d.attack_ms, "ms").log().decimals(places);
                knob(ui, vocal, k, "How fast it turns down. Slower lets the start of words through and sounds livelier, faster catches peaks.");
                let k = Knob::new("Release", &mut c.release_ms, 5.0, 2500.0, 1.0, d.release_ms, "ms").log().decimals(0);
                knob(ui, vocal, k, "How fast it comes back up. Too fast flutters and brings up breaths, too slow keeps the next word quiet.");
            });
            ui.add_enabled_ui(vocal.is_none(), |ui| {
                super::switch(ui, &mut c.auto_release, "Auto release")
                    .on_hover_text("Lets go quickly after a single peak and slowly after long loud parts. The release knob still sets the pace.")
                    .on_disabled_hover_text(VOCAL);
            });
        }
        2 => {
            knobs(ui, |ui| {
                let k = Knob::new("Makeup", &mut c.makeup_db, -12.0, 24.0, 0.5, d.makeup_db, "dB");
                knob(ui, None, k.size(KnobSize::Small), "Turns the result up again, to make up for what it took off.");
                let k = Knob::new("Mix", &mut c.mix, 0.0, 1.0, 0.01, d.mix, "%").percent();
                knob(ui, None, k.size(KnobSize::Small), "How much of the compressed sound replaces the original. Half and half keeps it lively while the quiet parts fill in (parallel compression).");
            });
            ui.horizontal(|ui| {
                super::switch(ui, &mut c.auto_gain, "Auto gain").on_hover_text("Makes up for the usual cut at these settings by itself. The makeup knob comes on top.");
                let p = ui::pal(ui);
                let color = if c.auto_gain { p.accent } else { p.text2.gamma_multiply(0.6) };
                ui.label(RichText::new(format!("{:+.1} dB", st.auto_db)).size(12.0).color(color))
                    .on_hover_text(if c.auto_gain { "The gain it adds now" } else { "The gain it would add" });
            });
        }
        3 => knobs(ui, |ui| {
            let k = Knob::new("Range", &mut c.range_db, 0.0, 60.0, 1.0, d.range_db, "dB").size(KnobSize::Small);
            knob(ui, None, k, "The most it may ever turn down. Set it to a few dB to keep a sudden shout from being squashed.");
            let k = Knob::new("Lift", &mut c.lift_db, 0.0, 24.0, 0.5, d.lift_db, "dB").size(KnobSize::Small);
            knob(ui, None, k, "Turns up quiet words that stay under the threshold, by up to this much. Room noise below about −60 dB is left alone.");
        }),
        4 => {
            knobs(ui, |ui| {
                let k = Knob::new("Hold", &mut c.hold_ms, 0.0, 500.0, 5.0, d.hold_ms, "ms").size(KnobSize::Small);
                knob(ui, None, k, "Waits this long before it lets go. Stops the level from wobbling on low notes with a fast release.");
                let k = Knob::new("Lookahead", &mut c.lookahead_ms, 0.0, dsp::LOOKAHEAD_MAX_MS, 0.1, d.lookahead_ms, "ms").size(KnobSize::Small);
                knob(ui, None, k, "Sees peaks coming, so even a slow attack is down in time. Delays your voice by as much.");
            });
            let ms = Fx::Comp(*c).latency_ms();
            let p = ui::pal(ui);
            let color = if ms > 0.0 { p.warn } else { p.text2 };
            ui.label(RichText::new(if ms > 0.0 { format!("adds {ms:.1} ms") } else { "adds no delay".into() }).size(12.0).color(color));
        }
        _ => {
            let tips = [
                (Character::Clean, "Clean", "Adds nothing."),
                (Character::Subtle, "Subtle", "A touch of a transformer's color, mostly in the lows."),
                (Character::Warm, "Warm", "Tube color: plainly warmer and thicker."),
            ];
            ui::seg_choice_tips(ui, &mut c.character, &tips);
            ui.add_space(4.0);
            cx.listen_button(ui, "Hear what it removes", Part::Removed);
        }
    });

    let changed = (c.sc_lo_hz, c.sc_hi_hz, c.sc_bell_db, c.rms) != (d.sc_lo_hz, d.sc_hi_hz, d.sc_bell_db, d.rms);
    spot(ui, "fold", Rect::from_min_size(ui.cursor().min, Vec2::new(100.0, 24.0)));
    super::fold(ui, "Side chain: what it listens to", changed, |ui| side_chain(ui, c, cx, st));

    // As sanitize() has it: the cuts never cross. Only after a change by hand.
    if *c != was {
        c.sc_hi_hz = c.sc_hi_hz.max(c.sc_lo_hz * 1.2);
    }
}

/// super::knobs with the labels on one line, whatever the sizes.
fn knobs(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 0.0), Layout::left_to_right(Align::Min).with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(14.0, 10.0);
        add(ui);
    });
}

/// One of a row of knobs. With `off` it's greyed and says why.
fn knob(ui: &mut egui::Ui, off: Option<&str>, k: Knob, tip: &str) {
    ui.allocate_ui_with_layout(Vec2::new(k.size.col_width(), 0.0), Layout::top_down(Align::Min), |ui| {
        ui.add_enabled_ui(off.is_none(), |ui| k.show(ui).on_hover_text(tip).on_disabled_hover_text(off.unwrap_or_default()));
    });
}

fn quick_start(ui: &mut egui::Ui, c: &mut Comp, own: &mut Option<Comp>) {
    let button = ui::icon_button(ui, true, ui::icon::CHEVRON_DOWN, "Quick start").on_hover_text("Settings to start from. Turn the threshold afterwards to fit your voice. Yours can be put back from the same menu.");
    spot(ui, "quick start", button.rect);
    let menu = egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    menu.show(|ui| {
        ui.set_width(300.0);
        ui.spacing_mut().button_padding = Vec2::new(8.0, 6.0);
        let p = ui::pal(ui);
        let entry = |ui: &mut egui::Ui, name: &str, what: &str, now: bool| {
            let mut job = egui::text::LayoutJob::default();
            job.append(name, 0.0, egui::TextFormat::simple(ui::semibold(13.0), if now { p.accent } else { p.text }));
            job.append(&format!("\n{what}"), 0.0, egui::TextFormat::simple(FontId::proportional(11.5), p.text2));
            let r = ui.button(job);
            spot(ui, name, r.rect);
            r.clicked()
        };
        let starts = quick_starts();
        let mut pick = None;
        for (name, what, to) in &starts {
            if entry(ui, name, what, c == to) {
                pick = Some(*to);
            }
        }
        if let Some(mine) = own.filter(|o| o != c) {
            ui.separator();
            if entry(ui, "Back to my own", "The settings from before the quick start.", false) {
                pick = Some(mine);
            }
        }
        if let Some(to) = pick {
            if starts.iter().all(|s| s.2 != *c) {
                *own = Some(*c);
            }
            *c = to;
            ui.close();
        }
    });
}

/// The curve and the last seconds side by side, on the same scale.
fn graphs(ui: &mut egui::Ui, c: &mut Comp, cx: &Cx, st: &mut State) {
    // Room for the knobs below in a small window, a bigger picture in a large one.
    let side = (ui.available_width() * 0.42).min(ui.ctx().content_rect().height() * 0.21).clamp(130.0, 260.0);
    let ((a, curve), (b, past)) = ui
        .horizontal(|ui| {
            let a = ui.allocate_exact_size(Vec2::splat(side), Sense::drag());
            (a, ui.allocate_exact_size(Vec2::new(ui.available_width(), side), Sense::drag()))
        })
        .inner;
    spot(ui, "curve", a);
    spot(ui, "past", b);

    let fine = if ui.input(|i| i.modifiers.shift) { 0.25 } else { 1.0 };
    // Right of the threshold a drag leans the curve over instead; Vocal's is fixed.
    let over = |c: &Comp, p: Pos2| Some(LO - LO * (p.x - a.left()) / a.width() - c.threshold_db).filter(|o| *o > 4.0 && c.style != CompStyle::Vocal);
    let hover = curve.hover_pos().and_then(|p| over(c, p));
    for r in [&curve, &past] {
        if r.drag_started() {
            st.over = r.interact_pointer_pos().filter(|_| r.id == curve.id).and_then(|p| over(c, p)).unwrap_or(0.0);
            st.grab = if st.over > 0.0 { 1.0 - 1.0 / c.ratio } else { c.threshold_db };
        }
        let d = r.drag_delta() * fine * -LO / side;
        if d == Vec2::ZERO {
            continue;
        }
        if st.over > 0.0 {
            st.grab = (st.grab + d.y / st.over).clamp(0.0, 0.99);
            c.ratio = 1.0 / (1.0 - st.grab);
        } else {
            let d = if r.id == curve.id { d.x * side / a.width() } else { -d.y };
            st.grab = (st.grab + d).clamp(LO, 0.0);
            c.threshold_db = (st.grab * 10.0).round() / 10.0;
        }
    }
    let leaning = if curve.dragged() { st.over > 0.0 } else { hover.is_some() };
    let tip = if c.style == CompStyle::Vocal {
        "Level in to level out. Drag sideways to move the threshold. Shift is finer."
    } else {
        "Level in to level out. Drag sideways to move the threshold, or up and down right of it for the ratio. Shift is finer."
    };
    curve.on_hover_cursor(if leaning { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal }).on_hover_text(tip);
    past.on_hover_cursor(CursorIcon::ResizeVertical).on_hover_text("Grey went in, green came out, amber is what it took off. Drag up or down to move the threshold.");

    st.curves(c);
    let level = ui::eased(ui, Id::unique((cx.id, "level")), cx.fx.level_db, 0.05);
    let change = ui::eased(ui, Id::unique((cx.id, "change")), cx.fx.change_db, 0.05);
    let out = dsp::comp_out_db(c, &FxMeter { level_db: level, change_db: change, ..cx.fx });
    curve_graph(ui, a, c, st, (live(cx) && level > LO).then_some((level, out)));
    past_graph(ui, b, c, st, change);
}

fn y_of(r: Rect, db: f32) -> f32 {
    r.bottom() - r.height() * ((db - LO) / -LO).clamp(0.0, 1.0)
}

fn small(painter: &egui::Painter, at: Pos2, align: Align2, text: impl ToString, color: Color32) -> Rect {
    painter.text(at, align, text, FontId::proportional(10.0), color)
}

fn dashes(a: Pos2, b: Pos2, color: Color32) -> Vec<Shape> {
    Shape::dashed_line(&[a, b], Stroke::new(1.5, color), 5.0, 4.0)
}

fn curve_graph(ui: &egui::Ui, r: Rect, c: &Comp, st: &State, dot: Option<(f32, f32)>) {
    let p = ui::pal(ui);
    let painter = ui.painter_at(r);
    let x = |db: f32| r.left() + r.width() * ((db - LO) / -LO).clamp(0.0, 1.0);
    painter.rect_filled(r, 6.0, p.bg);
    let knee = 0.5 * dsp::comp_knee_db(c);
    painter.rect_filled(Rect::from_x_y_ranges(x(c.threshold_db - knee)..=x(c.threshold_db + knee), r.y_range()), 0.0, p.warn.gamma_multiply(0.1));
    for db in [-48.0, -36.0, -24.0, -12.0] {
        painter.vline(x(db), r.y_range(), Stroke::new(1.0, p.divider));
        painter.hline(r.x_range(), y_of(r, db), Stroke::new(1.0, p.divider));
        small(&painter, Pos2::new(x(db) + 2.0, r.bottom() - 2.0), Align2::LEFT_BOTTOM, db, p.text2);
    }
    small(&painter, r.right_bottom() - Vec2::new(5.0, 14.0), Align2::RIGHT_BOTTOM, "in", p.text2);
    small(&painter, r.left_top() + Vec2::new(5.0, 3.0), Align2::LEFT_TOP, "out", p.text2);
    painter.extend(Shape::dashed_line(&[r.left_bottom(), r.right_top()], Stroke::new(1.0, p.seg), 3.0, 3.0));
    let thr = x(c.threshold_db);
    painter.extend(dashes(Pos2::new(thr, r.top()), Pos2::new(thr, r.bottom()), p.warn));
    let line = st.curve.iter().enumerate().map(|(i, out)| Pos2::new(x(LO + 0.5 * i as f32), y_of(r, *out))).collect();
    painter.add(Shape::line(line, Stroke::new(2.5, p.accent)));
    if let Some((level, out)) = dot {
        painter.circle(Pos2::new(x(level), y_of(r, out)), 5.0, p.accent, Stroke::new(1.5, p.bg));
    }
    painter.rect_stroke(r, 6.0, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
}

/// Level in and out over the last seconds, and what it took off (or lifted) hanging from the top.
fn past_graph(ui: &egui::Ui, r: Rect, c: &Comp, st: &State, change: f32) {
    let p = ui::pal(ui);
    let painter = ui.painter_at(r);
    painter.rect_filled(r, 6.0, p.bg);
    for db in [-48.0, -36.0, -24.0, -12.0] {
        painter.hline(r.x_range(), y_of(r, db), Stroke::new(1.0, p.divider));
        small(&painter, Pos2::new(r.right() - 5.0, y_of(r, db)), Align2::RIGHT_BOTTOM, db, p.text2);
    }
    let hang = |db: f32| r.top() + r.height() * (db / CUT).clamp(0.0, 1.0);
    if let Some(&(now, ..)) = st.past.back() {
        let x = |t: u64| r.right() - r.width() * (now - t) as f32 / TRACE as f32;
        let fill = |to: f32, y: &dyn Fn(f32, f32, f32) -> f32, color| {
            painter.add(band_fill(st.past.iter().map(|&(t, i, g, o)| (Pos2::new(x(t), y(i, g, o)), Pos2::new(x(t), to))), color));
        };
        let line = |y: &dyn Fn(f32, f32, f32) -> f32, color| {
            painter.add(Shape::line(st.past.iter().map(|&(t, i, g, o)| Pos2::new(x(t), y(i, g, o))).collect(), Stroke::new(1.5, color)));
        };
        fill(r.bottom(), &|i, _, _| y_of(r, i), p.seg.gamma_multiply(0.8));
        fill(r.bottom(), &|_, _, o| y_of(r, o), p.accent.gamma_multiply(0.25));
        line(&|_, _, o| y_of(r, o), p.accent);
        fill(r.top(), &|_, g, _| hang(-g), p.warn.gamma_multiply(0.2));
        line(&|_, g, _| hang(-g), p.warn);
        if c.lift_db > 0.0 {
            line(&|_, g, _| hang(g), p.good);
        }
    }
    for db in [6.0, 12.0, 18.0] {
        small(&painter, Pos2::new(r.left() + 5.0, hang(db)), Align2::LEFT_CENTER, format!("−{db}"), p.warn);
    }
    let thr = y_of(r, c.threshold_db);
    painter.extend(dashes(Pos2::new(r.left(), thr), Pos2::new(r.right(), thr), p.warn));

    let most = st.past.iter().map(|s| s.2).fold(0.0, f32::min);
    let text = format!("now {}  most {} dB", signed(change), signed(most));
    let text = painter.layout_no_wrap(text, ui::semibold(12.0), p.text);
    let chip = Rect::from_min_size(r.left_bottom() + Vec2::new(5.0, -5.0 - 20.0), text.size() + Vec2::new(12.0, 4.0));
    painter.rect_filled(chip, 4.0, p.bg.gamma_multiply(0.85));
    painter.galley(chip.min + Vec2::new(6.0, 2.0), text, p.text);
    painter.rect_stroke(r, 6.0, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
}

fn signed(db: f32) -> String {
    let sign = if db <= -0.05 { "−" } else if db >= 0.05 { "+" } else { "" };
    format!("{sign}{:.1}", db.abs())
}

/// What the level is judged on: the filters over the live spectrum, and their knobs.
fn side_chain(ui: &mut egui::Ui, c: &mut Comp, cx: &mut Cx, st: &mut State) {
    let d = Comp::default();
    ui::faceplate_bay(ui, "", |ui| {
        hears_graph(ui, c, cx, st);
        ui.add_space(6.0);
        knobs(ui, |ui| {
            let peaks = Knob::new("Average", &mut c.rms, 0.0, 1.0, 0.01, d.rms, "%").percent().size(KnobSize::Small);
            knob(ui, None, peaks, "0% goes by peaks, 100% by average loudness, which is closer to how loud it sounds. Opto and Bus use at least 50%.");
            let lo = Knob::new("Low cut", &mut c.sc_lo_hz, 20.0, 2000.0, 1.0, d.sc_lo_hz, "Hz").log().size(KnobSize::Small);
            knob(ui, None, lo, "Ignores what's below this, so pops and low notes don't turn the whole voice down. The sound itself isn't filtered.");
            let hi = Knob::new("High cut", &mut c.sc_hi_hz, 1000.0, 20_000.0, 1.0, d.sc_hi_hz, "Hz").log().size(KnobSize::Small);
            knob(ui, None, hi, "Ignores what's above this, so S sounds and hiss don't set it off.");
            let hz = Knob::new("Bell", &mut c.sc_bell_hz, 20.0, 20_000.0, 1.0, d.sc_bell_hz, "Hz").log().size(KnobSize::Small);
            knob(ui, None, hz, "The middle of the range that counts more or less.");
            let db = Knob::new("Bell gain", &mut c.sc_bell_db, -HEARS, HEARS, 0.5, d.sc_bell_db, "dB").size(KnobSize::Small);
            knob(ui, None, db, "Up reacts more to that range, for example a harsh 3 kHz. Down reacts less. 0 is off.");
            let q = Knob::new("Bell width", &mut c.sc_bell_q, 0.1, 18.0, 0.1, d.sc_bell_q, "Q").log().size(KnobSize::Small);
            knob(ui, None, q, "How narrow the bell is: a higher Q is narrower.");
        });
        cx.listen_button(ui, "Hear what it listens to", Part::Detector);
    });
}

fn hears_graph(ui: &mut egui::Ui, c: &mut Comp, cx: &Cx, st: &mut State) {
    const HANDLES: [&str; 3] = ["low", "high", "bell"];
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 140.0), Sense::click_and_drag());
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
        st.handle = resp.hover_pos().and_then(near);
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
    spot(ui, "hears", r);
    at.iter().zip(HANDLES).for_each(|(p, name)| spot(ui, name, Rect::from_center_size(*p, Vec2::ZERO)));
    if !ui.is_rect_visible(r) {
        return;
    }

    let p = ui::pal(ui);
    let painter = ui.painter_at(r);
    painter.rect_filled(r, 6.0, p.bg);
    for (hz, label) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")] {
        painter.vline(x(hz), r.y_range(), Stroke::new(1.0, p.divider));
        small(&painter, Pos2::new(x(hz) + 2.0, r.bottom() - 2.0), Align2::LEFT_BOTTOM, label, p.text2);
    }
    painter.hline(r.x_range(), y(0.0), Stroke::new(1.0, p.divider));
    for db in [-12.0, 12.0] {
        painter.hline(r.x_range(), y(db), Stroke::new(1.0, p.divider));
        small(&painter, Pos2::new(r.right() - 5.0, y(db)), Align2::RIGHT_BOTTOM, format!("{db:+}"), p.text2);
    }
    if live(cx) {
        st.spectrum.update(cx.scope, cx.id, ui.input(|i| i.stable_dt));
        let points = |extra: &dyn Fn(usize) -> f32| {
            let level = |i: usize| r.bottom() - r.height() * ((st.spectrum.before[i] + extra(i) + 90.0) / 90.0).clamp(0.0, 1.0);
            (0..spectrum::POINTS).step_by(2).map(|i| (Pos2::new(x(spectrum::freq(i)), level(i)), Pos2::new(x(spectrum::freq(i)), r.bottom()))).collect::<Vec<_>>()
        };
        painter.add(band_fill(points(&|_| 0.0).into_iter(), p.seg.gamma_multiply(0.6)));
        painter.add(band_fill(points(&|i| st.hears[i]).into_iter(), p.accent.gamma_multiply(0.25)));
    }
    // Not held inside, as y() does: a steep cut runs out of the picture.
    let line = st.hears.iter().enumerate().step_by(3).map(|(i, db)| Pos2::new(x(spectrum::freq(i)), r.center().y - inner.height() * 0.5 * db / HEARS)).collect();
    painter.add(Shape::line(line, Stroke::new(2.0, p.accent)));
    for (i, at) in at.into_iter().enumerate() {
        let hot = st.handle == Some(i);
        painter.circle(at, if hot { 7.0 } else { 5.5 }, if i == 2 { p.warn } else { p.accent }, Stroke::new(1.5, p.bg));
        if hot {
            let text = match i {
                0 => format!("low cut {}", hz(c.sc_lo_hz)),
                1 => format!("high cut {}", hz(c.sc_hi_hz)),
                _ => format!("bell {} {} dB Q {:.1}", hz(c.sc_bell_hz), signed(c.sc_bell_db), c.sc_bell_q),
            };
            let right = at.x > r.center().x;
            let (dx, align) = if right { (-12.0, Align2::RIGHT_BOTTOM) } else { (12.0, Align2::LEFT_BOTTOM) };
            small(&painter, Pos2::new(at.x + dx, (at.y - 6.0).max(r.top() + 14.0)), align, text, p.text);
        }
    }
    painter.rect_stroke(r, 6.0, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
    resp.on_hover_text("Drag the dots. Scroll on the amber one for its width, double click one to reset it.");
}

fn hz(f: f32) -> String {
    if f < 1000.0 { format!("{f:.0} Hz") } else { format!("{:.1} kHz", f / 1000.0) }
}

/// Where something is on screen, for the tests' mouse.
#[cfg(test)]
fn spot(ui: &egui::Ui, name: &str, r: Rect) {
    ui.data_mut(|d| d.insert_temp(Id::unique(("comp spot", name)), r));
}

#[cfg(not(test))]
fn spot(_: &egui::Ui, _: &str, _: Rect) {}

#[cfg(test)]
mod tests {
    use super::{Id, Pos2, Rect};
    use crate::dsp::{self, Character, Comp, CompStyle, Fx, Slot};
    use crate::{Saved, shot::Shot};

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
        saved.params.rack = Default::default();
        saved.params.rack[0] = Some(Slot { id: 1, on: true, fx: Fx::Comp(c) });
        let mut s = Shot::new(saved, dsp::tests::read_wav("tests/fixtures/pink.wav"), size, true);
        s.run(0.5, vec![]);
        s
    }

    fn comp(s: &Shot) -> Comp {
        let Some(Slot { fx: Fx::Comp(c), .. }) = s.app.saved.params.rack[0] else { panic!("no compressor") };
        c
    }

    fn spot(s: &Shot, name: &str) -> Rect {
        s.ctx.data(|d| d.get_temp(Id::unique(("comp spot", name)))).unwrap_or_else(|| panic!("no {name} on screen"))
    }

    fn at(p: Pos2) -> String {
        format!("{},{}", p.x, p.y)
    }

    fn drag(s: &mut Shot, from: Pos2, dx: f32, dy: f32) {
        s.act(&format!("drag {} {}", at(from), at(from + super::Vec2::new(dx, dy))));
    }

    /// Scrolls the page until all of it shows, from beside the graphs.
    fn reach(s: &mut Shot, name: &str) -> Rect {
        let page = s.ctx.content_rect();
        for _ in 0..40 {
            let r = spot(s, name);
            if r.bottom() < page.bottom() - 90.0 {
                return r;
            }
            let from = Pos2::new(spot(s, "curve").left() - 6.0, page.center().y + 60.0);
            s.act(&format!("scroll {} -1; wait 0.3", at(from)));
        }
        panic!("can't scroll to {name}");
    }

    fn open_fold(s: &mut Shot) {
        let r = reach(s, "fold");
        s.act(&format!("click {}; wait 0.3", at(r.center())));
        reach(s, "hears");
    }

    #[test]
    fn looking_changes_nothing() {
        for size in [[720, 520], [1320, 820], [2200, 1300]] {
            for c in [LOADED, Comp { style: CompStyle::Vocal, ..LOADED }] {
                let mut s = window(c, size);
                let was = s.app.saved.params.clone();
                open_fold(&mut s);
                for name in ["curve", "past", "hears", "low", "high", "bell"] {
                    let p = at(spot(&s, name).center());
                    s.act(&format!("click {p}"));
                }
                assert!(s.app.saved.params == was, "{size:?} changed a setting: {:?}", comp(&s));
            }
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
        // Vocal's ratio is its own: the same drag moves the threshold instead.
        let mut s = window(Comp { style: CompStyle::Vocal, ..was }, [1320, 820]);
        drag(&mut s, from, 20.0, 40.0);
        assert!(comp(&s).ratio == was.ratio && comp(&s).threshold_db > was.threshold_db, "{:?}", comp(&s));
    }

    #[test]
    fn side_chain_handles_drag_scroll_and_reset() {
        let mut s = window(Comp::default(), [1320, 820]);
        open_fold(&mut s);
        let graph = spot(&s, "hears");
        let decades = (20_000.0f32 / 20.0).log10();
        let turn = |px: f32| 10f32.powf(px * decades / (graph.width() - 20.0));
        let near = |a: f32, b: f32| (a / b - 1.0).abs() < 0.02;
        for (name, dx, get) in [("low", 160.0, (|c| c.sc_lo_hz) as fn(Comp) -> f32), ("high", -200.0, |c| c.sc_hi_hz), ("bell", 80.0, |c| c.sc_bell_hz)] {
            let (was, p) = (get(comp(&s)), spot(&s, name).center());
            drag(&mut s, p, dx, -30.0);
            assert!(near(get(comp(&s)), was * turn(dx)), "{name}: {was} to {:?}", comp(&s));
        }
        let bell = comp(&s).sc_bell_db;
        assert!(near(bell, 30.0 * 24.0 / 60.0), "{bell}");
        let p = at(spot(&s, "bell").center());
        s.act(&format!("scroll {p} 2; wait 0.3"));
        assert!(comp(&s).sc_bell_q > 1.2, "{:?}", comp(&s));
        assert_eq!(spot(&s, "hears"), graph, "the page scrolled too");
        s.act(&format!("dclick {p}"));
        let c = comp(&s);
        assert_eq!((c.sc_bell_hz, c.sc_bell_db, c.sc_bell_q), (1000.0, 0.0, 1.0));
        assert!(c.sc_lo_hz > 20.0 && c.sc_hi_hz < 20_000.0, "only that one: {c:?}");
    }

    #[test]
    fn a_quick_start_can_be_taken_back() {
        let mut s = window(LOADED, [720, 520]);
        let pick = |s: &mut Shot, name: &str| {
            let button = at(spot(s, "quick start").center());
            s.act(&format!("click {button}; wait 0.3"));
            let entry = at(spot(s, name).center());
            s.act(&format!("click {entry}; wait 0.3"));
        };
        for (name, _, to) in super::quick_starts() {
            pick(&mut s, name);
            assert!(comp(&s) == to, "{name}: {:?}", comp(&s));
            let mut p = s.app.saved.params.clone();
            p.sanitize();
            assert_eq!(p.rack[0].map(|s| s.fx), Some(Fx::Comp(to)), "{name} is outside what the knobs allow");
        }
        pick(&mut s, "Back to my own");
        assert!(comp(&s) == LOADED, "{:?}", comp(&s));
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
        s.app.sel_effect = 4;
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
            open_fold(&mut s);
        }
    }
}
