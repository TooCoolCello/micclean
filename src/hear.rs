//! Hear myself: your own voice in your headphones, cleaned as the others get it, or raw straight
//! from the mic, as close to at once as the devices allow. hear/side.rs keeps the listening side
//! running, apart from what the others hear; hear/win.rs and hear/plain.rs move the sound;
//! hear/flow.rs decides how much of it waits.

#[cfg(windows)]
pub mod asio;
#[cfg(all(test, windows))]
mod cables;
mod flow;
// The Mac's, but built into Windows' tests too.
#[cfg(any(test, not(windows)))]
mod plain;
mod side;
#[cfg(windows)]
pub mod win;

use crate::dsp::db2lin;
use crate::{App, listen_device, ui};
#[cfg(not(windows))]
use plain::Wake;
use ringbuf::traits::Producer;
use serde::{Deserialize, Serialize};
pub use side::Side;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
#[cfg(windows)]
use win::Wake;

/// What to play where: the mic itself (its name and channel) or, without one, what the others get.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Job {
    out: String,
    mic: Option<(String, Option<u16>)>,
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
    Ready { way: String, bluetooth: bool },
    /// Mic (or Tacet's last step) to headphones, in ms.
    Delay(f32),
    /// The howl guard shut it up.
    Howl,
    /// For the log.
    Log(String),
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
    Mic(String, Option<u16>),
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
}

/// How it goes right now, for the window.
#[derive(Default)]
pub struct Hearing {
    /// Mic to headphones, in ms, once it's known.
    pub delay: Option<f32>,
    /// Why it's silent, or not as fast as it could be. One plain sentence.
    pub note: Option<String>,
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
            let last = self.saved.hear.device.take().filter(|d| self.outputs.contains(d));
            self.saved.devices.monitor = last.or_else(|| listen_device(&self.outputs));
        }
    }

    pub fn hear_volume(&mut self) -> ui::Slider<'_> {
        let h = &mut self.saved.hear;
        ui::Slider::new("Your volume", if h.raw { &mut h.raw_db } else { &mut h.clean_db }, -30.0, 30.0, 0.5, 0.0, "dB")
    }
}
