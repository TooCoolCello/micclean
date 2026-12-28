//! Setup: the mic, where the sound goes, what you listen on, then Smart setup. Opens on the first
//! start; every step can be changed again later.

use super::*;

impl App {
    pub fn setup(&mut self, ui: &mut egui::Ui) {
        let head = ui.available_rect_before_wrap();
        self.tool_header(ui, "Five steps, and every one can be changed later");
        frame::scroll(ui, |ui| {
            rows(ui, |ui| {
                step(ui, 1, "Your mic", self.running() && !self.saved.devices.input.is_empty());
                self.mic_device(ui);
                self.mic_channels(ui);
                ui::card(ui, |ui| {
                    level_row(ui, "Level", self.mic_hold(), Some(ui::GOOD));
                    level_note(ui, LOUDEST);
                    level_note(ui, self.mic_advice());
                });
            });

            rows(ui, |ui| {
                step(ui, 2, "Where it goes", !self.saved.devices.output.is_empty());
                self.output_device(ui);
                ui::group(ui, icon::HELP, VOICE_APPS, &voice_apps_about(), |_| {}, |ui| notes(ui, steps));
            });

            rows(ui, |ui| {
                step(ui, 3, "What you listen on", true);
                let desc = "Speakers and open-back headphones leak into your mic. Tacet can cancel that echo";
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

            rows(ui, |ui| {
                step(ui, 4, "Tune it to your voice", self.saved.smart.is_some());
                self.smart_notes(ui);
                self.smart_card(ui);
            });

            rows(ui, |ui| {
                step(ui, 5, "Keep it running", self.autostart);
                self.autostart_row(ui);
            });
            ui.add_space(8.0);
            if ui::accent_button(ui, true, "Done").clicked() {
                self.goto(Page::Overview);
            }
        });
        // Close stays in reach.
        self.settings_news(ui, head.with_max_x(head.right() - 90.0));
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
