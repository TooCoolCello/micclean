//! Overview: how your mic sounds right now, the last seconds of it, and Smart setup.

use super::*;
use frame::Live;
use ui::Severity;

const FACTS_H: f32 = 84.0;

impl App {
    pub fn overview(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.headline_row(ui, m);
        self.trace_out(m);
        let room = ui.available_height();
        frame::scroll(ui, |ui| {
            // The graph takes what the rest leaves. When that isn't enough, the page scrolls and
            // the next card looks in at the bottom.
            let gap = ui.spacing().item_spacing.y;
            let id = ui.scope_id().with("cards");
            let cards = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
            let left = room - FACTS_H - 2.0 * gap;
            let height = if left - cards >= 190.0 { left - cards } else { (left - 16.0).max(190.0) };
            history(ui, &self.trace, height, Some(!self.mute_output));
            self.facts(ui, m);
            let used = rows(ui, |ui| {
                self.smart_card(ui);
                self.voice_app_card(ui);
                ui.min_rect().height()
            });
            remember_height(ui, id, cards, used);
        });
    }

    /// The state in a few words, what to know about it, and how good it is.
    pub fn headline(&self, m: &Meters) -> (&'static str, String, Severity) {
        let (live, state, line) = self.live(m);
        let s = &self.stats;
        let heard = s.voiced >= 100;
        let problem = self.problem().map(|p| p.1);
        match live {
            Live::Problem => ("Nobody can hear you", problem.unwrap_or(line), Severity::Critical),
            Live::Muted if !self.mute_output => ("Nobody can hear you", format!("{state}."), Severity::Warning),
            Live::Muted => ("Nobody can hear you", "Press Unmute below when you want to talk.".into(), Severity::Warning),
            Live::Bypassed => ("Nothing is cleaned right now", line, Severity::Warning),
            _ if heard && s.out_peak < -26.0 => ("You are too quiet", "Turn Loudness up, or run Smart setup.".into(), Severity::Warning),
            _ if heard && s.out_peak > -6.0 => ("You are too loud", "Turn Loudness down a little.".into(), Severity::Warning),
            _ if problem.is_some() => ("One thing to look at", problem.unwrap_or_default(), Severity::Warning),
            _ if !heard => ("Ready when you are", "Talk normally for a few seconds to check your level.".into(), Severity::Info),
            _ => ("Your mic sounds good", "Your level is in the good range.".into(), Severity::Good),
        }
    }

    fn headline_row(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let (p, low) = (ui::pal(ui), frame::Fit::of(ui).low);
        let (title, line, state) = self.headline(m);
        let (fill, color, glyph) = match (state, self.live(m).0) {
            (Severity::Good, _) => (p.subtle, p.accent, icon::CHECK),
            (Severity::Info, _) => (p.subtle, p.text2, icon::CHECK),
            (Severity::Critical, _) => (p.danger_bg, p.danger, icon::WARNING),
            (_, Live::Muted) => (p.warn_bg, p.warn, icon::PAUSE),
            (_, Live::Bypassed) => (p.warn_bg, p.warn, icon::COMPARE),
            _ => (p.warn_bg, p.warn, icon::WARNING),
        };
        let size = if low { 48.0 } else { 56.0 };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), size + 2.0), Sense::hover());
        let disc = Rect::from_center_size(rect.left_center() + vec2(size / 2.0, 0.0), egui::Vec2::splat(size));
        ui.painter().circle_filled(disc.center(), size / 2.0, fill);
        ui.painter().text(disc.center(), Align2::CENTER_CENTER, glyph, ui::icon_font(24.0), color);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
        if ui::icon_button(&mut right, true, icon::RECORD, "Test mic").on_hover_text("Record 10 seconds and hear them (F6)").clicked() {
            self.goto(Page::TestMic);
        }
        let text = Rect::from_min_max(Pos2::new(disc.right() + 16.0, rect.center().y - 29.0), Pos2::new(right.min_rect().left() - 16.0, rect.center().y + 29.0));
        ui::line_at(ui, text.with_max_y(text.top() + 37.0), Align2::LEFT_CENTER, title, ui::title_font(28.0), p.text);
        ui::line_at(ui, text.with_min_y(text.top() + 36.0), Align2::LEFT_CENTER, line, FontId::proportional(14.0), p.text2);
    }

    /// Four numbers about your voice, grey while nothing goes out.
    fn facts(&self, ui: &mut egui::Ui, m: &Meters) {
        let s = &self.stats;
        let running = self.running();
        let heard = s.voiced >= 100 && running;
        let or_none = |known: bool, text: String| if known { text.replace('-', "−") } else { "None yet".into() };
        let peaks = match s.out_peak {
            _ if !heard => "Talk to measure it",
            db if db < ui::GOOD.0 - 6.0 => "Too quiet",
            db if db > ui::GOOD.1 => "Too loud",
            _ => "On target",
        };
        let noise = if self.saved.params.denoise { "Fan, keys and room" } else { "Noise removal is off" };
        let facts = [
            ("Your voice peaks at", or_none(heard, format!("{:.0} dB", s.out_peak)), peaks.to_string()),
            ("Noise removed now", or_none(running, format!("{:.0} dB", m.denoise_db.abs())), noise.into()),
            ("Limiter at work", or_none(heard, format!("{:.0}%", s.lim_busy * 100.0)), "Of the time you talk".into()),
            ("Delay", or_none(self.engine.is_some(), format!("{:.0} ms", self.delay_ms())), format!("Processor {:.1}%", m.dsp_load * 100.0)),
        ];
        let p = ui::pal(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FACTS_H), Sense::hover());
        ui.painter().rect(rect, 4.0, p.card, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
        let (color, color2) = if running && !self.mute_output { (p.text, p.text2) } else { (p.text3, p.text3) };
        let (width, pad) = (rect.width() / 4.0, if frame::Fit::of(ui).narrow { 13.0 } else { 20.0 });
        for (i, (what, value, note)) in facts.into_iter().enumerate() {
            let cell = Rect::from_min_size(rect.min + vec2(width * i as f32, 12.0), vec2(width, 60.0));
            if i > 0 {
                ui.painter().vline(cell.left(), cell.y_range(), Stroke::new(1.0, p.divider));
            }
            let line = |top: f32, height: f32| Rect::from_min_size(cell.min + vec2(pad, top), vec2(width - pad - 8.0, height));
            ui::line_at(ui, line(0.0, 16.0), Align2::LEFT_CENTER, what, FontId::proportional(12.0), color2);
            ui::line_at(ui, line(17.0, 28.0), Align2::LEFT_CENTER, value, ui::title_font(20.0), color);
            ui::line_at(ui, line(44.0, 16.0), Align2::LEFT_CENTER, note, FontId::proportional(12.0), color2);
        }
    }

    /// From your mouth to the other app: both devices, the 10 ms blocks and the steps that look ahead.
    pub fn delay_ms(&self) -> f32 {
        let (cap, out) = self.latency_us;
        (cap + out) as f32 / 1000.0 + 10.0 + self.saved.params.latency_ms()
    }

    /// Which microphone the other apps have to use.
    fn voice_app_card(&mut self, ui: &mut egui::Ui) {
        let desc = format!("Pick {} as the microphone there and turn off their noise suppression", os::cable::MIC);
        ui::setting(ui, icon::HELP, "Discord and OBS", &desc, steps_button);
    }

    /// Smart setup: start it, and what it chose. Also in Setup. While it listens, [Self::smart_dialog]
    /// leads through it.
    pub fn smart_card(&mut self, ui: &mut egui::Ui) {
        let has_undo = self.smart_undo.is_some();
        let (mut undo, mut dismiss) = (false, false);
        let desc = match self.saved.smart {
            Some(_) => "Set for your voice. Run it again after a new mic or a new room",
            None => "Listens to your room, then to you for 15 seconds, and sets every step for your voice",
        };
        let chosen = self.saved.smart.as_ref().map(chosen_values);
        let control = |ui: &mut egui::Ui| self.smart_button(ui);
        match chosen {
            Some(chosen) => {
                ui::expander(ui, icon::SMART, "Smart setup", desc, control, |ui| {
                    for (what, value) in chosen {
                        ui::row(ui, what, |ui| {
                            ui.label(value);
                        });
                    }
                });
            }
            None => ui::setting(ui, icon::SMART, "Smart setup", desc, control),
        }
        if has_undo || !self.smart_report.is_empty() {
            let control = |ui: &mut egui::Ui| {
                dismiss = ui::Btn::new("Hide these notes").icon(icon::CLOSE).subtle().icon_only(true).show(ui).on_hover_text("Smart setup's settings stay").clicked();
                undo = has_undo
                    && ui::icon_button(ui, true, icon::UNDO, "Undo").on_hover_text("Puts every setting back to how it was before Smart setup").clicked();
            };
            ui::group(ui, icon::INFO, "What Smart setup did", "", control, |ui| {
                for line in &self.smart_report {
                    ui.horizontal(|ui| {
                        ui.add_space(32.0);
                        ui::caption(ui, line.as_str());
                    });
                }
            });
        }
        if dismiss {
            (self.smart_report, self.smart_undo) = (Vec::new(), None);
        }
        if undo && let Some(old) = self.smart_undo.take() {
            self.saved.params = Params { bypass: self.saved.params.bypass, ..old };
            self.smart_report = vec!["Undone: your settings are back to how they were.".into()];
        }
    }

    /// "Start", here and on the Tools page.
    pub fn smart_button(&mut self, ui: &mut egui::Ui) {
        let can_start = self.running() && !self.saved.params.bypass && self.record_progress.is_none() && self.calib.is_none();
        let text = if self.saved.smart.is_some() { "Run again" } else { "Start" };
        let resp = ui::button(ui, can_start, text)
            .on_hover_text("Others hear silence while it listens")
            .on_disabled_hover_text("Needs audio running, Bypass off, and no test recording running");
        if resp.clicked() {
            self.calib = Some(Calib { start: Instant::now(), frame: 0, quiet: Vec::new(), talk: Vec::new(), audio: None, taps: None });
            self.shared.lock().unwrap().record = Some(vec![0.0; (CALIB_END as usize - 1) * dsp::SR as usize]);
            self.smart_report.clear();
        }
    }

    /// Over every page while Smart setup listens: what to do now and how far it is.
    pub fn smart_dialog(&mut self, ctx: &egui::Context) {
        let Some(t) = self.calib.as_ref().map(|c| c.start.elapsed().as_secs_f32()) else { return };
        let title = if t < CALIB_QUIET { "Stay quiet for a moment" } else { "Read this out loud, like in a call" };
        let pressed = ui::dialog(ctx, "smart setup", title, &["Cancel"], |ui| {
            ui.label(if t < CALIB_QUIET { "Tacet listens to your room first. Then you read a few lines to it." } else { PASSAGE });
            ui.add_space(8.0);
            progress(ui, t / CALIB_END);
            ui.add_space(2.0);
            ui::caption(ui, "Others hear silence while it listens.");
        });
        if pressed.is_some() {
            self.calib = None;
            self.stop_recording();
        }
    }
}

/// What Smart setup picked, for the list under its card.
fn chosen_values(p: &Params) -> Vec<(&'static str, String)> {
    let bands = p.bands().map_or(0, |b| b.iter().flatten().filter(|x| x.on).count());
    let db = |v: f32| format!("{v:+.1} dB").replace('-', "−");
    let level = |v: f32| format!("{v:.0} dB").replace('-', "−");
    let mut rows = vec![
        ("Input gain", db(p.input_gain_db)),
        ("Noise removal", format!("{:.0}%", p.denoise_strength * 100.0)),
        ("Gate", level(p.gate_threshold_db)),
        ("EQ", format!("{bands} band{}", if bands == 1 { "" } else { "s" })),
    ];
    if let Some(dsp::Slot { fx: Fx::Deess(dsp::Deess { threshold_db, relative: false, .. }), .. }) = p.first(FxKind::Deess) {
        rows.push(("De-esser", level(*threshold_db)));
    }
    if let Some(c) = p.comp() {
        rows.push(("Compressor", format!("{}, {:.1}:1, {} makeup", level(c.threshold_db), c.ratio, db(c.makeup_db))));
    }
    rows.push(("Loudness", db(p.output_gain_db)));
    rows
}
