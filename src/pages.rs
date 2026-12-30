//! What the page area shows: one file per page, and what several of them use. The effects, the
//! gate and the limiter have their controls in panels.

use crate::*;
use egui::{Align2, FontId, Sense, vec2};

mod easy;
mod echo;
mod learn;
mod mic;
pub mod output;
mod overview;
mod plugin;
mod scope;
mod settings;
mod setup;
mod step;
mod test_mic;
#[cfg(test)]
mod tests;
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
            Page::Output => self.output(ui),
            Page::Tools => self.tools(ui),
            Page::TestMic => self.test_mic(ui, m),
            Page::Learn => self.learn_page(ui),
            Page::Scope => self.scope_page(ui, m),
            Page::Setup => self.setup(ui),
            Page::Settings => self.settings(ui),
        }
        self.smart_dialog(ui.ctx());
    }

    /// Keeps the [history] of the pages that show what goes out.
    fn trace_out(&mut self, m: &Meters) {
        self.trace.push(u32::MAX - 3, m.frames, m.in_db, 0.0, self.out_db(m));
    }

    /// The header of a tool's page, with the way back.
    fn tool_header(&mut self, ui: &mut egui::Ui, about: &str) {
        let title = self.page_name(self.page);
        frame::header(ui, &title, about, |ui| {
            if ui::Btn::new("Close").show(ui).on_hover_text("Back to where you were (Esc)").clicked() {
                self.leave_tool();
            }
        });
    }
}

/// "−23 dB", or "Silent" at the bottom of a meter.
pub fn level_text(db: f32) -> String {
    // The 0 added makes a rounded −0 a plain 0.
    if db <= -59.5 { "Silent".into() } else { format!("{:.0} dB", db.round() + 0.0).replace('-', "−") }
}

/// How much of a meter's line its name takes.
fn name_width(all: f32) -> f32 {
    (all * 0.32).clamp(80.0, 112.0)
}

/// Under the mic's levels, which hold its peaks.
const LOUDEST: &str = "Shows your loudest peaks, each for a moment";

/// What a card's levels should look like, under them and as far in as their bars.
fn level_note(ui: &mut egui::Ui, text: &str) {
    let indent = name_width(ui.available_width()) as i8;
    egui::Frame::new().inner_margin(egui::Margin { left: indent, right: 0, top: 0, bottom: 0 }).show(ui, |ui| ui::caption(ui, text));
}

/// Name left, value right, and the place for a meter between them, on one line. Each has its own
/// place, so a changing value moves nothing.
fn meter_line(ui: &mut egui::Ui, label: &str, value: &str) -> Rect {
    let p = ui::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let name_w = name_width(rect.width());
    ui::line_at(ui, rect.with_max_x(rect.left() + name_w - 8.0), Align2::LEFT_CENTER, label, FontId::proportional(14.0), p.text);
    ui::line_at(ui, rect.with_min_x(rect.right() - 60.0), Align2::RIGHT_CENTER, value, FontId::proportional(14.0), p.text2);
    let bar = Rect::from_x_y_ranges(rect.left() + name_w..=rect.right() - 68.0, rect.y_range());
    ui::spot(ui, label, rect);
    bar.shrink2(vec2(0.0, 10.0))
}

/// A name and what it says now, as high as a level.
fn value_row(ui: &mut egui::Ui, label: &str, value: &str) {
    let p = ui::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let name_w = name_width(rect.width());
    ui::line_at(ui, rect.with_max_x(rect.left() + name_w - 8.0), Align2::LEFT_CENTER, label, FontId::proportional(14.0), p.text);
    ui::line_at(ui, rect.with_min_x(rect.left() + name_w), Align2::RIGHT_CENTER, value, FontId::proportional(14.0), p.text2);
    ui::spot(ui, label, rect);
}

/// Lines under a card's title, as far in as the title.
fn notes(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().inner_margin(egui::Margin { left: 40, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        add(ui);
    });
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

/// The last 6 seconds under their heading: your mic in grey and, where the page has `out`, what goes
/// out over it (Some(false): nothing does). The numbers stand beside the plot, and the marked band
/// is where a voice should peak.
fn history(ui: &mut egui::Ui, trace: &panels::Trace, height: f32, out: Option<bool>) {
    let p = ui::pal(ui);
    let gap = ui.spacing().item_spacing.y;
    let height = height - 20.0 - gap;
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    ui::line_at(ui, head, Align2::LEFT_CENTER, "Last 6 seconds", ui::semibold(14.0), p.text);
    // From the right to the left.
    let keys = [(ui::Mark::Fill, p.accent, "Going out"), (ui::Mark::Fill, p.text4, "From your mic")];
    ui.scope_builder(egui::UiBuilder::new().max_rect(head).layout(Layout::right_to_left(Align::Center)), |ui| {
        ui::legend(ui, if out.is_some() { &keys } else { &keys[1..] });
    });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let plot = Rect::from_min_max(rect.min, rect.max - vec2(34.0, 20.0));
    let painter = ui.painter();
    let x = |ago: f32| plot.right() - plot.width() * (ago / 6.0).min(1.0);
    let y = |db: f32| plot.bottom() - plot.height() * ui::meter_at(db);
    let words = |at: Pos2, align: Align2, text: &str| painter.text(at, align, text, FontId::proportional(11.0), p.text2);
    painter.rect_filled(plot, 4.0, p.graph);
    painter.rect_filled(Rect::from_x_y_ranges(plot.x_range(), y(ui::GOOD.1)..=y(ui::GOOD.0)), 0.0, p.text.gamma_multiply(0.05));
    for (ago, text, align) in [(6.0, "6 s ago", Align2::LEFT_CENTER), (4.0, "4 s", Align2::CENTER_CENTER), (2.0, "2 s", Align2::CENTER_CENTER), (0.0, "now", Align2::RIGHT_CENTER)] {
        if align == Align2::CENTER_CENTER {
            painter.vline(x(ago), plot.y_range(), Stroke::new(1.0, p.grid));
        }
        words(Pos2::new(x(ago), plot.bottom() + 11.0), align, text);
    }
    let big = height > 210.0;
    for (db, text) in [(-12.0, "−12"), (-24.0, "−24"), (-36.0, "−36"), (-48.0, "−48")] {
        if big || db % 24.0 == 0.0 {
            painter.hline(plot.x_range(), y(db), Stroke::new(1.0, p.grid));
            words(Pos2::new(rect.right(), y(db)), Align2::RIGHT_CENTER, text);
        }
    }
    let area = |level: &dyn Fn((f32, f32, f32)) -> f32, color: Color32| {
        let edge: Vec<Pos2> = trace.levels().map(|l| Pos2::new(x(l.0), y(level(l)))).collect();
        painter.add(graphs::band_fill(edge.iter().map(|&at| (at, Pos2::new(at.x, plot.bottom()))), color));
        painter.add(egui::Shape::line(edge, Stroke::new(1.0, color))); // smooths its edge
    };
    area(&|l| l.1, p.graph.lerp_to_gamma(p.text, 0.2));
    if out == Some(true) {
        area(&|l| l.2, p.graph.lerp_to_gamma(p.accent, 0.55));
    }
    if big {
        words(Pos2::new(plot.right() - 10.0, y(ui::GOOD.1) - 9.0), Align2::RIGHT_CENTER, "Good level");
    }
}

/// The controls of a page whose graph takes the room under them. In a low window they scroll and
/// the graph stays, lower than usual when a message on top of the page takes room too.
fn over_graph(ui: &mut egui::Ui, controls: impl FnOnce(&mut egui::Ui)) {
    let id = ui.scope_id().with("over graph");
    let want = ui.data(|d| d.get_temp(id)).unwrap_or(f32::INFINITY);
    let mut room = ui.available_rect_before_wrap();
    let left = room.height() - frame::Fit::of(ui).gap();
    let graph = 190.0_f32.min(left - want.min(160.0)).max(90.0);
    room.max.y = room.top() + want.min(left - graph);
    let mut part = ui.new_child(egui::UiBuilder::new().max_rect(room));
    let used = frame::scroll(&mut part, |ui| {
        controls(ui);
        ui.min_rect().height()
    });
    ui.advance_cursor_after_rect(room);
    remember_height(ui, id, want, used);
}

/// Keeps how high a part of the page is, and draws the frame again when it isn't what it was laid
/// out with.
fn remember_height(ui: &egui::Ui, id: egui::Id, was: f32, is: f32) {
    if (is - was).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, is));
        ui.ctx().request_discard("a part of the page has another height");
    }
}

/// Cards that belong together sit closer than the parts of a page.
fn rows<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        add(ui)
    }).inner
}

/// A settings card with a slider in dB, and its number to type in.
fn gain_setting(ui: &mut egui::Ui, icon: &str, name: &str, desc: &str, value: &mut f32, lo: f32) {
    ui::setting(ui, icon, name, desc, |ui| {
        ui::Slider::new(name, value, lo, 30.0, 0.5, 0.0, "dB").width(96.0).number_box(ui);
        ui.add_space(4.0);
        ui::Slider::new(name, value, lo, 30.0, 0.5, 0.0, "dB").width(200.0).bare(ui);
    });
}

/// "Show steps", with how to connect a voice or streaming app under it.
fn steps_button(ui: &mut egui::Ui) {
    let btn = ui::button(ui, true, "Show steps");
    ui::flyout(&btn, 360.0, |ui| {
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            // The menu it opens in stretches lines to its width.
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui::heading(ui, VOICE_APPS);
                steps(ui);
            });
        });
    });
}

const VOICE_APPS: &str = "Set up Discord or OBS";

/// What to pick in the other apps, and how behind a button.
fn voice_apps(ui: &mut egui::Ui) {
    ui::setting(ui, icon::HELP, VOICE_APPS, &voice_apps_about(), steps_button);
}

fn voice_apps_about() -> String {
    format!("Pick {} as the microphone there and turn off their noise suppression", os::cable::MIC)
}

fn steps(ui: &mut egui::Ui) {
    for line in os::cable::STEPS {
        ui.label(*line);
    }
}

/// Heading above the cards that belong together.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui::heading(ui, text);
}

/// Looks for devices again, beside their drop-down.
fn refresh_button(ui: &mut egui::Ui) -> bool {
    ui::Btn::new("Refresh").icon(icon::REFRESH).subtle().icon_only(true).show(ui).on_hover_text("Plugged something in?").clicked()
}

/// A drop-down with the devices there are.
pub fn device_combo(ui: &mut egui::Ui, name: &str, picked: &mut String, devices: &[String], width: f32) -> egui::Response {
    let shown = if picked.is_empty() { "Pick one" } else { picked.as_str() }.to_string();
    ui::combo(ui, name, &shown, width, |ui| {
        if devices.is_empty() {
            ui::menu_item(ui, false, "", "Nothing found", "");
        }
        for d in devices {
            if ui::pick_item(ui, d == picked, d).clicked() {
                picked.clone_from(d);
            }
        }
    })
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
