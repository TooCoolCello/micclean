//! The pages that aren't steps of the sound, used with the mouse and the keyboard.

use super::*;
use crate::shot::Shot;

fn shot(page: Page, size: [usize; 2]) -> Shot {
    playing(page, size, Vec::new())
}

fn playing(page: Page, size: [usize; 2], clip: Vec<f32>) -> Shot {
    let devices = Devices { input: "Microphone".into(), output: "CABLE Input".into(), ..Default::default() };
    let mut s = Shot::new(Saved { params: crate::shot::full_rack(), devices, ..Default::default() }, clip, size, true);
    s.app.goto(page);
    s.run(0.3, vec![]);
    s
}

/// Clicks on the row with this title, `left` of the page's right edge.
fn click_in_row(s: &mut Shot, title: &str, left: f32) {
    let row = s.texts().find(|(t, r)| t == title && s.page().contains(r.center())).unwrap_or_else(|| panic!("no {title}")).1;
    let at = Pos2::new(s.page().right() - left, row.center().y);
    s.act(&format!("click {},{}; wait 0.4", at.x, at.y));
}

fn click(s: &mut Shot, text: &str) {
    let at = s.find(text).unwrap_or_else(|| panic!("no {text}")).center();
    s.act(&format!("click {},{}; wait 0.4", at.x, at.y));
}

/// Dragging a gain's slider and typing its number change that gain and nothing else.
#[test]
fn the_gain_cards_set_their_own_gain() {
    fn input(p: &mut Params) -> &mut f32 {
        &mut p.input_gain_db
    }
    fn output(p: &mut Params) -> &mut f32 {
        &mut p.output_gain_db
    }
    for size in [[1320, 820], [720, 520]] {
        for (page, name, gain) in [(Page::Mic, "Input gain", input as fn(&mut Params) -> &mut f32), (Page::Output, "Loudness", output)] {
            let mut s = shot(page, size);
            let before = s.app.saved.params.clone();
            let changed = |s: &Shot| {
                let mut now = s.app.saved.params.clone();
                let value = std::mem::replace(gain(&mut now), *gain(&mut before.clone()));
                assert!(now == before, "{name} changed something else too");
                value
            };
            let row = s.find(name).unwrap();
            let (right, y) = (s.page().right(), row.center().y + 9.0);
            s.act(&format!("drag {},{y} {},{y}", right - 260.0, right - 200.0));
            let dragged = changed(&s);
            assert!(dragged > 5.0, "{name} went to {dragged} dB");
            s.act(&format!("click {},{y}; hold ctrl; key A; hold none; type -6.5; key Enter", right - 100.0));
            assert_eq!(changed(&s), -6.5, "{name} typed");
        }
    }
}

/// In a small window the microphone's controls scroll and its graph stays where it is.
#[test]
fn the_microphones_graph_stays_when_its_controls_scroll() {
    // Something plays, or no time passes and nothing scrolls.
    let mut s = playing(Page::Mic, [720, 520], dsp::tests::read_wav("tests/fixtures/pink.wav"));
    let (graph, card) = (s.find("Last 6 seconds").unwrap(), s.find("Input gain").unwrap());
    s.act(&format!("scroll {},{} -5; wait 0.5", card.center().x, card.center().y));
    assert_eq!(s.find("Last 6 seconds").unwrap(), graph);
    assert!(s.find("After gain").is_some(), "the levels don't come up");
}

/// The overview fits a usual window, and its graph takes what a big one adds.
#[test]
fn the_overview_fills_the_window() {
    for size in [[1320, 820], [2200, 1300]] {
        let s = shot(Page::Overview, size);
        let last = s.find("Discord and OBS").expect("its last card is cut off");
        let left = s.page().bottom() - last.bottom();
        assert!((20.0..70.0).contains(&left), "{left} px under its last card at {size:?}");
    }
}

/// Every button on the Tools page does what it says.
#[test]
fn the_tools_open() {
    for page in [Page::TestMic, Page::Learn, Page::Scope, Page::Setup] {
        let mut s = shot(Page::Tools, [1320, 820]);
        let title = s.app.page_name(page);
        click_in_row(&mut s, &title, 60.0);
        assert_eq!(s.app.page, page);
    }
    let mut s = shot(Page::Tools, [1320, 820]);
    click(&mut s, "Show steps");
    assert!(s.find(os::cable::STEPS[0]).is_some(), "no steps");
    s.act("key Escape; wait 0.3");
    click(&mut s, "Manage");
    assert!(s.find("Save as").is_some() || s.find("Save").is_some(), "no presets");
}

/// Smart setup starts from a button, shows what to do over the page, and Cancel ends it.
#[test]
fn smart_setup_leads_through_and_cancels() {
    let mut s = shot(Page::Tools, [720, 520]);
    click(&mut s, "Start");
    assert!(s.app.calib.is_some() && s.app.shared.lock().unwrap().record.is_some());
    assert!(s.find("Stay quiet for a moment").is_some());
    s.app.calib.as_mut().unwrap().start -= Duration::from_secs_f32(CALIB_QUIET);
    s.run(0.1, vec![]);
    assert!(s.find("Read this out loud").is_some() && s.find(PASSAGE).is_some());
    click(&mut s, "Cancel");
    // An empty recording tells the audio thread to stop.
    assert!(s.app.calib.is_none() && s.app.shared.lock().unwrap().record.as_ref().is_some_and(Vec::is_empty));
}

/// What Smart setup did stands on the overview, and Undo puts every setting back.
#[test]
fn smart_setup_can_be_undone() {
    let mut s = shot(Page::Overview, [1320, 820]);
    let old = s.app.saved.params.clone();
    s.app.smart_undo = Some(old.clone());
    s.app.smart_report = vec!["Input gain went up".into()];
    s.app.saved.params.input_gain_db += 7.0;
    s.run(0.3, vec![]);
    assert!(s.find("Input gain went up").is_some());
    click(&mut s, "Undo");
    assert!(s.app.saved.params == old && s.app.smart_undo.is_none());
}

/// The headline says what the meters say, a problem before anything else.
#[test]
fn the_headline_goes_by_the_level() {
    let mut s = shot(Page::Overview, [1320, 820]);
    let mut says = |voiced, out_peak, muted| {
        (s.app.stats.voiced, s.app.stats.out_peak, s.app.stats.raw_peak) = (voiced, out_peak, -18.0);
        s.app.mute_output = muted;
        let m = s.app.meters.clone();
        s.app.headline(&m).0
    };
    assert_eq!(says(0, 0.0, false), "Ready when you are");
    assert_eq!(says(200, -14.0, false), "Your mic sounds good");
    assert_eq!(says(200, -30.0, false), "You are too quiet");
    assert_eq!(says(200, -3.0, false), "You are too loud");
    assert_eq!(says(200, -14.0, true), "Nobody can hear you");
}

/// The switches behind "Updates" say what the saved settings, which hold the opposite, do.
#[test]
fn the_update_switches_are_behind_updates() {
    let mut s = shot(Page::Settings, [1320, 820]);
    assert!(s.find("Tell me when one is ready").is_none());
    click_in_row(&mut s, "Updates", 56.0);
    for (name, off) in [("Look for updates once a day", 0), ("Tell me when one is ready", 1)] {
        let get = |s: &Shot| [s.app.saved.update_check_off, s.app.saved.update_popup_off];
        assert!(!get(&s)[off]);
        click_in_row(&mut s, name, 60.0);
        assert!(get(&s)[off], "{name}");
    }
}

/// An interface with two inputs: the one with the voice is offered, and each can be picked.
#[test]
fn the_input_with_the_voice_can_be_picked() {
    let mut s = shot(Page::Mic, [1320, 820]);
    assert!(s.find("Input to use").is_none());
    s.app.in_channels = 2;
    s.app.chan_hold[..2].copy_from_slice(&[-60.0, -20.0]);
    s.run(0.1, vec![]);
    click(&mut s, "Use Right");
    assert_eq!(s.app.saved.devices.input_channel, Some(1));
    click(&mut s, "Both");
    assert_eq!(s.app.saved.devices.input_channel, None);
}

/// Record, Learn and the looseness of a match reach the audio side and the settings.
#[test]
fn the_tools_do_their_job() {
    let mut s = shot(Page::TestMic, [720, 520]);
    click(&mut s, "Record");
    let secs = s.app.shared.lock().unwrap().record.as_ref().map(|r| r.len() as f32 / dsp::SR);
    assert_eq!(secs, Some(clips::record_secs(RECORD_SECS) as f32));

    let mut s = shot(Page::Learn, [1320, 820]);
    click(&mut s, "Name, like keyboard");
    s.act("type Fan; wait 0.1");
    click(&mut s, "Learn (5 s)");
    assert!(s.app.pending_noise_name == "Fan" && s.app.shared.lock().unwrap().learn.is_some());
    let row = s.find("Looseness").unwrap();
    let (right, y) = (s.page().right(), row.center().y + 9.0);
    s.act(&format!("drag {},{y} {},{y}", right - 260.0, right - 160.0));
    assert!(s.app.saved.params.learn_match > 6.0);
}

/// Reset asks first, resets the sound and nothing else, and can be undone.
#[test]
fn a_reset_can_be_undone() {
    let mut s = shot(Page::Settings, [1320, 1300]);
    let old = s.app.saved.params.clone();
    click(&mut s, "Reset");
    click(&mut s, "Cancel");
    assert!(s.app.saved.params == old);
    click(&mut s, "Reset");
    click(&mut s, "Reset everything");
    assert!(s.app.saved.params == Params::default() && s.app.saved.devices.input == "Microphone");
    click(&mut s, "Undo");
    assert!(s.app.saved.params == old);
}

#[test]
fn the_look_and_the_plugin_folders_can_be_changed() {
    let mut s = shot(Page::Settings, [1320, 1300]);
    click(&mut s, "Mint");
    click(&mut s, "Light");
    assert!(s.app.saved.accent == ui::Accent::Mint && s.app.saved.theme == egui::ThemePreference::Light);
    if plugins::SUPPORTED {
        s.app.saved.plugin_dirs = vec!["C:/My plugins".into()];
        click(&mut s, "Plugin folders");
        click_in_row(&mut s, "C:/My plugins", 60.0);
        assert!(s.app.saved.plugin_dirs.is_empty());
    }
}

/// The tray's window mutes, stops your own voice in your ears, and sets the loudness.
#[test]
fn the_trays_buttons_work() {
    let mut s = shot(Page::Overview, [tray::SIZE.x as usize, tray::SIZE.y as usize]);
    s.tray = true;
    s.app.saved.devices.monitor = Some("Headphones".into());
    s.run(0.2, vec![]);
    click(&mut s, "Mute");
    assert!(s.app.mute_output && s.find("Unmute").is_some());
    click(&mut s, "Hear myself");
    assert!(s.app.saved.devices.monitor.is_none());
    let y = s.find("Loudness").unwrap().center().y;
    s.act(&format!("drag 150,{y} 200,{y}"));
    assert!(s.app.saved.params.output_gain_db > 5.0);
}

/// Its boxes count whichever button is pressed, and Later doesn't ask again for that version.
#[test]
fn the_update_window_asks_once() {
    let mut s = shot(Page::Overview, [720, 520]);
    s.app.updater.set(update::State::Available(update::Release::sample("9.9.9")));
    s.app.update_prompt = true;
    s.run(0.2, vec![]);
    assert!(s.find("Tacet 9.9.9 is available").is_some());
    click(&mut s, "Don't show this again");
    click(&mut s, "Later");
    assert!(s.app.saved.update_popup_off && !s.app.update_prompt && s.app.update_dismissed.as_deref() == Some("9.9.9"));
}
