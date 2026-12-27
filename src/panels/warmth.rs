//! Warmth's controls.

use super::{Cx, tone};
use crate::dsp::{Drive, Fx, Part, Warmth, warmth_curve, warmth_harmonics};
use crate::ui::{self, Knob, KnobSize};
use eframe::egui::{self, Align2, FontId, Pos2, Rect, Shape, Stroke, Vec2};

/// What a window has besides the pictures: see `tone::height`.
const REST: f32 = 632.0;

/// Why the rest is grey without any drive.
const OFF: &str = "Does nothing while Drive is at 0";

pub fn show(ui: &mut egui::Ui, w: &mut Warmth, cx: &mut Cx) {
    super::bays(ui, &[("How it bends the sound", 320.0), ("Harmonics it adds to a 200 Hz note", 320.0)], |ui, i| if i == 0 { curve(ui, w, cx) } else { harmonics(ui, w, cx) });
    let on = w.amount > 0.0;
    super::bays(ui, &[("Drive", 352.0), ("What gets driven", 212.0), ("What comes out", 212.0)], |ui, i| match i {
        0 => drive(ui, w),
        1 => {
            ui.add_enabled_ui(on, |ui| driven(ui, w));
            cx.listen_button(ui, "Hear what's driven", Part::Detector);
        }
        _ => result(ui, w, cx),
    });
}

fn drive(ui: &mut egui::Ui, w: &mut Warmth) {
    ui::seg_choice(ui, &mut w.drive, &[(Drive::Tube, "Tube"), (Drive::Tape, "Tape"), (Drive::Iron, "Iron"), (Drive::Soft, "Soft"), (Drive::Hard, "Hard")]);
    tone::note(ui, match w.drive {
        Drive::Tube => "Round: mostly the octave, the 2nd harmonic",
        Drive::Tape => "Nearly all 2nd and 3rd harmonic, highs first",
        Drive::Iron => "Thickens low notes, leaves highs cleaner",
        Drive::Soft => "The gentlest: bends less and never goes flat",
        Drive::Hard => "Clean until it's loud, then a hard edge",
    });
    super::knobs(ui, |ui| {
        Knob::new("Drive", &mut w.amount, 0.0, 1.0, 0.01, 0.3, "%")
            .size(KnobSize::Large)
            .percent()
            .show(ui)
            .on_hover_text("How hard your voice is pushed into the curve. More drive, more harmonics.");
        ui.add_enabled_ui(w.amount > 0.0, |ui| {
            Knob::new("Even", &mut w.even, 0.0, 1.0, 0.01, 0.3, "%")
                .beside(KnobSize::Large)
                .percent()
                .show(ui)
                .on_hover_text("Bends one side of the wave more than the other. That adds even harmonics, above all the octave over your note: fuller rather than edgier.")
                .on_disabled_hover_text(OFF);
        });
        // Its delay is there at any drive, so it can always be turned off.
        let late = Fx::Warmth(*w).latency_ms();
        tone::beside(ui, 94.0, |ui| {
            super::switch(ui, &mut w.smooth, "Smooth").on_hover_text("Works at twice the rate, so nothing folds back down as grit. For high drive and bright voices.");
            tone::note(ui, &if late > 0.0 { format!("Adds {late:.2} ms of delay") } else { "Adds no delay".into() });
        });
    });
}

fn driven(ui: &mut egui::Ui, w: &mut Warmth) {
    super::switch(ui, &mut w.follow, "Follow my level")
        .on_hover_text("Drives quiet and loud words alike. Off, loud ones get more, as on real gear.")
        .on_disabled_hover_text(OFF);
    super::knobs(ui, |ui| {
        let lo = Knob::new("From", &mut w.lo_hz, 20.0, 2000.0, 1.0, 20.0, "Hz")
            .size(KnobSize::Small)
            .log()
            .show(ui)
            .on_hover_text("Sound below this isn't driven. Raise it if the low end gets muddy.")
            .on_disabled_hover_text(OFF);
        let hi = Knob::new("To", &mut w.hi_hz, 1000.0, 20_000.0, 1.0, 6000.0, "Hz")
            .size(KnobSize::Small)
            .log()
            .show(ui)
            .on_hover_text("Sound above this isn't driven. Lower it if S sounds get harsh.")
            .on_disabled_hover_text(OFF);
        tone::apart(&mut w.lo_hz, &mut w.hi_hz, lo.changed(), hi.changed());
    });
}

fn result(ui: &mut egui::Ui, w: &mut Warmth, cx: &mut Cx) {
    ui.add_enabled_ui(w.amount > 0.0, |ui| {
        let now = if w.keep_level { format!(" Now {} dB.", tone::signed(cx.fx.gain_db, 1)) } else { String::new() };
        super::switch(ui, &mut w.keep_level, "Keep my level")
            .on_hover_text(format!("Bending squashes loud peaks. This gives back the level that costs, so only the harmonics are new.{now}"))
            .on_disabled_hover_text(OFF);
        super::knobs(ui, |ui| {
            Knob::new("Tone", &mut w.tone_db, -12.0, 12.0, 0.5, 0.0, "dB")
                .size(KnobSize::Small)
                .show(ui)
                .on_hover_text("Makes just the added harmonics darker or brighter.")
                .on_disabled_hover_text(OFF);
            Knob::new("Level", &mut w.level_db, -24.0, 12.0, 0.5, 0.0, "dB")
                .size(KnobSize::Small)
                .show(ui)
                .on_hover_text("How loud the added harmonics are. Your voice itself stays as it is.")
                .on_disabled_hover_text(OFF);
        });
    });
    cx.listen_button(ui, "Hear what's added", Part::Removed);
}

/// What comes out for what goes in, -1 to 1 both ways, and how much of the curve the voice uses.
/// `warmth_curve` is the engine's own and starts at slope 1, so quiet sounds are on the straight
/// line; what Keep my level gives back on top isn't in it.
fn curve(ui: &mut egui::Ui, w: &Warmth, cx: &Cx) {
    const N: usize = 96;
    let pal = ui::pal(ui);
    let (rect, resp, painter) = tone::picture(ui, REST);
    let resp = resp.on_hover_text("The dashed line is an unchanged sound. The further the curve leaves it, the more harmonics it makes.");
    let at = |x: f32, y: f32| rect.center() + Vec2::new(x * rect.width(), -y.clamp(-1.0, 1.0) * rect.height()) / 2.0;
    for (v, db) in [(-0.5, "−6"), (-0.25, "−12"), (0.0, ""), (0.25, "−12"), (0.5, "−6")] {
        let (x, y) = (at(v, 0.0).x, at(0.0, v).y);
        painter.vline(x, rect.y_range(), Stroke::new(1.0, pal.divider));
        painter.hline(rect.x_range(), y, Stroke::new(1.0, pal.divider));
        tone::label(&painter, &pal, Pos2::new(x + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, db);
        tone::label(&painter, &pal, Pos2::new(rect.left() + 5.0, y - 1.0), Align2::LEFT_BOTTOM, db);
    }
    tone::label(&painter, &pal, rect.right_bottom() + Vec2::new(-4.0, -2.0), Align2::RIGHT_BOTTOM, "in, dB");
    tone::label(&painter, &pal, rect.left_top() + Vec2::new(5.0, 3.0), Align2::LEFT_TOP, "out, dB");
    painter.extend(Shape::dashed_line(&[at(-1.0, -1.0), at(1.0, 1.0)], Stroke::new(1.0, pal.text2.gamma_multiply(0.6)), 3.0, 3.0));

    let line = tone::once(ui, "Warmth's curve", *w, || (0..=N).map(|i| i as f32 / N as f32 * 2.0 - 1.0).map(|x| (x, warmth_curve(w, x))).collect::<Vec<_>>());
    let line: Vec<Pos2> = line.iter().map(|&(x, y)| at(x, y)).collect();
    painter.add(Shape::line(line.clone(), Stroke::new(1.5, pal.accent.gamma_multiply(0.6))));
    // The part of it the voice reaches right now.
    let peak = ui::eased(ui, resp.id.with("peak"), if cx.on { cx.fx.peak.min(1.0) } else { 0.0 }, 0.08);
    if peak > 0.003 {
        let used = Rect::from_x_y_ranges(at(-peak, 0.0).x..=at(peak, 0.0).x, rect.y_range());
        painter.with_clip_rect(used.intersect(painter.clip_rect())).add(Shape::line(line, Stroke::new(3.0, pal.warn)));
        for x in [-peak, peak] {
            painter.circle(at(x, warmth_curve(w, x)), 4.5, pal.warn, Stroke::new(1.5, pal.bg));
        }
    }
    let now = if peak > 0.003 { format!("your voice now, up to {} dB", tone::signed(20.0 * peak.log10(), 0)) } else { "your voice now".into() };
    tone::legend(ui, &[(pal.accent, "the curve"), (pal.warn, &now)]);
}

fn harmonics(ui: &mut egui::Ui, w: &Warmth, cx: &Cx) {
    const LOWEST: f32 = -90.0;
    let pal = ui::pal(ui);
    let (rect, resp, painter) = tone::picture(ui, REST);
    let resp = resp.on_hover_text("For a steady note at −14 dB, measured against it. The even ones sound full, the odd ones edgy.");
    let y = |db: f32| rect.top() + 18.0 + (rect.height() - 36.0) * (db / LOWEST).clamp(0.0, 1.0);
    let small = FontId::proportional(10.0);
    for db in [0.0, -20.0, -40.0, -60.0, -80.0] {
        painter.hline(rect.x_range(), y(db), Stroke::new(1.0, pal.divider));
        painter.text(Pos2::new(rect.right() - 4.0, y(db) - 1.0), Align2::RIGHT_BOTTOM, tone::signed(db, 0), small.clone(), pal.text2);
    }
    let made = tone::once(ui, "Warmth's harmonics", *w, || warmth_harmonics(w));
    let step = (rect.width() - 30.0) / 6.0;
    for (i, &db) in made.iter().enumerate() {
        let x = rect.left() + (i as f32 + 0.5) * step;
        let color = if i % 2 == 0 { pal.warn } else { pal.accent };
        if db > LOWEST {
            let half = (step * 0.3).min(22.0);
            painter.rect_filled(Rect::from_x_y_ranges(x - half..=x + half, y(db)..=y(LOWEST)), 2.0, color.gamma_multiply(0.85));
            painter.text(Pos2::new(x, y(db) - 2.0), Align2::CENTER_BOTTOM, tone::signed(db, 0), small.clone(), pal.text);
        }
        painter.text(Pos2::new(x, rect.bottom() - 3.0), Align2::CENTER_BOTTOM, ["2nd", "3rd", "4th", "5th", "6th", "7th"][i], small.clone(), pal.text2);
    }
    let added = ui::eased(ui, resp.id.with("added"), cx.fx.level_db.max(-90.0), 0.25);
    let now = if cx.on && added > -89.0 {
        format!("now {:.0} dB {} your voice", added.abs(), if added > 0.0 { "over" } else { "under" })
    } else {
        "now none".into()
    };
    tone::legend(ui, &[(pal.warn, "even"), (pal.accent, "odd"), (egui::Color32::TRANSPARENT, &now)]);
}

#[cfg(test)]
mod tests {
    use super::super::tone::tests::{at, drag, fx, looking_changes_nothing, open};
    use super::*;
    use crate::shot::Shot;

    const TYPES: [Drive; 5] = [Drive::Tube, Drive::Tape, Drive::Iron, Drive::Soft, Drive::Hard];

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
        looking_changes_nothing(Fx::Warmth(loaded), "HOW IT BENDS");
        looking_changes_nothing(Fx::Warmth(Warmth { amount: 0.0, ..loaded }), "HOW IT BENDS");
    }

    #[test]
    fn the_controls_answer_and_rest_without_drive() {
        let mut s = open(Fx::Warmth(Warmth::default()), [1320, 820]);
        for (name, drive) in ["Tape", "Iron", "Soft", "Hard", "Tube"].into_iter().zip([Drive::Tape, Drive::Iron, Drive::Soft, Drive::Hard, Drive::Tube]) {
            let p = at(&s, name);
            s.act(&format!("click {},{}", p.x, p.y));
            assert_eq!(now(&s).drive, drive);
        }
        // The switches sit left of their names.
        let flip = |s: &mut Shot, name: &str| {
            let r = s.find(name).unwrap();
            s.act(&format!("click {},{}", r.left() - 25.0, r.center().y));
        };
        for name in ["Follow my level", "Keep my level", "Smooth"] {
            flip(&mut s, name);
        }
        assert_eq!(now(&s), Warmth { follow: true, keep_level: true, smooth: true, ..Warmth::default() });
        assert!(s.find("Adds 0.44 ms of delay").is_some(), "it says what it costs");

        // From pushes To along.
        let from = at(&s, "FROM") + Vec2::new(0.0, 40.0);
        drag(&mut s, from, Vec2::new(0.0, -300.0));
        assert_eq!((now(&s).lo_hz, now(&s).hi_hz), (2000.0, 6000.0));
        let to = at(&s, "TO") + Vec2::new(0.0, 40.0);
        drag(&mut s, to, Vec2::new(0.0, 300.0));
        assert_eq!(now(&s).hi_hz, 1000.0);
        assert!(now(&s).lo_hz <= 1000.0 / 1.2 + 0.1, "{:?}", now(&s));

        let knob = Pos2::new(at(&s, "EVEN").x - 112.0, at(&s, "EVEN").y + 50.0);
        drag(&mut s, knob, Vec2::new(0.0, 300.0));
        let off = now(&s);
        assert_eq!(off.amount, 0.0);
        for name in ["Follow my level", "Keep my level"] {
            flip(&mut s, name);
        }
        drag(&mut s, to, Vec2::new(0.0, -50.0));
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
            let shown = s.find("your voice now, up to −").is_some();
            let peak = s.app.meters.fx[0].peak;
            assert!(shown && (0.01..=1.5).contains(&peak), "follow {follow}: {peak}");
        }
    }

    #[test]
    fn the_curve_starts_as_the_dashed_line() {
        for drive in TYPES {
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
        let [tube, tape, iron, soft, hard] = TYPES.map(|d| warmth_harmonics(&at(d)));
        assert!(tube[0] > tube[1] + 5.0, "Tube: {tube:.0?}");
        assert!(tape[2..].iter().all(|&h| h < tape[1] - 30.0), "Tape: {tape:.0?}");
        assert!([tube, iron, hard].iter().all(|o| soft[1] < o[1] - 3.0), "Soft: {soft:.0?} against {tube:.0?} {iron:.0?} {hard:.0?}");
        let top = |d| warmth_curve(&at(d), 1.0) - warmth_curve(&at(d), 0.9);
        assert!(TYPES.iter().all(|&d| d == Drive::Soft || top(d) < top(Drive::Soft) / 2.0), "Soft goes on: {:?}", TYPES.map(top));
    }
}
