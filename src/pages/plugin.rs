//! A plugin's page: its own window docked in ours, or what keeps it from running.

use super::*;
use ui::Severity;

impl App {
    pub fn plugin(&mut self, ui: &mut egui::Ui, node: Node, key: u32) {
        // A plugin's window lies over everything we paint, so it makes room for menus and dialogs.
        let can_dock = !self.update_prompt
            && !self.show_notices
            && !self.list_over
            && self.preset_edit.is_none()
            && !egui::Popup::is_any_open(ui.ctx())
            && self.hwnd.is_some_and(ui::is_foreground_or_plugin);
        let entry = self.saved.plugins.iter_mut().find(|e| e.key == key);
        let (mut retry, mut again) = (false, false);
        match (entry, self.plugins.get_mut(key)) {
            (Some(e), _) if e.crashed => {
                let why = "It crashed or stopped answering, so it is kept off. Tacet kept running without it.";
                ui::info_bar(ui, Severity::Warning, "This plugin stopped", why, false, |ui| {
                    again = ui::button(ui, true, "Try again").clicked();
                });
                e.crashed &= !again;
            }
            (_, Some(Ok(inst))) => {
                if let Some(why) = &inst.editor_error {
                    ui::info_bar(ui, Severity::Warning, "Its window has a problem", why, false, |_| {});
                }
                let p = ui::pal(ui);
                let rect = ui.available_rect_before_wrap();
                ui.allocate_rect(rect, Sense::hover());
                ui.painter().rect(rect, 4.0, p.graph, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
                let mut dock = can_dock;
                if inst.is_popped_out() {
                    dock = false;
                    let middle = Rect::from_center_size(rect.center(), vec2(rect.width().min(320.0), 80.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(middle).layout(Layout::top_down(Align::Center)), |ui| {
                        ui.label("It is open in its own window");
                        ui.add_space(8.0);
                        dock = ui::accent_button(ui, true, "Bring it back").clicked();
                    });
                } else {
                    let text = "The plugin's own window goes here";
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(14.0), p.text2);
                }
                if dock && let Some((ox, oy)) = self.hwnd.and_then(ui::client_origin) {
                    let px = |v: f32| (v * ui.ctx().pixels_per_point()).round() as i32;
                    let r = rect.shrink(1.0);
                    inst.dock_editor(self.hwnd, ox + px(r.left()), oy + px(r.top()), px(r.width()), px(r.height()), ui.visuals().dark_mode);
                    self.active_docked_plugin = Some(key);
                }
            }
            (_, Some(Err(why))) => {
                ui::info_bar(ui, Severity::Critical, "It didn't load", why, false, |ui| {
                    retry = ui::button(ui, true, "Try again").clicked();
                });
            }
            (None, _) => {
                let how = "Remove it from the list, then add it again.";
                ui::info_bar(ui, Severity::Warning, "This plugin isn't in your settings any more", how, false, |_| {});
            }
            _ if !plugins::SUPPORTED => {
                ui::info_bar(ui, Severity::Info, "Windows only", "Plugins don't run on a Mac yet, so it stays off here.", false, |_| {});
            }
            _ => {
                ui::caption(ui, "Loading the plugin");
            }
        }
        if retry {
            self.plugins.retry(key);
        }
        if again {
            self.set_on(node, true);
        }
    }
}
