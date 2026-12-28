//! Setup: the mic, where the sound goes, what you listen on, then Smart setup. Opens on the first
//! start; every step can be changed again later.

use super::*;

impl App {
    pub fn setup(&mut self, ui: &mut egui::Ui) {
        self.tool_header(ui, "Five steps, and every one can be changed later");
        frame::scroll(ui, |ui| {
            step(ui, 1, "Your mic", self.running() && !self.saved.devices.input.is_empty());
            rows(ui, |ui| {
                self.mic_device(ui);
                self.mic_channels(ui);
                ui::card(ui, |ui| {
                    level_row(ui, "Level", self.raw_hold, Some((-24.0, -9.0)));
                    level_note(ui, self.mic_advice());
                });
            });

            step(ui, 2, "Where it goes", !self.saved.devices.output.is_empty());
            rows(ui, |ui| {
                self.output_device(ui);
                voice_apps(ui, |_| {});
                ui::card(ui, steps);
            });

            step(ui, 3, "What you listen on", true);
            rows(ui, |ui| {
                let desc = "Speakers and open-back headphones leak into your mic, so others hear themselves. Tacet can cancel that";
                let mut open = self.saved.devices.echo_ref.is_some();
                let before = open;
                ui::setting(ui, icon::HEADPHONE, "Headphones or speakers", desc, |ui| {
                    ui::choice(ui, &mut open, &[(false, "Closed headphones"), (true, "Open ones or speakers")]);
                });
                if open != before {
                    self.set_on(Node::Echo, open);
                }
                if open {
                    ui::setting(ui, icon::ECHO, "Sound to cancel", "What plays on your speakers", |ui| {
                        let choices = echo_choices(&self.outputs);
                        device_or_off(ui, "Speakers to cancel", &mut self.saved.devices.echo_ref, &choices, 300.0, echo_label);
                    });
                }
            });

            step(ui, 4, "Tune it to your voice", self.saved.smart.is_some());
            self.smart_card(ui);

            step(ui, 5, "Keep it running", self.autostart);
            self.autostart_row(ui);
            ui.add_space(8.0);
            if ui::accent_button(ui, true, "Done").clicked() {
                self.goto(Page::Overview);
            }
        });
    }
}

/// "2  Where it goes" with a check mark once it's done: a step's heading, above its cards.
fn step(ui: &mut egui::Ui, n: u32, title: &str, done: bool) {
    let p = ui::pal(ui);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(n.to_string()).font(ui::semibold(14.0)).color(p.accent));
        ui.label(RichText::new(title).font(ui::semibold(14.0)));
        if done {
            ui.label(RichText::new(icon::CHECK).font(ui::icon_font(12.0)).color(p.good));
        }
    });
}
