//! The window that says a new version is out.

use super::*;

impl App {
    /// Both check boxes apply whichever button is pressed.
    pub fn update_popup(&mut self, ctx: &egui::Context) {
        let update::State::Available(r) = self.updater.state() else {
            self.update_prompt = false;
            return;
        };
        let (auto, quiet) = (&mut self.saved.auto_update, &mut self.saved.update_popup_off);
        let buttons = [if update::ONE_CLICK { "Update now" } else { "Download" }, "Later"];
        let pressed = ui::dialog(ctx, "update_prompt", &format!("Tacet {} is available", r.version), &buttons, |ui| {
            ui.label(format!("You have {}. {}", update::VERSION, update::HOW));
            ui.add_space(4.0);
            if update::ONE_CLICK {
                ui::check(ui, auto, "Update by itself from now on");
            }
            ui::check(ui, quiet, "Don't show this again");
        });
        let Some(pressed) = pressed else { return };
        self.update_prompt = false;
        self.update_dismissed = Some(r.version.clone());
        if pressed == 0 {
            self.start_update(r);
        }
    }

    /// You asked for it, so it goes in as soon as it's downloaded, whatever you're doing.
    pub fn start_update(&mut self, r: update::Release) {
        self.update_now = true;
        self.updater.download(r);
    }
}
