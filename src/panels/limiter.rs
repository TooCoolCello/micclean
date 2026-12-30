//! The limiter's graphs and controls.

use super::gate::{db, delay_line};
use super::graph::{self, Past, Plot, pull};
use super::Cx;
use crate::dsp::{Limiter, SR, limit_curve_db};
use crate::ui::{self, Mark, Slider};
use eframe::egui::{self, CursorIcon, Pos2, Rangef, Rect, Sense};

pub fn show(ui: &mut egui::Ui, l: &mut Limiter, cx: &mut Cx) {
    let (p, m) = (ui::pal(ui), cx.slow);
    let (left, right) = graph::square(graph::room(ui));
    curve(ui, l, cx, left);
    // Its own scale: a limiter that takes off more than this is working on every word.
    let most = -cx.trace.most_down();
    let scale = [6.0, 12.0].into_iter().find(|s| *s >= most).unwrap_or(24.0);
    let past = Past::new(right, cx.trace, -60.0, 0.0, scale);
    let about = "Grey: what comes in. Coloured: what you send. The line on top is how far it turns peaks down. Drag up or down to move the ceiling. Shift is finer.";
    let hot = past.pull(ui, &mut l.ceiling_db, -12.0, 0.0, about);
    let painter = past.sound(ui);
    past.level_line(ui, &painter, l.ceiling_db, hot, || ceiling(l));
    let down = |v: f32| if v < 0.05 { "0.0 dB".into() } else { db(-v) };
    let peak = if m.out_db <= -59.0 { "Silent".into() } else { db(m.out_db) };
    let (before, after) = graph::before_after(ui, cx.on);
    graph::legend(
        ui,
        &[(Mark::Fill, before, "Before"), (Mark::Fill, after, "After"), (Mark::Line, p.text, "Turned down, top scale"), (Mark::Dash, p.text, "Ceiling")],
        &[("Now", 52.0, down(m.lim_db)), ("Most in 6 s", 52.0, down(most)), ("Peak out", 52.0, peak)],
    );
    graph::controls(ui, |ui| controls(ui, l));
}

fn ceiling(l: &Limiter) -> String {
    format!("ceiling {:.2} dB", l.ceiling_db).replace('-', "−")
}

fn controls(ui: &mut egui::Ui, l: &mut Limiter) {
    let d = Limiter::default();
    ui::columns(ui, &["How high", "How fast", "Catching peaks"], 220.0, |ui, i| match i {
        0 => {
            Slider::new("Ceiling", &mut l.ceiling_db, -12.0, 0.0, 0.1, d.ceiling_db, "dB")
                .decimals(2)
                .show(ui)
                .on_hover_text("No sample you send is over this. Around −1 leaves room for apps that compress the sound again.");
            Slider::new("Soft", &mut l.soft, 0.0, 1.0, 0.05, d.soft, "%")
                .percent()
                .show(ui)
                .on_hover_text("Rounds off the last few dB under the ceiling, so it starts sooner and gentler. At 0 it leaves everything under the ceiling alone.");
        }
        1 => {
            Slider::new("Release", &mut l.release_ms, 1.0, 1000.0, 1.0, d.release_ms, "ms")
                .log()
                .show(ui)
                .on_hover_text("How long it takes to let go after a peak. Too short sounds rough, too long makes a loud word duck the next.");
            graph::check(ui, &mut l.auto_release, "Auto release", "")
                .on_hover_text("The release follows the sound: quick after a single peak, up to 6 times slower while it's loud for long.");
        }
        _ => {
            Slider::new("Look ahead", &mut l.lookahead_ms, 0.0, 5.0, 0.1, d.lookahead_ms, "ms")
                .show(ui)
                .on_hover_text("Sees a peak coming this long before, so it can turn down smoothly instead of at once. Delays your voice by as much.");
            // What it adds with this look ahead: from 0.33 ms up, nothing.
            let more = Limiter { true_peak: true, ..*l }.delay() - Limiter { true_peak: false, ..*l }.delay();
            let adds = if more > 0 { format!("+{:.2} ms", more as f32 * 1000.0 / SR) } else { String::new() };
            graph::check(ui, &mut l.true_peak, "True peak", &adds)
                .on_hover_text("Also catches peaks between the samples, that only show up when the sound is played. Needs 0.33 ms of look ahead and adds what's missing.");
            delay_line(ui, l.delay() as f32 * 1000.0 / SR);
        }
    });
    ui::caption(ui, "Working on every word? Turn Loudness down, in the bar below or on the Output page. The limiter stays on even in Bypass, so nothing you send can clip.");
}

/// Peaks in to peaks out, with the ceiling to drag up and down.
fn curve(ui: &egui::Ui, l: &mut Limiter, cx: &Cx, room: Rect) {
    let (p, m) = (ui::pal(ui), cx.m);
    let range = Rangef::new(-24.0, 12.0);
    let plot = Plot::new(room, range);
    let resp = ui.interact(plot.rect, ui.scope_id().with("curve"), Sense::drag());
    pull(ui, &resp, |v| -v.y, range.span() / plot.rect.height(), &mut l.ceiling_db, -12.0, 0.0);
    plot.paint(ui, 6.0, cx.on, [l.ceiling_db, l.soft], |i| limit_curve_db(l, i));
    let hot = resp.hovered() || resp.dragged();
    let at = plot.at(0.0, l.ceiling_db).y;
    let painter = ui.painter_at(plot.rect);
    graph::dashes(&painter, &[Pos2::new(plot.rect.left(), at), Pos2::new(plot.rect.right(), at)], p.text, hot);
    if hot {
        graph::tag(&painter, plot.rect, p, Pos2::new(plot.rect.left(), at), ceiling(l));
    }
    if m.out_db + m.lim_db > range.min && cx.on {
        plot.dot(ui, m.out_db + m.lim_db, m.out_db, p.accent);
    }
    plot.handle(ui, plot.at(l.ceiling_db, l.ceiling_db), cx.on, hot);
    ui::spot(ui, "Peaks in and out", plot.rect);
    graph::spot(ui, "curve", plot.rect);
    resp.on_hover_cursor(CursorIcon::ResizeVertical).on_hover_text("Peaks in to peaks out. Drag up or down to move the ceiling, Shift is finer");
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests::{all_in_reach, loaded, looking_changes_nothing, open};
    use super::super::graph::tests::spot;
    use super::*;
    use crate::{Page, dsp::Params};

    #[test]
    fn looking_at_the_limiter_changes_nothing() {
        looking_changes_nothing(Page::Limiter, loaded(), "");
    }

    #[test]
    fn the_limiter_fits_a_small_window() {
        let texts = [crate::ui::icon::UNDO, "Turned down, top scale", "Now", "Most in 6 s", "Peak out", "Ceiling", "Soft", "Release", "Auto release", "Look ahead", "True peak", "Adds 1.2 ms", "Working on every word"];
        all_in_reach(Page::Limiter, &texts);
    }

    /// Without lookahead true peaks need 0.33 ms of their own, with enough of it none.
    #[test]
    fn a_click_on_the_words_flips_a_switch_and_the_delay_says_so() {
        let mut s = open(Page::Limiter, Params::default(), Vec::new(), [1320, 820]);
        let mut click = |text: &str| {
            let at = s.find(text).unwrap_or_else(|| panic!("no {text}")).center();
            s.act(&format!("click {},{}", at.x, at.y));
            (s.app.saved.params.limiter, s.find("Adds 0.33 ms of delay").is_some())
        };
        let d = Limiter::default();
        assert!(click("Auto release") == (Limiter { auto_release: true, ..d }, false));
        assert!(click("True peak") == (Limiter { auto_release: true, true_peak: true, ..d }, true));
        assert!(s.find("+0.33 ms").is_some(), "beside the words");
        s.app.saved.params.limiter.lookahead_ms = 1.0;
        s.run(0.1, vec![]);
        assert!(s.find("+0.33 ms").is_none() && s.find("Adds 1.0 ms of delay").is_some());
    }

    #[test]
    fn the_ceiling_moves_by_as_far_as_the_mouse_and_reset_brings_it_back() {
        let mut s = open(Page::Limiter, loaded(), Vec::new(), [1320, 1000]);
        assert!(s.find("Adds 1.2 ms").is_some(), "the delay is on screen");
        let curve = spot(&s, "curve");
        let at = curve.center();
        s.act(&format!("drag {0},{1} {0},{2}", at.x, at.y, at.y + 3.0 * curve.height() / 36.0));
        assert_eq!(s.app.saved.params.limiter.ceiling_db, -4.2, "-1.23 and 3 dB down, to a tenth");
        let past = spot(&s, "past");
        let at = past.center();
        s.act(&format!("drag {0},{1} {0},{2}", at.x, at.y, at.y + 3.0 * past.height() / 60.0));
        assert_eq!(s.app.saved.params.limiter.ceiling_db, -7.2, "the graph beside it moves it too");
        let at = s.find("Reset").unwrap().center();
        s.act(&format!("click {},{}", at.x, at.y));
        assert!(s.app.saved.params.limiter == Params::default().limiter);
        assert!(s.find("Adds no delay").is_some());
    }
}
