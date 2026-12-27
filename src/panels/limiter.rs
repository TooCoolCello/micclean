//! The clip guard's meters and controls.

use super::gate::{Plot, db, delay_line, pull};
use super::{Cx, bays, knobs, switch};
use crate::dsp::{Limiter, SR, limit_curve_db};
use crate::graphs;
use crate::ui::{self, Knob, KnobSize};
use eframe::egui::{self, Align, CursorIcon, Layout, Pos2, Rangef, RichText, Vec2};

pub fn show(ui: &mut egui::Ui, l: &mut Limiter, cx: &mut Cx) {
    let (p, m) = (ui::pal(ui), cx.m);
    let what = "Turns down only the peaks that would go over the ceiling. It can't be switched off, on purpose: even in Bypass nothing you send can clip.";
    ui.label(RichText::new(what).color(p.text_mu));
    ui.add_space(8.0);

    let w = ui.available_width();
    let wide = w >= 760.0;
    let layout = if wide { Layout::left_to_right(Align::TOP) } else { Layout::top_down(Align::LEFT) };
    ui.allocate_ui_with_layout(Vec2::new(w, 0.0), layout, |ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        curve(ui, l, cx, Vec2::new(if wide { 230.0 } else { w }, 190.0));
        ui.vertical(|ui| {
            let peak = if m.out_db <= -59.0 { "−∞ dB".into() } else { db(m.out_db) };
            graphs::meter_row(ui, "Peak out", m.out_db, -60.0, 0.0, Some(l.ceiling_db), p.accent, &peak);
            let down = if m.lim_db < 0.05 { "0.0 dB".into() } else { db(-m.lim_db) };
            graphs::meter_row(ui, "Turned down", m.lim_db, 0.0, 12.0, None, p.warn, &down);
            cx.trace.graph(ui, 98.0, -36.0, 12.0, Some(l.ceiling_db));
        });
    });
    ui.add_space(8.0);

    let d = Limiter::default();
    bays(ui, &[("Ceiling", 324.0), ("How it moves", 440.0)], |ui, i| match i {
        0 => {
            knobs(ui, |ui| {
                Knob::new("Ceiling", &mut l.ceiling_db, -12.0, 0.0, 0.1, d.ceiling_db, "dB")
                    .size(KnobSize::Large)
                    .decimals(2)
                    .show(ui)
                    .on_hover_text("No sample you send is over this. Around −1 leaves room for apps that compress the sound again.");
                Knob::new("Soft", &mut l.soft, 0.0, 1.0, 0.05, d.soft, "%")
                    .size(KnobSize::Small)
                    .percent()
                    .show(ui)
                    .on_hover_text("Rounds off the last few dB under the ceiling, so it starts sooner and gentler. At 0 it leaves everything under the ceiling alone.");
                switch(ui, &mut l.true_peak, "True peak (+0.33 ms)")
                    .on_hover_text("Also catches peaks between the samples, that only show up when the sound is played. Its delay is part of the lookahead once that's 0.33 ms or more.");
            });
        }
        _ => {
            knobs(ui, |ui| {
                Knob::new("Release", &mut l.release_ms, 1.0, 1000.0, 1.0, d.release_ms, "ms")
                    .size(KnobSize::Large)
                    .log()
                    .show(ui)
                    .on_hover_text("How long it takes to let go after a peak. Too short sounds rough, too long makes a loud word duck the next.");
                Knob::new("Lookahead", &mut l.lookahead_ms, 0.0, 5.0, 0.1, d.lookahead_ms, "ms")
                    .size(KnobSize::Small)
                    .show(ui)
                    .on_hover_text("Sees a peak coming this long before, so it can turn down smoothly instead of at once. Delays your voice by as much.");
                switch(ui, &mut l.auto_release, "Auto release")
                    .on_hover_text("The release follows the sound: quick after a single peak, up to 6 times slower while it's loud for long.");
            });
            delay_line(ui, l.delay() as f32 * 1000.0 / SR);
        }
    });
    ui.horizontal(|ui| {
        if ui::icon_button(ui, *l != d, ui::icon::REFRESH, "Reset").on_hover_text("Puts these controls back to how they came").clicked() {
            *l = d;
        }
        let hint = "Works on every word? Turn Loudness down in the top strip or on the Output tab.";
        ui.add(egui::Label::new(RichText::new(hint).small().color(p.text2)).wrap());
    });
}

/// Peaks in to peaks out, with the ceiling to drag up and down.
fn curve(ui: &mut egui::Ui, l: &mut Limiter, cx: &Cx, size: Vec2) {
    let (p, m) = (ui::pal(ui), cx.m);
    let (x, y) = (Rangef::new(-24.0, 12.0), Rangef::new(-24.0, 6.0));
    let (plot, resp) = Plot::show(ui, size, x, y, 6.0, true, &[l.ceiling_db, l.soft], |i| limit_curve_db(l, i));
    pull(ui, &resp, |v| -v.y, y.span() / size.y, &mut l.ceiling_db, -12.0, 0.0);
    let at = plot.at(0.0, l.ceiling_db).y;
    plot.dashes(ui, [Pos2::new(plot.rect.left(), at), Pos2::new(plot.rect.right(), at)], p.warn, resp.hovered() || resp.dragged());
    plot.legend(ui, &[(format!("ceiling {:.2} dB", l.ceiling_db).replace('-', "−"), p.warn)]);
    if m.out_db + m.lim_db > x.min {
        plot.dot(ui, m.out_db + m.lim_db, m.out_db, if m.lim_db > 0.1 { p.warn } else { p.good });
    }
    resp.on_hover_cursor(CursorIcon::ResizeVertical);
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests::{loaded, looking_changes_nothing, open};
    use super::*;
    use crate::{Tab, dsp::Params};

    #[test]
    fn looking_at_the_clip_guard_changes_nothing() {
        looking_changes_nothing(Tab::Protect, 0, loaded(), "ceiling ");
    }

    #[test]
    fn the_ceiling_moves_by_as_far_as_the_mouse_and_reset_brings_it_back() {
        let mut s = open(Tab::Protect, 0, loaded(), Vec::new(), [1320, 1000]);
        assert!(s.find("Adds 1.2 ms").is_some(), "the delay is on screen");
        let at = s.find("ceiling ").unwrap().center() + Vec2::new(0.0, 60.0);
        // 30 dB over 190 points.
        s.act(&format!("drag {0},{1} {0},{2}", at.x, at.y, at.y + 19.0));
        assert_eq!(s.app.saved.params.limiter.ceiling_db, -4.2, "-1.23 and 3 dB down, to a tenth");
        let at = s.find("Reset").unwrap().center();
        s.act(&format!("click {},{}", at.x, at.y));
        assert!(s.app.saved.params.limiter == Params::default().limiter);
        assert!(s.find("Adds no delay").is_some());
    }
}
