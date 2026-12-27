//! Tame loud parts' controls: its curve and what it's doing to the sound, then every setting.

use super::spectrum::{self, Spectrum};
use super::{Cx, TRACE};
use crate::dsp::{self, Character, Comp, CompStyle, Fx, FxMeter, Part};
use crate::graphs::band_fill;
use crate::ui::{self, Knob, KnobSize};
use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Id, Layout, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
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

const CHARACTERS: [(Character, &str, &str); 3] = [
    (Character::Clean, "Clean", "Adds nothing."),
    (Character::Subtle, "Subtle", "A touch of a transformer's color, mostly in the lows."),
    (Character::Warm, "Warm", "Tube color: plainly warmer and thicker."),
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
    /// The settings quick starts replaced, the latest last.
    own: Vec<Comp>,
    /// What a drag has got to before rounding: the threshold, or the level out at `lean`, the
    /// level in it was started at to lean the curve over.
    grab: f32,
    lean: Option<f32>,
    /// The side chain's filters are open, and their handle under the mouse: low cut, high cut, bell.
    open: bool,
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
    let wide = ui.available_width();
    let mut top = |ui: &mut egui::Ui| {
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 36.0; // as tall as the styles
            quick_start(ui, c, &mut st.own);
        });
        ui.scope(|ui| {
            if wide < 520.0 {
                ui.spacing_mut().button_padding.x = 7.0;
            }
            ui::seg_choice_tips(ui, &mut c.style, &STYLES);
        });
    };
    if wide > 680.0 { ui.horizontal(top).inner } else { top(ui) }
    st.remember(c, cx);
    st.curves(c);
    graphs(ui, c, cx, st);

    let d = Comp::default();
    let vocal = (c.style == CompStyle::Vocal).then_some(VOCAL);
    let mut opened = false;
    super::bays(ui, &[("Amount", 409.0), ("Timing", 377.0), ("Output", 477.0), ("Side chain", 293.0)], |ui, i| {
        ui.spacing_mut().interact_size.y = 20.0; // switches and buttons no taller than they need
        match i {
            0 => row(ui, |ui| {
                let k = Knob::new("Threshold", &mut c.threshold_db, LO, 0.0, 0.5, d.threshold_db, "dB");
                knob(ui, None, k.size(KnobSize::Large), "Sound louder than this gets turned down. Lower it until the loud words show an amber cut in the graph.");
                let k = Knob::new("Ratio", &mut c.ratio, 1.0, 100.0, 0.1, d.ratio, ":1").log();
                knob(ui, vocal, k.beside(KnobSize::Large), "How firmly it turns down. At 4:1, sound 4 dB over the threshold comes out 1 dB over.");
                let k = Knob::new("Knee", &mut c.knee_db, 0.0, 40.0, 1.0, d.knee_db, "dB").size(KnobSize::Small);
                knob(ui, vocal, k.beside(KnobSize::Large), "How gradually it sets in around the threshold. Wide is smoother, 0 is a hard corner. Opto is always 12 dB wider than this.");
                let k = Knob::new("Range", &mut c.range_db, 0.0, 60.0, 1.0, d.range_db, "dB").size(KnobSize::Small);
                knob(ui, None, k.beside(KnobSize::Large), "The most it may ever turn down. Set it to a few dB to keep a sudden shout from being squashed.");
            }),
            1 => {
                row(ui, |ui| {
                    let places = if c.attack_ms < 1.0 { 2 } else if c.attack_ms < 9.95 { 1 } else { 0 };
                    let k = Knob::new("Attack", &mut c.attack_ms, 0.05, 250.0, 0.1, d.attack_ms, "ms").log().decimals(places);
                    knob(ui, vocal, k.size(KnobSize::Small), "How fast it turns down. Slower lets the start of words through and sounds livelier, faster catches peaks.");
                    let k = Knob::new("Release", &mut c.release_ms, 5.0, 2500.0, 1.0, d.release_ms, "ms").log().decimals(0);
                    knob(ui, vocal, k.size(KnobSize::Small), "How fast it comes back up. Too fast flutters and brings up breaths, too slow keeps the next word quiet.");
                    let k = Knob::new("Hold", &mut c.hold_ms, 0.0, 500.0, 5.0, d.hold_ms, "ms");
                    knob(ui, None, k.size(KnobSize::Small), "Waits this long before it lets go. Stops the level from wobbling on low notes with a fast release.");
                    let k = Knob::new("Lookahead", &mut c.lookahead_ms, 0.0, dsp::LOOKAHEAD_MAX_MS, 0.1, d.lookahead_ms, "ms");
                    knob(ui, None, k.size(KnobSize::Small), "Hears peaks this much early, so a fast attack is down before they arrive. Delays your voice by as much.");
                });
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(vocal.is_none(), |ui| {
                        super::switch(ui, &mut c.auto_release, "Auto release")
                            .on_hover_text("Lets go quickly after a single peak and slowly after long loud parts. The release knob still sets the pace.")
                            .on_disabled_hover_text(VOCAL);
                    });
                    let ms = Fx::Comp(*c).latency_ms();
                    if ms > 0.0 {
                        ui.label(RichText::new(format!("lookahead adds {ms:.1} ms")).size(12.0).color(ui::pal(ui).warn));
                    }
                });
            }
            2 => row(ui, |ui| {
                let k = Knob::new("Lift", &mut c.lift_db, 0.0, 24.0, 0.5, d.lift_db, "dB").size(KnobSize::Small);
                knob(ui, None, k, "Turns up quiet words that stay under the threshold, by up to this much. Room noise below about −60 dB is left alone.");
                let k = Knob::new("Makeup", &mut c.makeup_db, -12.0, 24.0, 0.5, d.makeup_db, "dB").size(KnobSize::Small);
                knob(ui, None, k, "Turns the result up again, to make up for what it took off.");
                let k = Knob::new("Mix", &mut c.mix, 0.0, 1.0, 0.01, d.mix, "%").percent().size(KnobSize::Small);
                knob(ui, None, k, "How much of the compressed sound replaces the original. Half and half keeps it lively while the quiet parts fill in (parallel compression).");
                column(ui, 182.0, |ui| {
                    ui::seg_choice_tips(ui, &mut c.character, &CHARACTERS);
                    ui.horizontal(|ui| {
                        super::switch(ui, &mut c.auto_gain, "Auto gain").on_hover_text("Makes up for the usual cut at these settings by itself. The makeup knob comes on top.");
                        let p = ui::pal(ui);
                        let color = if c.auto_gain { p.accent } else { p.text2.gamma_multiply(0.6) };
                        ui.label(RichText::new(format!("{} dB", signed(st.auto_db))).size(12.0).color(color))
                            .on_hover_text(if c.auto_gain { "The gain it adds now" } else { "The gain it would add" });
                    });
                    cx.listen_button(ui, "Hear what's cut", Part::Removed);
                });
            }),
            _ => row(ui, |ui| {
                // What the engine uses, whatever the setting says.
                let least = if matches!(c.style, CompStyle::Opto | CompStyle::Bus) { 0.5 } else { 0.0 };
                let mut rms = c.rms.max(least);
                let k = Knob::new("Average", &mut rms, least, 1.0, 0.01, least, "%").percent().size(KnobSize::Small);
                knob(ui, None, k, "0% goes by peaks, 100% by average loudness (RMS), which is closer to how loud it sounds. Opto and Bus use at least 50%.");
                if rms != c.rms.max(least) {
                    c.rms = rms;
                }
                column(ui, 176.0, |ui| {
                    let arrow = if st.open { ui::icon::CHEVRON_DOWN } else { ui::icon::CHEVRON_RIGHT };
                    let tip = "Choose what it reacts to: less of the lows or highs, or more of one range. The sound itself isn't filtered.";
                    if ui::icon_button(ui, true, arrow, "Filters").on_hover_text(tip).clicked() {
                        st.open = !st.open;
                        opened = st.open;
                    }
                    let (text, used) = filters(c);
                    let p = ui::pal(ui);
                    ui.label(RichText::new(text).size(12.0).color(if used { p.accent } else { p.text2 }));
                    cx.listen_button(ui, "Hear what it goes by", Part::Detector);
                });
            }),
        }
    });
    if st.open {
        let at = side_chain(ui, c, cx, st);
        if opened {
            ui.scroll_to_rect(at, None);
        }
    }

    // As sanitize() has it: the cuts never cross. Only after a change by hand.
    if *c != was {
        c.sc_hi_hz = c.sc_hi_hz.max(c.sc_lo_hz * 1.2);
    }
}

/// What the side chain's filters let it hear, and whether they do anything.
fn filters(c: &Comp) -> (String, bool) {
    let (lo, hi) = (c.sc_lo_hz > 20.0, c.sc_hi_hz < 20_000.0);
    let mut text = match (lo, hi) {
        (true, true) => format!("hears {} to {}", hz(c.sc_lo_hz), hz(c.sc_hi_hz)),
        (true, false) => format!("hears above {}", hz(c.sc_lo_hz)),
        (false, true) => format!("hears below {}", hz(c.sc_hi_hz)),
        (false, false) => "hears everything".into(),
    };
    if c.sc_bell_db != 0.0 {
        text += &format!("\n{} dB at {}", signed(c.sc_bell_db), hz(c.sc_bell_hz));
    }
    (text, lo || hi || c.sc_bell_db != 0.0)
}

/// super::knobs, closer together so more fit in a row, and level at the top.
fn row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 0.0), Layout::left_to_right(Align::Min).with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(7.0, 10.0);
        add(ui);
    });
}

fn column(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(Vec2::new(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        add(ui);
    });
}

/// One of a row of knobs. With `off` it's greyed and says why.
fn knob(ui: &mut egui::Ui, off: Option<&str>, k: Knob, tip: &str) {
    column(ui, k.size.col_width(), |ui| {
        ui.add_enabled_ui(off.is_none(), |ui| k.show(ui).on_hover_text(tip).on_disabled_hover_text(off.unwrap_or_default()));
    });
}

fn quick_start(ui: &mut egui::Ui, c: &mut Comp, own: &mut Vec<Comp>) {
    let button = ui::icon_button(ui, true, ui::icon::CHEVRON_DOWN, "Quick start").on_hover_text("Settings to start from. Turn the threshold afterwards to fit your voice. Yours can be put back from the same menu.");
    let menu = egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    menu.show(|ui| {
        ui.set_width(300.0);
        ui.spacing_mut().button_padding = Vec2::new(8.0, 6.0);
        let p = ui::pal(ui);
        let entry = |ui: &mut egui::Ui, name: &str, what: &str, now: bool| {
            let mut job = egui::text::LayoutJob::default();
            job.append(name, 0.0, egui::TextFormat::simple(ui::semibold(13.0), if now { p.accent } else { p.text }));
            job.append(&format!("\n{what}"), 0.0, egui::TextFormat::simple(FontId::proportional(11.5), p.text2));
            ui.button(job).clicked()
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
            ui.separator();
            if entry(ui, "Back to my own", "The settings from before the quick start.", false) {
                *c = own.pop().unwrap();
                ui.close();
            }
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

    // Right of the threshold a drag leans the curve over instead; Vocal's is fixed.
    let level_at = |c: &Comp, p: Pos2| Some(LO - LO * (p.x - a.left()) / a.width()).filter(|l| *l > c.threshold_db + 4.0 && c.style != CompStyle::Vocal);
    // Without automatic make-up, which moves the whole curve as it leans.
    let out = |c: &Comp, ratio, level| dsp::comp_curve_db(&Comp { ratio, auto_gain: false, ..*c }, level);
    let fine = if ui.input(|i| i.modifiers.shift) { 0.25 } else { 1.0 };
    for r in [&curve, &past] {
        if r.drag_started() {
            st.lean = r.interact_pointer_pos().filter(|_| r.id == curve.id).and_then(|p| level_at(c, p));
            st.grab = st.lean.map_or(c.threshold_db, |l| out(c, c.ratio, l));
        }
        let d = r.drag_delta() * fine * -LO / side;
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
    let held = curve.dragged() || past.dragged();
    let hot = if held {
        Some(st.lean)
    } else {
        curve.hover_pos().map(|p| level_at(c, p)).or(past.hovered().then_some(None))
    };
    let tip = if c.style == CompStyle::Vocal {
        "Level in to level out. Drag sideways to move the threshold. Shift is finer."
    } else {
        "Level in to level out. Drag sideways to move the threshold, or up and down right of it for the ratio. Shift is finer."
    };
    curve.on_hover_cursor(if hot.flatten().is_some() { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal }).on_hover_text(tip);
    let lifted = match (c.lift_db > 0.0, ui.visuals().dark_mode) {
        (false, _) => "",
        (_, true) => ", white what it lifted",
        (_, false) => ", black what it lifted",
    };
    let tip = format!("Grey is the level it goes by, green the same after it, amber what it took off{lifted}. Drag up or down to move the threshold.");
    past.on_hover_cursor(CursorIcon::ResizeVertical).on_hover_text(tip);

    st.curves(c);
    // Off, it waits at the bottom, not at the 0 dB of an empty meter.
    let on = live(cx);
    let level = ui::eased(ui, Id::unique((cx.id, "level")), if on { cx.fx.level_db.max(LO) } else { LO }, 0.05);
    let change = ui::eased(ui, Id::unique((cx.id, "change")), if on { cx.fx.change_db } else { 0.0 }, 0.05);
    let now = dsp::comp_out_db(c, &FxMeter { level_db: level, change_db: change, ..cx.fx });
    curve_graph(ui, a, c, st, (on && level > LO + 0.5).then_some((level, now)), hot);
    past_graph(ui, b, c, st, change, hot == Some(None), cx.on);
}

fn y_of(r: Rect, db: f32) -> f32 {
    r.bottom() - r.height() * ((db - LO) / -LO).clamp(0.0, 1.0)
}

/// A small word on a graph, on a scrap of background to stay readable over the sound.
fn small(painter: &Painter, p: &ui::Palette, at: Pos2, align: Align2, text: impl ToString, color: Color32) {
    let words = painter.layout_no_wrap(text.to_string(), FontId::proportional(10.0), color);
    let r = align.anchor_size(at, words.size());
    painter.rect_filled(r.expand2(Vec2::new(2.0, 0.0)), 2.0, p.bg.gamma_multiply(0.8));
    painter.galley(r.min, words, color);
}

/// The threshold; thicker while the mouse can move it.
fn dashes(a: Pos2, b: Pos2, hot: bool, color: Color32) -> Vec<Shape> {
    Shape::dashed_line(&[a, b], Stroke::new(if hot { 2.5 } else { 1.5 }, color), 5.0, 4.0)
}

fn dot(painter: &Painter, p: &ui::Palette, at: Pos2, hot: bool, color: Color32) {
    painter.circle(at, if hot { 7.0 } else { 5.0 }, color, Stroke::new(1.5, p.bg));
}

/// `hot`: what the mouse can move, the threshold or (with a level) the curve above it.
fn curve_graph(ui: &egui::Ui, r: Rect, c: &Comp, st: &State, now: Option<(f32, f32)>, hot: Option<Option<f32>>) {
    let p = ui::pal(ui);
    let painter = ui.painter_at(r);
    let x = |db: f32| r.left() + r.width() * ((db - LO) / -LO).clamp(0.0, 1.0);
    let on_curve = |db: f32| Pos2::new(x(db), y_of(r, dsp::comp_curve_db(c, db)));
    painter.rect_filled(r, 6.0, p.bg);
    let knee = 0.5 * dsp::comp_knee_db(c);
    painter.rect_filled(Rect::from_x_y_ranges(x(c.threshold_db - knee)..=x(c.threshold_db + knee), r.y_range()), 0.0, p.warn.gamma_multiply(0.1));
    for db in [-48.0, -36.0, -24.0, -12.0] {
        painter.vline(x(db), r.y_range(), Stroke::new(1.0, p.divider));
        painter.hline(r.x_range(), y_of(r, db), Stroke::new(1.0, p.divider));
    }
    painter.extend(Shape::dashed_line(&[r.left_bottom(), r.right_top()], Stroke::new(1.0, p.seg), 3.0, 3.0));
    let thr = x(c.threshold_db);
    painter.extend(dashes(Pos2::new(thr, r.top()), Pos2::new(thr, r.bottom()), hot == Some(None), p.warn));
    for db in [-48.0, -36.0, -24.0, -12.0] {
        small(&painter, &p, Pos2::new(x(db), r.bottom() - 2.0), Align2::CENTER_BOTTOM, signed0(db), p.text2);
        if db > -48.0 {
            small(&painter, &p, Pos2::new(r.left() + 5.0, y_of(r, db)), Align2::LEFT_CENTER, signed0(db), p.text2);
        }
    }
    small(&painter, &p, r.right_bottom() - Vec2::new(5.0, 2.0), Align2::RIGHT_BOTTOM, "in", p.text2);
    small(&painter, &p, r.left_top() + Vec2::new(5.0, 3.0), Align2::LEFT_TOP, "out", p.text2);
    let line: Vec<Pos2> = st.curve.iter().enumerate().map(|(i, out)| Pos2::new(x(LO + 0.5 * i as f32), y_of(r, *out))).collect();
    if hot.flatten().is_some() {
        painter.add(Shape::line(line.iter().copied().filter(|p| p.x >= thr).collect(), Stroke::new(6.0, p.accent.gamma_multiply(0.4))));
    }
    painter.add(Shape::line(line, Stroke::new(2.5, p.accent)));
    dot(&painter, &p, on_curve(c.threshold_db), hot == Some(None), p.warn);
    if let Some((level, out)) = now {
        dot(&painter, &p, Pos2::new(x(level), y_of(r, out)), false, p.accent);
    }
    // What a drag here changes.
    let (at, text) = match hot {
        Some(Some(level)) => (on_curve(level), if c.ratio >= 99.95 { "∞:1".into() } else { format!("{:.1}:1", c.ratio) }),
        Some(None) => (on_curve(c.threshold_db), format!("{} dB", signed(c.threshold_db))),
        None => (Pos2::ZERO, String::new()),
    };
    if hot.is_some() {
        let left = at.x > r.center().x;
        let (dx, align) = if left { (-10.0, Align2::RIGHT_BOTTOM) } else { (10.0, Align2::LEFT_BOTTOM) };
        small(&painter, &p, Pos2::new(at.x + dx, (at.y - 8.0).max(r.top() + 16.0)), align, text, p.text);
    }
    painter.rect_stroke(r, 6.0, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
}

/// Level in and out over the last seconds, and what it took off (or lifted) hanging from the top.
fn past_graph(ui: &egui::Ui, r: Rect, c: &Comp, st: &State, change: f32, hot: bool, on: bool) {
    let p = ui::pal(ui);
    let painter = ui.painter_at(r);
    painter.rect_filled(r, 6.0, p.bg);
    for db in [-48.0, -36.0, -24.0, -12.0] {
        painter.hline(r.x_range(), y_of(r, db), Stroke::new(1.0, p.divider));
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
        fill(r.bottom(), &|_, _, o| y_of(r, o), p.accent.gamma_multiply(0.2));
        fill(r.bottom(), &|i, _, _| y_of(r, i), p.seg.gamma_multiply(0.5));
        line(&|_, _, o| y_of(r, o), p.accent);
        fill(r.top(), &|_, g, _| hang(-g), p.warn.gamma_multiply(0.12));
        line(&|_, g, _| hang(-g), p.warn);
        if c.lift_db > 0.0 {
            fill(r.top(), &|_, g, _| hang(g), p.text.gamma_multiply(0.35));
        }
    }
    let thr = y_of(r, c.threshold_db);
    painter.extend(dashes(Pos2::new(r.left(), thr), Pos2::new(r.right(), thr), hot, p.warn));
    for db in [-48.0, -36.0, -24.0, -12.0] {
        small(&painter, &p, Pos2::new(r.right() - 5.0, y_of(r, db)), Align2::RIGHT_CENTER, signed0(db), p.text2);
    }
    for db in [6.0, 12.0, 18.0] {
        small(&painter, &p, Pos2::new(r.left() + 5.0, hang(db)), Align2::LEFT_CENTER, signed0(-db), p.warn);
    }

    let text = if on {
        let most = st.past.iter().map(|s| s.2).fold(0.0, f32::min);
        format!("now {}  most {} dB", signed(change), signed(most))
    } else {
        "switched off".into()
    };
    let text = painter.layout_no_wrap(text, ui::semibold(12.0), p.text);
    let chip = Rect::from_min_size(r.left_bottom() + Vec2::new(5.0, -5.0 - 20.0), text.size() + Vec2::new(12.0, 4.0));
    painter.rect_filled(chip, 4.0, p.bg.gamma_multiply(0.85));
    painter.galley(chip.min + Vec2::new(6.0, 2.0), text, p.text);
    painter.rect_stroke(r, 6.0, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
}

/// A number on a scale, with a real minus.
fn signed0(db: f32) -> String {
    format!("−{:.0}", -db)
}

fn signed(db: f32) -> String {
    let sign = if db <= -0.05 { "−" } else if db >= 0.05 { "+" } else { "" };
    format!("{sign}{:.1}", db.abs())
}

/// The side chain's filters over the live spectrum, and their knobs. Where they are on screen.
fn side_chain(ui: &mut egui::Ui, c: &mut Comp, cx: &mut Cx, st: &mut State) -> Rect {
    let d = Comp::default();
    let top = ui.cursor().min;
    ui::faceplate_bay(ui, "What it goes by", |ui| {
        hears_graph(ui, c, cx, st);
        ui.add_space(6.0);
        row(ui, |ui| {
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
    });
    Rect::from_min_max(top, Pos2::new(ui.max_rect().right(), ui.cursor().top()))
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
    spot(ui, "hears", r);
    at.iter().zip(HANDLES).for_each(|(p, name)| spot(ui, name, Rect::from_center_size(*p, Vec2::ZERO)));
    if !ui.is_rect_visible(r) {
        return;
    }

    let p = ui::pal(ui);
    let painter = ui.painter_at(r);
    painter.rect_filled(r, 6.0, p.bg);
    const TICKS: [(f32, &str); 8] = [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")];
    for (hz, _) in TICKS {
        painter.vline(x(hz), r.y_range(), Stroke::new(1.0, p.divider));
    }
    for db in [-12.0, 0.0, 12.0] {
        painter.hline(r.x_range(), y(db), Stroke::new(1.0, p.divider));
    }
    if live(cx) {
        st.spectrum.update(cx.scope, cx.id, ui.input(|i| i.stable_dt));
        let before = st.spectrum.before().unwrap_or_default();
        let points = |extra: &dyn Fn(usize) -> f32| {
            let level = |i: usize| r.bottom() - r.height() * ((before[i] + extra(i) + 90.0) / 90.0).clamp(0.0, 1.0);
            (0..spectrum::POINTS).step_by(2).map(|i| (Pos2::new(x(spectrum::freq(i)), level(i)), Pos2::new(x(spectrum::freq(i)), r.bottom()))).collect::<Vec<_>>()
        };
        painter.add(band_fill(points(&|_| 0.0).into_iter(), p.seg.gamma_multiply(0.6)));
        painter.add(band_fill(points(&|i| st.hears[i]).into_iter(), p.accent.gamma_multiply(0.25)));
    }
    for (hz, label) in TICKS {
        small(&painter, &p, Pos2::new(x(hz), r.bottom() - 2.0), Align2::CENTER_BOTTOM, label, p.text2);
    }
    for (db, label) in [(-12.0, "−12"), (12.0, "+12")] {
        small(&painter, &p, Pos2::new(r.left() + 5.0, y(db)), Align2::LEFT_CENTER, label, p.text2);
    }
    // Not held inside, as y() does: a steep cut runs out of the picture.
    let line = st.hears.iter().enumerate().step_by(3).map(|(i, db)| Pos2::new(x(spectrum::freq(i)), r.center().y - inner.height() * 0.5 * db / HEARS)).collect();
    painter.add(Shape::line(line, Stroke::new(2.0, p.accent)));
    for (i, at) in at.into_iter().enumerate() {
        let hot = st.handle == Some(i);
        dot(&painter, &p, at, hot, if i == 2 { p.warn } else { p.accent });
        if hot {
            let text = match i {
                0 => format!("low cut {}", hz(c.sc_lo_hz)),
                1 => format!("high cut {}", hz(c.sc_hi_hz)),
                _ => format!("bell {} {} dB Q {:.1}", hz(c.sc_bell_hz), signed(c.sc_bell_db), c.sc_bell_q),
            };
            let right = at.x > r.center().x;
            let (dx, align) = if right { (-12.0, Align2::RIGHT_BOTTOM) } else { (12.0, Align2::LEFT_BOTTOM) };
            small(&painter, &p, Pos2::new(at.x + dx, (at.y - 6.0).max(r.top() + 16.0)), align, text, p.text);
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
    use crate::dsp::{self, Character, Comp, CompStyle, Fx, Listen, Part, Slot};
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

    /// Where a text is, scrolling down to it from beside the graphs.
    fn see(s: &mut Shot, text: &str) -> Rect {
        let from = Pos2::new(spot(s, "curve").left() - 6.0, s.ctx.content_rect().center().y + 60.0);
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
        click(s, "Filters");
        s.run(0.5, vec![]);
        let (r, page) = (spot(s, "hears"), s.ctx.content_rect());
        assert!(r.top() > 110.0 && r.bottom() < page.bottom() - 60.0, "{r:?} on {page:?}");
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
                click(&mut s, "7.8 dB");
                open_filters(&mut s);
                for name in ["hears", "low", "high", "bell"] {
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
            open_filters(&mut s);
        }
    }
}
