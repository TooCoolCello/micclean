//! Air's controls.

use super::tone::{self, Act, Freq};
use super::Cx;
use crate::dsp::{AIR_MAX_DB, Air, Part, air_response_db};
use crate::ui::{self, Knob, KnobSize};
use eframe::egui::{self, CursorIcon, Pos2, Shape, Stroke};

/// What a window has besides the picture: see `tone::height`.
const REST: f32 = 605.0;
/// Why the rest is grey without any lift.
const OFF: &str = "Does nothing while Air is at 0";

pub fn show(ui: &mut egui::Ui, a: &mut Air, cx: &mut Cx) {
    super::bays(ui, &[("What gets lifted", 400.0)], |ui, _| lift(ui, a, cx));
    super::bays(ui, &[("How much", 326.0), ("Where and when", 326.0)], |ui, i| if i == 0 { how_much(ui, a, cx) } else { place(ui, a, cx) });
}

fn how_much(ui: &mut egui::Ui, a: &mut Air, cx: &mut Cx) {
    super::knobs(ui, |ui| {
        Knob::new("Air", &mut a.amount, 0.0, 1.0, 0.01, 0.5, "%")
            .size(KnobSize::Large)
            .percent()
            .show(ui)
            .on_hover_text(format!("How far the top end is lifted, up to {AIR_MAX_DB:.0} dB. More opens up a dull mic."));
        ui.add_enabled_ui(a.amount > 0.0, |ui| {
            Knob::new("Shimmer", &mut a.shimmer, 0.0, 2.0, 0.05, 1.0, "%")
                .beside(KnobSize::Large)
                .percent()
                .show(ui)
                .on_hover_text("New overtones made from your voice, on top of the lift. For a mic without any top end; they show in the sound, not in the yellow curve.")
                .on_disabled_hover_text(OFF);
        });
    });
    cx.listen_button(ui, "Hear what's added", Part::Removed);
}

fn place(ui: &mut egui::Ui, a: &mut Air, cx: &mut Cx) {
    super::knobs(ui, |ui| {
        ui.add_enabled_ui(a.amount > 0.0, |ui| {
            Knob::new("Frequency", &mut a.freq_hz, 3000.0, 16_000.0, 1.0, 9000.0, "Hz")
                .log()
                .show(ui)
                .on_hover_text("Where the lift starts. Lower adds presence, higher only sparkle.")
                .on_disabled_hover_text(OFF);
        });
        ui.add_enabled_ui(a.amount > 0.0, |ui| {
            Knob::new("S guard", &mut a.duck, 0.0, 1.0, 0.01, 1.0, "%")
                .percent()
                .show(ui)
                .on_hover_text("How far the lift backs off during S sounds, so it doesn't make them sharp. At 0 it's always up.")
                .on_disabled_hover_text(OFF);
        });
    });
    cx.listen_button(ui, "Hear the top end", Part::Detector);
}

fn lift(ui: &mut egui::Ui, a: &mut Air, cx: &Cx) {
    let pal = ui::pal(ui);
    let g = Freq::show(ui, cx, REST, 10.0, -2.0, &[0.0, 2.0, 4.0, 6.0, 8.0]);
    let dot = |a: &Air| Pos2::new(g.x(a.freq_hz), g.y(a.amount * AIR_MAX_DB));
    let (hot, act) = tone::grab(ui, &g.resp, *a, |p| (dot(a).distance(p) < 12.0).then_some(()));
    if hot.is_some() {
        ui.ctx().set_cursor_icon(if matches!(act, Act::Move(..)) { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    match act {
        Act::Move((), was, by) => {
            (a.freq_hz, a.amount) = (was.freq_hz, was.amount);
            if by.x != 0.0 {
                a.freq_hz = (was.freq_hz * g.times(by.x)).round().clamp(3000.0, 16_000.0);
            }
            if by.y != 0.0 {
                a.amount = ((was.amount - g.less(by.y) / AIR_MAX_DB).clamp(0.0, 1.0) * 100.0).round() / 100.0;
            }
        }
        Act::Reset(()) => (a.freq_hz, a.amount) = (Air::default().freq_hz, Air::default().amount),
        Act::Nothing => {}
    }

    let up = a.amount * AIR_MAX_DB;
    let most = tone::once(ui, "Air's most", *a, || tone::response(|hz| air_response_db(a, up, hz)));
    let faint = pal.warn.gamma_multiply(0.5);
    g.painter.add(Shape::line(g.line(&most), Stroke::new(1.0, faint)));
    // The dot stands for how far it lifts right at the top, so it's above the curve's middle.
    let stem = Pos2::new(dot(a).x, g.y(air_response_db(a, up, a.freq_hz)));
    g.painter.line_segment([stem, dot(a)], Stroke::new(1.0, faint));
    // Steps nobody can see, so it's worked out only while it moves.
    let lift = (cx.fx.change_db * 20.0).round() / 20.0;
    let now = tone::once(ui, "Air's lift", (*a, lift), || tone::response(|hz| air_response_db(a, lift, hz)));
    g.fill(&now, pal.warn);
    g.handle(&pal, dot(a), pal.warn, hot.is_some(), format!("{:.1} kHz · up to {} dB", a.freq_hz / 1000.0, tone::signed(up, 1)));
    let shown = ui::eased(ui, g.resp.id.with("lift"), cx.fx.change_db, 0.15);
    tone::legend(ui, &[(pal.text2, "before"), (pal.accent, "after"), (pal.warn, &format!("lift now {} dB", tone::signed(shown, 1))), (faint, "the most it lifts")]);
}

#[cfg(test)]
mod tests {
    use super::super::tone::tests::{at, drag, fx, graph, looking_changes_nothing, open};
    use super::*;
    use crate::dsp::Fx;
    use crate::shot::Shot;
    use eframe::egui::Vec2;

    fn now(s: &Shot) -> Air {
        let Fx::Air(a) = fx(s) else { panic!() };
        a
    }

    #[test]
    fn looking_at_it_changes_nothing() {
        let loaded = Air { amount: 0.777, freq_hz: 7654.3, shimmer: 1.234, duck: 0.567 };
        looking_changes_nothing(Fx::Air(loaded), "WHAT GETS LIFTED");
        looking_changes_nothing(Fx::Air(Air { amount: 0.0, ..loaded }), "WHAT GETS LIFTED");
    }

    #[test]
    fn the_dot_is_the_frequency_and_the_amount() {
        let mut s = open(Fx::Air(Air::default()), [1320, 820]);
        let g = graph(&s, REST);
        let dot = |a: Air| Pos2::new(g.left() + g.width() * (a.freq_hz / 200.0).ln() / 100f32.ln(), g.top() + g.height() * (10.0 - 8.0 * a.amount) / 12.0);
        drag(&mut s, dot(Air::default()) + Vec2::new(5.0, -5.0), Vec2::new(-60.0, g.height() / 10.0));
        let a = now(&s);
        assert!((a.freq_hz / (9000.0 * 100f32.powf(-60.0 / g.width())) - 1.0).abs() < 0.01, "{a:?}");
        assert!((a.amount - 0.35).abs() < 0.005, "{a:?}");
        assert_eq!((a.shimmer, a.duck), (1.0, 1.0));

        // Off the graph it stops where the knobs do.
        drag(&mut s, dot(a), Vec2::new(500.0, g.height()));
        assert_eq!((now(&s).freq_hz, now(&s).amount), (16_000.0, 0.0));
        let off = now(&s);
        let shimmer = at(&s, "SHIMMER") + Vec2::new(0.0, 45.0);
        drag(&mut s, shimmer, Vec2::new(0.0, -40.0));
        assert_eq!(now(&s), off, "without any lift the rest does nothing");
        drag(&mut s, dot(off), Vec2::new(0.0, -g.height()));
        assert_eq!(now(&s).amount, 1.0);
        drag(&mut s, shimmer, Vec2::new(0.0, 40.0));
        assert!(now(&s).shimmer < 0.9, "{:?}", now(&s));

        let p = dot(now(&s));
        s.act(&format!("dclick {},{}", p.x, p.y));
        assert_eq!((now(&s).freq_hz, now(&s).amount), (9000.0, 0.5), "a double click takes it back");
    }
}
