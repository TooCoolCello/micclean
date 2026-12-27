//! Echo cancellation: what plays on your speakers, and how much of it is taken out of the mic.

use super::*;

impl App {
    pub fn echo(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.step_header(ui, Node::Echo, m);
        let p = ui::pal(ui);
        frame::scroll(ui, |ui| {
            let about = "Everything you hear leaves Hear myself out, so your own voice isn't cancelled";
            ui::setting(ui, icon::SPEAKERS, "What plays on your speakers", about, |ui| {
                if ui::button(ui, true, "Refresh").on_hover_text("Plugged something in?").clicked() {
                    self.refresh_devices();
                }
                let choices = echo_choices(&self.outputs);
                device_or_off(ui, "Sound to cancel", &mut self.saved.devices.echo_ref, &choices, 300.0, echo_label);
            });
            if self.saved.devices.echo_ref.is_none() {
                ui::card(ui, |ui| ui::caption(ui, "Turn this on when you use speakers or open-back headphones: their sound leaks into your mic, so others hear themselves."));
                return;
            }
            ui::card(ui, |ui| {
                level_row(ui, "Playing now", m.echo_ref_db, None);
                let removed = m.echo_erle_db.map_or("Listening".into(), |db| format!("−{db:.0} dB"));
                part_row(ui, "Echo removed", m.echo_erle_db.unwrap_or(0.0) / 40.0, p.accent, &removed);
                ui::row(ui, "Delay of your speakers", |ui| {
                    ui::reading(ui, 60.0, m.echo_delay_ms.map_or("Unknown".into(), |ms| format!("{ms} ms")));
                });
            });
        });
    }
}
