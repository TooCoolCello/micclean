//! The de-esser's controls.

use super::graph::{self, Past};
use super::tone::{self, Act, Freq};
use super::{Cx, Trace};
use crate::dsp::{Deess, DeessMode, Fx, LOOKAHEAD_MAX_MS, Part, deess_response_db};
use crate::ui::{self, Mark, Slider};
use eframe::egui::{self, CursorIcon, PointerButton, Pos2, Rect, Stroke, Vec2};

/// The deepest cut there is (dB).
const DEPTH: f32 = 24.0;
/// The moving graph's levels go down to here.
const LEVELS: f32 = -60.0;

pub fn show(ui: &mut egui::Ui, d: &mut Deess, cx: &mut Cx) {
    let room = graph::room(ui);
    let (left, right) = graph::split(room, ((room.width() - graph::GAP) / 2.0).floor());
    range(ui, left, d, cx);
    moving(ui, right, d, cx);
    let p = ui::pal(ui);
    let (before, after) = graph::before_after(ui, cx.on);
    let shown = ui::eased(ui, ui.scope_id().with("cut"), cx.fx.change_db, 0.15);
    // Nothing as soon as the header says it leaves them alone.
    let shown = if cx.fx.change_db.abs() > 0.05 { shown } else { 0.0 };
    let mut keys = vec![
        (Mark::Line, graph::acts(ui, cx.on), "What gets softened"),
        (Mark::Fill, before, "S sounds before"),
        (Mark::Fill, after, "After"),
        (Mark::Line, if cx.on { p.text } else { p.text4 }, "Turned down, top scale"),
    ];
    // Off, there's none that goes by the voice.
    if cx.on || !d.relative {
        keys.push((Mark::Dash, if cx.on { p.text } else { p.text3 }, "Threshold"));
    }
    graph::legend(ui, &keys, &[("Now", 52.0, format!("{} dB", graph::signed(shown, 1)))]);
    graph::controls(ui, |ui| ui::columns(ui, &["How much", "Where", "How fast"], 170.0, |ui, i| match i {
        0 => how_much(ui, d),
        1 => place(ui, d, cx),
        _ => timing(ui, d, cx),
    }));
}

fn how_much(ui: &mut egui::Ui, d: &mut Deess) {
    if d.relative {
        Slider::new("Threshold", &mut d.relative_db, -30.0, 10.0, 0.5, -6.0, "dB")
            .show(ui)
            .on_hover_text("How loud an S may get for your voice before it's turned down. 0 is an average S; lower catches more.");
    } else {
        Slider::new("Threshold", &mut d.threshold_db, -60.0, 0.0, 0.5, -24.0, "dB")
            .show(ui)
            .on_hover_text("S sounds louder than this are turned down. Lower catches softer ones.");
    }
    Slider::new("Range", &mut d.range_db, 0.0, DEPTH, 0.5, 12.0, "dB")
        .show(ui)
        .on_hover_text("The most it takes off. Lower it if S sounds start to lisp.");
    Slider::new("Ratio", &mut d.ratio, 1.0, 20.0, 0.1, 4.0, ":1")
        .log()
        .show(ui)
        .on_hover_text("How firmly it holds an S down once it's over the threshold. At 1:1 nothing happens.");
    graph::check(ui, &mut d.relative, "Go by my voice", "").on_hover_text("On: an S is judged against how loud you're talking, so quiet and loud words are treated alike, and vowels are left alone. Off: by a level you set.");
    ui::caption_line(ui, if d.relative { "Judged against your voice" } else { "Judged by a fixed level" });
}

fn place(ui: &mut egui::Ui, d: &mut Deess, cx: &mut Cx) {
    ui::caption_line(ui, match d.mode {
        DeessMode::Shelf => "Cuts everything above From",
        DeessMode::Band => "Cuts between From and To only",
        DeessMode::Wide => "Turns the whole voice down",
    });
    ui::choice_with(ui, &mut d.mode, &[(DeessMode::Shelf, "Shelf", ""), (DeessMode::Band, "Band", ""), (DeessMode::Wide, "Wide", "")], true);
    let lo = Slider::new("From", &mut d.lo_hz, 1000.0, 16_000.0, 1.0, 5000.0, "Hz")
        .log()
        .show(ui)
        .on_hover_text("Where your S sounds start. Lower for a deep voice, higher for a bright one.");
    let hi = Slider::new("To", &mut d.hi_hz, 2000.0, 20_000.0, 1.0, 20_000.0, "Hz")
        .log()
        .show(ui)
        .on_hover_text("Nothing above this counts as an S. In Band it also ends the cut here.");
    tone::apart(&mut d.lo_hz, &mut d.hi_hz, lo.changed(), hi.changed());
    graph::line(ui, |ui| cx.listen_button(ui, "Hear S sounds", Part::Detector));
}

fn timing(ui: &mut egui::Ui, d: &mut Deess, cx: &mut Cx) {
    Slider::new("Attack", &mut d.attack_ms, 0.1, 50.0, 0.1, 1.0, "ms")
        .log()
        .show(ui)
        .on_hover_text("How soon it turns an S down. Longer lets its start through.");
    Slider::new("Release", &mut d.release_ms, 5.0, 500.0, 1.0, 60.0, "ms")
        .log()
        .decimals(0)
        .show(ui)
        .on_hover_text("How soon it lets go after an S. Too long dulls the vowel after it.");
    Slider::new("Look ahead", &mut d.lookahead_ms, 0.0, LOOKAHEAD_MAX_MS, 0.1, 0.0, "ms")
        .show(ui)
        .on_hover_text("Gets ready before the S arrives, so not even its start slips through. Everything is late by as much.");
    ui.add_space(9.0); // as high as the button beside it
    graph::line(ui, |ui| cx.listen_button(ui, "Hear what's cut", Part::Removed));
    super::gate::delay_line(ui, Fx::Deess(*d).latency_ms());
}

/// What can be dragged on the picture: either end of the range, or the dot in it, which moves
/// all of it and sets the most it may cut.
#[derive(Clone, Copy, PartialEq)]
enum Grip {
    From,
    To,
    Dot,
}

/// The live sound under what it may cut, with both ends of the range and a dot to drag.
fn range(ui: &mut egui::Ui, room: Rect, d: &mut Deess, cx: &Cx) {
    let p = ui::pal(ui);
    let about = "Your voice, and where S sounds are softened. Drag a line for where they start or end, or the dot for both and the most it takes off. Shift is finer. A double click puts it back.";
    let g = Freq::show(ui, cx, room, 3.0, -27.0, 6.0, about);
    let dot = |d: &Deess| Pos2::new(g.x((d.lo_hz * d.hi_hz).sqrt()), g.y(-d.range_db));
    let (hot, act) = tone::grab(ui, &g.resp, *d, |p| {
        let ends = [(Grip::From, d.lo_hz), (Grip::To, d.hi_hz)].map(|(e, hz)| (e, (g.x(hz) - p.x).abs()));
        let end = if ends[1].1 < ends[0].1 { ends[1] } else { ends[0] };
        if dot(d).distance(p) < 12.0 { Some(Grip::Dot) } else { (end.1 < 7.0).then_some(end.0) }
    });
    let holds = matches!(act, Act::Move(..));
    match act {
        Act::Move(what, was, by) => {
            let k = g.times(by.x);
            (d.lo_hz, d.hi_hz) = (was.lo_hz, was.hi_hz);
            match what {
                Grip::From if by.x != 0.0 => d.lo_hz = (was.lo_hz * k).round().clamp(1000.0, 16_000.0),
                Grip::To if by.x != 0.0 => d.hi_hz = (was.hi_hz * k).round().clamp(2000.0, 20_000.0),
                Grip::Dot => {
                    d.range_db = tone::moved(was.range_db, g.less(by.y), 0.0, DEPTH);
                    // Stops where either end has to, so the range keeps its width.
                    let k = k.min(16_000.0 / was.lo_hz).min(20_000.0 / was.hi_hz).max(1000.0 / was.lo_hz).max(2000.0 / was.hi_hz);
                    if by.x != 0.0 {
                        (d.lo_hz, d.hi_hz) = ((was.lo_hz * k).round(), (was.hi_hz * k).round());
                    }
                }
                _ => {}
            }
            tone::apart(&mut d.lo_hz, &mut d.hi_hz, what != Grip::To && by.x != 0.0, what == Grip::To && by.x != 0.0);
        }
        Act::Reset(what) => {
            let new = Deess::default();
            if what != Grip::To {
                d.lo_hz = new.lo_hz;
            }
            if what != Grip::From {
                d.hi_hz = new.hi_hz;
            }
            if what == Grip::Dot {
                d.range_db = new.range_db;
            }
            tone::apart(&mut d.lo_hz, &mut d.hi_hz, what != Grip::To, what == Grip::To);
        }
        Act::Nothing => {}
    }
    if let Some(what) = hot {
        ui.ctx().set_cursor_icon(match what {
            Grip::Dot if holds => CursorIcon::Grabbing,
            Grip::Dot => CursorIcon::Grab,
            _ => CursorIcon::ResizeHorizontal,
        });
    }

    let color = graph::acts(ui, cx.on);
    let inside = Rect::from_x_y_ranges(g.x(d.lo_hz)..=g.x(d.hi_hz), g.rect.y_range());
    g.painter.rect_filled(inside, 0.0, color.gamma_multiply(0.07));
    let most = graph::once(ui, "de-esser's most", *d, || tone::response(|hz| deess_response_db(d, d.range_db, hz)));
    // Steps nobody can see, so it's worked out only while it moves.
    let cut = (-cx.fx.change_db * 10.0).round() / 10.0;
    let now = graph::once(ui, "de-esser's cut", (*d, cut), || tone::response(|hz| deess_response_db(d, cut, hz)));
    g.filter(&most, &now, color);
    let ends = [(Grip::From, d.lo_hz, "from"), (Grip::To, d.hi_hz, "up to")];
    for (end, hz, _) in ends {
        let (x, lit) = (g.x(hz), hot == Some(end));
        let color = if lit { p.text } else { color };
        g.painter.vline(x, g.rect.y_range(), Stroke::new(if lit { 2.0 } else { 1.0 }, color.gamma_multiply(0.7)));
        let grip = Pos2::new(x.clamp(g.rect.left() + 3.0, g.rect.right() - 3.0), g.rect.center().y);
        g.painter.rect_filled(Rect::from_center_size(grip, Vec2::new(5.0, 24.0)), 2.5, color);
    }
    g.handle(p, dot(d), color, hot == Some(Grip::Dot), format!("{} to {} · at most {} dB", khz(d.lo_hz), khz(d.hi_hz), graph::signed(-d.range_db, 1)));
    // Over all of it.
    if let Some((_, hz, says)) = ends.into_iter().find(|e| hot == Some(e.0)) {
        graph::tag(&g.painter, g.rect, p, Pos2::new(g.x(hz), g.rect.center().y - 8.0), format!("S sounds {says} {}", khz(hz)));
    }
}

fn khz(hz: f32) -> String {
    format!("{:.1} kHz", hz / 1000.0)
}

/// The S range's level over the last seconds, with the threshold through it. Dragging moves that.
fn moving(ui: &mut egui::Ui, room: Rect, d: &mut Deess, cx: &Cx) {
    let g = Past::new(room, cx.trace, LEVELS, 0.0, if d.range_db > DEPTH / 2.0 { DEPTH } else { DEPTH / 2.0 });
    let new = Deess::default();
    let (value, new, min, max) = if d.relative { (&mut d.relative_db, new.relative_db, -30.0, 10.0) } else { (&mut d.threshold_db, new.threshold_db, -60.0, 0.0) };
    let hot = g.pull(ui, value, min, max, "Drag up or down to move the threshold. Shift is finer. A double click puts it back.");
    if hot && ui.input(|i| i.pointer.button_double_clicked(PointerButton::Primary)) {
        *value = new;
    }
    let text = format!("threshold {} dB", graph::signed(*value, 1));

    let painter = g.sound(ui);
    // Going by the voice the threshold follows it, so it's a line with a past too.
    let kept = tone::keep::<Trace>(ui, "de-esser's threshold");
    let mut past = kept.lock().unwrap();
    if !d.relative || !cx.on || cx.trace.v.len() < 2 {
        *past = Trace::default(); // or a line would run from where it was left off
    } else if cx.fx.thresh_db != 0.0 {
        past.push(cx.id, cx.m.frames, cx.fx.thresh_db, 0.0, cx.fx.thresh_db);
    }
    if !d.relative {
        return g.level_line(ui, &painter, d.threshold_db, hot, || text);
    }
    let p = ui::pal(ui);
    let line: Vec<Pos2> = past.v.iter().map(|h| Pos2::new(g.x(h.frame), g.y(h.level))).collect();
    graph::dashes(&painter, &line, p.text, hot);
    if hot {
        graph::tag(&painter, g.levels, p, Pos2::new(g.levels.center().x, line.last().map_or(g.levels.center().y, |p| p.y)), text);
    }
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests::slide;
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
        looking_changes_nothing(Fx::Deess(loaded), "5k");
        looking_changes_nothing(Fx::Deess(Deess { relative: false, mode: DeessMode::Wide, ..loaded }), "5k");
    }

    #[test]
    fn the_range_is_dragged_on_the_picture() {
        let d = Deess::default();
        let mut s = open(Fx::Deess(d), [1320, 820]);
        let (g, per_db) = graph(&s, 3.0, ("−12", -12.0));
        let x = |hz: f32| g.left() + g.width() * (hz / 20.0).ln() / 1000f32.ln();
        let times = |dx: f32| 1000f32.powf(dx / g.width());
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
        let dot = Pos2::new(x((b.lo_hz * b.hi_hz).sqrt()), g.top() + 15.0 * per_db);
        drag(&mut s, dot + Vec2::new(3.0, -3.0), Vec2::new(-40.0, 3.0 * per_db));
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
    fn a_handle_comes_back_with_the_pointer_and_resets() {
        let d = Deess { lo_hz: 6000.0, hi_hz: 9000.0, ..Deess::default() };
        let mut s = open(Fx::Deess(d), [1320, 820]);
        let (g, per_db) = graph(&s, 3.0, ("−12", -12.0));
        let x = |hz: f32| g.left() + g.width() * (hz / 20.0).ln() / 1000f32.ln();
        let (dot, tenth) = (Pos2::new(x((d.lo_hz * d.hi_hz).sqrt()), g.top() + 15.0 * per_db), 3.0 * per_db);
        // Far past its limits and back to a little under where it was.
        s.act(&format!("press {0},{1}; move {2},{3}; move {0},{4}", dot.x, dot.y, dot.x - 600.0, dot.y + 300.0, dot.y + tenth));
        assert_eq!(now(&s), Deess { range_db: 15.0, ..d });
        s.act(&format!("release {},{}", dot.x, dot.y + tenth));

        // From pushes To along, and gives it back.
        let from = Pos2::new(x(d.lo_hz), g.top() + 10.0);
        s.act(&format!("press {0},{1}; move {2},{1}", from.x, from.y, x(12_000.0)));
        assert!(now(&s).hi_hz >= 14_000.0, "{:?}", now(&s));
        s.act(&format!("move {0},{1}; release {0},{1}", from.x, from.y));
        assert_eq!(now(&s), Deess { range_db: 15.0, ..d });

        s.act(&format!("dclick {},{}", from.x, from.y));
        assert_eq!((now(&s).lo_hz, now(&s).hi_hz), (5000.0, 9000.0));
        // Any sooner and it would count as part of the first one.
        s.act(&format!("wait 0.7; dclick {},{}", x(9000.0), from.y));
        assert_eq!((now(&s).lo_hz, now(&s).hi_hz), (5000.0, 20_000.0));
        s.act(&format!("wait 0.7; dclick {},{}", x(10_000.0), dot.y + tenth));
        assert_eq!(now(&s), Deess::default());
    }

    #[test]
    fn opening_a_value_to_type_and_leaving_it_changes_nothing() {
        let d = Deess { lo_hz: 4321.1, ..Deess::default() };
        let mut s = open(Fx::Deess(d), [1320, 820]);
        let p = at(&s, "4.32 kHz");
        s.act(&format!("click {},{}; wait 0.1; click {},{}", p.x, p.y, p.x, p.y + 40.0));
        assert_eq!(now(&s), d);
        s.act(&format!("click {},{}; wait 0.1; type 4.5k; key Enter", p.x, p.y));
        assert_eq!(now(&s).lo_hz, 4500.0);
    }

    #[test]
    fn the_threshold_is_dragged_on_the_moving_graph() {
        let mut s = open(Fx::Deess(Deess::default()), [1320, 820]);
        // The numbers of the moving graph are the rightmost.
        let y = |text: &str| s.texts().filter(|t| t.0 == text).max_by(|a, b| a.1.right().total_cmp(&b.1.right())).unwrap().1.center().y;
        let tenth = (y("−48") - y("−24")) / 4.0;
        let p = Pos2::new(at(&s, "2 s").x, y("−36"));
        drag(&mut s, p, Vec2::new(5.0, tenth));
        assert!((now(&s).threshold_db + 30.0).abs() < 0.05, "{:?}", now(&s));

        // Going by the voice there's another threshold, and the fixed one waits as it was.
        let label = at(&s, "Go by my voice");
        s.act(&format!("click {},{}", label.x, label.y));
        assert!(now(&s).relative);
        assert!(s.find("Judged against your voice").is_some());
        drag(&mut s, p, Vec2::new(0.0, -tenth));
        assert!((now(&s).relative_db - 0.0).abs() < 0.05 && (now(&s).threshold_db + 30.0).abs() < 0.05, "{:?}", now(&s));
        drag(&mut s, p, Vec2::new(0.0, -400.0));
        assert_eq!(now(&s).relative_db, 10.0);
        in_range(&s);
        s.act(&format!("dclick {},{}", p.x, p.y));
        assert_eq!((now(&s).relative_db, now(&s).threshold_db), (-6.0, -30.0));
    }

    /// The number under the graphs and the line under the title say the same.
    #[test]
    fn it_agrees_on_when_it_does_nothing() {
        let mut s = open(Fx::Deess(Deess { threshold_db: -60.0, ..Deess::default() }), [1320, 820]);
        let reads = |s: &Shot| {
            let now = super::super::tone::tests::exactly(s, "Now");
            s.texts().find(|t| t.1.left() > now.x && (t.1.center().y - now.y).abs() < 3.0).unwrap().0.clone()
        };
        assert!(s.find("Leaving them").is_none() && reads(&s) != "0.0 dB", "{}", reads(&s));
        slide(&mut s, "Range", -900.0);
        for _ in 0..60 {
            s.run(0.0, vec![]);
            assert!(s.find("Leaving them").is_none() || reads(&s) == "0.0 dB", "{}", reads(&s));
        }
        assert_eq!(reads(&s), "0.0 dB");
        assert_eq!(at(&s, "Hear S sounds").y, at(&s, "Hear what's cut").y);
    }

    #[test]
    fn the_mode_and_look_ahead() {
        let mut s = open(Fx::Deess(Deess::default()), [1320, 820]);
        for (name, mode) in [("Band", DeessMode::Band), ("Wide", DeessMode::Wide), ("Shelf", DeessMode::Shelf)] {
            let p = at(&s, name);
            s.act(&format!("click {},{}", p.x, p.y));
            assert_eq!(now(&s).mode, mode);
        }
        slide(&mut s, "Look ahead", 900.0);
        assert_eq!(now(&s).lookahead_ms, LOOKAHEAD_MAX_MS);
        assert!(s.find("Adds 10.0 ms of delay").is_some(), "it says what it costs");
    }

    #[test]
    #[ignore = "a measurement: MC_SET=... MC_WAV=... cargo test --release tone_paint_time -- --ignored --nocapture"]
    fn tone_paint_time() {
        let clip = dsp::tests::read_wav(&std::env::var("MC_WAV").unwrap_or("tests/fixtures/pink.wav".into()));
        let params: dsp::Params = std::env::var("MC_SET").map_or_else(|_| dsp::Params::default(), |f| ron::from_str(&std::fs::read_to_string(f).unwrap()).unwrap());
        for slot in params.rack.iter().flatten() {
            let mut s = Shot::new(Saved { params: params.clone(), ..Default::default() }, clip.clone(), [1320, 820], true);
            s.app.goto(crate::Page::Fx(slot.id));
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
