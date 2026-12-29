//! Hear myself: your own voice in your headphones, cleaned as the others get it, or raw straight
//! from the mic, as close to at once as the devices allow. hear/side.rs keeps the listening side
//! running, apart from what the others hear; hear/win.rs and hear/plain.rs move the sound;
//! hear/flow.rs decides how much of it waits; hear/watch.rs watches the mic while a faster way is on.

#[cfg(windows)]
pub mod asio;
#[cfg(all(test, windows))]
mod cables;
mod flow;
// The Mac's, but built into Windows' tests too.
#[cfg(any(test, not(windows)))]
mod plain;
mod side;
mod watch;
#[cfg(windows)]
pub mod win;

use crate::audio::Devices;
use crate::dsp::db2lin;
use crate::{App, Page, listen_device, ui};
use eframe::egui::{self, Align2, Rect};
#[cfg(not(windows))]
use plain::Wake;
use ringbuf::traits::Producer;
use serde::{Deserialize, Serialize};
pub use side::{Side, helper};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
#[cfg(windows)]
use win::Wake;

/// What to play where: the mic itself (its name and channel) or, without one, what the others get.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Job {
    out: String,
    mic: Option<(String, Option<u16>)>,
    /// The faster way for the mic, or as usual.
    fast: Option<Way>,
}

/// How loud, or not at all. To the helper, one JSON line each.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
struct Level {
    db: f32,
    mute: bool,
}

/// What the listening side has to say. From the helper, one JSON line each.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Say {
    /// It plays, and which way.
    Ready { goes: Goes, bluetooth: bool },
    /// What the driver it plays through has to pick from.
    Has(Channels),
    /// Mic (or Tacet's last step) to headphones, in ms.
    Delay(f32),
    /// The howl guard shut it up.
    Howl,
    /// For the log.
    Log(String),
    /// The faster way can't work as things are set up. Why, in one plain sentence.
    Never(String),
    /// It ended. For the faster way: it doesn't work now, but may next time.
    Failed(String),
}

/// The listening side's controls, read while it plays.
#[derive(Default)]
pub struct Knobs {
    db: AtomicU32,
    /// Silent until the first level comes.
    open: AtomicBool,
    stop: AtomicBool,
    howled: AtomicBool,
}

impl Knobs {
    fn turn(&self, l: Level) {
        self.db.store(l.db.to_bits(), Relaxed);
        self.open.store(!l.mute, Relaxed);
    }

    fn gain(&self) -> f32 {
        if self.open.load(Relaxed) { db2lin(f32::from_bits(self.db.load(Relaxed))) } else { 0.0 }
    }

    /// Fades out and ends, soon.
    fn close(&self) {
        self.open.store(false, Relaxed);
        self.stop.store(true, Relaxed);
    }
}

/// Tacet's cleaned blocks on their way to your ears too: the processing thread's end. Nothing here
/// waits; what the listening side is too late for is gone.
pub struct Feed {
    ring: ringbuf::HeapProd<f32>,
    wake: Arc<Wake>,
}

impl Feed {
    pub fn push(&mut self, x: &[f32]) {
        self.ring.push_slice(x);
        self.wake.wake();
    }
}

/// Where the listening side gets its sound.
pub enum Source {
    /// Its name and channel, and whether to ask Windows for its smallest steps.
    #[cfg_attr(not(windows), allow(dead_code))] // a Mac's are always small
    Mic(String, Option<u16>, bool),
    /// Tacet's cleaned blocks (Feed's other end), and what says that one is in.
    #[cfg_attr(not(windows), allow(dead_code))] // a Mac's headphones look by themselves
    Tacet(ringbuf::HeapCons<f32>, Arc<Wake>),
}

impl Source {
    /// Nothing louder than this, and how late a block may be before it's missed: at the start, and
    /// at most, in seconds.
    fn limits(&self) -> (f32, (f64, f64)) {
        match self {
            // -3 dBFS: this is a mic with no gate or limiter, right in your ears.
            Self::Mic(..) => (0.708, (0.001, 0.02)),
            // The chain's limiter is before it. Up to the 30 ms it always had.
            Self::Tacet(..) => (1.0, (0.002, 0.03)),
        }
    }
}

/// Says the delay when it moved enough to see.
fn tell(told: &mut f32, ms: f32, say: &mut dyn FnMut(Say)) {
    if (ms - *told).abs() >= 0.3 {
        *told = ms;
        say(Say::Delay(ms));
    }
}

/// Whether `out` is a Bluetooth device, as far as the system says.
fn bluetooth(out: &str) -> bool {
    use cpal::traits::DeviceTrait;
    crate::audio::find(false, out).ok().and_then(|d| d.description().ok()).is_some_and(|d| d.interface_type() == cpal::InterfaceType::Bluetooth)
}

/// Saved. Which device it's on, and whether it is, is `devices.monitor`.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hear {
    /// Straight from the mic instead of cleaned.
    pub raw: bool,
    /// Your own volume in dB, one for each. The others never hear these.
    pub raw_db: f32,
    pub clean_db: f32,
    /// The device it was on last, for when it's turned on again.
    pub device: Option<String>,
    /// The faster way last tried, or found not to work.
    pub fast: Option<Fast>,
}

/// A faster way than Windows' usual steps, for this mic on these headphones only. It is never
/// taken before the person asked for it: it might disturb what the others hear, so it's watched.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Fast {
    pub mic: String,
    pub channel: Option<u16>,
    pub out: String,
    pub way: Way,
    pub went: Went,
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Way {
    /// Windows' smallest steps for the mic, too.
    #[default]
    Steps,
    /// The interface's own ASIO driver, by class id and name.
    Driver {
        id: String,
        name: String,
        /// Picked by hand: the driver's input and its two outputs. None: found by their names.
        picks: Option<[u16; 3]>,
        /// Samples at a time. None: Tacet chooses.
        size: Option<u16>,
    },
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Went {
    /// Being tried. Found like this at a start, Tacet or the PC went down with it.
    #[default]
    Trying,
    /// Taken by itself from now on. `blip`: it interrupts the mic for a moment when it starts.
    Well { blip: bool },
    /// Not taken again until asked for. Why, in one plain sentence.
    Badly(String),
}

/// The way it goes now.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Goes {
    /// The larger of the mic's and the headphones' steps, in ms, and whether that one can't go lower.
    Windows { step: f32, fixed: bool },
    Driver { name: String, size: u16, rate: u32 },
    Mac,
}

/// What a driver has to pick from.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Channels {
    pub ins: Vec<String>,
    pub outs: Vec<String>,
    /// The sizes worth offering, smallest first.
    pub sizes: Vec<u16>,
}

/// How it goes right now, for the window.
#[derive(Default)]
pub struct Hearing {
    /// Mic to headphones, in ms, once it's known.
    pub delay: Option<f32>,
    /// Why it's silent, or not as fast as it could be. One plain sentence.
    pub note: Option<String>,
    /// How it goes, once it plays.
    pub goes: Option<Goes>,
    /// A faster way there is for this mic and these headphones, not asked for yet.
    pub offer: Option<Way>,
    /// The channels of the driver last asked about (its class id), or why there are none.
    pub channels: Option<(String, Result<Channels, String>)>,
}

impl Hear {
    /// As it was saved last: the safe copy is written before a faster way is tried, eframe's file
    /// may be from before that. A try that's in there took Tacet or the PC down.
    pub fn at_start(&mut self, last: Option<Hear>) {
        if let Some(last) = last {
            self.fast = last.fast;
        }
        if let Some(f) = self.fast.as_mut().filter(|f| f.went == Went::Trying) {
            f.went = Went::Badly("Tacet or the PC stopped while it was tried.".into());
        }
    }
}

impl Fast {
    fn is_for(&self, d: &Devices) -> bool {
        self.mic == d.input && self.channel == d.input_channel && Some(&self.out) == d.monitor.as_ref()
    }
}

/// The faster way.
impl App {
    /// [Self::fast_here], to change it.
    fn hear_fast(&mut self) -> Option<&mut Fast> {
        self.saved.hear.fast.as_mut().filter(|f| f.is_for(&self.saved.devices))
    }

    /// Takes this way from now on, watched, or says why not (hearing.note).
    pub fn try_fast(&mut self, way: Way) {
        let d = &self.saved.devices;
        let Some(out) = d.monitor.clone() else {
            self.hearing.note = Some("Turn on Hear myself first.".into());
            return;
        };
        self.saved.hear.fast = Some(Fast { mic: d.input.clone(), channel: d.input_channel, out, way, went: Went::Trying });
        self.saved.hear.raw = true; // it's only for that
        self.side.again();
    }

    /// Back to Windows' usual way, until asked again.
    pub fn stop_fast(&mut self) {
        if let Some(f) = self.hear_fast() {
            f.went = Went::Badly("You went back to the usual way.".into());
        }
    }

    /// The drivers one can pick by hand: (class id, name).
    pub fn hear_drivers(&self) -> Vec<(String, String)> {
        #[cfg(windows)]
        return asio::drivers();
        #[cfg(not(windows))]
        Vec::new()
    }

    /// Looks the driver's channels up; they come in hearing.channels.
    pub fn ask_channels(&mut self, id: &str) {
        self.hearing.channels = self.side.ask_channels(id).map(|has| (id.into(), Ok(has)));
    }
}

impl App {
    pub fn hears(&self) -> bool {
        self.saved.devices.monitor.is_some()
    }

    /// Whether you hear what the effects do.
    pub fn hears_clean(&self) -> bool {
        self.hears() && !self.saved.hear.raw
    }

    pub fn set_hear(&mut self, on: bool) {
        if !on {
            if let Some(d) = self.saved.devices.monitor.take() {
                self.saved.hear.device = Some(d);
            }
        } else if !self.hears() {
            self.refresh_devices(); // your headphones may have been plugged in since
            let last = self.saved.hear.device.take().filter(|d| self.outputs.contains(d));
            self.saved.devices.monitor = last.or_else(|| listen_device(&self.outputs));
        }
    }

    pub fn hear_volume(&mut self) -> ui::Slider<'_> {
        let h = &mut self.saved.hear;
        ui::Slider::new("Your volume", if h.raw { &mut h.raw_db } else { &mut h.clean_db }, -30.0, 30.0, 0.5, 0.0, "dB")
    }
}

/// What each way is, wherever you pick one.
pub const RAW: &str = "Raw is straight from your mic, with the least delay.";
pub const CLEANED: &str = "Cleaned is what the others hear, a little later.";
/// A screen share takes every program's sound out of Windows' mixer, whatever it plays on.
pub const ONLY_YOU: &str = "Only you hear this, unless you share your screen with sound.";

/// Its controls, the same ones everywhere.
impl App {
    /// What to do first to hear what the effects do. None while you do.
    pub fn hear_first(&self) -> Option<&'static str> {
        (!self.hears_clean()).then_some(if self.hears() { "Switch Hear myself to Cleaned" } else { "Turn on Hear myself" })
    }

    /// How late you hear yourself, once it's known.
    pub fn hear_delay(&self) -> Option<String> {
        self.hearing.delay.filter(|_| self.hears()).map(|ms| format!("{ms:.0} ms"))
    }

    /// Which way, and how late: "Raw, 3 ms".
    pub fn hear_state(&self) -> String {
        if !self.hears() {
            return "Off".into();
        }
        let way = if self.saved.hear.raw { "Raw" } else { "Cleaned" };
        self.hear_delay().map_or(way.into(), |delay| format!("{way}, {delay}"))
    }

    pub fn hear_way(&mut self, ui: &mut egui::Ui, fill: bool) {
        ui::choice_with(ui, &mut self.saved.hear.raw, &[(true, "Raw", RAW), (false, "Cleaned", CLEANED)], fill);
    }

    /// The device it's on, or will be on. None is your default output.
    pub fn hear_on(&self) -> Option<&String> {
        self.saved.devices.monitor.as_ref().or(self.saved.hear.device.as_ref().filter(|d| self.outputs.contains(d)))
    }

    /// Which way it goes, once it plays.
    pub fn hear_through(&self) -> Option<String> {
        self.hearing.goes.as_ref().filter(|_| self.hears()).map(|goes| match goes {
            Goes::Windows { .. } => "Through Windows".into(),
            Goes::Driver { name, .. } => format!("Through its own driver ({name})"),
            Goes::Mac => "Through macOS".into(),
        })
    }

    /// The faster way kept for the mic and headphones picked now.
    pub fn fast_here(&self) -> Option<&Fast> {
        self.saved.hear.fast.as_ref().filter(|f| f.is_for(&self.saved.devices))
    }

    /// What there is to say or do about a faster way for raw. Short leaves out what it is.
    pub fn faster(&self, short: bool) -> Option<Faster> {
        if !self.hears() || !self.saved.hear.raw {
            return None;
        }
        let Some(fast) = self.fast_here() else {
            let way = self.hearing.offer.clone()?;
            let what = match &way {
                _ if short => String::new(),
                Way::Steps => "Windows can take your mic in smaller steps. ".into(),
                // Without the end of "Name USB ASIO Driver".
                Way::Driver { name, .. } => format!("{}'s own driver skips Windows' mixer. ", name.split(" ASIO").next().unwrap_or(name)),
            };
            let about = format!("{what}Your mic may cut out for a moment when it starts. Tacet watches your mic meanwhile, and goes back if anything goes wrong.");
            return Some(Faster { title: "There may be a faster way", about, button: ("Try the faster way", Some(way)) });
        };
        let again = ("Try again", Some(fast.way.clone()));
        // Its driver was asked for, and Windows is what plays: the note says why.
        let waits = matches!((&fast.way, &self.hearing.goes), (Way::Driver { .. }, Some(Goes::Windows { .. })));
        match (&fast.went, &self.hearing.note) {
            (Went::Badly(why), _) => Some(Faster { title: "The faster way is off", about: why.clone(), button: again }),
            (_, Some(note)) if waits => Some(Faster { title: "The faster way has to wait", about: note.clone(), button: again }),
            (Went::Trying, _) => Some(Faster { title: "Trying it for 30 s", about: "Tacet watches your mic meanwhile.".into(), button: ("Stop", None) }),
            (Went::Well { .. }, _) => None,
        }
    }

    /// [Self::faster]'s button. A double click counts once: what it says next does the opposite.
    pub fn faster_button(&mut self, ui: &mut egui::Ui, (label, way): (&str, Option<Way>)) {
        let press = ui::button(ui, true, label);
        if press.clicked() && !press.double_clicked() {
            match way {
                Some(way) => self.try_fast(way),
                None => self.stop_fast(),
            }
        }
    }

    /// Windows from now on, without an offer.
    pub fn stay_with_windows(&mut self) {
        if self.fast_here().is_none() {
            // Nothing to stay away from.
            let (Some(way), Some(out)) = (self.hearing.offer.take(), self.saved.devices.monitor.clone()) else { return };
            let d = &self.saved.devices;
            self.saved.hear.fast = Some(Fast { mic: d.input.clone(), channel: d.input_channel, out, way, went: Went::Trying });
        }
        self.stop_fast();
    }

    /// The note, unless [Self::faster] says the same.
    pub fn hear_note(&self) -> Option<&str> {
        self.hearing.note.as_deref().filter(|note| self.faster(true).is_none_or(|f| f.about != *note))
    }

    /// The note and what else is worth knowing about the way it goes, a sentence each.
    pub fn hear_lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.hear_note().map(Into::into).into_iter().collect();
        let faster = self.faster(true);
        if let Some(Goes::Windows { step, fixed: true }) = self.hearing.goes
            && self.hears() && self.saved.hear.raw && faster.is_none() && lines.is_empty()
        {
            lines.push(format!("This device's Windows driver works in {} ms steps.", (step * 10.0).round() / 10.0));
        }
        if self.saved.hear.raw && faster.is_none() && self.fast_here().is_some_and(|f| f.went == Went::Well { blip: true }) {
            lines.push("The faster way can interrupt your mic for a moment when it starts. The others hear that.".into());
        }
        lines
    }

    /// Whether turning raw on takes the others your mic for a moment.
    pub fn raw_blips(&self) -> bool {
        let on = Devices { monitor: self.hear_on().cloned(), ..self.saved.devices.clone() };
        !(self.hears() && self.saved.hear.raw) && self.saved.hear.fast.as_ref().is_some_and(|f| f.went == Went::Well { blip: true } && f.is_for(&on))
    }

    /// All of it, for a flyout. That grows upwards: what comes and goes is above the switch, or
    /// turning it on would move it away from under the pointer.
    pub fn hear_panel(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 8.0;
        if let Some(Faster { title, about, button }) = self.faster(true) {
            ui::heading(ui, title);
            ui::caption(ui, about);
            self.faster_button(ui, button);
            ui::menu_line(ui);
        }
        for line in self.hear_through().into_iter().chain(self.hear_lines()) {
            ui::caption(ui, line);
        }
        let mut on = self.hears();
        let head = Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), 36.0));
        ui::line_at(ui, head, Align2::LEFT_CENTER, "Hear myself", ui::semibold(14.0), ui::pal(ui).text);
        ui::row(ui, "", |ui| {
            if ui::switch(ui, &mut on, "Hear myself").changed() {
                self.set_hear(on);
            }
            if let Some(delay) = self.hear_delay() {
                ui.add_space(4.0);
                ui::caption_line(ui, format!("{delay} delay"));
            }
        });
        self.hear_way(ui, true);
        ui::caption(ui, format!("{RAW}\n{CLEANED}"));
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.hear_volume().show(ui);
            ui::caption(ui, ONLY_YOU);
        });
        // Its list would close the flyout it opens from: that's on the page.
        ui::row(ui, &format!("Plays on {}", self.hear_on().map_or("your default output", |d| d)), |ui| {
            if ui::Btn::new("Change").show(ui).clicked() {
                ui.close();
                self.goto(Page::Output);
                ui::flash(ui.ctx(), "Hear myself on");
            }
        });
    }
}

/// The faster way, for the window: what about it, and its button with the way it takes (none: back).
pub struct Faster {
    pub title: &'static str,
    pub about: String,
    pub button: (&'static str, Option<Way>),
}
