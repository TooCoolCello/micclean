//! Output: where your clean voice goes, hearing it yourself, and how loud it is sent.

use super::*;
use os::cable;

impl App {
    pub fn output(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.step_header(ui, Node::Output, m);
        frame::scroll(ui, |ui| {
            ui::columns(ui, &["Level", "Loudness"], 280.0, |ui, i| match i {
                0 => {
                    level_row(ui, "Going out", self.meter_out_smooth, Some(ui::GOOD));
                    ui::caption(ui, "Your voice should peak in the marked part, from −20 to −6 dB.");
                }
                _ => {
                    self.loudness().show(ui);
                    ui::caption(ui, "The last step before the limiter, which keeps loud words from clipping.");
                }
            });
            self.output_device(ui);
            let output = &self.saved.devices.output;
            if audio::can_be_exclusive(output) {
                let desc = match self.engine.as_ref().and_then(|e| e.shared_output.as_deref()) {
                    Some(why) if self.saved.devices.exclusive_output => format!("Couldn't take the cable for itself: {why}"),
                    _ => "Tacet takes the virtual cable for itself, so a screen share doesn't send your voice twice.".into(),
                };
                ui::setting(ui, icon::SCREEN, "Keep my voice out of screen shares", &desc, |ui| {
                    ui::switch(ui, &mut self.saved.devices.exclusive_output, "Keep my voice out of screen shares");
                });
            }
            ui::setting(ui, icon::HEADPHONE, "Hear myself", "Plays your clean voice on this device too", |ui| {
                device_or_off(ui, "Hear myself on", &mut self.saved.devices.monitor, &self.outputs, 300.0, str::to_string);
            });
            if let (Some(r), Some(name)) = (self.rates[2].filter(|&r| r != dsp::SR as u32), &self.saved.devices.monitor) {
                rate_note(ui, name, r, &converts());
            }
            let on = self.saved.devices.monitor.as_deref().unwrap_or("your default output");
            let desc = format!("1 kHz at −18 dB, on {on}. The others don't hear it.");
            let playing = self.playback.is_some();
            let mut press = false;
            ui::setting(ui, icon::VOLUME, "Test tone", &desc, |ui| {
                press = ui::button(ui, true, if playing { "Stop" } else { "Play" }).clicked();
            });
            match (press, playing) {
                (true, true) => self.stop_playback(),
                (true, false) => self.play_test_tone(),
                _ => {}
            }
        });
    }

    /// The device the clean voice goes to, and what a virtual cable still needs. Also in Setup.
    pub fn output_device(&mut self, ui: &mut egui::Ui) {
        let mut refresh = cable::just_installed();
        ui::setting(ui, icon::SPEAKERS, "Send to", "A virtual cable for voice and streaming apps, or a device", |ui| {
            refresh |= ui::button(ui, true, "Refresh").on_hover_text("Plugged something in?").clicked();
            device_combo(ui, "Send to device", &mut self.saved.devices.output, &self.outputs, 300.0);
        });
        if let Some(r) = self.rates[1].filter(|&r| r != dsp::SR as u32) {
            rate_note(ui, &self.saved.devices.output, r, &converts());
        }
        let found = self.outputs.iter().find(|n| n.contains(cable::SEND));
        let note = cable::note().unwrap_or_default();
        match found {
            Some(c) if self.saved.devices.output != *c => ui::setting(ui, icon::INFO, cable::FOUND, &note, |ui| {
                if ui::accent_button(ui, true, format!("Use {}", cable::SEND)).clicked() {
                    self.saved.devices.output.clone_from(c);
                }
            }),
            None => ui::setting(ui, icon::INFO, cable::MISSING, &note, |ui| {
                if ui::accent_button(ui, true, cable::GET).clicked() {
                    cable::get();
                }
                refresh |= ui::button(ui, true, "Refresh list").clicked();
            }),
            _ => {}
        }
        ui::expander(ui, icon::HELP, "In your voice app", &format!("Pick {} as its microphone", cable::MIC), |_| {}, |ui| {
            for line in cable::STEPS {
                ui.label(*line);
            }
        });
        if refresh {
            self.refresh_devices();
        }
    }
}

fn converts() -> String {
    let system = if cfg!(windows) { "Windows" } else { "macOS" };
    format!("{system} converts Tacet's 48000 Hz for it, which adds delay. {}", os::SET_48K)
}
