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
        for (page, name, gain) in [(Page::Mic, "Input gain", input as fn(&mut Params) -> &mut f32), (Page::Output, "Loudness for others", output)] {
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
        let last = s.find("Set up Discord or OBS").expect("its last card is cut off");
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

/// A click beside its window isn't Cancel: not the second one of a double-click on Start, and not
/// one on the title bar. Escape is.
#[test]
fn smart_setup_outlives_a_click_beside_it() {
    let mut s = shot(Page::Tools, [1320, 820]);
    let at = s.find("Start").unwrap().center();
    s.act(&format!("click {},{}; wait 0.1; click {},{}; wait 0.4", at.x, at.y, at.x, at.y));
    assert!(s.app.calib.is_some(), "the second click of Start ended it");
    for (x, y) in [(600, 16), (60, 400), (1300, 700)] {
        s.act(&format!("click {x},{y}; wait 0.4"));
        assert!(s.app.calib.is_some() && s.find("Cancel").is_some(), "a click at {x},{y} ended it");
    }
    s.act("key Escape; wait 0.4");
    assert!(s.app.calib.is_none());
}

/// Smart setup as it stands once you've read for `reading` seconds and it saw `looks` of your voice.
fn read_for(s: &mut Shot, reading: f32, looks: usize, word: usize) {
    s.app.start_smart();
    let c = s.app.calib.as_mut().unwrap();
    for at in [&mut c.start, &mut c.moved, &mut c.heard] {
        *at -= Duration::from_secs_f32(CALIB_QUIET + reading);
    }
    (c.quiet, c.talk) = (smart::tests::quiet(-70.0), vec![smart::tests::take(-26.0, -20.0, -40.0); looks]);
    c.fake = Some(word);
    s.app.smart_step();
}

/// Its recording comes back, and it says how it went.
fn finish(s: &mut Shot) {
    assert!(std::mem::take(&mut s.app.shared.lock().unwrap().record_done), "the recording isn't asked for");
    s.app.shared.lock().unwrap().recorded = Some(vec![0.0; dsp::SR as usize]);
    s.app.sync(1.0);
    s.app.smart_step();
    s.run(0.4, vec![]);
}

/// It ends half a second after the last word, without it once it can't follow you, never before
/// there's enough to go by, and at the latest after 30 s.
#[test]
fn smart_setup_ends_when_you_have_read_it() {
    let all = PASSAGE.split_whitespace().count();
    // Seconds of reading, looks at your voice, words read: it ends now, or half a second on.
    for (reading, looks, word, now, soon) in [
        (12.0, 300, all, false, true),
        (12.0, 300, all - 1, false, false),
        (8.0, 300, all, false, false), // too short
        (12.0, 150, all, false, false), // hardly any voice
        (14.5, 300, 0, false, false),
        (15.1, 300, 0, true, true), // can't follow you
        (15.1, 300, 20, false, false), // still follows you
        (15.1, 150, 0, false, false),
        (29.0, 0, all, false, false),
        (30.1, 0, 0, true, true),
    ] {
        let mut s = shot(Page::Overview, [720, 520]);
        read_for(&mut s, reading, looks, word);
        let case = format!("{reading} s, {looks} looks, word {word}");
        assert_eq!(s.app.calib.as_ref().unwrap().ending.is_some(), now, "{case}");
        let c = s.app.calib.as_mut().unwrap();
        c.read = c.read.map(|at| at - Duration::from_millis(500));
        s.app.smart_step();
        assert_eq!(s.app.calib.as_ref().unwrap().ending.is_some(), soon, "{case}, half a second on");
    }
}

/// The recording's sound gets to what follows you, from the start of Smart setup on.
#[test]
fn smart_setup_hears_the_mic() {
    use ringbuf::traits::{Producer, Split};
    let mut s = shot(Page::Overview, [720, 520]);
    let (mut mic, tap) = ringbuf::HeapRb::<f32>::new(1000).split();
    s.app.shared.lock().unwrap().tap = Some(tap);
    mic.push_slice(&[0.5; 1000]); // a test recording from before
    s.app.start_smart();
    for part in [[0.1; 480], [0.2; 480]] {
        mic.push_slice(&part);
        s.app.sync(1.0);
    }
    assert_eq!(s.app.calib.as_ref().unwrap().sound, [[0.1; 480], [0.2; 480]].concat());
    s.app.smart_step();
    assert!(s.app.calib.as_ref().unwrap().sound.is_empty());
}

/// A real voice from the recording's sound marks the words in the window, and the last one ends it.
#[test]
fn smart_setup_follows_a_voice() {
    let mut s = shot(Page::Overview, [720, 520]);
    s.app.start_smart();
    s.app.calib.as_mut().unwrap().start -= Duration::from_secs_f32(CALIB_QUIET);
    let mut seen = Vec::new();
    // What the audio thread hands over in a tenth of a second.
    for part in dsp::tests::read_wav("tests/fixtures/reading.wav").chunks(1600) {
        let c = s.app.calib.as_mut().unwrap();
        c.sound.extend(part.iter().flat_map(|x| [x * 0.1; 3]));
        s.app.smart_step();
        seen.push(s.app.calib.as_ref().unwrap().word);
    }
    s.app.calib.as_mut().unwrap().sound = vec![0.0; dsp::SR as usize];
    s.app.smart_step();
    let c = s.app.calib.as_mut().unwrap();
    assert!(seen.is_sorted() && seen[seen.len() / 2] > 10, "{seen:?}");
    assert_eq!((c.word, c.read.is_some()), (PASSAGE.split_whitespace().count(), true), "{seen:?}");
    // Read in twelve seconds, with enough of the voice seen: it's over half a second on.
    c.talk = vec![smart::tests::take(-26.0, -20.0, -40.0); 300];
    c.start -= Duration::from_secs(12);
    c.read = c.read.map(|at| at - Duration::from_millis(500));
    s.app.smart_step();
    assert!(s.app.calib.as_ref().unwrap().ending.is_some());
}

/// It asks whether to keep the setup after it worked, also when nothing had to change, and not
/// after it failed or was cancelled. Esc is "Not now".
#[test]
fn smart_setup_asks_once_it_worked() {
    let asks = "Save this setup?";
    let mut s = shot(Page::Tools, [720, 520]);
    for run in ["first", "again", "nothing left"] {
        read_for(&mut s, 16.0, 300, 0);
        finish(&mut s);
        assert!(s.app.calib.is_none() && s.app.smart_undo.is_some() && s.find(asks).is_some(), "{run}");
        assert!(!s.app.may_update(), "no update under the question");
        assert_eq!(s.find("Your settings already suit your voice. Nothing changed.").is_some(), run == "nothing left", "{:?}", s.app.smart_report);
        s.act("key Escape; wait 0.4");
        assert!(s.find(asks).is_none() && s.app.saved.presets.iter().all(|p| !p.whole), "{run}");
    }
    let mut s = shot(Page::Overview, [720, 520]);
    read_for(&mut s, 30.1, 10, 0);
    finish(&mut s);
    assert!(s.app.calib.is_none() && s.app.smart_report.len() == 1 && s.app.smart_undo.is_none());
    assert!(s.find(asks).is_none() && s.find("Save...").is_none(), "asks after it failed");
    read_for(&mut s, 5.0, 100, 9);
    s.run(0.2, vec![]);
    s.act("key Escape; wait 0.4");
    assert!(s.app.calib.is_none() && s.find(asks).is_none(), "asks after Cancel");
}

/// A failed run after a good one says so, and doesn't offer the good one's Undo as its own.
#[test]
fn smart_setup_that_fails_says_only_that() {
    let mut s = shot(Page::Overview, [720, 520]);
    s.state("tuned");
    read_for(&mut s, 30.1, 10, 0);
    finish(&mut s);
    assert!(s.app.smart_report.len() == 1 && s.app.smart_undo.is_none());
    assert!(s.find("What Smart setup did").is_none() && s.find("Undo").is_none());
}

/// Asked again later, the question doesn't pass off what you changed since as Smart setup's.
#[test]
fn the_question_can_come_later() {
    let mut s = shot(Page::Overview, [720, 520]);
    s.state("tuned");
    s.app.saved.params.input_gain_db += 3.0;
    s.run(0.2, vec![]);
    click(&mut s, "Save...");
    assert!(s.find("Save this setup?").is_some());
    assert!(s.find("1 step is different from before Smart setup.").is_some());
}

/// "My default" is one preset, first in the list. A new one gets a free name, and says so when it
/// takes another's place.
#[test]
fn smart_setup_can_be_saved() {
    let mut s = shot(Page::Overview, [720, 520]);
    s.app.saved.presets = starter_presets(&Params::default());
    let others = s.app.saved.presets.len();
    for gain in [3.0, 5.0] {
        s.app.saved.params.input_gain_db = gain;
        s.state("tuned");
        s.run(0.2, vec![]);
        click(&mut s, "Save...");
        assert_eq!(s.find("Saving as your default").is_some(), gain == 5.0, "says what it replaces");
        click(&mut s, "Save as my default");
        let list = &s.app.saved.presets;
        assert!(list.len() == others + 1 && list[0].name == MY_DEFAULT && list[0].whole);
        assert!(list[0].params.input_gain_db == gain && s.app.saved.last_preset == MY_DEFAULT && !s.app.ask_save);
    }
    let replaces = "Replaces the preset of the same name";
    for name in ["Smart setup", "Smart setup 2"] {
        click(&mut s, "Save...");
        click(&mut s, "Save as a new preset");
        assert!(s.app.preset_edit.as_ref().is_some_and(|(_, n)| n == name) && s.find(replaces).is_none());
        s.act("key Enter; wait 0.4");
        assert!(s.app.saved.presets.last().is_some_and(|p| p.name == name && p.whole));
    }
    click(&mut s, "Save...");
    click(&mut s, "Save as a new preset");
    s.act("hold ctrl; key A; hold none; type Smart setup; wait 0.2");
    assert!(s.find(replaces).is_some());
    click(&mut s, "Cancel");
    assert_eq!(s.app.saved.presets.len(), others + 3);
}

/// The text is there whole and big in every window, at every word, and nothing moves as you read.
#[test]
fn the_text_to_read_fits() {
    for (size, easy, height) in [([1320, 820], false, 5.0 * 26.0), ([720, 520], false, 5.0 * 26.0), ([440, 620], true, 7.0 * 22.0), ([440, 480], true, 6.0 * 20.0)] {
        let mut s = shot(Page::Overview, size);
        s.app.saved.devices.input = "Microphone (Some Maker USB Studio Microphone Model 1234 Pro)".into();
        s.app.saved.easy = easy;
        s.app.start_smart();
        s.run(0.4, vec![]);
        let cancel = s.find("Cancel").unwrap();
        s.app.calib = None;
        let mut before = None;
        for word in 0..=PASSAGE.split_whitespace().count() {
            read_for(&mut s, 4.0, 0, word);
            s.run(if word == 0 { 0.4 } else { 0.05 }, vec![]);
            // Shot only lists text that nothing cuts off.
            let text = s.find(PASSAGE).unwrap_or_else(|| panic!("cut off at {size:?}"));
            assert!(s.ctx.content_rect().contains_rect(text) && text.height() > height, "{text:?} at {size:?}");
            // The line under a word may stand out a little.
            assert!(before.get_or_insert(text).expand(6.0).contains_rect(text), "moves at word {word}, {size:?}");
            assert_eq!(s.find("Cancel").unwrap(), cancel, "word {word}, {size:?}");
            assert_eq!(s.find("We can't hear you").is_some(), word == 0, "word {word}, {size:?}");
        }
    }
}

/// What Smart setup did stands on the pages it starts from, whole, and Undo puts every setting back.
#[test]
fn smart_setup_can_be_undone() {
    let line = "Input gain went up. ".repeat(12);
    for page in [Page::Overview, Page::Tools, Page::Setup] {
        for size in [[1320, 820], [720, 520]] {
            // Something plays, or no time passes and nothing scrolls.
            let mut s = playing(page, size, dsp::tests::read_wav("tests/fixtures/pink.wav"));
            let old = s.app.saved.params.clone();
            s.app.smart_undo = Some(old.clone());
            s.app.smart_report = vec![line.trim().into()];
            s.app.saved.params.input_gain_db += 7.0;
            // As if it just ran: the page scrolls to its notes.
            s.ctx.data_mut(|d| d.insert_temp(egui::Id::unique(overview::SMART_RAN), true));
            s.run(1.0, vec![]);
            let said = s.find(line.trim()).unwrap_or_else(|| panic!("no notes on {page:?}"));
            assert!(s.page().contains_rect(said), "{said:?} on {page:?} at {size:?}");
            click(&mut s, "Undo");
            assert!(s.app.saved.params == old && s.app.smart_undo.is_none());
        }
    }
}

#[test]
fn levels_have_no_minus_zero() {
    assert_eq!([level_text(-0.3), level_text(-12.4)], ["0 dB", "−12 dB"]);
}

/// The headline says what the meters say, a problem before anything else.
#[test]
fn the_headline_goes_by_the_level() {
    let mut s = shot(Page::Overview, [1320, 820]);
    let mut says = |voiced, out_peak, muted| {
        (s.app.stats.voiced, s.app.stats.out_peak, s.app.stats.raw_peak) = (voiced, out_peak, -18.0);
        s.app.saved.muted = muted;
        let m = s.app.meters.clone();
        s.app.headline(&m).0
    };
    assert_eq!(says(0, 0.0, false), "Ready when you are");
    assert_eq!(says(200, -14.0, false), "Your mic sounds good");
    assert_eq!(says(200, -22.0, false), "You are a little quiet");
    assert_eq!(says(200, -30.0, false), "You are too quiet");
    assert_eq!(says(200, -3.0, false), "You are too loud");
    assert_eq!(says(200, -14.0, true), "Nobody can hear you");
}

/// Bypass measures nothing, so the numbers from before it are gone.
#[test]
fn bypass_hides_the_old_numbers() {
    let mut s = shot(Page::Overview, [1320, 820]);
    s.app.saved.params.bypass = true;
    (s.app.stats.voiced, s.app.stats.out_peak) = (200, -14.0);
    s.run(0.2, vec![]);
    assert!(s.find("Not measured in Bypass").is_some() && s.find("On target").is_none() && s.find("−14 dB").is_none());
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
    s.app.saved.hidden_plugin_dirs = vec!["C:/VST".into()];
    click(&mut s, "Reset");
    click(&mut s, "Reset");
    assert!(s.app.saved.params == Params::default() && s.app.saved.devices.input == "Microphone");
    assert!(s.app.saved.hidden_plugin_dirs.len() == 1, "the plugin folders aren't part of the sound");
    click(&mut s, "Undo");
    assert!(s.app.saved.params == old);
}

/// A double click on Reset is no answer to its question.
#[test]
fn a_double_click_resets_nothing() {
    let mut s = shot(Page::Settings, [1320, 1300]);
    let old = s.app.saved.params.clone();
    let at = s.find("Reset").unwrap().center();
    s.act(&format!("click {0},{1}; wait 0.1; click {0},{1}; wait 0.4", at.x, at.y));
    assert!(s.app.saved.params == old && !s.app.reset_armed);
}

/// What the settings page has to say is on it in the smallest window too, and in reach of the eye.
#[test]
fn the_settings_say_what_they_did() {
    for size in [[1320, 820], [720, 520]] {
        let mut s = shot(Page::Settings, size);
        let row = s.find("Theme").unwrap();
        s.app.settings_toast(ui::Severity::Warning, "This isn't a settings file");
        s.run(0.3, vec![]);
        let msg = s.find("This isn't a settings file").unwrap_or_else(|| panic!("nothing said at {size:?}"));
        assert!(s.page().contains_rect(msg) && s.find("Theme").unwrap() == row, "{msg:?} at {size:?}");
        // Setup can turn starting by itself on too, so it says when that failed. Close stays free.
        s.app.goto(Page::Setup);
        s.run(0.3, vec![]);
        let (msg, close) = (s.find("This isn't a settings file").expect("nothing said on Setup"), s.find("Close").unwrap());
        assert!(s.page().contains_rect(msg) && msg.right() < close.left() - 12.0, "{msg:?} and {close:?} at {size:?}");
    }
}

/// The licenses' lines fit the dialog, and no word is lost.
#[test]
fn the_licenses_are_broken_at_spaces() {
    let lines = settings::wrapped(NOTICES);
    assert!(lines.iter().all(|l| l.chars().count() <= 80));
    assert!(lines.iter().flat_map(|l| l.split_whitespace()).eq(NOTICES.split_whitespace()));
}

#[test]
fn the_look_and_the_plugin_folders_can_be_changed() {
    let mut s = shot(Page::Settings, [1320, 1300]);
    click(&mut s, "Graphite");
    click(&mut s, "Light");
    assert!(s.app.saved.accent_color == ui::Accent::Graphite && s.app.saved.theme == egui::ThemePreference::Light);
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
    let (open, quit) = (s.find("Open Tacet").unwrap(), s.find("Quit").unwrap());
    assert!(quit.top() - open.top() > 28.0, "Quit lies over Open Tacet");
    click(&mut s, "Mute");
    assert!(s.app.saved.muted && s.find("Unmute").is_some());
    let push = |s: &mut Shot, name: &str| {
        let y = s.find(name).unwrap().center().y;
        s.act(&format!("drag 200,{y} 220,{y}"));
        let (h, others) = (&s.app.saved.hear, s.app.saved.params.output_gain_db);
        [h.raw_db, h.clean_db, others].map(|db| db > 5.0)
    };
    click(&mut s, "Raw");
    assert!(s.app.saved.hear.raw);
    assert_eq!(push(&mut s, "Your volume"), [true, false, false]);
    assert_eq!(push(&mut s, "Loudness for others"), [true, false, true]);
    click(&mut s, "Hear myself");
    assert!(!s.app.hears());
    // Off, there is nothing to pick, and nothing moved: the same place turns it on again.
    click(&mut s, "Cleaned");
    assert!(s.app.saved.hear.raw);
    click(&mut s, "Hear myself");
    assert_eq!(s.app.saved.devices.monitor.as_deref(), Some("Headphones"));
}

/// What you hear is set apart from what the others get.
#[test]
fn the_output_pages_two_sections() {
    let mut s = shot(Page::Output, [1320, 820]);
    s.app.outputs.push("Speakers".into());
    let params = s.app.saved.params.clone();
    click_in_row(&mut s, "Hear myself", 40.0);
    assert!(s.app.hears_clean());
    // Another device, off and on.
    for device in ["Headphones", "Speakers"] {
        click_in_row(&mut s, "Hear myself", 200.0);
        click(&mut s, device);
        assert_eq!((s.app.hears(), s.app.hear_on().map(|d| &**d)), (device == "Headphones", Some(device)));
        click_in_row(&mut s, "Hear myself", 40.0);
    }
    s.app.hearing.delay = Some(3.4);
    click(&mut s, "Raw");
    assert!(s.app.hears() && s.app.saved.hear.raw && s.find("3 ms").is_some());
    let (x, y) = (s.page().right() - 260.0, s.find("Your volume").unwrap().center().y + 9.0);
    s.act(&format!("drag {x},{y} {},{y}", x + 40.0));
    assert!(s.app.saved.hear.raw_db > 5.0 && s.app.saved.hear.clean_db == 0.0);
    assert!(s.app.saved.params == params, "the others got something of it");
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

/// Scrolls the page down until this is on it.
fn reach(s: &mut Shot, text: &str) {
    let (x, y) = (s.page().left() + 80.0, s.page().bottom() - 40.0);
    for _ in 0..30 {
        if s.find(text).is_some() {
            return;
        }
        s.act(&format!("scroll {x},{y} -1; wait 0.2"));
    }
    panic!("no {text}");
}

fn press(s: &mut Shot, text: &str) {
    reach(s, text);
    click(s, text);
}

fn hearing(state: &str, size: [usize; 2]) -> Shot {
    let mut s = playing(Page::Output, size, dsp::tests::read_wav("tests/fixtures/pink.wav"));
    s.hear(state);
    s.run(0.2, vec![]);
    s
}

/// What the faster way's button does in each state, on the Output page and in the bar's flyout.
#[test]
fn the_faster_way_takes_a_click() {
    use hear::{Way, Went};
    for (state, button) in [("offer", "Try the faster way"), ("offer_steps", "Try the faster way"), ("trying", "Stop"), ("failed", "Try again"), ("waits", "Try again")] {
        for size in [[1320, 820], [720, 520]] {
            for flyout in [false, true] {
                let mut s = hearing(state, size);
                let before = s.app.saved.hear.fast.clone();
                if flyout {
                    // In sight at once, also in a low window.
                    open_hear(&mut s, size);
                    assert!(s.app.saved.hear.fast == before, "taken without a click");
                    click(&mut s, button);
                } else {
                    press(&mut s, button);
                }
                let fast = s.app.fast_here().unwrap_or_else(|| panic!("{state}, {size:?}, flyout {flyout}: nothing came of it"));
                assert!(if state == "trying" { matches!(fast.went, Went::Badly(_)) } else { fast.went == Went::Trying }, "{state}: {:?}", fast.went);
                assert_eq!(fast.way == Way::Steps, state == "offer_steps");
            }
        }
    }
}

/// Opens the bar's flyout with Hear myself in it.
fn open_hear(s: &mut Shot, size: [usize; 2]) {
    let opens = if size[0] == 720 { icon::MORE } else { icon::CHEVRON_DOWN };
    let at = s.texts().find(|t| t.0.ends_with(opens) && t.1.top() > size[1] as f32 - 64.0).expect("no arrow").1.center();
    s.act(&format!("click {},{}; wait 0.3", at.x, at.y));
}

/// Hear myself's switch in the bar's flyout stays under the pointer: a second click at the same
/// place turns it off again, whatever the first one brought into view.
#[test]
fn the_flyouts_switch_stays_under_the_pointer() {
    // In a low window an offer doesn't fit above it, and the flyout scrolls.
    for (size, states) in [([1320, 820], &["clean", "raw", "offer", "failed", "blip", "well", "apart"][..]), ([720, 520], &["clean", "raw"])] {
        for state in states {
            let mut s = hearing(state, size);
            s.app.set_hear(false);
            s.run(0.2, vec![]);
            open_hear(&mut s, size);
            // The flyout is painted last.
            let last = |s: &Shot, text: &str| s.texts().filter(|t| t.0 == text).last().unwrap().1;
            let (at, raw) = (last(&s, "Hear myself"), s.app.saved.hear.raw);
            let x = last(&s, "Change").center().x;
            for on in [true, false] {
                s.act(&format!("click {x},{}; wait 0.6", at.center().y));
                assert_eq!((s.app.hears(), s.app.saved.hear.raw), (on, raw), "{state} at {size:?}");
                assert_eq!(last(&s, "Hear myself"), at, "{state} at {size:?}, on: {on}");
            }
        }
    }
}

/// Stop pressed twice in a hurry stops it: the second press isn't a try again.
#[test]
fn a_double_click_on_stop_stops() {
    let mut s = hearing("trying", [1320, 1000]);
    reach(&mut s, "Stop");
    let at = s.find("Stop").unwrap().center();
    s.act(&format!("dclick {},{}; wait 0.4", at.x, at.y));
    assert!(matches!(s.app.fast_here().unwrap().went, hear::Went::Badly(_)));
}

/// By hand, Raw takes the way that was picked, only after Use this, and gives it up again.
#[test]
fn the_way_raw_goes_by_hand() {
    use hear::{Way, Went};
    const OPEN: &str = "Set it up by hand";
    let mut s = hearing("hand", [1320, 820]);
    reach(&mut s, OPEN);
    assert!(s.find("Turn your speakers down first").is_none(), "it starts open");
    press(&mut s, OPEN);
    press(&mut s, "Use this");
    assert_eq!(s.app.fast_here().unwrap().went, Went::Well { blip: false }, "it's what is used already");
    for (now, then) in [("2: Analogue 2", "4: Analogue 4"), ("3: Output 3", "1: Output 1"), ("Automatic", "64 samples")] {
        press(&mut s, now);
        click(&mut s, then);
    }
    assert_eq!(s.app.fast_here().unwrap().went, Went::Well { blip: false }, "taken before Use this");
    press(&mut s, "Use this");
    let fast = s.app.fast_here().unwrap().clone();
    assert_eq!(fast.went, Went::Trying);
    assert_eq!(fast.way, Way::Driver { id: "{1}".into(), name: "Interface USB ASIO Driver".into(), picks: Some([3, 0, 3]), size: Some(64) });
    // Windows stays until it's asked for again, Automatic looks anew.
    for (now, then) in [("Interface USB ASIO Driver", "Windows"), ("Windows", "Automatic")] {
        s.act(&format!("scroll {},400 40; wait 0.3", s.page().left() + 80.0));
        reach(&mut s, "Way");
        click(&mut s, now);
        click(&mut s, then);
        assert_eq!(s.app.fast_here().map(|f| matches!(f.went, Went::Badly(_))), (then == "Windows").then_some(true));
    }

    let mut s = hearing("refused", [1320, 820]);
    press(&mut s, OPEN);
    reach(&mut s, "The driver didn't start.");
    press(&mut s, "Ask again");
    assert!(s.find("The driver didn't start.").is_none(), "it wasn't asked again");

    let mut s = hearing("clean", [1320, 820]);
    press(&mut s, OPEN);
    reach(&mut s, "Turn on Hear myself and pick Raw first.");
}

/// The box says how it goes now: not what was picked before it changed.
#[test]
fn by_hand_says_how_it_goes_now() {
    use hear::Went;
    const WINDOWS: &str = "Works with every device.";
    const AUTO: &str = "Tacet looks for a faster way and asks before it takes one.";
    let pick = |s: &mut Shot, now: &str, then: &str| {
        // The other box called Automatic is further down.
        reach(s, "Way");
        let y = s.find("Way").unwrap().center().y;
        let at = s.texts().find(|t| t.0 == now && (t.1.center().y - y).abs() < 4.0).unwrap_or_else(|| panic!("the way isn't {now}")).1.center();
        s.act(&format!("click {},{}; wait 0.4", at.x, at.y));
        click(s, then);
    };
    // Windows, then the faster way after all: the box follows, and Windows can be picked again.
    let mut s = hearing("offer", [1320, 1000]);
    press(&mut s, "Set it up by hand");
    pick(&mut s, "Automatic", "Windows");
    assert!(s.find(WINDOWS).is_some());
    click(&mut s, "Try again");
    assert_eq!(s.app.fast_here().unwrap().went, Went::Trying);
    assert!(s.find(WINDOWS).is_none(), "it says Windows while the driver is tried");
    pick(&mut s, "Automatic", "Windows");
    assert!(matches!(s.app.fast_here().unwrap().went, Went::Badly(_)));

    // Another mic: the driver and channels of the last one aren't how this one goes. Its way is
    // kept for when it comes back.
    let mut s = hearing("hand", [1320, 1000]);
    press(&mut s, "Set it up by hand");
    reach(&mut s, "2: Analogue 2");
    let kept = s.app.saved.hear.fast.clone();
    s.app.saved.devices.input = "Another".into();
    s.run(0.3, vec![]);
    reach(&mut s, AUTO);
    pick(&mut s, "Automatic", "Windows");
    pick(&mut s, "Windows", "Automatic");
    assert!(s.app.saved.hear.fast == kept, "the other mic's way is gone");
}

/// What Hear myself has to say fits the page and the flyout in every state, down to the end.
#[test]
fn every_way_to_hear_yourself_fits() {
    for size in [[1320, 820], [720, 520]] {
        for state in ["clean", "raw", "offer", "offer_steps", "trying", "well", "blip", "failed", "waits", "steps", "apart", "hand", "refused"] {
            let fits = |s: &Shot, area: Rect| {
                let texts: Vec<_> = s.texts().filter(|(t, r)| !t.trim().is_empty() && area.contains_rect(*r)).collect();
                for (i, (a, at)) in texts.iter().enumerate() {
                    assert!(!a.ends_with('…'), "{state} at {size:?}: {a:?} is cut");
                    let over = texts[i + 1..].iter().find(|(_, other)| other.shrink(1.0).intersects(at.shrink(1.0)));
                    assert!(over.is_none(), "{state} at {size:?}: {a:?} lies on {over:?}");
                }
            };
            let mut s = hearing(state, size);
            press(&mut s, "Set it up by hand");
            for _ in 0..12 {
                fits(&s, s.page());
                assert!(s.texts().all(|t| t.1.right() <= size[0] as f32), "{state} at {size:?}");
                s.act(&format!("scroll {},{} -2; wait 0.2", s.page().left() + 80.0, s.page().bottom() - 40.0));
            }
            assert!(s.find("Test tone").is_some(), "{state} at {size:?} doesn't scroll to its end");
        }
    }
}
