//! Tools: checks and fixes you need now and then, and the way to their pages.

use super::*;

impl App {
    pub fn tools(&mut self, ui: &mut egui::Ui) {
        frame::header(ui, "Tools", "Checks and fixes you need now and then", |_| {});
        frame::scroll(ui, |ui| {
            self.smart_notes(ui);
            rows(ui, |ui| {
                self.tool_row(ui, Page::TestMic, "Record 10 seconds and hear them as they were and cleaned", "F6");
                let about = "Listens to your room, then to you reading a few lines, and sets every step for your voice";
                ui::setting(ui, icon::SETUP, "Smart setup", about, |ui| self.smart_button(ui));
                self.tool_row(ui, Page::Learn, "Teach it a noise to mute, or your voice, which it never cuts", "F7");
                self.tool_row(ui, Page::Scope, "What comes in and what goes out, by pitch", "F8");
                let names: Vec<&str> = self.saved.presets.iter().map(|p| p.name.as_str()).collect();
                let about = if names.is_empty() { "Save your settings under a name".into() } else { names.join(", ") };
                ui::setting(ui, icon::PRESET, "Presets", &about, |ui| {
                    self.open_presets |= ui::button(ui, true, "Manage").on_hover_text("Pick, save, rename or delete one (F5)").clicked();
                });
                self.tool_row(ui, Page::Setup, "Your devices and Smart setup, step by step", "F9");
                voice_apps(ui);
                ui::setting(ui, icon::REFRESH, "Restart audio", "Fixes a device that stopped answering", |ui| {
                    if ui::button(ui, true, "Restart").on_hover_text("Restart audio (F12)").clicked() {
                        self.restart();
                    }
                });
            });
        });
    }

    fn tool_row(&mut self, ui: &mut egui::Ui, page: Page, about: &str, key: &str) {
        let title = self.page_name(page);
        ui::setting(ui, self.page_icon(page), &title, about, |ui| {
            if ui::button(ui, true, "Open").on_hover_text(format!("{title} ({key})")).clicked() {
                self.goto(page);
            }
        });
    }
}
