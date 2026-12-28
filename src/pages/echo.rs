//! Echo cancellation: what plays on your speakers, and how much of it is taken out of the mic.

use super::*;

impl App {
    pub fn echo(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.step_header(ui, Node::Echo, m);
        let on = self.saved.devices.echo_ref.is_some() && m.reason != "no audio";
        let speakers = if on { m.echo_ref_db } else { -120.0 };
        // The number tells it apart from the steps on the other pages.
        self.trace.push(u32::MAX - 5, m.frames, speakers, m.in_db - speakers);
        panels::echo(ui, m, &self.trace, on);
        panels::controls(ui, |ui| {
            let about = "Everything you hear leaves Hear myself out, so your own voice isn't cancelled";
            ui::setting(ui, icon::SPEAKERS, "What plays on your speakers", about, |ui| {
                if ui::button(ui, true, "Refresh").on_hover_text("Plugged something in?").clicked() {
                    self.refresh_devices();
                }
                let choices = echo_choices(&self.outputs);
                device_or_off(ui, "Sound to cancel", &mut self.saved.devices.echo_ref, &choices, 264.0, echo_label);
            });
            let when = "Turn it on if you use speakers or open-back headphones: their sound leaks into your mic, so others hear themselves. Closed headphones don't need it";
            ui::setting(ui, icon::INFO, "When to use it", when, |_| {});
        });
    }
}
