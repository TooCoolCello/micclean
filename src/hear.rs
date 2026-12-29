//! Hear myself: your own voice in your headphones, cleaned as the others get it, or raw straight
//! from the mic, as close to at once as the devices allow.

#[cfg(windows)]
pub mod asio;

use crate::{App, listen_device, ui};
use serde::{Deserialize, Serialize};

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
