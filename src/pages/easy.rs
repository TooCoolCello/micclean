//! Easy view: one small window with just the basics, for whoever wants to talk and not turn knobs.
//! Looking at it changes nothing, and each control changes only what it names: the whole window
//! finds your settings as it left them.

use super::*;
use ui::{Btn, Severity};

/// How much of the noise each choice removes.
const STRENGTHS: [(f32, &str); 3] = [(0.7, "Light"), (0.85, "Medium"), (1.0, "Strong")];
const TITLE_H: f32 = 48.0;
/// The mic gave nothing at all for this long: a mute switch, maybe.
const SILENT: Duration = Duration::from_secs(10);

/// What the top says in a state: how bad it is, icon, title, line and button.
type Words = (Severity, &'static str, &'static str, &'static str, Option<(&'static str, Fix)>);

fn words(id: &str) -> Option<Words> {
    use Severity::{Critical, Good, Info, Warning};
    let bad = |title, line, button| (Critical, icon::WARNING, title, line, button);
    let warn = |title, line, button| (Warning, icon::WARNING, title, line, button);
    let sound = Some(("Sound settings", Fix::SoundSettings));
    let again = Some(("Try again", Fix::Restart));
    Some(match id {
        "no_input" => bad("No microphone found", "Plug one in. Tacet picks it up by itself.", None),
        "gone" => bad("Your mic is unplugged", "Plug it back in and Tacet carries on. Or pick another one below.", None),
        "no_output" => bad("Your voice goes nowhere yet", "One free helper is missing.", Some(("Show me", Fix::Setup))),
        "stopped" => bad("Tacet can't start", "Another app may be using your mic. Close it, then try again.", again),
        "tuning" => (Info, icon::PAUSE, "Others hear silence for a moment", "Tacet is listening to you.", None),
        "recording" => (Info, icon::MIC, "Talk now, like in a call", "Tacet records you to play it back.", None),
        "playing" => (Info, icon::PAUSE, "Others hear silence for a moment", "You are hearing the recording.", None),
        "muted" => (Warning, icon::PAUSE, "You are muted", "Nobody can hear you.", Some(("Unmute", Fix::Unmute))),
        "bypass" => warn("Cleaning is off", "Others hear your mic as it is.", Some(("Turn on", Fix::BypassOff))),
        "mic_cable" => warn("That isn't a microphone", "Pick your real mic below.", None),
        "pc_into_cable" => warn("Can't hear your PC?", "Windows plays its sound into the helper. Pick your headphones or speakers in Sound settings.", sound),
        "clipping" => warn("Your mic is turned up too far", "Turn it down in Sound settings or on the mic.", sound),
        "failed" => warn("Tacet can't hear your speakers", "Others may hear an echo. Use headphones, or try again.", again),
        "plugin_crash" => warn("An added effect stopped", "Your mic works without it.", Some(("Try it again", Fix::Plugins))),
        "echo_monitor" => warn("You hear yourself, and it cuts into your voice", "Turn that off to sound better.", Some(("Turn it off", Fix::MonitorOff))),
        "quiet" => warn("Your mic is very quiet", "Turn it up in Sound settings, or move closer.", sound),
        "limiter" => warn("You are too loud", "Others may hear it distort.", Some(("Make me quieter", Fix::Quieter))),
        "low" => warn("You are a bit quiet", "Others may have trouble hearing you.", Some(("Make me louder", Fix::Louder))),
        "silent" => (Info, icon::MIC, "Nothing from your mic right now", "Fine if you are quiet. If you are talking, look for a mute switch on your headset.", None),
        "wait" => (Info, icon::MIC, "Say something", "Tacet checks your mic while you talk.", None),
        "good" => (Good, icon::CHECK, "Your mic sounds good", "Others hear your voice, cleaned.", None),
        _ => return None,
    })
}

impl App {
    pub fn easy_window(&mut self, ui: &mut egui::Ui) {
        self.bypass_hold = false; // its button is in the other view
        let p = ui::pal(ui);
        let bare = egui::Frame::new().fill(p.mica);
        let bar = |panel: egui::Panel| panel.exact_size(TITLE_H).resizable(false).show_separator_line(false).frame(bare);
        bar(egui::Panel::top("easy title")).show(ui, easy_title);
        let leave = bar(egui::Panel::bottom("easy foot")).show(ui, |ui| easy_foot(ui, !self.occupied())).inner;
        egui::CentralPanel::default().frame(bare.fill(p.layer)).show(ui, |ui| {
            let r = ui.max_rect();
            ui.painter().hline(r.x_range(), r.top() + 0.5, egui::Stroke::new(1.0, p.card_stroke));
            ui.scope_builder(egui::UiBuilder::new().max_rect(r - egui::Margin { left: 16, right: 16, top: 6, bottom: 0 }), |ui| {
                frame::scroll(ui, |ui| self.easy_page(ui));
            });
        });
        self.smart_dialog(ui.ctx());
        if leave {
            self.set_easy(ui.ctx(), false);
        }
    }

    fn easy_page(&mut self, ui: &mut egui::Ui) {
        // Its own strength stays a choice for as long as you look, so a click is no one-way street.
        let found = (self.saved.params.denoise, self.saved.params.denoise_strength);
        let named = STRENGTHS.iter().find(|s| found.0 && (s.0 - found.1).abs() < 0.005).map(|s| (true, s.0));
        if named.is_none() {
            self.own_noise = Some(found);
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let id = self.easy_state();
        let (severity, icon, title, line, button) = words(id).expect("a test goes through them");
        hero(ui, severity, icon, title, line, button.is_some());
        // Off while nobody hears you. While Tacet records or listens it moves: that is how you see it does.
        let out = if severity == Severity::Critical || matches!(id, "muted" | "playing") { -60.0 } else { self.meter_out_smooth };
        if let Some(fix) = level(ui, out, button) {
            self.fix(ui.ctx(), fix);
        }
        ui.add_space(10.0);

        card(ui, |ui| {
            ui.label("Microphone");
            ui.add_space(2.0);
            let d = &mut self.saved.devices;
            let before = d.input.clone();
            let width = ui.available_width();
            let combo = ui.add_enabled_ui(!(self.calib.is_some() || self.record_progress.is_some()), |ui| device_combo(ui, "Microphone", &mut d.input, &self.inputs, width)).inner;
            if d.input != before {
                d.input_channel = None;
            }
            // Something may have been plugged in since. Tests keep their own list.
            if combo.clicked() && !cfg!(test) {
                self.refresh_devices();
            }
        });
        card(ui, |ui| {
            let mut speakers = self.saved.devices.echo_ref.is_some();
            let changed = pair(ui, "I listen on", |ui| ui::choice(ui, &mut speakers, &[(false, "Headphones"), (true, "Speakers")]));
            if changed {
                self.set_on(Node::Echo, speakers);
            }
            ui::caption(ui, "Pick Speakers for open-back headphones too.");
        });
        card(ui, |ui| {
            let mut noise = named.unwrap_or(found);
            let mut choices: Vec<_> = STRENGTHS.iter().map(|&(s, name)| ((true, s), name)).collect();
            choices.extend(self.own_noise.map(|own| (own, "My own")));
            if pair(ui, "Background noise", |ui| ui::choice(ui, &mut noise, &choices)) {
                (self.saved.params.denoise, self.saved.params.denoise_strength) = noise;
            }
            ui::caption(ui, "Strong removes the most. Go lower if your voice sounds robotic.");
        });

        let ready = severity != Severity::Critical;
        self.hear(ui, ready && !self.occupied());
        ui.add_space(8.0);
        self.tune(ui, ready && !self.occupied() && !self.saved.params.bypass, button.is_none());
        if self.saved.devices.monitor.is_some() {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            frame::inside(ui, row.with_min_x(row.left() + 16.0), |ui| ui.colored_label(ui::pal(ui).text2, "You also hear yourself."));
            ui.scope_builder(egui::UiBuilder::new().max_rect(row.with_max_x(row.right() - 16.0)).layout(Layout::right_to_left(Align::Center)), |ui| {
                if ui.link("Turn it off").clicked() {
                    self.fix(ui.ctx(), Fix::MonitorOff);
                }
            });
        } else {
            ui.add_space(12.0);
        }
    }

    /// The first of these that is true now, by its name in [words].
    fn easy_state(&self) -> &'static str {
        let (d, s) = (&self.saved.devices, &self.stats);
        let problems = self.problems();
        let has = |id| problems.iter().any(|p| p.0 == id);
        let gone = |name: &String, list: &[String]| self.engine.is_none() && !name.is_empty() && !list.contains(name);
        // Of the two that can fail, only what echo cancellation listens to has an echo for others.
        let deaf = self.engine.as_ref().is_some_and(|e| e.failed.iter().any(|(name, _)| Some(name) == d.echo_ref.as_ref()));
        let (heard, average) = (s.voiced >= 100, s.out_peak.round());
        let states = [
            ("no_input", has("no_input")),
            ("gone", gone(&d.input, &self.inputs)),
            ("no_output", has("no_output") || gone(&d.output, &self.outputs)),
            ("stopped", has("stopped")),
            ("tuning", self.calib.is_some()),
            ("recording", self.record_progress.is_some()),
            ("playing", self.playing()),
            ("muted", self.saved.muted),
            ("bypass", has("bypass")),
            ("mic_cable", has("mic_cable")),
            ("pc_into_cable", self.default_is_cable),
            ("clipping", has("clipping")),
            ("failed", has("failed") && deaf),
            ("plugin_crash", has("plugin_crash")),
            ("echo_monitor", has("echo_monitor")),
            ("quiet", has("quiet")),
            ("limiter", has("limiter") || heard && average > ui::GOOD.1),
            ("low", heard && average < ui::GOOD.0),
            ("silent", self.heard.elapsed() > SILENT),
            ("wait", !heard),
        ];
        states.into_iter().find(|s| s.1).map_or("good", |s| s.0)
    }

    /// Records you, then plays it back as it was and cleaned.
    fn hear(&mut self, ui: &mut egui::Ui, can_start: bool) {
        const ABOUT: &str = "Only you hear this. Others hear silence while it plays.";
        if let Some(part) = self.record_progress.filter(|_| self.calib.is_none()) {
            block(ui, icon::RECORD, |ui, text| {
                ui::line_at(ui, text.with_max_y(text.center().y + 4.0), Align2::LEFT_CENTER, "Recording", FontId::proportional(14.0), ui::pal(ui).text);
                frame::inside(ui, text.with_min_y(text.center().y + 4.0).with_max_y(text.center().y + 16.0), |ui| progress(ui, part));
            });
            return;
        }
        if self.clip.is_none() || self.calib.is_some() {
            if action(ui, can_start, false, icon::HEADPHONE, "Hear how I sound", ABOUT) {
                self.start_recording();
            }
            return;
        }
        ui::caption(ui, ABOUT);
        // As high as the row it takes the place of, so the one below stays put.
        ui.add_space(1.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let each = (ui.available_width() - 16.0) / 3.0;
            for (cleaned, name) in [(false, "Before"), (true, "After")] {
                let on = self.playing() && self.plays_cleaned == cleaned;
                if Btn::new(name).icon(if on { icon::STOP } else { icon::PLAY }).on(on).min_width(each).show(ui).clicked() {
                    if on { self.stop_playback() } else { self.play(cleaned) }
                }
            }
            if Btn::new("Record again").enabled(can_start || self.playing()).min_width(each).show(ui).clicked() {
                self.stop_playback();
                self.start_recording();
            }
        });
    }

    /// Smart setup, under the name it has for people. It stands out until done once, if nothing
    /// more pressing does.
    fn tune(&mut self, ui: &mut egui::Ui, can_start: bool, may_stand_out: bool) {
        if self.smart_report.is_empty() || self.calib.is_some() {
            let first = self.saved.smart.is_none();
            let about = if first { "Do this once. About 20 seconds. Others hear silence." } else { "About 20 seconds. Others hear silence." };
            if action(ui, can_start, first && may_stand_out, icon::SETUP, "Tune to my voice", about) {
                self.start_smart();
            }
            return;
        }
        let done = self.smart_undo.is_some();
        let (icon, text) = if done { (icon::CHECK, "Tuned to your voice.") } else { (icon::WARNING, "That didn't work. Read the lines out loud.") };
        let (mut keep, mut undo, mut again) = (false, false, false);
        block(ui, icon, |ui, rect| {
            let mut right = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
            right.spacing_mut().item_spacing.x = 8.0;
            if done {
                undo = Btn::new("Undo").show(&mut right).clicked();
                keep = Btn::new("Keep").show(&mut right).clicked();
            } else {
                again = Btn::new("Try again").enabled(can_start).show(&mut right).clicked();
            }
            let room = rect.with_max_x(right.min_rect().left() - 12.0);
            frame::inside(ui, room, |ui| ui.add(egui::Label::new(text).wrap()));
        });
        if undo && let Some(old) = self.smart_undo.take() {
            self.saved.params = Params { bypass: self.saved.params.bypass, ..old };
        }
        if keep || undo || again {
            (self.smart_report, self.smart_undo) = (Vec::new(), None);
        }
        if again {
            self.start_smart();
        }
    }
}

/// The logo and two buttons. The rest moves the window, and there is no bigger size to click for.
fn easy_title(ui: &mut egui::Ui) {
    let (bar, ctx) = (ui.max_rect(), ui.ctx().clone());
    let drag = ui.interact(bar, ui.scope_id().with("drag"), Sense::CLICK | Sense::DRAG);
    if drag.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    let inner = bar.with_min_x(bar.left() + 16.0);
    frame::inside(ui, inner, |ui| ui::draw_logo(ui, 16.0));
    ui::line_at(ui, bar.with_min_x(bar.left() + 44.0), Align2::LEFT_CENTER, "Tacet", FontId::proportional(12.0), ui::pal(ui).text);
    frame::inside(ui, bar.with_min_x(bar.right() - 92.0), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (kind, cmd) in [(0, ViewportCommand::Minimized(true)), (2, ViewportCommand::Close)] {
            if ui::caption_button(ui, kind, false, TITLE_H).clicked() {
                ctx.send_viewport_cmd(cmd);
            }
        }
    });
}

/// The way to the whole window.
fn easy_foot(ui: &mut egui::Ui, enabled: bool) -> bool {
    let (p, bar) = (ui::pal(ui), ui.max_rect());
    let resp = ui.interact(bar, ui.scope_id().with("detailed"), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, "Detailed view"));
    ui::spot(ui, "Detailed view", bar);
    if enabled && resp.hovered() {
        ui.painter().rect_filled(bar, 0.0, p.subtle);
    }
    ui.painter().hline(bar.x_range(), bar.top() + 0.5, egui::Stroke::new(1.0, p.divider));
    let [text, text2] = if enabled { [p.text, p.text2] } else { [p.text4; 2] };
    let row = bar.shrink2(vec2(16.0, 0.0));
    let name = ui::line_at(ui, row, Align2::LEFT_CENTER, "Detailed view", FontId::proportional(14.0), text);
    ui::line_at(ui, row.with_min_x(name.right() + 16.0), Align2::LEFT_CENTER, "Same sound, every control.", FontId::proportional(12.0), text2);
    ui.painter().text(row.right_center(), Align2::RIGHT_CENTER, icon::CHEVRON_RIGHT, ui::icon_font(12.0), text);
    ui::focus_ring(ui, &resp, -3.0);
    if enabled { resp.clicked() } else { resp.on_hover_text("Not while Tacet listens, records or plays"); false }
}

/// How your mic does, first thing in the window.
fn hero(ui: &mut egui::Ui, severity: Severity, icon: &str, title: &str, line: &str, over_button: bool) {
    let p = ui::pal(ui);
    let room = ui.available_width() - 72.0;
    let mut head = ui.painter().layout_no_wrap(title.into(), ui::title_font(20.0), p.text);
    if head.size().x > room {
        head = ui.painter().layout(title.into(), ui::semibold(16.0), p.text, room);
    }
    let body = ui.painter().layout(line.into(), FontId::proportional(14.0), p.text2, room);
    let text_h = head.size().y + body.size().y;
    // Two lines stay within the space around it, so nothing below moves with the words. Only over
    // a button there is no such space.
    let height = if text_h > if over_button { 64.0 } else { 72.0 } { text_h + 4.0 } else { 64.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{title}. {line}")));
    let (fill, color) = match severity {
        Severity::Good => (p.subtle, p.accent),
        Severity::Info => (p.subtle, p.text2),
        Severity::Warning => (p.warn_bg, p.warn),
        Severity::Critical => (p.danger_bg, p.danger),
    };
    let disc = Pos2::new(rect.left() + 28.0, rect.center().y);
    ui.painter().circle_filled(disc, 28.0, fill);
    ui.painter().text(disc, Align2::CENTER_CENTER, icon, ui::icon_font(24.0), color);
    let at = Pos2::new(rect.left() + 72.0, rect.center().y - text_h / 2.0);
    let below = at + vec2(0.0, head.size().y);
    ui.painter().galley(at, head, p.text);
    ui.painter().galley(below, body, p.text2);
}

/// What goes out, and beside it what to do about the state above.
fn level(ui: &mut egui::Ui, db: f32, button: Option<(&str, Fix)>) -> Option<Fix> {
    let (mut row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    let mut pressed = None;
    if let Some((label, fix)) = button {
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(Layout::right_to_left(Align::Center)));
        if Btn::new(label).accent().show(&mut right).clicked() {
            pressed = Some(fix);
        }
        row.max.x = right.min_rect().left() - 16.0;
    }
    ui::meter(ui, egui::Rect::from_center_size(row.center(), vec2(row.width(), 8.0)), db, None);
    pressed
}

/// A card of this window, with the gap under it.
fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui::card_with(ui, egui::Margin { left: 16, right: 16, top: 10, bottom: 12 }, add);
    ui.add_space(12.0);
}

/// A name with its choices at the right.
fn pair(ui: &mut egui::Ui, name: &str, choices: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    let name = frame::inside(ui, row, |ui| ui.label(name).rect);
    // What stays free after the name is all they get: four of them move closer together.
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(row.with_min_x(name.right() + 12.0)).layout(Layout::right_to_left(Align::Center)));
    choices(&mut right)
}

/// A row that says how something went: its icon, and in the rest of it whatever `add` puts there.
fn block(ui: &mut egui::Ui, icon: &str, add: impl FnOnce(&mut egui::Ui, egui::Rect)) {
    let p = ui::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
    ui.painter().rect(rect, 4.0, p.card, egui::Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
    ui.painter().text(Pos2::new(rect.left() + 26.0, rect.center().y), Align2::CENTER_CENTER, icon, ui::icon_font(20.0), p.text);
    add(ui, rect.with_min_x(rect.left() + 52.0).with_max_x(rect.right() - 16.0));
}

/// A button as wide as the window, with a line about what it does.
fn action(ui: &mut egui::Ui, enabled: bool, accent: bool, icon: &str, title: &str, about: &str) -> bool {
    let p = ui::pal(ui);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{title}. {about}")));
    ui::spot(ui, title, rect);
    let (hot, down) = (enabled && resp.hovered(), enabled && resp.is_pointer_button_down_on());
    let painter = ui.painter();
    let [text, text2] = match (enabled, accent) {
        (false, _) => [p.text4; 2],
        (true, true) => [p.on_accent; 2],
        (true, false) => [p.text, p.text2],
    };
    if accent && enabled {
        painter.rect_filled(rect, 4.0, p.accent.gamma_multiply(if down { 0.8 } else if hot { 0.9 } else { 1.0 }));
    } else {
        let fill = if down { p.control_pressed } else if hot { p.control_hover } else { p.control };
        painter.rect(rect, 4.0, fill, egui::Stroke::new(1.0, p.control_stroke), egui::StrokeKind::Inside);
    }
    painter.text(Pos2::new(rect.left() + 26.0, rect.center().y), Align2::CENTER_CENTER, icon, ui::icon_font(20.0), text);
    let lines = rect.with_min_x(rect.left() + 52.0).with_max_x(rect.right() - 12.0);
    ui::line_at(ui, lines.with_max_y(rect.top() + 28.0).with_min_y(rect.top() + 7.0), Align2::LEFT_CENTER, title, FontId::proportional(14.0), text);
    ui::line_at(ui, lines.with_min_y(rect.top() + 26.0).with_max_y(rect.top() + 45.0), Align2::LEFT_CENTER, about, FontId::proportional(12.0), text2);
    ui::focus_ring(ui, &resp, 4.0);
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shot::{Shot, full_rack};

    /// What Easy view has no words for on purpose: it keeps the problem to itself, for the whole
    /// window to tell. Your mic works all the same.
    const HIDDEN: [&str; 3] = ["missing", "shared_output", "rate"];

    /// Easy view over a full rack, with a noise strength and a listening device of its own.
    fn easy(size: [usize; 2], dark: bool, states: &str) -> Shot {
        let devices = Devices { input: "Microphone".into(), output: "CABLE Input".into(), input_channel: Some(1), monitor: Some("Headphones".into()), ..Default::default() };
        let params = Params { denoise_strength: 0.37, ..full_rack() };
        let presets = vec![Preset { name: "Mine".into(), params: Params::default() }];
        let mut s = Shot::new(Saved { params, devices, presets, presets_seeded: true, last_preset: "Mine".into(), easy: true, ..Default::default() }, Vec::new(), size, dark);
        s.app.inputs.push("Webcam".into());
        states.split_whitespace().for_each(|name| s.state(name));
        s.run(0.3, vec![]);
        s
    }

    fn click(s: &mut Shot, text: &str) {
        let at = s.find(text).unwrap_or_else(|| panic!("no {text}")).center();
        s.act(&format!("click {},{}; wait 0.4", at.x, at.y));
    }

    fn shows(s: &Shot, text: &str) -> bool {
        s.texts().any(|t| t.0 == text)
    }

    /// Everything saved, but for the view itself.
    fn settings(s: &Shot) -> Saved {
        Saved { easy: false, full_size: None, full_max: false, ..parse_saved(Some(&ron::to_string(&s.app.saved).unwrap())).unwrap() }
    }

    fn same(a: &Saved, b: &Saved) -> bool {
        ron::to_string(a).unwrap() == ron::to_string(b).unwrap()
    }

    #[test]
    fn going_there_and_back_changes_nothing() {
        let mut s = easy([1320, 820], true, "");
        s.app.saved.easy = false;
        s.app.goto(Page::Settings);
        s.run(0.3, vec![]);
        let before = settings(&s);
        s.sent.clear();
        let row = s.find("Easy view").unwrap();
        s.act(&format!("click {},{}; wait 0.4", s.page().right() - 60.0, row.center().y));
        assert!(s.app.saved.easy && shows(&s, "I listen on"));
        let sizes = |s: &Shot| s.sent.iter().filter(|c| matches!(c, ViewportCommand::InnerSize(_))).cloned().collect::<Vec<_>>();
        assert_eq!(sizes(&s), [ViewportCommand::InnerSize(EASY)], "once, not every frame");
        click(&mut s, "Detailed view");
        assert!(!s.app.saved.easy && s.app.page == Page::Settings);
        assert_eq!(sizes(&s).len(), 2);
        assert!(same(&settings(&s), &before));
    }

    /// Each control sets what it names, once more changes nothing, and nothing else moves.
    #[test]
    fn every_control_changes_only_its_own() {
        type Change = fn(&mut Saved);
        let steps: [(&str, &str, Change); 11] = [
            ("", "Speakers", |s| s.devices.echo_ref = Some(audio::EVERYTHING.into())),
            ("", "Headphones", |s| s.devices.echo_ref = None),
            ("", "Light", |s| (s.params.denoise, s.params.denoise_strength) = (true, 0.7)),
            ("", "Medium", |s| s.params.denoise_strength = 0.85),
            ("", "Strong", |s| s.params.denoise_strength = 1.0),
            ("", "My own", |s| s.params.denoise_strength = 0.37),
            ("", "Turn it off", |s| s.devices.monitor = None),
            ("low", "Make me louder", |s| s.params.output_gain_db += 3.0),
            ("loud", "Make me quieter", |s| s.params.output_gain_db -= 3.0),
            ("muted", "Unmute", |s| s.muted = false),
            ("bypass", "Turn on", |s| s.params.bypass = false),
        ];
        let mut s = easy([440, 620], true, "");
        for (state, button, change) in steps {
            s.state(if state.is_empty() { "good" } else { state });
            s.run(0.1, vec![]);
            let mut want = settings(&s);
            change(&mut want);
            click(&mut s, button);
            assert!(same(&settings(&s), &want), "{button}");
            if shows(&s, button) && state.is_empty() {
                click(&mut s, button);
                assert!(same(&settings(&s), &want), "{button} again");
            }
        }
        // Another mic starts with both its channels.
        let mut want = settings(&s);
        (want.devices.input, want.devices.input_channel) = ("Webcam".into(), None);
        let combo = s.texts().find(|t| t.0 == "Microphone" && t.1.left() > 40.0).unwrap().1.center();
        s.act(&format!("click {},{}; wait 0.4", combo.x, combo.y));
        click(&mut s, "Webcam");
        assert!(same(&settings(&s), &want), "the microphone");
    }

    #[test]
    fn louder_stops_at_the_end_of_its_range() {
        let mut s = easy([440, 620], true, "low");
        s.app.saved.params.output_gain_db = 29.0;
        click(&mut s, "Make me louder");
        assert_eq!(s.app.saved.params.output_gain_db, 30.0);
        assert!(shows(&s, "Say something"), "it measures again");
    }

    /// The whole window's keys do nothing here, and a held bypass doesn't come along.
    #[test]
    fn its_keys_do_nothing() {
        let mut s = easy([440, 620], true, "");
        let before = settings(&s);
        s.app.bypass_hold = true;
        s.act("key F5; hold ctrl; key F; key M; key Z; key B; key S; key 1; hold none; key F1; key M; key Escape; wait 0.2");
        assert!(same(&settings(&s), &before));
        assert!(!s.app.find.open && !s.app.bypass_hold && s.app.record_progress.is_none() && s.app.page == Page::Overview);
    }

    #[test]
    fn every_problem_has_plain_words() {
        let ids = |text: &'static str, from: &str, to: &str, mark: &str| -> Vec<&'static str> {
            let part = text.split_once(from).unwrap().1.split_once(to).unwrap().0;
            part.split(mark).skip(1).filter_map(|t| t.split_once("\", ")).map(|t| t.0).filter(|id| id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')).collect()
        };
        let problems = ids(include_str!("../main.rs"), "fn problems(&self)", "\n    }\n", "(\"");
        assert!(problems.len() >= 14, "{problems:?}");
        let states = ids(include_str!("easy.rs"), "let states = [", "];", "(\"");
        assert!(states.len() >= 20, "{states:?}");
        for id in &problems {
            assert_ne!(words(id).is_some(), HIDDEN.contains(id), "{id}: give it words in easy.rs, and its place in easy_state(), or hide it");
            assert!(HIDDEN.contains(id) || states.contains(id), "{id} never shows");
        }
        for id in states.into_iter().chain(["good"]) {
            let (_, _, title, line, button) = words(id).unwrap_or_else(|| panic!("no words for {id}"));
            let all = format!("{title} {line} {}", button.map_or("", |b| b.0)).to_lowercase();
            for hard in ["db", "hz", "gate", "bypass", "clip", "limiter", "sample", "driver", "latency", "\u{2014}"] {
                assert!(!all.split(|c: char| !c.is_alphanumeric() && c != '\u{2014}').any(|w| w.starts_with(hard)), "{id}: {hard}");
            }
        }
    }

    /// What is worse goes first.
    #[test]
    fn the_worst_goes_first() {
        let mut s = easy([440, 620], true, "");
        for (state, title) in [
            ("good", "Your mic sounds good"),
            ("silent", "Nothing from your mic right now"),
            ("low", "You are a bit quiet"),
            ("loud", "You are too loud"),
            ("hears_itself", "You hear yourself, and it cuts into your voice"),
            ("pc_into_cable", "Can't hear your PC?"),
            ("miccable", "That isn't a microphone"),
            ("nocable", "Your voice goes nowhere yet"),
            ("gone", "Your mic is unplugged"),
            ("nomic", "No microphone found"),
        ] {
            s.state(state);
            s.run(0.1, vec![]);
            assert!(shows(&s, title), "{state}");
        }
        for (states, title) in [("bypass low", "Cleaning is off"), ("muted bypass", "You are muted"), ("recording muted", "Talk now, like in a call"), ("playing muted", "Others hear silence for a moment"), ("nocable muted", "Your voice goes nowhere yet")] {
            assert!(shows(&easy([440, 620], true, states), title), "{states}");
        }
    }

    /// While something is under way there is no way out, and what plays goes to nobody else.
    #[test]
    fn it_stays_until_you_are_done() {
        for state in ["recording", "playing", "tuning"] {
            let mut s = easy([440, 620], true, state);
            let foot = s.texts().find(|t| t.0 == "Detailed view").unwrap().1.center();
            if state != "tuning" {
                s.act(&format!("click {},{}; wait 0.2", foot.x, foot.y)); // there it cancels
            }
            assert!(s.app.saved.easy, "{state}");
            assert_eq!(s.app.shared.lock().unwrap().mute_sent, state != "recording", "{state}");
            s.app.saved.easy = false;
            assert_eq!(s.app.held_back().is_some(), state == "tuning", "{state} in the whole window");
        }
    }

    #[test]
    fn a_tuning_can_be_kept_or_undone() {
        for (button, gain) in [("Keep", 7.0), ("Undo", Params::default().output_gain_db)] {
            let mut s = easy([440, 620], true, "tuned");
            s.app.saved.params.output_gain_db = 7.0;
            click(&mut s, button);
            assert_eq!(s.app.saved.params.output_gain_db, gain);
            assert!(shows(&s, "Tune to my voice") && s.app.smart_undo.is_none(), "{button}");
        }
        let mut s = easy([440, 620], true, "tuning_failed");
        click(&mut s, "Try again");
        assert!(s.app.calib.is_some());
    }

    /// Nothing lies on anything else in any state, and on a low screen all of it scrolls into view.
    #[test]
    fn every_state_fits() {
        for size in [[440, 620], [440, 480]] {
            for (i, state) in ["", "nomic", "gone", "nocable", "muted", "bypass", "miccable", "recording", "clip", "playing", "tuned", "tuning_failed", "hears_itself", "pc_into_cable", "low", "loud", "good", "silent", "clip tuned hears_itself"].iter().enumerate() {
                let mut s = easy(size, i % 2 == 0, state);
                for low in [false, true] {
                    if low {
                        s.act("scroll 220,300 -40; wait 0.5");
                        assert!(shows(&s, "You also hear yourself."), "{state} at {size:?} doesn't scroll to its end");
                    }
                    let texts: Vec<_> = s.texts().filter(|(t, _)| !t.trim().is_empty()).collect();
                    for (i, (a, at)) in texts.iter().enumerate() {
                        let over = texts[i + 1..].iter().find(|(_, other)| other.shrink(1.0).intersects(at.shrink(1.0)));
                        assert!(over.is_none(), "{state} at {size:?}: {a:?} lies on {over:?}");
                        assert!(at.left() >= 0.0 && at.right() <= 440.0, "{state} at {size:?}: {a:?} is cut");
                    }
                }
            }
        }
    }
}
