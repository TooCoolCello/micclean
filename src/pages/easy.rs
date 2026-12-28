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
        "no_output" => bad("Your voice goes nowhere yet", "One free helper is missing.", Some(("Show me", Fix::Cable))),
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
            let step = self.first_step();
            let r = r - egui::Margin { left: 16, right: 16, top: if step.is_some() { 20 } else { 6 }, bottom: 0 };
            // Its own id, so a step doesn't start where the last one was scrolled to.
            ui.scope_builder(egui::UiBuilder::new().id_salt(step).max_rect(r), |ui| {
                frame::scroll(ui, |ui| match step {
                    None => self.easy_page(ui),
                    Some(1) => self.step_mic(ui),
                    Some(2) => self.step_cable(ui, r.height()),
                    Some(_) => self.step_discord(ui, r.height()),
                });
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
            self.fix(fix);
        }
        ui.add_space(10.0);

        card(ui, |ui| {
            ui.label("Microphone");
            ui.add_space(2.0);
            self.mic_combo(ui);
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
        self.tune(ui, ready && !self.occupied() && !self.saved.params.bypass, matches!(severity, Severity::Good | Severity::Info));
        if self.saved.devices.monitor.is_some() {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            frame::inside(ui, row.with_min_x(row.left() + 16.0), |ui| ui.colored_label(ui::pal(ui).text2, "You also hear yourself."));
            ui.scope_builder(egui::UiBuilder::new().max_rect(row.with_max_x(row.right() - 16.0)).layout(Layout::right_to_left(Align::Center)), |ui| {
                if ui.link("Turn it off").clicked() {
                    self.fix(Fix::MonitorOff);
                }
            });
        } else {
            ui.add_space(12.0);
        }
    }

    /// The list of microphones. Another one starts with both its channels.
    fn mic_combo(&mut self, ui: &mut egui::Ui) {
        let d = &mut self.saved.devices;
        let before = d.input.clone();
        let width = ui.available_width();
        let combo = ui.add_enabled_ui(!(self.calib.is_some() || self.record_progress.is_some()), |ui| device_combo(ui, "Microphone", &mut d.input, &self.inputs, width)).inner;
        if d.input != before {
            d.input_channel = None;
        }
        // Something may have been plugged in since.
        if combo.clicked() {
            self.refresh_devices();
        }
    }

    /// Which of the three first steps is next, until the last one's Done. Worked out and not kept:
    /// after a restart in between they go on by themselves.
    pub fn first_step(&self) -> Option<u8> {
        let step = if self.saved.devices.input.is_empty() || !self.listen_picked {
            1
        } else if !self.has_cable() && !self.cable_later {
            2
        } else {
            3
        };
        (!self.saved.setup_done).then_some(step)
    }

    fn has_cable(&self) -> bool {
        self.outputs.iter().any(|n| os::cable::is_send(n))
    }

    /// Speakers or not, as you said before a restart. Headphones leave no trace but the cable, which
    /// only comes after them.
    fn picked_before(&self) -> Option<bool> {
        let speakers = self.saved.devices.echo_ref.is_some();
        (speakers || !self.first_start && self.has_cable()).then_some(speakers)
    }

    /// Your mic, and what you listen on, which is this step's Next.
    fn step_mic(&mut self, ui: &mut egui::Ui) {
        let id = match self.easy_state() {
            id @ ("no_input" | "gone" | "mic_cable") => id,
            _ if !self.running() => "stopped",
            _ => "",
        };
        let line = words(id).map_or("Pick your microphone. The bar moves when you talk.".into(), |w| format!("{}. {}", w.2, w.3));
        step_head(ui, 1, "Say something", &line);
        let ready = !matches!(id, "no_input" | "gone");
        ui::card_with(ui, egui::Margin::same(16), |ui| {
            self.mic_combo(ui);
            ui.add_space(12.0);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            ui::meter(ui, bar, if ready { self.meter_in_smooth } else { -60.0 }, None);
        });
        ui.add_space(32.0);
        ui.label(RichText::new("What do you listen on?").font(ui::title_font(20.0)));
        ui.add_space(12.0);
        let speakers = self.saved.devices.echo_ref.is_some();
        let marked = self.picked_before();
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 164.0), Sense::hover());
        let half = (row.width() - 12.0) / 2.0;
        let left = row.with_max_x(row.left() + half);
        let right = row.with_min_x(row.right() - half);
        for (place, choice, icon, name) in [(left, false, icon::HEADPHONE, "Headphones"), (right, true, icon::SPEAKERS, "Speakers")] {
            if tile(ui, place, ready, marked == Some(choice), icon, name) {
                if choice != speakers {
                    self.set_on(Node::Echo, choice);
                }
                self.listen_picked = true;
            }
        }
        ui.add_space(12.0);
        ui::caption(ui, "Open-back headphones count as speakers.");
        ui.add_space(16.0);
    }

    /// The cable other apps hear you through. Once it's there, the watchdog picks it and the last
    /// step follows by itself.
    fn step_cable(&mut self, ui: &mut egui::Ui, room: f32) {
        let whose = if cfg!(windows) { ": VB-Cable, by VB-Audio" } else { "" };
        step_head(ui, 2, "One free helper", &format!("Discord and other apps need a free helper to get your cleaned voice{whose}."));
        let p = ui::pal(ui);
        ui::card_with(ui, egui::Margin::same(16), |ui| {
            if cfg!(not(windows)) {
                ui.label(os::cable::note().unwrap_or(os::cable::MISSING_NOTE.into()));
                return;
            }
            ui.spacing_mut().item_spacing.y = 14.0;
            for (n, text) in [("1", "Download it and unpack it."), ("2", "Right-click the setup file, choose Run as administrator."), ("3", "Restart the PC if it asks. Tacet comes back here by itself.")] {
                let row = ui.available_rect_before_wrap();
                let text = ui.scope_builder(egui::UiBuilder::new().max_rect(row.with_min_x(row.left() + 32.0)), |ui| ui.label(text).rect).inner;
                ui.painter().text(Pos2::new(row.left(), text.top()), Align2::LEFT_TOP, n, ui::semibold(14.0), p.accent);
            }
        });
        ui.add_space(20.0);
        if Btn::new(os::cable::GET).accent().min_width(ui.available_width()).show(ui).clicked() {
            os::cable::get();
        }
        ui.add_space(20.0);
        let waiting = format!("Waiting for {}...", os::cable::NAME);
        let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &waiting));
        let text = ui.painter().text(row.center() + vec2(14.0, 0.0), Align2::CENTER_CENTER, &waiting, FontId::proportional(14.0), p.text2);
        // Turned by the window's own 30 frames a second: egui's spinner redraws at the monitor's.
        let turn = if ui::anim_time(1.0) > 0.0 { ui.input(|i| i.time) as f32 * 4.0 } else { 0.0 };
        let middle = Pos2::new(text.left() - 20.0, row.center().y);
        let arc = (0..=16).map(|i| middle + 7.0 * egui::Vec2::angled(turn + i as f32 * 0.25)).collect();
        ui.painter().line(arc, egui::Stroke::new(2.0, p.accent));
        to_the_bottom(ui, room, 26.0);
        ui.vertical_centered(|ui| {
            if ui.link("Do this later").clicked() {
                self.cable_later = true;
            }
        });
        ui.add_space(22.0);
    }

    /// What to set in Discord, and how Tacet goes on from here.
    fn step_discord(&mut self, ui: &mut egui::Ui, room: f32) {
        step_head(ui, 3, "Last step: tell Discord", "In Discord open User Settings, then Voice & Video.");
        let p = ui::pal(ui);
        ui::card_with(ui, egui::Margin::same(16), |ui| {
            ui.spacing_mut().item_spacing.y = 14.0;
            for (name, value) in [("Input Device", os::cable::MIC), ("Input Profile", "Studio")] {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                frame::inside(ui, row, |ui| ui.colored_label(p.text2, name));
                frame::inside(ui, row.with_min_x(row.left() + 116.0), |ui| ui.label(RichText::new(value).font(ui::semibold(14.0))));
            }
            ui::caption(ui, "No such row? Turn off Noise Suppression, Echo Cancellation and Automatic Gain Control.");
        });
        ui.add_space(12.0);
        if update::ONE_CLICK {
            let about = "Tacet updates itself when you are not talking.";
            card(ui, |ui| {
                pair(ui, about, |ui| ui::switch(ui, &mut self.saved.auto_update, about).changed());
            });
        }
        if !self.saved.close_quits {
            let place = if cfg!(windows) { "near the clock" } else { "in the menu bar" };
            ui.colored_label(p.text2, format!("Closing this window keeps Tacet running, {place}."));
        }
        to_the_bottom(ui, room, 32.0);
        if Btn::new("Done").accent().min_width(ui.available_width()).show(ui).clicked() {
            (self.saved.setup_done, self.page) = (true, Page::Overview);
        }
        ui.add_space(16.0);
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

/// How far you are, and what a step wants from you.
fn step_head(ui: &mut egui::Ui, n: u8, title: &str, line: &str) {
    ui.spacing_mut().item_spacing.y = 0.0;
    ui::caption(ui, format!("Step {n} of 3"));
    ui.add_space(4.0);
    ui.label(RichText::new(title).font(ui::title_font(28.0)));
    ui.add_space(4.0);
    ui.colored_label(ui::pal(ui).text2, line);
    ui.add_space(20.0);
}

/// Puts what comes next, this high, at the window's lower edge if there is room above it.
fn to_the_bottom(ui: &mut egui::Ui, room: f32, height: f32) {
    ui.add_space((room - ui.min_rect().height() - height - 16.0).max(16.0));
}

/// A big button: an icon over its name.
fn tile(ui: &mut egui::Ui, rect: egui::Rect, enabled: bool, marked: bool, icon: &str, name: &str) -> bool {
    let p = ui::pal(ui);
    let resp = ui.interact(rect, ui.scope_id().with(name), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, marked, name));
    let painter = ui.painter();
    painter.rect(rect, 4.0, control_fill(p, &resp, enabled), if marked { egui::Stroke::new(2.0, p.accent) } else { egui::Stroke::new(1.0, p.control_stroke) }, egui::StrokeKind::Inside);
    let [color, text] = if enabled { [p.accent, p.text] } else { [p.text4; 2] };
    painter.text(rect.center() - vec2(0.0, 16.0), Align2::CENTER_CENTER, icon, ui::icon_font(32.0), color);
    painter.text(rect.center() + vec2(0.0, 22.0), Align2::CENTER_CENTER, name, ui::semibold(14.0), text);
    ui::focus_ring(ui, &resp, 4.0);
    enabled && resp.clicked()
}

fn control_fill(p: &ui::Palette, resp: &egui::Response, enabled: bool) -> egui::Color32 {
    if enabled && resp.is_pointer_button_down_on() {
        p.control_pressed
    } else if enabled && resp.hovered() {
        p.control_hover
    } else {
        p.control
    }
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
        painter.rect(rect, 4.0, control_fill(p, &resp, enabled), egui::Stroke::new(1.0, p.control_stroke), egui::StrokeKind::Inside);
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

    /// What the watchdog does three seconds on, with these plugged in.
    fn plugged_in(s: &mut Shot, inputs: &[&str], outputs: &[&str]) {
        (s.app.inputs, s.app.outputs) = (inputs.iter().map(|n| n.to_string()).collect(), outputs.iter().map(|n| n.to_string()).collect());
        s.app.next_check = Instant::now();
        s.app.watchdog();
        s.run(0.3, vec![]);
    }

    /// Someone new with neither a mic nor the cable: each turns up while its step waits for it.
    #[test]
    fn the_first_steps_go_on_by_themselves() {
        let mut s = Shot::new(Saved { easy: true, ..Default::default() }, Vec::new(), [440, 620], true);
        (s.app.saved.setup_done, s.app.first_start) = (false, true);
        plugged_in(&mut s, &[], &["Headphones"]);
        assert!(shows(&s, "Step 1 of 3") && shows(&s, "No microphone found. Plug one in. Tacet picks it up by itself."));
        click(&mut s, "Speakers");
        assert!(shows(&s, "Step 1 of 3") && s.app.saved.devices.echo_ref.is_none(), "grey without a mic");
        plugged_in(&mut s, &["CABLE Output", "Microphone"], &["Headphones"]);
        assert!(s.app.saved.devices.input == "Microphone" && shows(&s, "Pick your microphone. The bar moves when you talk."));
        click(&mut s, "Speakers");
        assert!(s.app.saved.devices.echo_ref.is_some() && shows(&s, "Step 2 of 3") && shows(&s, &format!("Waiting for {}...", os::cable::NAME)));
        plugged_in(&mut s, &["Microphone"], &["Headphones"]);
        assert!(shows(&s, "Step 2 of 3") && s.app.saved.devices.output.is_empty());
        plugged_in(&mut s, &["Microphone"], &["Headphones", os::cable::SEND]);
        assert!(shows(&s, "Step 3 of 3") && s.app.saved.devices.output == os::cable::SEND);
        assert!(!s.app.saved.setup_done, "only Done ends them");
        click(&mut s, "Done");
        assert!(s.app.saved.setup_done && s.app.saved.easy && s.app.page == Page::Overview);
        assert!(shows(&s, "I listen on") && shows(&s, "Tune to my voice") && s.app.saved.smart.is_none());
    }

    /// Without the cable you get to the end too, and what is missing leads back to it.
    #[test]
    fn the_cable_can_wait() {
        let mut s = easy([440, 480], false, "first2");
        let to_its_end = "scroll 220,300 -40; wait 0.5";
        s.act(to_its_end);
        click(&mut s, "Do this later");
        assert!(shows(&s, "Last step: tell Discord"), "a step starts at its top");
        s.act(to_its_end);
        click(&mut s, "Done");
        assert!(shows(&s, "Your voice goes nowhere yet"));
        let before = settings(&s);
        click(&mut s, "Show me");
        assert!(s.app.first_step() == Some(2) && s.app.saved.easy);
        plugged_in(&mut s, &["Microphone"], &[os::cable::SEND]);
        s.act(to_its_end);
        click(&mut s, "Done");
        let want = Saved { devices: Devices { output: os::cable::SEND.into(), ..before.devices.clone() }, ..before };
        assert!(shows(&s, "Say something") && same(&settings(&s), &want), "nothing else moved");
        // It was there and is gone.
        s.app.outputs.clear();
        s.run(0.1, vec![]);
        click(&mut s, "Show me");
        assert_eq!(s.app.first_step(), Some(2));
    }

    /// Back after a restart, step 1 marks your answer from before, so it is one click.
    #[test]
    fn a_restart_marks_what_you_picked() {
        let mut s = easy([440, 620], true, "first1");
        assert_eq!(s.app.picked_before(), None, "the cable was there before Tacet");
        s.app.first_start = false;
        assert_eq!(s.app.picked_before(), Some(false), "it came after Headphones");
        s.app.saved.devices.echo_ref = Some("Headphones".into());
        assert_eq!(s.app.picked_before(), Some(true));
        // Pressed again, it keeps the device it listens to.
        click(&mut s, "Speakers");
        assert!(shows(&s, "Step 3 of 3") && s.app.saved.devices.echo_ref.as_deref() == Some("Headphones"));
    }

    #[test]
    fn leaving_the_steps_opens_setup() {
        for step in ["first1", "first2", "first3"] {
            let mut s = easy([440, 620], true, step);
            click(&mut s, "Detailed view");
            assert!(!s.app.saved.easy && !s.app.saved.setup_done && s.app.page == Page::Setup, "{step}");
        }
    }

    /// The switch in the last step is the one that lets updates install, and none does before Done.
    #[test]
    fn nothing_installs_before_done() {
        let mut s = easy([440, 620], true, "first3");
        (s.app.installed, s.app.last_voice) = (true, Instant::now() - Duration::from_secs(60));
        if update::ONE_CLICK {
            let row = s.find("Tacet updates itself").unwrap();
            for on in [false, true] {
                s.act(&format!("click {},{}; wait 0.4", 440.0 - 16.0 - 16.0 - 20.0, row.center().y));
                assert_eq!(s.app.saved.auto_update, on);
            }
        }
        assert!(!s.app.may_update());
        click(&mut s, "Done");
        assert!(s.app.may_update());
        s.app.last_voice = Instant::now();
        assert!(!s.app.may_update(), "not while you talk");
    }

    /// Nothing lies on anything else in any state, and on a low screen all of it scrolls into view.
    #[test]
    fn every_state_fits() {
        for size in [[440, 620], [440, 480]] {
            for (i, state) in ["", "nomic", "gone", "nocable", "muted", "bypass", "miccable", "recording", "clip", "playing", "tuned", "tuning_failed", "hears_itself", "pc_into_cable", "low", "loud", "good", "silent", "clip tuned hears_itself", "first1", "first1 nomic", "first1 gone", "first2", "first3"].iter().enumerate() {
                let mut s = easy(size, i % 2 == 0, state);
                let last = match state.split(' ').next() {
                    Some("first1") => "Open-back headphones count as speakers.",
                    Some("first2") => "Do this later",
                    Some("first3") => "Done",
                    _ => "You also hear yourself.",
                };
                for low in [false, true] {
                    if low {
                        s.act("scroll 220,300 -40; wait 0.5");
                        assert!(shows(&s, last), "{state} at {size:?} doesn't scroll to its end");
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
    // ---- review-1: what could hurt someone ----

    struct Mem(String);
    impl eframe::Storage for Mem {
        fn get_string(&self, _: &str) -> Option<String> { Some(self.0.clone()) }
        fn set_string(&mut self, _: &str, value: String) { self.0 = value; }
        fn remove_string(&mut self, _: &str) {}
        fn flush(&mut self) {}
    }
    fn start(first: bool, saved: &str) -> App {
        let store = Mem(saved.into());
        let mut cc = eframe::CreationContext::_new_kittest(Default::default());
        cc.storage = Some(&store);
        App::new(&cc, first)
    }
    /// One pass of the real logic(), as with the window up or in the tray.
    fn logic(s: &mut Shot) {
        s.app.next_update_check = Instant::now() + Duration::from_secs(3600); // never asks GitHub
        let ctx = s.ctx.clone();
        eframe::App::logic(&mut s.app, &ctx, &mut eframe::Frame::_new_kittest());
    }

    #[test]
    fn rv_update_waits_for_you() {
        let mut closed = Vec::new();
        for (easy_view, what) in [(true, "idle"), (true, "talking"), (true, "tuning"), (true, "recording"), (true, "playing"), (true, "setup"), (false, "talking"), (false, "tuning"), (false, "recording")] {
            let mut s = easy([440, 620], true, if what == "playing" { "clip" } else { "" });
            s.app.saved.easy = easy_view;
            (s.app.installed, s.app.saved.auto_update) = (true, true);
            s.app.last_voice = Instant::now() - Duration::from_secs(11);
            assert!(s.app.may_update(), "{what}: a pause, so the download may begin");
            s.app.updater.set(update::State::Installing); // what install() does first; the download runs on its own thread
            s.run(0.1, vec![]);
            match what {
                "talking" => s.app.last_voice = Instant::now(),
                "tuning" if easy_view => click(&mut s, "Tune to my voice"),
                "tuning" => s.app.start_smart(),
                "recording" => {
                    if easy_view { click(&mut s, "Hear how I sound"); assert!(s.app.shared.lock().unwrap().record.is_some(), "the click started it"); }
                    s.state("recording"); // the audio thread's answer
                }
                "playing" => { click(&mut s, "After"); s.app.rendering = Some(std::thread::spawn(|| { std::thread::sleep(Duration::from_secs(2)); Vec::new() })); }
                "setup" => { s.state("nocable"); s.app.fix(Fix::Cable); }
                _ => (),
            }
            s.run(0.1, vec![]);
            assert_eq!(s.app.may_update(), what == "idle", "{what}");
            s.app.updater.set(update::State::Restarting); // what install() does when the download is through
            logic(&mut s);
            if s.app.quitting && what != "idle" { closed.push(format!("{}: {what}", if easy_view { "Easy" } else { "Detailed" })); }
        }
        assert!(closed.is_empty(), "Tacet closed itself in the middle of: {closed:?}");
    }

    #[test]
    fn rv_gate_off_counts_as_talking() {
        // Goes out in full (no gate), and is 100% voice.
        let p = Params { gate: false, gate_threshold_db: -20.0, ..Params::default() };
        let m = dsp::Meters { vad: 0.95, in_db: -22.0, out_db: -14.0, gate_level_db: -30.0, ..Default::default() };
        let mut st = Stats::default();
        st.look(&m, &p, 0.1, Instant::now());
        assert!(st.last_voice.is_some(), "others hear you, and an update thinks you're quiet");
    }

    #[test]
    fn rv_show_me_keeps_my_output() {
        let mut s = easy([440, 620], true, "");
        s.app.saved.devices.output = "Voicemeeter Input".into(); // not started yet
        s.run(0.2, vec![]);
        assert!(shows(&s, "Your voice goes nowhere yet"));
        let before = settings(&s);
        click(&mut s, "Show me");
        plugged_in(&mut s, &["Microphone"], &["CABLE Input", "Headphones", "Voicemeeter Input"]); // started now
        let now = settings(&s);
        assert_eq!((now.devices.output.as_str(), now.setup_done), (before.devices.output.as_str(), before.setup_done));
    }

    fn entry(key: u32, name: &str, crashed: bool) -> plugins::Entry {
        plugins::Entry { key, info: plugins::Info { format: plugins::Format::Vst3, path: "C:/none.vst3".into(), uid: format!("{key}"), name: name.into(), vendor: String::new() }, state: "00ff".into(), crashed }
    }

    #[test]
    fn rv_try_again_turns_on_only_what_stopped() {
        let mut s = easy([440, 620], true, "good");
        s.app.saved.plugins = vec![entry(1, "Old one", true), entry(2, "New one", true)];
        let free: Vec<usize> = (0..s.app.saved.params.rack.len()).filter(|&i| s.app.saved.params.rack[i].is_none()).collect();
        s.app.saved.params.rack[free[0]] = Some(dsp::Slot { id: 901, on: false, fx: Fx::Plugin { key: 1 } }); // stopped long ago, left off
        s.app.saved.params.rack[free[1]] = Some(dsp::Slot { id: 902, on: false, fx: Fx::Plugin { key: 2 } });
        s.app.plugin_crash = Some("New one (it stopped)".into());
        s.run(0.2, vec![]);
        click(&mut s, "Try it again");
        let on: Vec<bool> = [free[0], free[1]].map(|i| s.app.saved.params.rack[i].unwrap().on).to_vec();
        assert_eq!(on, [false, true]);
    }

    #[test]
    fn rv_window_size_from_a_maximized_window() {
        let mut s = easy([1320, 820], true, "");
        s.app.saved.easy = false;
        let mut sizes = Vec::new();
        for (max, inner, to) in [(false, [1500.0, 900.0], None), (true, [1920.0, 1040.0], Some(true)), (false, [440.0, 620.0], Some(false))] {
            let mut input = egui::RawInput::default();
            let v = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            (v.maximized, v.inner_rect, v.outer_rect) = (Some(max), Some(Rect::from_min_size(Pos2::ZERO, inner.into())), Some(Rect::from_min_size(Pos2::ZERO, inner.into())));
            let ctx = s.ctx.clone();
            let out = ctx.run_ui(input, |ui| {
                eframe::App::ui(&mut s.app, ui, &mut eframe::Frame::_new_kittest());
                if let Some(on) = to { let c = ui.ctx().clone(); s.app.set_easy(&c, on); }
            });
            sizes.push(out.viewport_output[&egui::ViewportId::ROOT].commands.iter().filter(|c| matches!(c, ViewportCommand::InnerSize(_) | ViewportCommand::Maximized(_))).cloned().collect::<Vec<_>>());
        }
        assert_eq!(sizes[2], [ViewportCommand::InnerSize(vec2(1500.0, 900.0)), ViewportCommand::Maximized(true)]);
    }

    #[test]
    fn rv_undo_keeps_what_came_after() {
        let mut s = easy([440, 620], true, "tuned");
        s.app.smart_undo = Some(s.app.saved.params.clone());
        s.app.saved.params.output_gain_db = 7.0; // what tuning changed
        s.run(0.1, vec![]);
        click(&mut s, "Light");
        assert_eq!(s.app.saved.params.denoise_strength, 0.7);
        click(&mut s, "Undo");
        assert_eq!((s.app.saved.params.denoise_strength, s.app.saved.params.output_gain_db), (0.7, Params::default().output_gain_db));
    }

    /// A muted person clicks everything there is, and stays muted from start to end.
    #[test]
    fn rv_only_unmute_unmutes() {
        let mut s = easy([440, 620], true, "muted");
        let quiet = |s: &Shot, after: &str| assert!(s.app.saved.muted && s.app.shared.lock().unwrap().mute_sent, "live after {after}");
        for b in ["Speakers", "Headphones", "Light", "Strong", "Turn it off", "Hear how I sound", "Tune to my voice"] {
            click(&mut s, b);
            quiet(&s, b);
        }
        s.app.calib = None;
        for st in ["tuned", "tuning_failed", "clip"] {
            s.state(st);
            s.run(0.1, vec![]);
            quiet(&s, st);
        }
        for b in ["After", "Before", "Record again"] {
            click(&mut s, b);
            s.run(0.5, vec![]);
            quiet(&s, b);
        }
        s.app.record_progress = None;
        s.app.shared.lock().unwrap().record_progress = None;
        s.run(0.2, vec![]);
        for f in [Fix::Restart, Fix::BypassOff, Fix::Quieter, Fix::Louder, Fix::EchoEverything, Fix::Plugins, Fix::MonitorOff, Fix::Cable] {
            s.app.fix(f);
            s.run(0.1, vec![]);
            quiet(&s, "a fix");
        }
        click(&mut s, "Done"); quiet(&s, "Done");
        for (i, o) in [(vec!["Webcam"], vec!["Headphones"]), (vec![], vec![]), (vec!["Microphone"], vec!["CABLE Input"])] {
            plugged_in(&mut s, &i, &o);
            s.app.saved.devices.input = i.first().unwrap_or(&"").to_string();
            logic(&mut s);
            quiet(&s, "another device");
        }
        s.app.stop_playback();
        s.app.rendering = None;
        assert!(!s.app.occupied());
        for on in [false, true, false] {
            let c = s.ctx.clone();
            s.app.set_easy(&c, on);
            assert_eq!(s.app.saved.easy, on);
            for page in [Page::Settings, Page::Setup, Page::Overview, Page::Mic, Page::Output] {
                s.app.goto(page);
                s.run(0.1, vec![]);
                quiet(&s, "a view");
            }
        }
        // The new audio thread of a restart reads the same flag; the next start reads the file.
        s.app.restart();
        quiet(&s, "restart()");
        let mut m = Mem(String::new());
        eframe::App::save(&mut s.app, &mut m);
        let again = start(false, &m.0);
        assert!(again.saved.muted && again.shared.lock().unwrap().mute_sent, "live after an update");
        // Both files kept it.
        let kept = std::fs::read_to_string(os::settings_dir().join("settings.ron")).unwrap();
        assert!(kept.contains("muted:true"), "the safe copy forgot");
    }

    /// The outgoing voice comes back after every end of a playback, seen or not.
    #[test]
    fn rv_the_voice_comes_back() {
        let sent = |s: &Shot| !s.app.shared.lock().unwrap().mute_sent;
        for (how, hidden) in [("over", false), ("over", true), ("panic", true), ("stop", false), ("panic", false), ("muted", true)] {
            let mut s = easy([440, 620], true, "clip");
            s.app.hidden = hidden;
            assert!(sent(&s));
            click(&mut s, "After");
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            s.app.rendering = Some(std::thread::spawn(move || { let _ = rx.recv(); if how == "panic" { panic!("on purpose") } Vec::new() }));
            for _ in 0..3 { logic(&mut s); assert!(!sent(&s), "{how}: others hear you over it"); }
            s.app.restart(); // a device came or went
            logic(&mut s);
            assert!(!sent(&s) && s.app.playing(), "{how}: restarted");
            let c = s.ctx.clone();
            s.app.set_easy(&c, false);
            assert!(s.app.saved.easy, "no way out while it plays");
            if how == "muted" { s.app.saved.muted = true; }
            if how == "stop" { click(&mut s, "After"); } else { let _ = tx.send(()); }
            std::thread::sleep(Duration::from_millis(100));
            for _ in 0..2 { logic(&mut s); }
            assert_eq!((sent(&s), s.app.playing()), (how != "muted", false), "{how}, hidden {hidden}");
        }
    }

    /// Pressing what is already chosen, with odd values.
    #[test]
    fn rv_odd_values_stay() {
        for (denoise, strength) in [(true, 0.37), (true, 0.0), (true, 0.7001), (true, 0.72), (true, 0.996), (true, 1.0), (false, 1.0), (false, 0.7), (false, 0.2), (true, 0.85)] {
            for echo in [None, Some("Headphones"), Some(audio::EVERYTHING)] {
                let mut s = easy([440, 620], true, "");
                s.app.own_noise = None;
                (s.app.saved.params.denoise, s.app.saved.params.denoise_strength, s.app.saved.devices.echo_ref) = (denoise, strength, echo.map(String::from));
                s.app.saved.devices.monitor = None;
                s.run(0.3, vec![]);
                let before = settings(&s);
                click(&mut s, if echo.is_some() { "Speakers" } else { "Headphones" });
                assert!(same(&settings(&s), &before), "{denoise} {strength} {echo:?}: listening");
                let own = shows(&s, "My own");
                let named = STRENGTHS.iter().find(|x| x.0 == strength).filter(|_| denoise);
                match named { Some(x) => click(&mut s, x.1), None if own => click(&mut s, "My own"), None => click(&mut s, STRENGTHS.iter().min_by(|a, b| (a.0 - strength).abs().total_cmp(&(b.0 - strength).abs())).unwrap().1) }
                assert!(same(&settings(&s), &before), "{denoise} {strength} {echo:?}: noise");
                click(&mut s, "Medium");
                if own { click(&mut s, "My own"); assert!(same(&settings(&s), &before), "{denoise} {strength}: back to mine"); }
            }
        }
    }

    /// Real saves from before (not in this repo): all of it is there, in Detailed view, through Easy
    /// view and back and one more start.
    #[test]
    fn rv_real_saves() {
        let root = std::path::Path::new("C:/Users/Carson/ClaudeProjects/micclean-lab/before-install");
        let mut files: Vec<std::path::PathBuf> = Vec::new();
        for d in ["t2-settings-after-quit", "t3-settings-after-quit"] {
            files.extend(["settings-before-0.14.ron", "data/app.ron", "data/settings.ron"].map(|f| root.join(d).join(f)));
            files.extend(std::fs::read_dir(root.join(d).join("backups")).unwrap().map(|e| e.unwrap().path()));
        }
        let mut n = 0;
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let inner = backup::settings_in(&text).unwrap_or_else(|| panic!("{name}: no settings in it"));
            let want = parse_saved(Some(&inner)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!want.easy && !want.muted && want.setup_done, "{name}");
            let mut app = start(false, &inner);
            assert!(!app.saved.easy && !app.saved.muted && app.first_step().is_none(), "{name}");
            let strip = |s: &Saved| ron::to_string(&Saved { easy: false, full_size: None, full_max: false, ..parse_saved(Some(&ron::to_string(s).unwrap())).unwrap() }).unwrap();
            assert!(strip(&app.saved) == strip(&want), "{name}: starting changed something");
            let ctx = egui::Context::default();
            app.set_easy(&ctx, true);
            assert!(app.saved.easy, "{name}");
            let params = app.saved.params.clone();
            let mut m = Mem(String::new());
            let used: Vec<u32> = std::iter::once(&want.params).chain(want.smart.as_ref()).chain(want.presets.iter().map(|p| &p.params)).flat_map(|p| p.plugins()).collect();
            let keep = want.plugins.iter().filter(|e| used.contains(&e.key)).count();
            eframe::App::save(&mut app, &mut m);
            let mut app = start(false, &m.0);
            assert!(app.saved.easy && app.first_step().is_none(), "{name}: Easy view is kept");
            app.set_easy(&egui::Context::default(), false);
            eframe::App::save(&mut app, &mut m);
            let app = start(false, &m.0);
            assert!(!app.saved.easy && app.saved.params == params && app.saved.plugins.len() == keep && app.saved.last_preset == want.last_preset && app.saved.presets.len() == want.presets.len(), "{name}");
            let without = |s: &Saved| { let mut s = parse_saved(Some(&strip(s))).unwrap(); s.plugins.clear(); ron::to_string(&s).unwrap() };
            assert!(without(&app.saved) == without(&want), "{name}: there and back changed something");
            n += 1;
        }
        eprintln!("{n} real saves");
        assert!(n > 10);
    }

    /// What you held down to listen in Detailed view doesn't come along, nor into the sound.
    #[test]
    fn rv_listening_stays_behind() {
        let mut s = easy([1320, 820], true, "");
        s.app.saved.easy = false;
        s.run(0.2, vec![]);
        let before = settings(&s);
        let c = s.ctx.clone();
        (s.app.listen_shown, s.app.listen_hold, s.app.bypass_hold) = (Listen::Denoise, Listen::Denoise, true);
        s.app.set_easy(&c, true);
        s.run(0.2, vec![]);
        let sh = s.app.shared.lock().unwrap();
        assert!(sh.listen == Listen::Off && sh.params == before.params && !sh.mute_sent);
        drop(sh);
        assert!(same(&settings(&s), &before));
    }

    /// Muted, and another app had the mic: the second press of "Try again" lands on "Unmute".
    #[test]
    fn rv_try_again_twice_keeps_you_muted() {
        let mut s = easy([440, 620], true, "muted");
        crate::tests::DEAD.set(true);
        s.run(0.1, vec![]);
        assert!(shows(&s, "Tacet can't start") && !shows(&s, "Unmute"));
        let at = s.find("Try again").unwrap().center();
        // Pressed; restart() opens the mic (the window stands still meanwhile), and the audio runs.
        s.act(&format!("click {},{}", at.x, at.y));
        crate::tests::DEAD.set(false);
        s.act(&format!("click {},{}; wait 0.2", at.x, at.y));
        assert!(s.app.saved.muted && s.app.shared.lock().unwrap().mute_sent, "on air without ever aiming at Unmute");
    }

    /// Settings nobody can read: the start isn't on air for who was muted.
    #[test]
    fn rv_unreadable_settings_mute() {
        let app = start(false, "(muted:true,setup_done:true,params:(rack:17))");
        assert!(app.saved.muted, "defaults: on air with the first mic and the cable");
    }
}
