//! Overview: how your mic sounds right now, the last seconds of it, and Smart setup.

use super::*;
use frame::Live;

impl App {
    pub fn overview(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.headline_row(ui, m);
        frame::scroll(ui, |ui| {
            let p = ui::pal(ui);
            self.trace.push(u32::MAX - 3, m.frames, m.in_db, m.out_db - m.in_db);
            ui::card(ui, |ui| {
                ui::row(ui, "", |ui| {
                    ui::legend(ui, &[(ui::Mark::Line, p.text3, "From your mic"), (ui::Mark::Line, p.accent, "Going out")]);
                });
                self.trace.graph(ui, if frame::Fit::of(ui).low { 120.0 } else { 190.0 }, -60.0, 0.0, None);
            });
            self.facts(ui, m);
            self.smart_card(ui);
            self.voice_app_card(ui);
        });
    }

    /// The state in a few words, what to know about it, and whether it's a good one.
    pub fn headline(&self, m: &Meters) -> (&'static str, String, bool) {
        let (live, _, line) = self.live(m);
        let s = &self.stats;
        match live {
            Live::Problem => ("No sound from your mic", self.problem().map_or(line, |(_, title, ..)| title), false),
            Live::Muted => ("Nobody can hear you", "You muted yourself. Press Unmute below to go on.".into(), false),
            Live::Bypassed => ("Nothing is cleaned right now", line, false),
            _ if s.voiced < 100 => ("Ready when you are", "Talk normally for a few seconds to check your level.".into(), true),
            _ if s.out_peak < -26.0 => ("You are too quiet", "Turn Loudness up, or run Smart setup.".into(), false),
            _ if s.out_peak > -6.0 => ("You are too loud", "Turn Loudness down a little.".into(), false),
            _ => ("Your mic sounds good", line, true),
        }
    }

    fn headline_row(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let (p, fit) = (ui::pal(ui), frame::Fit::of(ui));
        let (title, line, good) = self.headline(m);
        let (color, on_color, glyph) = frame::live_look(p, self.live(m).0);
        let (color, on_color, glyph) = if good { (color, on_color, glyph) } else { (color, on_color, icon::MIC) };
        let size = if fit.low { 36.0 } else { 56.0 };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), size + 4.0), Sense::hover());
        let disc = Rect::from_min_size(rect.min + vec2(0.0, 2.0), egui::Vec2::splat(size));
        ui.painter().circle_filled(disc.center(), size / 2.0, color);
        ui.painter().text(disc.center(), Align2::CENTER_CENTER, glyph, ui::icon_font(size * 0.42), on_color);
        let test = Rect::from_min_max(Pos2::new(rect.right() - 110.0, rect.top()), rect.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(test).layout(Layout::right_to_left(Align::Center)), |ui| {
            if ui::icon_button(ui, true, icon::RECORD, "Test mic").on_hover_text("Record 10 seconds and hear them (F6)").clicked() {
                self.goto(Page::TestMic);
            }
        });
        let text = Rect::from_min_max(Pos2::new(disc.right() + 16.0, rect.top()), Pos2::new(test.left() - 12.0, rect.bottom()));
        if fit.low {
            ui::line_at(ui, text, Align2::LEFT_CENTER, title, ui::title_font(28.0), p.text);
        } else {
            ui::line_at(ui, text.with_max_y(rect.top() + 37.0), Align2::LEFT_CENTER, title, ui::title_font(28.0), p.text);
            ui::line_at(ui, text.with_min_y(rect.top() + 36.0), Align2::LEFT_CENTER, line, FontId::proportional(14.0), p.text2);
        }
    }

    /// Four numbers about your voice right now.
    fn facts(&self, ui: &mut egui::Ui, m: &Meters) {
        let s = &self.stats;
        let heard = s.voiced >= 100 && self.running();
        let none = || "None yet".to_string();
        let peaks = match s.out_peak {
            _ if !heard => "Talk to measure it",
            db if db < ui::GOOD.0 - 6.0 => "Too quiet",
            db if db > ui::GOOD.1 => "Too loud",
            _ => "On target",
        };
        let facts = [
            ("Your voice peaks at", if heard { format!("{:.0} dB", s.out_peak).replace('-', "−") } else { none() }, peaks.to_string()),
            ("Noise removed now", if self.running() { format!("{:.0} dB", m.denoise_db.abs()) } else { none() }, "Fan, keys and room".into()),
            ("Limiter", format!("{:.1} dB", m.lim_db), if m.lim_db > 0.1 { "Catching a loud word" } else { "Nothing to catch" }.into()),
            (
                "Delay",
                if self.engine.is_some() { format!("{:.0} ms", self.delay_ms()) } else { none() },
                format!("Processor {:.0}%", m.dsp_load * 100.0),
            ),
        ];
        let p = ui::pal(ui);
        ui::columns(ui, &["", "", "", ""], 130.0, |ui, i| {
            let (what, value, note) = &facts[i];
            ui.spacing_mut().item_spacing.y = 0.0;
            for (text, font, color, h) in [(*what, FontId::proportional(12.0), p.text2, 18.0), (value, ui::semibold(20.0), p.text, 28.0), (note, FontId::proportional(12.0), p.text2, 18.0)] {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                ui::line_at(ui, rect, Align2::LEFT_CENTER, text, font, color);
            }
        });
    }

    /// From your mouth to the other app: both devices, the 10 ms blocks and the steps that look ahead.
    pub fn delay_ms(&self) -> f32 {
        let (cap, out) = self.latency_us;
        (cap + out) as f32 / 1000.0 + 10.0 + self.saved.params.latency_ms()
    }

    /// Which microphone the other apps have to use.
    fn voice_app_card(&mut self, ui: &mut egui::Ui) {
        let desc = format!("Pick {} as the microphone there", os::cable::MIC);
        ui::setting(ui, icon::HELP, "Discord and OBS", &desc, |ui| {
            let btn = ui::button(ui, true, "Show steps");
            ui::flyout(&btn, 360.0, |ui| {
                egui::Frame::new().inner_margin(12).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for line in os::cable::STEPS {
                        ui.label(*line);
                    }
                });
            });
        });
    }

    /// Smart setup: start it, follow its two steps, and what it chose. Also in Setup.
    pub fn smart_card(&mut self, ui: &mut egui::Ui) {
        let can_start = self.running() && !self.saved.params.bypass && self.record_progress.is_none();
        let has_smart = self.saved.smart.is_some();
        let listening = self.calib.as_ref().map(|c| c.start.elapsed().as_secs_f32());
        let has_undo = self.smart_undo.is_some();
        let (mut start, mut cancel, mut undo, mut dismiss) = (false, false, false, false);
        let desc = "Listens to your room for 3 seconds and to you reading for 15, then sets everything for your voice. Others hear silence while it listens.";
        let control = |ui: &mut egui::Ui| {
            if listening.is_some() {
                cancel = ui::button(ui, true, "Cancel").clicked();
                return;
            }
            start = ui::accent_button(ui, can_start, if has_smart { "Run again" } else { "Start" })
                .on_disabled_hover_text("Needs audio running, Bypass off, and no test recording running")
                .clicked();
            undo = has_undo
                && ui::button(ui, true, "Undo").on_hover_text("Puts every setting back to how it was before Smart setup").clicked();
        };
        ui::group(ui, icon::SMART, if has_smart { "Set for your voice" } else { "Smart setup" }, desc, control, |ui| {
            if let Some(t) = listening {
                ui.add_space(8.0);
                if t < CALIB_QUIET {
                    ui::heading(ui, "Step 1 of 2: stay quiet for a moment");
                } else {
                    ui::heading(ui, "Step 2 of 2: read this out loud, like you would in a call");
                    ui.label(PASSAGE);
                }
                ui.add_space(8.0);
                progress(ui, t / CALIB_END);
                return;
            }
            if let Some(chosen) = &self.saved.smart {
                ui::more(ui, "What it chose", "", |ui| {
                    for (what, value) in chosen_values(chosen) {
                        ui::row(ui, what, |ui| {
                            ui.label(value);
                        });
                    }
                });
            }
            if !self.smart_report.is_empty() {
                ui.add_space(8.0);
                for line in &self.smart_report {
                    ui::caption(ui, line.as_str());
                }
                ui.add_space(4.0);
                dismiss = ui::button(ui, true, "Hide these notes").on_hover_text("Smart setup's settings stay").clicked();
            }
        });
        if dismiss {
            (self.smart_report, self.smart_undo) = (Vec::new(), None);
        }
        if start {
            self.calib = Some(Calib { start: Instant::now(), frame: 0, quiet: Vec::new(), talk: Vec::new(), audio: None, taps: None });
            self.shared.lock().unwrap().record = Some(vec![0.0; (CALIB_END as usize - 1) * dsp::SR as usize]);
            self.smart_report.clear();
        }
        if cancel {
            self.calib = None;
            self.stop_recording();
        }
        if undo && let Some(old) = self.smart_undo.take() {
            self.saved.params = Params { bypass: self.saved.params.bypass, ..old };
            self.smart_report = vec!["Undone: your settings are back to how they were.".into()];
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
