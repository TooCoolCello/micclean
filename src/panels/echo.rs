//! What the echo canceller hears and does.

use super::Trace;
use super::graph::{self, Past};
use crate::dsp::Meters;
use crate::ui::Mark;
use eframe::egui::{self, Sense};

/// Your speakers and your mic over the last seconds. `on`: it runs, so its numbers are live.
pub fn show(ui: &mut egui::Ui, m: &Meters, trace: &Trace, on: bool) {
    let room = graph::room(ui);
    let past = Past::new(room, trace, -60.0, 0.0, 0.0);
    let painter = past.paint(ui);
    let speakers = graph::before_after(ui, on).0;
    let mic = graph::acts(ui, on);
    past.fill(&painter, |h| h.level, speakers);
    past.line(&painter, |h| h.after, mic);
    ui.interact(past.plot, ui.scope_id().with("echo"), Sense::hover())
        .on_hover_text("How loud your speakers play, and your mic with their sound already taken out. While only they play, the line should stay low.");

    let live = |v: Option<String>, none: &str| if on { v.unwrap_or(none.into()) } else { "−".into() };
    graph::legend(
        ui,
        &[(Mark::Fill, speakers, "Your speakers"), (Mark::Line, mic, "Your mic")],
        &[
            ("Playing now", 44.0, live((m.echo_ref_db > -100.0).then(|| format!("{} dB", graph::signed(m.echo_ref_db, 0))), "Nothing")),
            ("Echo removed", 54.0, live(m.echo_erle_db.map(|db| format!("{} dB", graph::signed(-db, 0))), "Listening")),
            ("Delay of your speakers", 58.0, live(m.echo_delay_ms.map(|ms| format!("{ms} ms")), "Unknown")),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests::{all_in_reach, open};
    use super::super::tone::tests::at;
    use crate::{Page, audio, dsp};

    #[test]
    fn it_shows_your_speakers_and_what_it_takes_out() {
        let mut s = open(Page::Echo, dsp::Params::default(), dsp::tests::read_wav("tests/fixtures/pink.wav"), [1320, 820]);
        let click = |p: eframe::egui::Pos2| format!("click {},{}", p.x, p.y);
        s.act(&click(at(&s, "Turn on")));
        assert_eq!(s.app.saved.devices.echo_ref.as_deref(), Some(audio::EVERYTHING));
        // As audio.rs would measure them, which no test runs.
        let m = &mut s.chain.meters;
        (m.echo_ref_db, m.echo_erle_db, m.echo_delay_ms) = (-20.4, None, None);
        s.run(0.1, vec![]);
        assert!(s.find("Listening").is_some() && s.find("Unknown").is_some(), "nothing found yet");
        let m = &mut s.chain.meters;
        (m.echo_ref_db, m.echo_erle_db, m.echo_delay_ms) = (-20.4, Some(24.0), Some(46));
        s.run(0.1, vec![]);
        for text in ["−20 dB", "−24 dB", "46 ms"] {
            assert!(s.find(text).is_some(), "{text}");
        }

        s.act(&click(at(&s, "Everything you hear (")));
        s.act(&click(at(&s, "Headphones")));
        assert_eq!(s.app.saved.devices.echo_ref.as_deref(), Some("Headphones"));
    }

    #[test]
    fn it_fits_a_small_window() {
        all_in_reach(Page::Echo, &["Your speakers", "Your mic", "Playing now", "Delay of your speakers", "What plays on your speakers", "Refresh", "When to use it"]);
    }
}
