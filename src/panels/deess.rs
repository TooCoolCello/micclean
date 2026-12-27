//! Soften S sounds' controls.

use super::tone::{self, Freq};
use super::{Cx, TRACE, Trace};
use crate::dsp::{Deess, DeessMode, Fx, LOOKAHEAD_MAX_MS, Part, deess_response_db};
use crate::ui::{self, Knob, KnobSize};
use eframe::egui::{self, CursorIcon, PointerButton, Pos2, Rect, Sense, Shape, Stroke, Vec2};

/// Both pictures show cuts down to the deepest there is (dB), the moving one levels from here up.
const DEPTH: f32 = 24.0;
const LEVELS: f32 = -60.0;

pub fn show(ui: &mut egui::Ui, d: &mut Deess, cx: &mut Cx) {
    super::bays(ui, &[("What gets softened", 400.0), ("S sounds against the threshold", 250.0)], |ui, i| if i == 0 { range(ui, d, cx) } else { moving(ui, d, cx) });
    super::bays(ui, &[("How much", 336.0), ("Where", 212.0), ("How fast", 212.0)], |ui, i| match i {
        0 => how_much(ui, d, cx),
        1 => place(ui, d, cx),
        _ => timing(ui, d),
    });
}

fn how_much(ui: &mut egui::Ui, d: &mut Deess, cx: &mut Cx) {
    super::switch(ui, &mut d.relative, "Go by my voice").on_hover_text("On: an S is judged against how loud you're talking, so quiet and loud words are treated alike. Off: by a level you set.");
    tone::note(ui, if d.relative { "Judged against how loud you talk" } else { "Judged by a fixed level" });
    super::knobs(ui, |ui| {
        if d.relative {
            Knob::new("Threshold", &mut d.relative_db, -30.0, 10.0, 0.5, -6.0, "dB")
                .size(KnobSize::Large)
                .show(ui)
                .on_hover_text("How loud an S may get for your voice before it's turned down. 0 is an average S; lower catches more.");
        } else {
            Knob::new("Threshold", &mut d.threshold_db, -60.0, 0.0, 0.5, -24.0, "dB")
                .size(KnobSize::Large)
                .show(ui)
                .on_hover_text("S sounds louder than this are turned down. Lower catches softer ones.");
        }
        Knob::new("Range", &mut d.range_db, 0.0, DEPTH, 0.5, 12.0, "dB")
            .show(ui)
            .on_hover_text("The most it takes off. Lower it if S sounds start to lisp.");
        Knob::new("Ratio", &mut d.ratio, 1.0, 20.0, 0.1, 4.0, ":1")
            .size(KnobSize::Small)
            .log()
            .show(ui)
            .on_hover_text("How firmly it holds an S down once it's over the threshold. At 1:1 nothing happens.");
    });
    cx.listen_button(ui, "Hear what's cut", Part::Removed);
}

fn place(ui: &mut egui::Ui, d: &mut Deess, cx: &mut Cx) {
    ui::seg_choice(ui, &mut d.mode, &[(DeessMode::Shelf, "Shelf"), (DeessMode::Band, "Band"), (DeessMode::Wide, "Wide")]);
    tone::note(ui, match d.mode {
        DeessMode::Shelf => "Cuts everything above From",
        DeessMode::Band => "Cuts between From and To only",
        DeessMode::Wide => "Turns the whole voice down",
    });
    super::knobs(ui, |ui| {
        let lo = Knob::new("From", &mut d.lo_hz, 1000.0, 16_000.0, 1.0, 5000.0, "Hz")
            .size(KnobSize::Small)
            .log()
            .show(ui)
            .on_hover_text("Where your S sounds start. Lower for a deep voice, higher for a bright one.");
        let hi = Knob::new("To", &mut d.hi_hz, 2000.0, 20_000.0, 1.0, 20_000.0, "Hz")
            .size(KnobSize::Small)
            .log()
            .show(ui)
            .on_hover_text("Nothing above this counts as an S. In Band it also ends the cut here.");
        tone::apart(&mut d.lo_hz, &mut d.hi_hz, lo.changed(), hi.changed());
    });
    cx.listen_button(ui, "Hear S sounds", Part::Detector);
}

fn timing(ui: &mut egui::Ui, d: &mut Deess) {
    super::knobs(ui, |ui| {
        Knob::new("Attack", &mut d.attack_ms, 0.1, 50.0, 0.1, 1.0, "ms")
            .size(KnobSize::Small)
            .log()
            .show(ui)
            .on_hover_text("How soon it turns an S down. Longer lets its start through.");
        Knob::new("Release", &mut d.release_ms, 5.0, 500.0, 1.0, 60.0, "ms")
            .size(KnobSize::Small)
            .log()
            .decimals(0)
            .show(ui)
            .on_hover_text("How soon it lets go after an S. Too long dulls the vowel after it.");
        Knob::new("Look ahead", &mut d.lookahead_ms, 0.0, LOOKAHEAD_MAX_MS, 0.1, 0.0, "ms")
            .size(KnobSize::Small)
            .show(ui)
            .on_hover_text("Gets ready before the S arrives, so not even its start slips through. Everything is late by as much.");
    });
    let late = Fx::Deess(*d).latency_ms();
    tone::note(ui, &if late > 0.0 { format!("Adds {late:.1} ms of delay") } else { "Adds no delay".into() });
}

/// What can be dragged on the picture: either end of the range, or the dot in it, which moves
/// all of it and sets the most it may cut.
#[derive(Clone, Copy, PartialEq)]
enum Grip {
    From,
    To,
    Dot,
}

fn range(ui: &mut egui::Ui, d: &mut Deess, cx: &Cx) {
    let pal = ui::pal(ui);
    let g = Freq::show(ui, cx, 3.0, -27.0, &[0.0, -6.0, -12.0, -18.0, -24.0]);
    let dot = |d: &Deess| Pos2::new(g.x((d.lo_hz * d.hi_hz).sqrt()), g.y(-d.range_db));
    let (hot, moved) = tone::grab(ui, &g.resp, |p| {
        let ends = [(Grip::From, d.lo_hz), (Grip::To, d.hi_hz)].map(|(e, hz)| (e, (g.x(hz) - p.x).abs()));
        let end = if ends[1].1 < ends[0].1 { ends[1] } else { ends[0] };
        if dot(d).distance(p) < 12.0 { Some(Grip::Dot) } else { (end.1 < 7.0).then_some(end.0) }
    });
    if let Some((what, by)) = moved {
        let k = g.times(by.x);
        match what {
            Grip::From => {
                d.lo_hz = (d.lo_hz * k).clamp(1000.0, 16_000.0);
                tone::apart(&mut d.lo_hz, &mut d.hi_hz, true, false);
            }
            Grip::To => {
                d.hi_hz = (d.hi_hz * k).clamp(2000.0, 20_000.0);
                tone::apart(&mut d.lo_hz, &mut d.hi_hz, false, true);
            }
            Grip::Dot => {
                d.range_db = (d.range_db + g.less(by.y)).clamp(0.0, DEPTH);
                // Stops where either end has to, so the range keeps its width.
                let (lo, hi) = (d.lo_hz * k, d.hi_hz * k);
                if by.x != 0.0 && (1000.0..=16_000.0).contains(&lo) && (2000.0..=20_000.0).contains(&hi) {
                    (d.lo_hz, d.hi_hz) = (lo, hi.max(lo * 1.2));
                }
            }
        }
    }
    if let Some(what) = hot {
        ui.ctx().set_cursor_icon(match what {
            Grip::Dot if moved.is_some() => CursorIcon::Grabbing,
            Grip::Dot => CursorIcon::Grab,
            _ => CursorIcon::ResizeHorizontal,
        });
    }

    let inside = Rect::from_x_y_ranges(g.x(d.lo_hz)..=g.x(d.hi_hz), g.rect.y_range());
    g.painter.rect_filled(inside, 0.0, pal.accent.gamma_multiply(0.07));
    let most = tone::once(ui, "de-esser's most", *d, || tone::response(|hz| deess_response_db(d, d.range_db, hz)));
    let faint = pal.warn.gamma_multiply(0.5);
    g.painter.add(Shape::line(g.line(&most), Stroke::new(1.0, faint)));
    // Steps nobody can see, so it's worked out only while it moves.
    let cut = (-cx.fx.change_db * 10.0).round() / 10.0;
    let now = tone::once(ui, "de-esser's cut", (*d, cut), || tone::response(|hz| deess_response_db(d, cut, hz)));
    g.fill(&now, pal.warn);
    for (end, hz) in [(Grip::From, d.lo_hz), (Grip::To, d.hi_hz)] {
        let (x, lit) = (g.x(hz), hot == Some(end));
        g.painter.vline(x, g.rect.y_range(), Stroke::new(if lit { 2.0 } else { 1.0 }, if lit { pal.text } else { pal.accent }));
        let grip = Pos2::new(x.clamp(g.rect.left() + 3.0, g.rect.right() - 3.0), g.rect.center().y);
        g.painter.rect_filled(Rect::from_center_size(grip, Vec2::new(5.0, 24.0)), 2.5, if lit { pal.text } else { pal.accent });
        if lit {
            g.tag(&pal, grip - Vec2::new(0.0, 8.0), khz(hz));
        }
    }
    g.handle(&pal, dot(d), pal.warn, hot == Some(Grip::Dot), format!("{} to {} · at most {} dB", khz(d.lo_hz), khz(d.hi_hz), tone::signed(-d.range_db, 1)));
    let shown = ui::eased(ui, g.resp.id.with("cut"), cx.fx.change_db, 0.15);
    let now = format!("cut now {} dB", tone::signed(shown, 1));
    tone::legend(ui, &[(pal.text2, "before"), (pal.accent, "after"), (pal.warn, &now), (faint, "the most it cuts")]);
}

fn khz(hz: f32) -> String {
    format!("{:.1} kHz", hz / 1000.0)
}

/// The S range's level over the last seconds, with the threshold through it. Dragging moves that.
fn moving(ui: &mut egui::Ui, d: &mut Deess, cx: &Cx) {
    let pal = ui::pal(ui);
    let rect = Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), tone::HEIGHT));
    cx.trace.graph(ui, tone::HEIGHT, LEVELS, DEPTH, (!d.relative).then_some(d.threshold_db));
    let resp = ui.interact(rect, ui.scope_id().with("threshold"), Sense::drag());
    let resp = resp.on_hover_cursor(CursorIcon::ResizeVertical).on_hover_text("Drag up or down to move the threshold.");
    if resp.dragged_by(PointerButton::Primary) && resp.drag_delta().y != 0.0 {
        let by = resp.drag_delta().y / rect.height() * LEVELS;
        if d.relative {
            d.relative_db = (d.relative_db + by).clamp(-30.0, 10.0);
        } else {
            d.threshold_db = (d.threshold_db + by).clamp(-60.0, 0.0);
        }
    }
    if d.relative {
        // The threshold follows the voice, so it's a line with a past too.
        let kept = tone::keep::<Trace>(ui, "de-esser's threshold");
        let mut past = kept.lock().unwrap();
        if cx.fx.thresh_db != 0.0 {
            past.push(cx.id, cx.m.frames, cx.fx.thresh_db, 0.0);
        }
        let at = |&(frame, db, _): &(u64, f32, f32)| {
            let x = rect.right() - rect.width() * cx.m.frames.saturating_sub(frame) as f32 / TRACE as f32;
            Pos2::new(x, rect.bottom() - rect.height() * ((db - LEVELS) / -LEVELS).clamp(0.0, 1.0))
        };
        ui.painter_at(rect).extend(Shape::dashed_line(&past.v.iter().map(at).collect::<Vec<_>>(), Stroke::new(1.5, pal.warn), 5.0, 4.0));
    }
    tone::legend(ui, &[(pal.text2, "S sounds"), (pal.accent, "softened"), (pal.warn, "cut")]);
}

#[cfg(test)]
mod tests {
    use super::super::tone::tests::{at, drag, fx, graph, looking_changes_nothing, open};
    use super::*;
    use crate::{Saved, dsp, shot::Shot};

    fn now(s: &Shot) -> Deess {
        let Fx::Deess(d) = fx(s) else { panic!() };
        d
    }

    /// In range as far as the engine goes, so it plays what the page shows.
    fn in_range(s: &Shot) {
        let mut p = s.app.saved.params.clone();
        p.sanitize();
        assert_eq!(p.rack, s.app.saved.params.rack);
        assert!(now(s).hi_hz >= now(s).lo_hz * 1.2 - 0.1, "{:?}", now(s));
    }

    #[test]
    fn looking_at_it_changes_nothing() {
        let loaded = Deess {
            threshold_db: -31.37,
            range_db: 7.13,
            ratio: 3.333,
            attack_ms: 0.05,
            release_ms: 77.7,
            lo_hz: 4321.1,
            hi_hz: 9876.5,
            mode: DeessMode::Band,
            relative: true,
            relative_db: -3.21,
            lookahead_ms: 3.33,
        };
        looking_changes_nothing(Fx::Deess(loaded), "WHAT GETS SOFTENED");
        looking_changes_nothing(Fx::Deess(Deess { relative: false, mode: DeessMode::Wide, ..loaded }), "WHAT GETS SOFTENED");
    }

    #[test]
    fn the_range_is_dragged_on_the_picture() {
        let d = Deess::default();
        let mut s = open(Fx::Deess(d), [1320, 820]);
        let g = graph(&s);
        let x = |hz: f32| g.left() + g.width() * (hz / 200.0).ln() / 100f32.ln();
        let times = |dx: f32| 100f32.powf(dx / g.width());
        let near = |a: f32, b: f32| (a / b - 1.0).abs() < 0.01;

        // Beside its line, so a jump to the pointer would show.
        drag(&mut s, Pos2::new(x(5000.0) + 4.0, g.center().y + 30.0), Vec2::new(-50.0, 20.0));
        let a = now(&s);
        assert!(near(a.lo_hz, 5000.0 * times(-50.0)), "{a:?}");
        assert_eq!(Deess { lo_hz: d.lo_hz, ..a }, d, "nothing else moved");

        drag(&mut s, Pos2::new(g.right() - 3.0, g.center().y - 30.0), Vec2::new(-80.0, 0.0));
        let b = now(&s);
        assert!(near(b.hi_hz, 20_000.0 * times(-80.0)), "{b:?}");
        assert_eq!(b.lo_hz, a.lo_hz);

        // The dot takes both along and sets the most it cuts.
        let dot = Pos2::new(x((b.lo_hz * b.hi_hz).sqrt()), g.top() + g.height() * 15.0 / 30.0);
        drag(&mut s, dot + Vec2::new(3.0, -3.0), Vec2::new(-40.0, 17.0));
        let c = now(&s);
        assert!(near(c.lo_hz, b.lo_hz * times(-40.0)) && near(c.hi_hz, b.hi_hz * times(-40.0)), "{c:?}");
        assert!((c.range_db - 15.0).abs() < 0.05, "{c:?}");
        in_range(&s);

        // Past each other and off the graph: they push, and stop where the knobs do.
        drag(&mut s, Pos2::new(x(c.hi_hz), g.top() + 15.0), Vec2::new(-400.0, 0.0));
        assert_eq!(now(&s).hi_hz, 2000.0);
        in_range(&s);
        let lo = Pos2::new(x(now(&s).lo_hz) - 3.0, g.top() + 15.0);
        drag(&mut s, lo, Vec2::new(600.0, 0.0));
        assert_eq!(now(&s).lo_hz, 16_000.0);
        in_range(&s);
    }

    #[test]
    fn the_threshold_is_dragged_on_the_moving_graph() {
        let mut s = open(Fx::Deess(Deess::default()), [1320, 820]);
        let p = at(&s, "S SOUNDS AGAINST") + Vec2::new(0.0, 100.0);
        drag(&mut s, p, Vec2::new(5.0, 17.0));
        assert!((now(&s).threshold_db + 30.0).abs() < 0.05, "{:?}", now(&s));

        // Going by the voice there's another threshold, and the fixed one waits as it was.
        let label = at(&s, "Go by my voice");
        s.act(&format!("click {},{}", s.find("Go by my voice").unwrap().left() - 25.0, label.y));
        assert!(now(&s).relative);
        assert!(s.find("Judged against how loud you talk").is_some());
        drag(&mut s, p, Vec2::new(0.0, -17.0));
        assert!((now(&s).relative_db - 0.0).abs() < 0.05 && (now(&s).threshold_db + 30.0).abs() < 0.05, "{:?}", now(&s));
        drag(&mut s, p, Vec2::new(0.0, -400.0));
        assert_eq!(now(&s).relative_db, 10.0);
        in_range(&s);
    }

    #[test]
    fn the_mode_and_look_ahead() {
        let mut s = open(Fx::Deess(Deess::default()), [1320, 820]);
        for (name, mode) in [("Band", DeessMode::Band), ("Wide", DeessMode::Wide), ("Shelf", DeessMode::Shelf)] {
            let p = at(&s, name);
            s.act(&format!("click {},{}", p.x, p.y));
            assert_eq!(now(&s).mode, mode);
        }
        let p = at(&s, "LOOK AHEAD") + Vec2::new(0.0, 40.0);
        drag(&mut s, p, Vec2::new(0.0, -75.0));
        assert!((now(&s).lookahead_ms - 5.0).abs() < 0.11, "{:?}", now(&s));
        assert!(s.find("Adds 5.0 ms of delay").is_some(), "it says what it costs");
    }

    #[test]
    #[ignore = "a measurement: MC_SET=... MC_WAV=... cargo test --release tone_paint_time -- --ignored --nocapture"]
    fn tone_paint_time() {
        let clip = dsp::tests::read_wav(&std::env::var("MC_WAV").unwrap_or("tests/fixtures/pink.wav".into()));
        let params: dsp::Params = std::env::var("MC_SET").map_or_else(|_| dsp::Params::default(), |f| ron::from_str(&std::fs::read_to_string(f).unwrap()).unwrap());
        for (step, slot) in params.rack.iter().flatten().enumerate() {
            let mut s = Shot::new(Saved { params: params.clone(), ..Default::default() }, clip.clone(), [1320, 820], true);
            s.app.sel_effect = step;
            s.run(3.0, vec![]);
            s.ms.clear();
            s.run(10.0, vec![]);
            let mid = |k: usize| {
                let mut ms: Vec<f32> = s.ms.iter().map(|m| m[k]).collect();
                ms.sort_by(f32::total_cmp);
                ms[ms.len() / 2]
            };
            println!("{:?}: App::ui {:.3} ms, triangles {:.3} ms, median of {} frames", slot.fx.kind(), mid(0), mid(1), s.ms.len());
        }
    }
}
