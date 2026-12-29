//! Hear myself: your own voice in your headphones, cleaned as the others get it, or raw straight
//! from the mic, as close to at once as the devices allow.

#[cfg(windows)]
pub mod asio;

use crate::{App, Page, listen_device, ui};
use eframe::egui::{self, Align2, Rect};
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

/// What each way is, wherever you pick one.
pub const RAW: &str = "Raw is straight from your mic, nearly instant.";
pub const CLEANED: &str = "Cleaned is what the others hear, a little later.";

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

    /// All of it, for a flyout.
    pub fn hear_panel(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 8.0;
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
            ui::caption(ui, "Only you hear this");
        });
        // Its list would close the flyout it opens from: that's on the page.
        ui::row(ui, &format!("Plays on {}", self.hear_on().map_or("your default output", |d| d)), |ui| {
            if ui::Btn::new("Change").show(ui).clicked() {
                ui.close();
                self.goto(Page::Output);
                ui::flash(ui.ctx(), "Hear myself on");
            }
        });
        if let Some(note) = &self.hearing.note {
            ui::caption(ui, note);
        }
    }
}
