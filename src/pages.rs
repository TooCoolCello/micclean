//! What the page area shows: one file per page, and what several of them use. The effects, the
//! gate and the limiter have their controls in panels.

use crate::*;
use egui::{Align2, FontId, Sense, vec2};

mod echo;
mod learn;
mod mic;
mod output;
mod overview;
mod plugin;
mod scope;
mod settings;
mod setup;
mod step;
mod test_mic;
mod tools;
pub mod tray;
mod update_popup;

pub use learn::OUTDATED;

impl App {
    pub fn show_page(&mut self, ui: &mut egui::Ui, m: &Meters) {
        // Its effect was removed.
        if matches!(self.page, Page::Fx(_)) && self.page.node(&self.saved.params).is_none() {
            self.page = Page::Overview;
        }
        match self.page {
            Page::Overview => self.overview(ui, m),
            Page::Mic => self.mic(ui, m),
            Page::Echo => self.echo(ui, m),
            Page::Noise | Page::Gate | Page::Level | Page::Fx(_) | Page::Limiter => self.step(ui, m),
            Page::Output => self.output(ui, m),
            Page::Tools => self.tools(ui),
            Page::TestMic => self.test_mic(ui),
            Page::Learn => self.learn_page(ui),
            Page::Scope => self.scope_page(ui, m),
            Page::Setup => self.setup(ui),
            Page::Settings => self.settings(ui),
        }
    }

    /// The header of a tool's page, with the way back.
    fn tool_header(&mut self, ui: &mut egui::Ui, about: &str) {
        let title = self.page_name(self.page);
        frame::header(ui, &title, about, |ui| {
            if ui::Btn::new("Close").subtle().show(ui).on_hover_text("Back to where you were (Esc)").clicked() {
                self.leave_tool();
            }
        });
    }
}

/// "−23 dB", or "−∞ dB" at the bottom of a meter.
pub fn level_text(db: f32) -> String {
    if db <= -59.5 { "−∞ dB".into() } else { format!("{db:.0} dB").replace('-', "−") }
}

/// Name left, value right, and the place for a meter between them, on one line. Each has its own
/// place, so a changing value moves nothing.
fn meter_line(ui: &mut egui::Ui, label: &str, value: &str) -> Rect {
    let p = ui::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let name_w = (rect.width() * 0.32).clamp(80.0, 150.0);
    ui::line_at(ui, rect.with_max_x(rect.left() + name_w - 8.0), Align2::LEFT_CENTER, label, FontId::proportional(14.0), p.text);
    ui::line_at(ui, rect.with_min_x(rect.right() - 60.0), Align2::RIGHT_CENTER, value, FontId::proportional(14.0), p.text2);
    let bar = Rect::from_x_y_ranges(rect.left() + name_w..=rect.right() - 68.0, rect.y_range());
    ui::spot(ui, label, rect);
    bar.shrink2(vec2(0.0, 10.0))
}

/// A level from -60 to 0 dB with its name and number, and the zone it should peak in.
pub fn level_row(ui: &mut egui::Ui, label: &str, db: f32, zone: Option<(f32, f32)>) {
    let bar = meter_line(ui, label, &level_text(db));
    ui::meter(ui, bar, db, zone);
}

/// How far something is, from 0 to 1, with its name and a value of its own.
pub fn part_row(ui: &mut egui::Ui, label: &str, part: f32, color: Color32, value: &str) {
    let bar = meter_line(ui, label, value);
    ui.painter().rect_filled(bar, 4.0, ui::pal(ui).track);
    if part > 0.005 {
        ui.painter().rect_filled(bar.with_max_x(bar.left() + (bar.width() * part.min(1.0)).max(8.0)), 4.0, color);
    }
}

/// A thin line that fills up while something is going on.
pub fn progress(ui: &mut egui::Ui, part: f32) {
    let p = ui::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 2.0, p.track);
    ui.painter().rect_filled(rect.with_max_x(rect.left() + rect.width() * part.clamp(0.0, 1.0)), 2.0, p.accent);
}

/// Heading above the cards that belong together.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui::heading(ui, text);
}

/// A drop-down with the devices there are.
pub fn device_combo(ui: &mut egui::Ui, name: &str, picked: &mut String, devices: &[String], width: f32) {
    let shown = if picked.is_empty() { "Pick one" } else { picked.as_str() }.to_string();
    ui::combo(ui, name, &shown, width, |ui| {
        for d in devices {
            if ui::pick_item(ui, d == picked, d).clicked() {
                picked.clone_from(d);
            }
        }
    });
}

/// The same for something that can be off, with a name to show for each device.
pub fn device_or_off(ui: &mut egui::Ui, name: &str, picked: &mut Option<String>, devices: &[String], width: f32, label: impl Fn(&str) -> String) {
    let shown = picked.as_deref().map_or("Off".into(), &label);
    ui::combo(ui, name, &shown, width, |ui| {
        if ui::pick_item(ui, picked.is_none(), "Off").clicked() {
            *picked = None;
        }
        for d in devices {
            if ui::pick_item(ui, picked.as_ref() == Some(d), &label(d)).clicked() {
                *picked = Some(d.clone());
            }
        }
    });
}

/// "CABLE Input runs at 44100 Hz", with what that costs and how to fix it.
fn rate_note(ui: &mut egui::Ui, name: &str, rate: u32, desc: &str) {
    ui::setting(ui, icon::WARNING, &format!("{name} runs at {rate} Hz"), desc, |ui| {
        if ui::button(ui, true, os::SOUND_SETTINGS).clicked() {
            os::sound_settings();
        }
    });
}
