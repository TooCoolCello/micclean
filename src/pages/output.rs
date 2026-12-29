//! Output: what the others hear (where your clean voice goes and how loud), and what you hear.

use super::*;
use hear::{CLEANED, RAW};
use os::cable;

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
        if let (Some(r), Some(name)) = (self.rates[2].filter(|&r| r != dsp::SR as u32), &self.saved.devices.monitor) {
            rate_note(ui, name, r, &converts());
        }
        ui::setting(ui, icon::COMPARE, "Raw or cleaned", &format!("{RAW} {CLEANED}"), |ui| self.hear_way(ui, false));
        ui::setting(ui, icon::VOLUME, "Your volume", "Only you hear this", |ui| {
            self.hear_volume().width(96.0).number_box(ui);
            ui.add_space(4.0);
            self.hear_volume().width(200.0).bare(ui);
        });
        let about = self.hearing.note.as_deref().unwrap_or("How much later than you speak you hear yourself");
        ui::setting(ui, icon::CLOCK, "Delay", about, |ui| {
            let unknown = if self.hears() { "Not known yet" } else { "Off" };
            ui::reading(ui, 120.0, self.hear_delay().unwrap_or(unknown.into()));
        });
        let on = self.saved.devices.monitor.as_deref().unwrap_or("your default output");
        let desc = format!("1 kHz at −18 dB, on {on}. The others don't hear it.");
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
