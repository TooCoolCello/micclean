//! Tools: the way to the pages you need now and then.

use super::*;

impl App {
    pub fn tools(&mut self, ui: &mut egui::Ui) {
        frame::header(ui, "Tools", "Check your mic, teach it sounds, or set it up again", |_| {});
        let tools = [
            (Page::TestMic, icon::RECORD, "Test mic", "Record 10 seconds and hear them as they were and cleaned", "F6"),
            (Page::Learn, icon::LEARN, "Learn a sound", "Teach it a noise to mute, or your voice, which it never cuts", "F7"),
            (Page::Scope, icon::SCOPE, "Scope", "What comes in and what goes out, by pitch", "F8"),
            (Page::Setup, icon::SETUP, "Setup", "Your devices, step by step", "F9"),
        ];
        frame::scroll(ui, |ui| {
            for (page, icon, title, about, key) in tools {
                ui::setting(ui, icon, title, about, |ui| {
                    if ui::button(ui, true, "Open").on_hover_text(format!("{title} ({key})")).clicked() {
                        self.goto(page);
                    }
                });
            }
        });
    }
}
