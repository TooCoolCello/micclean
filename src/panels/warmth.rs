//! Warmth's controls.

use super::Cx;
use super::graph;
use super::tone::{self, Freq};
use crate::dsp::{Drive, Fx, Part, Warmth, warmth_curve, warmth_harmonics};
use crate::ui::{self, Mark, Slider};
use eframe::egui::{self, Align2, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2};

/// Why the rest is grey without any drive.
const OFF: &str = "Does nothing while Drive is at 0";

const TYPES: [(Drive, &str, &str); 5] = [
    (Drive::Tube, "Tube", "Round: mostly the octave, the 2nd harmonic"),
    (Drive::Tape, "Tape", "Nearly all 2nd and 3rd harmonic, highs first"),
    (Drive::Iron, "Iron", "Thickens low notes, leaves highs cleaner"),
    (Drive::Soft, "Soft", "The gentlest: bends less and never goes flat"),
    (Drive::Hard, "Hard", "Clean until it's loud, then a hard edge"),
];

pub fn show(ui: &mut egui::Ui, w: &mut Warmth, cx: &mut Cx) {
    graph::explained(ui, |ui| {
        ui::choice_with(ui, &mut w.drive, &TYPES, false);
        TYPES.iter().find(|t| t.0 == w.drive).map_or("", |t| t.2)
    });
    let room = graph::room(ui);
    let (left, right) = graph::square(room);
    let peak = curve(ui, left, w, cx);
    let (even, odd) = harmonics(ui, right, w, cx);
    let p = ui::pal(ui);
    let voice = if peak > 0.003 { format!("up to {} dB", graph::signed(20.0 * peak.log10(), 0)) } else { "−".into() };
    // In a pause there's no voice to measure it against: it stays, then it goes with the voice's.
    let id = ui.scope_id().with("added");
    if peak <= 0.003 {
        ui.data_mut(|d| d.remove_temp::<f32>(id));
    } else if cx.fx.peak > 0.003 {
        ui::eased(ui, id, cx.fx.level_db.max(-90.0), 0.25);
    }
    let added = match ui.data(|d| d.get_temp::<f32>(id)) {
        _ if !cx.on || w.amount == 0.0 => "none".into(),
        None => "−".into(),
        Some(a) if a < -80.0 => "none".into(),
        Some(a) => format!("{:.0} dB {} your voice", a.abs(), if a > 0.0 { "over" } else { "under" }),
    };
    graph::legend(
        ui,
        &[(Mark::Line, even, "How it bends the sound"), (Mark::Dash, p.text2, "Unchanged"), (Mark::Fill, even, "Even, full"), (Mark::Fill, odd, "Odd, edgy")],
        &[("Your voice now", 82.0, voice), ("Added now", 130.0, added)],
    );
    let on = w.amount > 0.0;
    graph::controls(ui, |ui| ui::columns(ui, &["How much", "What gets driven", "What comes out", "Listen"], 180.0, |ui, i| match i {
        0 => drive(ui, w),
        1 => _ = ui.add_enabled_ui(on, |ui| driven(ui, w)),
        2 => _ = ui.add_enabled_ui(on, |ui| result(ui, w, cx)),
        _ => {
            graph::line(ui, |ui| cx.listen_button(ui, "Hear what's driven", Part::Detector));
            graph::line(ui, |ui| cx.listen_button(ui, "Hear what's added", Part::Removed));
        }
    }));
}

fn drive(ui: &mut egui::Ui, w: &mut Warmth) {
    Slider::new("Drive", &mut w.amount, 0.0, 1.0, 0.01, 0.3, "%")
        .percent()
        .show(ui)
        .on_hover_text("How hard your voice is pushed into the curve. More drive, more harmonics.");
    ui.add_enabled_ui(w.amount > 0.0, |ui| {
        Slider::new("Even", &mut w.even, 0.0, 1.0, 0.01, 0.3, "%")
            .percent()
            .show(ui)
            .on_hover_text("Bends one side of the wave more than the other. That adds even harmonics, above all the octave over your note: fuller rather than edgier.")
            .on_disabled_hover_text(OFF);
    });
    // Its delay is there at any drive, so it can always be turned off.
    graph::check(ui, &mut w.smooth, "Smooth", "").on_hover_text("Works at twice the rate, so nothing folds back down as grit. For high drive and bright voices.");
    super::gate::delay_line(ui, Fx::Warmth(*w).latency_ms());
}

fn driven(ui: &mut egui::Ui, w: &mut Warmth) {
    let lo = Slider::new("From", &mut w.lo_hz, 20.0, 2000.0, 1.0, 20.0, "Hz")
        .log()
        .show(ui)
        .on_hover_text("Sound below this isn't driven. Raise it if the low end gets muddy.")
        .on_disabled_hover_text(OFF);
    let hi = Slider::new("To", &mut w.hi_hz, 1000.0, 20_000.0, 1.0, 6000.0, "Hz")
        .log()
        .show(ui)
        .on_hover_text("Sound above this isn't driven. Lower it if S sounds get harsh.")
        .on_disabled_hover_text(OFF);
    tone::apart(&mut w.lo_hz, &mut w.hi_hz, lo.changed(), hi.changed());
    graph::check(ui, &mut w.follow, "Follow my level", "")
        .on_hover_text("Drives quiet and loud words alike. Off, loud ones get more, as on real gear.")
        .on_disabled_hover_text(OFF);
}

fn result(ui: &mut egui::Ui, w: &mut Warmth, cx: &Cx) {
    Slider::new("Tone", &mut w.tone_db, -12.0, 12.0, 0.5, 0.0, "dB")
        .show(ui)
        .on_hover_text("Makes just the added harmonics darker or brighter.")
        .on_disabled_hover_text(OFF);
    Slider::new("Level", &mut w.level_db, -24.0, 12.0, 0.5, 0.0, "dB")
        .show(ui)
        .on_hover_text("How loud the added harmonics are. Your voice itself stays as it is.")
        .on_disabled_hover_text(OFF);
    let now = if w.keep_level { format!(" Now {} dB.", graph::signed(cx.fx.gain_db, 1)) } else { String::new() };
    graph::check(ui, &mut w.keep_level, "Keep my level", "")
        .on_hover_text(format!("Bending squashes loud peaks. This gives back the level that costs, so only the harmonics are new.{now}"))
        .on_disabled_hover_text(OFF);
}

/// What comes out for what goes in, -1 to 1 both ways, and thicker how much of the curve the voice
/// uses, which it returns. `warmth_curve` is the engine's own and starts at slope 1, so quiet sounds
/// are on the straight line; what Keep my level gives back on top isn't in it.
fn curve(ui: &mut egui::Ui, room: Rect, w: &Warmth, cx: &Cx) -> f32 {
    const N: usize = 96;
    let p = ui::pal(ui);
    let rect = room.with_max_y(room.bottom() - graph::UNDER);
    let resp = ui
        .interact(rect, ui.scope_id().with("curve"), Sense::hover())
        .on_hover_text("What comes out for what goes in. The dashed line is an unchanged sound. The further the curve leaves it, the more harmonics it makes.");
    let painter = graph::plot(ui, rect);
    let at = |x: f32, y: f32| rect.center() + Vec2::new(x * rect.width(), -y.clamp(-1.0, 1.0) * rect.height()) / 2.0;
    let under = rect.bottom() + 11.0;
    for (v, db) in [(-0.5, "−6"), (-0.25, "−12"), (0.0, "Quiet"), (0.25, "−12"), (0.5, "−6")] {
        painter.vline(at(v, 0.0).x, rect.y_range(), Stroke::new(1.0, p.grid));
        painter.hline(rect.x_range(), at(0.0, v).y, Stroke::new(1.0, p.grid));
        if rect.width() > 240.0 || v == 0.0 {
            graph::number(ui, Pos2::new(at(v, 0.0).x, under), Align2::CENTER_CENTER, db);
        }
    }
    graph::number(ui, Pos2::new(rect.left(), under), Align2::LEFT_CENTER, "Loud");
    graph::number(ui, Pos2::new(rect.right(), under), Align2::RIGHT_CENTER, "Loud");
    painter.extend(Shape::dashed_line(&[at(-1.0, -1.0), at(1.0, 1.0)], Stroke::new(1.0, p.text2), 4.0, 4.0));

    let color = graph::acts(ui, cx.on);
    let line = graph::once(ui, "Warmth's curve", *w, || (0..=N).map(|i| i as f32 / N as f32 * 2.0 - 1.0).map(|x| (x, warmth_curve(w, x))).collect::<Vec<_>>());
    let line: Vec<Pos2> = line.iter().map(|&(x, y)| at(x, y)).collect();
    painter.add(Shape::line(line.clone(), Stroke::new(2.0, color)));
    // The part of it the voice reaches right now.
    let peak = ui::eased(ui, resp.id.with("peak"), if cx.on { cx.fx.peak.min(1.0) } else { 0.0 }, 0.08);
    if peak > 0.003 {
        let used = Rect::from_x_y_ranges(at(-peak, 0.0).x..=at(peak, 0.0).x, rect.y_range());
        painter.with_clip_rect(used.intersect(painter.clip_rect())).add(Shape::line(line, Stroke::new(4.0, color)));
        for x in [-peak, peak] {
            painter.circle(at(x, warmth_curve(w, x)), 5.0, color, Stroke::new(2.0, p.graph));
        }
    }
    peak
}

/// The harmonics it makes from a steady note, and the colours of the even and the odd ones.
fn harmonics(ui: &mut egui::Ui, room: Rect, w: &Warmth, cx: &Cx) -> (egui::Color32, egui::Color32) {
    const LOWEST: f32 = -90.0;
    let p = ui::pal(ui);
    let rect = Rect::from_min_max(room.min, room.max - Vec2::new(graph::BESIDE, graph::UNDER));
    ui.interact(rect, ui.scope_id().with("harmonics"), Sense::hover())
        .on_hover_text("The harmonics it adds to a steady 200 Hz note at −14 dB, measured against it. The even ones sound full, the odd ones edgy.");
    let painter = graph::plot(ui, rect);
    // Room over the highest bar for its number.
    let y = |db: f32| rect.top() + 18.0 + (rect.height() - 18.0) * (db / LOWEST).clamp(0.0, 1.0);
    graph::db_lines(ui, &painter, rect, (0..5).map(|k| -20.0 * k as f32).map(|db| (y(db), db)));
    let made = graph::once(ui, "Warmth's harmonics", *w, || warmth_harmonics(w));
    // Covering the lines under them.
    let [even, odd, note] = if cx.on { [p.accent, p.accent.gamma_multiply(0.5), Freq::voice(ui)] } else { [p.text3, p.text4, Freq::voice(ui)] }.map(|c| p.graph.blend(c));
    let step = rect.width() / (made.len() + 1) as f32;
    let names = ["Your note", "2nd", "3rd", "4th", "5th", "6th", "7th"];
    for (i, (name, &db)) in names.iter().zip([0.0].iter().chain(made.iter())).enumerate() {
        let x = rect.left() + (i as f32 + 0.5) * step;
        let color = if i == 0 { note } else if i % 2 == 1 { even } else { odd };
        if db > LOWEST {
            let half = (step * 0.3).min(26.0);
            painter.rect_filled(Rect::from_x_y_ranges(x - half..=x + half, y(db)..=rect.bottom()), 2.0, color);
            if i > 0 {
                painter.text(Pos2::new(x, y(db) - 2.0), Align2::CENTER_BOTTOM, graph::signed(db, 0), FontId::proportional(11.0), p.text);
            }
        }
        graph::number(ui, Pos2::new(x, rect.bottom() + 11.0), Align2::CENTER_CENTER, name);
    }
    (even, odd)
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests::slide;
    use super::super::tone::tests::{at, fx, looking_changes_nothing, open};
    use super::*;
    use crate::dsp::{self, Params, Slot};
    use crate::{Page, shot::Shot};

    fn now(s: &Shot) -> Warmth {
        let Fx::Warmth(w) = fx(s) else { panic!() };
        w
    }

    #[test]
    fn looking_at_it_changes_nothing() {
        let loaded = Warmth {
            amount: 0.777,
            drive: Drive::Iron,
            even: 0.333,
            lo_hz: 87.6,
            hi_hz: 4321.1,
            tone_db: -3.21,
            level_db: 4.56,
            follow: true,
            smooth: true,
            keep_level: true,
        };
        looking_changes_nothing(Fx::Warmth(loaded), "Quiet");
        looking_changes_nothing(Fx::Warmth(Warmth { amount: 0.0, ..loaded }), "Quiet");
    }

    /// Over a pause there is nothing to measure what it adds against: no number, least of all a wild one.
    #[test]
    fn a_pause_shows_no_number() {
        let mut params = Params { denoise: false, gate: false, rack: Default::default(), ..Params::default() };
        params.rack[0] = Some(Slot { id: 7, on: true, fx: Fx::Warmth(Warmth { amount: 0.5, ..Warmth::default() }) });
        let mut clip = dsp::tests::read_wav("tests/fixtures/pink.wav");
        clip.truncate(dsp::FRAME * 100);
        clip.resize(dsp::FRAME * 400, 0.0);
        let mut s = crate::panels::gate::tests::open(Page::Fx(7), params, clip, [1320, 820]);
        let adds = |s: &Shot| s.texts().any(|t| t.0.ends_with(" your voice"));
        assert!(adds(&s), "it says nothing while you talk");
        s.run(1.0, vec![]);
        assert!(!adds(&s), "a number in a pause");
    }

    #[test]
    fn the_controls_answer_and_rest_without_drive() {
        let mut s = open(Fx::Warmth(Warmth::default()), [1320, 820]);
        for (drive, name, what) in TYPES.into_iter().rev() {
            let p = at(&s, name);
            s.act(&format!("click {},{}", p.x, p.y));
            assert_eq!(now(&s).drive, drive);
            assert!(s.find(what).is_some() && at(&s, name) == p, "{name} says what it does and nothing moves");
        }
        // The boxes sit left of their names.
        let flip = |s: &mut Shot, name: &str| {
            let r = s.find(name).unwrap();
            s.act(&format!("click {},{}", r.left() - 18.0, r.center().y));
        };
        for name in ["Follow my level", "Keep my level", "Smooth"] {
            flip(&mut s, name);
        }
        assert_eq!(now(&s), Warmth { follow: true, keep_level: true, smooth: true, ..Warmth::default() });
        assert!(s.find("Adds 0.44 ms of delay").is_some(), "it says what it costs");

        // From pushes To along.
        slide(&mut s, "From", 900.0);
        assert_eq!((now(&s).lo_hz, now(&s).hi_hz), (2000.0, 6000.0));
        slide(&mut s, "To", -900.0);
        assert_eq!(now(&s).hi_hz, 1000.0);
        assert!(now(&s).lo_hz <= 1000.0 / 1.2 + 0.1, "{:?}", now(&s));

        slide(&mut s, "Drive", -900.0);
        let off = now(&s);
        assert_eq!(off.amount, 0.0);
        assert!(s.find("none").is_some(), "nothing is added now");
        for name in ["Follow my level", "Keep my level"] {
            flip(&mut s, name);
        }
        slide(&mut s, "To", 900.0);
        assert_eq!(now(&s), off, "without drive these rest");
        flip(&mut s, "Smooth");
        assert!(!now(&s).smooth, "its delay can still be taken out");
    }

    /// The live part of the curve ends where the sound really peaks.
    #[test]
    fn the_curve_shows_how_far_the_sound_reaches() {
        for follow in [false, true] {
            let w = Warmth { lo_hz: 20.0, hi_hz: 20_000.0, follow, ..Warmth::default() };
            let mut s = open(Fx::Warmth(w), [1320, 820]);
            s.run(1.0, vec![]);
            let shown = s.find("up to −").is_some();
            let peak = s.app.meters.fx[0].peak;
            assert!(shown && (0.01..=1.5).contains(&peak), "follow {follow}: {peak}");
        }
    }

    #[test]
    fn the_curve_starts_as_the_dashed_line() {
        for (drive, ..) in TYPES {
            for (amount, even) in [(0.0, 0.3), (0.3, 0.3), (1.0, 1.0)] {
                let slope = warmth_curve(&Warmth { drive, amount, even, ..Warmth::default() }, 1e-3) / 1e-3;
                assert!((slope - 1.0).abs() < 0.02, "{drive:?} at {amount}: {slope}");
            }
        }
    }

    /// What the line under the types says of each, beyond what sat.rs's own tests cover (Tape's
    /// highs, Iron's lows, Tube's octave, Hard's clean start).
    #[test]
    fn the_types_are_as_described() {
        let at = |drive| Warmth { drive, amount: 0.7, ..Warmth::default() };
        let [tube, tape, iron, soft, hard] = TYPES.map(|t| warmth_harmonics(&at(t.0)));
        assert!(tube[0] > tube[1] + 5.0, "Tube: {tube:.0?}");
        assert!(tape[2..].iter().all(|&h| h < tape[1] - 30.0), "Tape: {tape:.0?}");
        assert!([tube, iron, hard].iter().all(|o| soft[1] < o[1] - 3.0), "Soft: {soft:.0?} against {tube:.0?} {iron:.0?} {hard:.0?}");
        let top = |d| warmth_curve(&at(d), 1.0) - warmth_curve(&at(d), 0.9);
        assert!(TYPES.iter().all(|&(d, ..)| d == Drive::Soft || top(d) < top(Drive::Soft) / 2.0), "Soft goes on: {:?}", TYPES.map(|t| top(t.0)));
    }
}
