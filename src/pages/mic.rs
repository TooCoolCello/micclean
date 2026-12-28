//! Microphone: the device, which of its inputs, and its level before and after gain.

use super::*;

impl App {
    pub fn mic(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.step_header(ui, Node::Input);
        self.trace.push(u32::MAX - 4, m.frames, m.in_db, 0.0, m.in_db);
        over_graph(ui, |ui| {
            rows(ui, |ui| {
                self.mic_device(ui);
                self.mic_channels(ui);
                let about = "Set the knob on your mic or audio interface first, that's cleaner. Then trim here";
                gain_setting(ui, icon::VOLUME, "Input gain", about, &mut self.saved.params.input_gain_db, -20.0);
            });
            ui::card(ui, |ui| {
                level_row(ui, "Before gain", self.raw_hold, None);
                level_row(ui, "After gain", self.mic_hold(), Some(ui::GOOD));
                level_note(ui, LOUDEST);
                level_note(ui, self.mic_advice());
            });
        });
        history(ui, &self.trace, ui.available_height(), None);
    }

    /// The microphone to use, and a warning when it doesn't run at our rate. Also in Setup.
    pub fn mic_device(&mut self, ui: &mut egui::Ui) {
        ui::setting(ui, icon::MIC, "Device", "Your mic or audio interface", |ui| {
            let d = &mut self.saved.devices;
            let before = d.input.clone();
            device_combo(ui, "Your microphone", &mut d.input, &self.inputs, 300.0);
            if d.input != before {
                d.input_channel = None;
            }
            if refresh_button(ui) {
                self.refresh_devices();
            }
        });
        if let Some(r) = self.rates[0].filter(|&r| r != dsp::SR as u32) {
            let desc = format!("Tacet converts it to 48000 Hz. Setting the device to 48000 Hz in {} skips that.", os::SOUND_SETTINGS);
            rate_note(ui, &self.saved.devices.input, r, &desc);
        }
    }

    /// Which input of the device your voice is on. An audio interface shows up as one device for
    /// all its inputs, and the one with your voice is far louder than the others.
    pub fn mic_channels(&mut self, ui: &mut egui::Ui) {
        let n = usize::from(self.in_channels).min(audio::MAX_CH);
        if n < 2 {
            return;
        }
        let name = |c: usize| match (n, c) {
            (2, 0) => "Left".to_string(),
            (2, _) => "Right".to_string(),
            _ => format!("Input {}", c + 1),
        };
        let used = &mut self.saved.devices.input_channel;
        let about = "Pick the one your mic is plugged into. Mixing in an empty one costs 6 dB and adds hiss.";
        let control = |ui: &mut egui::Ui| {
            if n == 2 {
                ui::choice(ui, used, &[(Some(0), "Left"), (Some(1), "Right"), (None, "Both")]);
                return;
            }
            let shown = used.map_or("All, mixed".into(), |c| name(usize::from(c)));
            ui::combo(ui, "Input to use", &shown, 160.0, |ui| {
                if ui::pick_item(ui, used.is_none(), "All, mixed").clicked() {
                    *used = None;
                }
                for c in 0..n {
                    if ui::pick_item(ui, *used == Some(c as u16), &name(c)).clicked() {
                        *used = Some(c as u16);
                    }
                }
            });
        };
        let holds = &self.chan_hold[..n];
        ui::group(ui, icon::MIC, "Input to use", about, control, |ui| {
            for (c, &db) in holds.iter().enumerate() {
                level_row(ui, &name(c), db, None);
            }
        });
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| holds[b].total_cmp(&holds[a]));
        let top = order[0];
        if holds[top] > -50.0 && holds[top] - holds[order[1]] >= 15.0 && *used != Some(top as u16) {
            ui::info_bar(ui, ui::Severity::Info, &format!("Your voice is on {}", name(top)), "The other inputs are silent.", false, |ui| {
                if ui::button(ui, true, format!("Use {}", name(top))).clicked() {
                    *used = Some(top as u16);
                }
            });
        }
    }

    /// Your mic with its input gain, held at its peaks for a moment.
    pub fn mic_hold(&self) -> f32 {
        self.raw_hold + self.saved.params.input_gain_db
    }

    /// What the level of the mic itself asks for. It goes by the average while you talk.
    pub fn mic_advice(&self) -> &'static str {
        match () {
            _ if !self.running() => "Audio isn't running.",
            _ if self.stats.voiced < 100 => "Talk normally for a few seconds to check your level.",
            _ if self.stats.raw_peak < -42.0 => "Very quiet. Turn up the gain knob on your mic or audio interface: that's cleaner than adding gain here.",
            _ if self.stats.raw_peak < -30.0 => "A little quiet. Turn up the gain knob on your mic or audio interface.",
            _ if self.stats.raw_peak > -8.0 => "Very loud. Turn the gain knob on your mic or audio interface down a little, or it may clip.",
            _ => "Your mic's level is good.",
        }
    }
}
