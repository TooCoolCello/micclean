//! Output: what the others hear (where your clean voice goes and how loud), and what you hear.

use super::*;
use hear::{CLEANED, Channels, Fast, Faster, ONLY_YOU, RAW, Way, Went};
use os::cable;

const DIRECT: &str = "Many interfaces and headsets can play your mic in your headphones by themselves (direct monitoring or sidetone). That's the fastest way there is; turn Raw off if you use it.";

/// How long a driver has to say what channels it has, in seconds. The helper is stopped after 5.
const ASKED: f64 = 8.0;

/// Which way raw goes.
#[derive(Clone, PartialEq)]
enum Pick {
    Auto,
    Windows,
    /// Class id and name.
    Driver(String, String),
}

impl Pick {
    fn name(&self) -> &str {
        match self {
            Self::Auto => "Automatic",
            Self::Windows => "Windows",
            Self::Driver(_, name) => name,
        }
    }
}

/// What "Set it up by hand" has picked, before it's used.
#[derive(Default)]
pub struct ByHand {
    /// The mic, its channel and the headphones it's for.
    pair: (String, Option<u16>, Option<String>),
    /// None: as it is now.
    pick: Option<Pick>,
    /// The input and the two outputs.
    picks: [u16; 3],
    size: Option<u16>,
    /// When the driver was asked for its channels, and its answer. Kept here: hearing starts over
    /// with every way.
    asked: Option<f64>,
    found: Option<Result<Channels, String>>,
}

impl App {
    pub fn output(&mut self, ui: &mut egui::Ui) {
        self.step_header(ui, Node::Output);
        frame::scroll(ui, |ui| {
            ui::card(ui, |ui| {
                level_row(ui, "Going out", self.meter_out_smooth, Some(ui::GOOD));
                level_note(ui, "Peaks should land in the marked part, −20 to −6 dB. Loudness for others moves them.");
            });
            rows(ui, |ui| self.output_rows(ui));
        });
    }

    fn output_rows(&mut self, ui: &mut egui::Ui) {
        section(ui, "What others hear");
        self.output_device(ui);
        let about = "The last step before the limiter, which keeps loud words from clipping";
        gain_setting(ui, icon::VOLUME, "Loudness for others", about, &mut self.saved.params.output_gain_db, -20.0);
        let output = &self.saved.devices.output;
        if audio::can_be_exclusive(output) {
            let desc = match self.engine.as_ref().and_then(|e| e.shared_output.as_deref()) {
                Some(why) if self.saved.devices.exclusive_output => format!("Couldn't take the cable for itself: {why}"),
                _ => "Tacet takes the virtual cable for itself, so a screen share doesn't send your voice twice".into(),
            };
            ui::setting(ui, icon::SCREEN, "Keep my voice out of screen shares", &desc, |ui| {
                ui::switch(ui, &mut self.saved.devices.exclusive_output, "Keep my voice out of screen shares");
            });
        }
        voice_apps(ui);
        section(ui, "What you hear");
        let mut hears = self.hears();
        ui::setting(ui, icon::HEADPHONE, "Hear myself", "Plays your own voice on this device", |ui| {
            if ui::switch(ui, &mut hears, "Hear myself").changed() {
                self.set_hear(hears);
            }
            let shown = self.hear_on().map_or("Your default output", |d| d).to_string();
            let mut picked = shown.clone();
            device_combo(ui, "Hear myself on", &mut picked, &self.outputs, 252.0);
            // Picked while it's off, it's for when it's turned on.
            if picked != shown {
                *if hears { &mut self.saved.devices.monitor } else { &mut self.saved.hear.device } = Some(picked);
            }
        });
        ui::setting(ui, icon::COMPARE, "Raw or cleaned", &format!("{RAW} {CLEANED}"), |ui| self.hear_way(ui, false));
        ui::setting(ui, icon::VOLUME, "Your volume", ONLY_YOU, |ui| {
            self.hear_volume().width(96.0).number_box(ui);
            ui.add_space(4.0);
            self.hear_volume().width(200.0).bare(ui);
        });
        let mut about = vec![self.hear_through().unwrap_or("How much later than you speak you hear yourself".into())];
        about.extend(self.hear_lines());
        if self.hears() && self.saved.hear.raw && self.hearing.delay.is_some_and(|ms| ms > 10.0) {
            about.push(DIRECT.into());
        }
        ui::setting(ui, icon::CLOCK, "Delay", &about.join("\n"), |ui| {
            let unknown = if self.hears() { "Not known yet" } else { "Off" };
            ui::reading(ui, 120.0, self.hear_delay().unwrap_or(unknown.into()));
        });
        if let Some(Faster { title, about, button }) = self.faster(false) {
            ui::setting(ui, icon::INFO, title, &about, |ui| self.faster_button(ui, button));
        }
        if cfg!(windows) {
            ui::expander(ui, icon::SETTINGS, "Set it up by hand", "How Raw goes, for when Tacet can't tell by the names of your devices", |_| {}, |ui| self.by_hand(ui));
        }
        let on = self.saved.devices.monitor.as_deref().unwrap_or("your default output");
        let desc = format!("1 kHz at −18 dB, on {on}. {ONLY_YOU}");
        let playing = self.playback.is_some();
        let mut press = false;
        ui::setting(ui, icon::MUSIC, "Test tone", &desc, |ui| {
            let (text, glyph) = if playing { ("Stop", icon::STOP) } else { ("Play", icon::PLAY) };
            press = ui::icon_button(ui, true, glyph, text).clicked();
        });
        match (press, playing) {
            (true, true) => self.stop_playback(),
            (true, false) => self.play_test_tone(),
            _ => {}
        }
    }

    /// Raw's way as you want it. A driver has to be asked what there is to pick from, which loads it:
    /// only after you picked it.
    fn by_hand(&mut self, ui: &mut egui::Ui) {
        if !self.hears() || !self.saved.hear.raw {
            ui::caption(ui, "Turn on Hear myself and pick Raw first.");
            return;
        }
        let d = &self.saved.devices;
        let pair = (d.input.clone(), d.input_channel, d.monitor.clone());
        let mut hand = std::mem::take(&mut self.by_hand);
        if hand.pair != pair {
            hand = ByHand { pair, ..Default::default() };
        }
        let fast = self.fast_here();
        let uses = fast.filter(|f| !matches!(f.went, Went::Badly(_))).map(|f| f.way.clone());
        // Windows is only as picked until there's something to stay away from.
        let chosen = hand.pick.clone().filter(|pick| *pick != Pick::Windows || fast.is_none() && self.hearing.offer.is_none());
        let pick = chosen.unwrap_or_else(|| match (&uses, fast) {
            (Some(Way::Driver { id, name, picks: Some(picks), size }), _) => {
                (hand.picks, hand.size) = (*picks, *size);
                Pick::Driver(id.clone(), name.clone())
            }
            (None, Some(_)) => Pick::Windows,
            _ => Pick::Auto,
        });
        let mut picked = None;
        ui::row(ui, "Way", |ui| {
            ui::combo(ui, "Way", pick.name(), 300.0, |ui| {
                let drivers = self.hear_drivers().into_iter().map(|(id, name)| Pick::Driver(id, name));
                for way in [Pick::Auto, Pick::Windows].into_iter().chain(drivers) {
                    if ui::pick_item(ui, way == pick, way.name()).clicked() {
                        picked = Some(way);
                    }
                }
            });
        });
        let now = ui.input(|i| i.time);
        let mut ask = false;
        match &pick {
            Pick::Auto => _ = ui::caption(ui, "Tacet looks for a faster way and asks before it takes one."),
            Pick::Windows => _ = ui::caption(ui, "Works with every device."),
            Pick::Driver(id, name) => {
                if hand.found.is_none()
                    && let Some((_, found)) = self.hearing.channels.as_ref().filter(|c| c.0 == *id)
                {
                    (hand.pick, hand.found) = (Some(pick.clone()), Some(found.clone()));
                }
                match &hand.found {
                    None if hand.asked.is_some_and(|at| now - at < ASKED) => _ = ui::caption(ui, "Asking the driver what it has..."),
                    None => {
                        let [i, l, r] = hand.picks.map(|n| n + 1);
                        ui::caption(ui, if hand.pick.is_none() { format!("Input {i}, outputs {l} and {r}") } else { "The driver didn't answer.".into() });
                        ask = ui::button(ui, true, if hand.pick.is_none() { "Change" } else { "Ask again" }).clicked();
                    }
                    Some(Err(why)) => {
                        ui::caption(ui, why);
                        ask = ui::button(ui, true, "Ask again").clicked();
                    }
                    Some(Ok(has)) => {
                        let [input, left, right] = &mut hand.picks;
                        let mut good = true;
                        for (name, n, list) in [("Input", input, &has.ins), ("Left output", left, &has.outs), ("Right output", right, &has.outs)] {
                            // Two can have the same name.
                            let label = |i: usize| list.get(i).map(|name| format!("{}: {name}", i + 1));
                            let shown = label(usize::from(*n));
                            good &= shown.is_some();
                            ui::row(ui, name, |ui| {
                                ui::combo(ui, name, shown.as_deref().unwrap_or("Pick one"), 300.0, |ui| {
                                    for i in 0..list.len() {
                                        if ui::pick_item(ui, i == usize::from(*n), &label(i).unwrap()).clicked() {
                                            *n = i as u16;
                                        }
                                    }
                                });
                            });
                        }
                        let samples = |size: Option<u16>| size.map_or("Automatic".into(), |n| format!("{n} samples"));
                        ui::row(ui, "Size", |ui| {
                            ui::combo(ui, "Size", &samples(hand.size), 300.0, |ui| {
                                for size in std::iter::once(None).chain(has.sizes.iter().copied().map(Some)) {
                                    if ui::pick_item(ui, size == hand.size, &samples(size)).clicked() {
                                        hand.size = size;
                                    }
                                }
                            });
                        });
                        let way = Way::Driver { id: id.clone(), name: name.clone(), picks: Some(hand.picks), size: hand.size };
                        ui::caption(ui, "Your mic may cut out for a moment when it starts.");
                        ui::row(ui, "Turn your speakers down first. A wrong output can be a loudspeaker.", |ui| {
                            if ui::accent_button(ui, good && uses.as_ref() != Some(&way), "Use this").clicked() {
                                hand.pick = Some(pick.clone());
                                self.try_fast(way);
                            }
                        });
                    }
                }
            }
        }
        if let Some(way) = picked.filter(|way| *way != pick) {
            hand = ByHand { pair: hand.pair, picks: [0, 0, 1], ..Default::default() };
            match &way {
                // What's kept for another mic or other headphones stays.
                Pick::Auto if self.fast_here().is_some() => self.saved.hear.fast = None,
                Pick::Auto => {}
                Pick::Windows => self.stay_with_windows(),
                Pick::Driver(id, _) => {
                    // What it had the last time.
                    if let Some(Fast { way: Way::Driver { id: last, picks: Some(picks), size, .. }, .. }) = self.fast_here()
                        && last == id
                    {
                        (hand.picks, hand.size) = (*picks, *size);
                    }
                    ask = true;
                }
            }
            hand.pick = Some(way).filter(|way| *way != Pick::Auto);
        }
        if ask {
            if hand.pick.is_none() {
                hand.pick = Some(pick.clone());
            }
            if let Some(Pick::Driver(id, _)) = &hand.pick {
                (hand.asked, hand.found, self.hearing.channels) = (Some(now), None, None);
                self.ask_channels(id);
            }
        }
        self.by_hand = hand;
    }

    /// The device the clean voice goes to, and what a virtual cable still needs. Also in Setup.
    pub fn output_device(&mut self, ui: &mut egui::Ui) {
        let mut refresh = cable::just_installed();
        ui::setting(ui, icon::SPEAKERS, "Send to", "A virtual cable for voice and streaming apps, or a device", |ui| {
            device_combo(ui, "Send to device", &mut self.saved.devices.output, &self.outputs, 300.0);
            refresh |= refresh_button(ui);
        });
        if let Some(r) = self.rates[1].filter(|&r| r != dsp::SR as u32) {
            rate_note(ui, &self.saved.devices.output, r, &converts());
        }
        let found = self.outputs.iter().find(|n| cable::is_send(n));
        let note = cable::note();
        match found {
            Some(c) if self.saved.devices.output != *c => ui::setting(ui, icon::INFO, cable::FOUND, &note.unwrap_or_default(), |ui| {
                if ui::accent_button(ui, true, format!("Use {}", cable::SEND)).clicked() {
                    self.saved.devices.output.clone_from(c);
                }
            }),
            None => ui::setting(ui, icon::INFO, cable::MISSING, &note.unwrap_or(cable::MISSING_NOTE.into()), |ui| {
                if ui::accent_button(ui, true, cable::GET).clicked() {
                    cable::get();
                }
                refresh |= ui::button(ui, true, "Refresh list").clicked();
            }),
            _ => {}
        }
        if refresh {
            self.refresh_devices();
        }
    }
}

fn converts() -> String {
    let system = if cfg!(windows) { "Windows" } else { "macOS" };
    format!("{system} converts Tacet's 48000 Hz for it, which adds delay. {}", os::SET_48K)
}
