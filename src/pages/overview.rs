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
            let top = ui.cursor().top();
            self.smart_notes(ui);
            let room = room - (ui.cursor().top() - top);
            // The graph takes what the rest leaves. When that isn't enough, the page scrolls and
            // the next card's title looks in at the bottom.
            let gap = ui.spacing().item_spacing.y;
            let id = ui.scope_id().with("cards");
            let cards = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
            let left = room - FACTS_H - 2.0 * gap;
            let height = if left - cards >= 190.0 { left - cards } else { (left - 36.0).max(190.0) };
            history(ui, &self.trace, height, Some(!self.saved.muted));
            self.facts(ui);
            let used = rows(ui, |ui| {
                self.smart_card(ui);
                voice_apps(ui);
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
        let (title, advice, level, _) = verdict(s.out_peak);
        let problem = self.problem().map(|p| p.1);
        match live {
            Live::Problem => ("Nobody can hear you", problem.unwrap_or(line), Severity::Critical),
            Live::Muted if !self.saved.muted => ("Nobody can hear you", format!("{state}."), Severity::Warning),
            Live::Muted => ("Nobody can hear you", "Press Unmute below when you want to talk.".into(), Severity::Warning),
            Live::Bypassed => ("Nothing is cleaned right now", format!("{line}."), Severity::Warning),
            _ if heard && level == Severity::Warning => (title, advice.into(), level),
            _ if problem.is_some() => ("One thing to look at", problem.unwrap_or_default(), Severity::Warning),
            _ if !heard => ("Ready when you are", "Talk normally for a few seconds to check your level.".into(), Severity::Info),
            _ => (title, advice.into(), level),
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
    fn facts(&self, ui: &mut egui::Ui) {
        let (s, m) = (&self.stats, &self.slow.m);
        let running = self.running();
        let bypassed = self.saved.params.bypass || self.bypass_hold;
        let heard = s.voiced >= 100 && running && !bypassed;
        // Nothing is measured in Bypass, and what was before it isn't what goes out.
        let (none, unknown) = if bypassed { ("None", "Not measured in Bypass") } else { ("None yet", "Talk to measure it") };
        let or_none = |known: bool, text: String| if known { text } else { none.into() };
        let noise_db = if bypassed { 0.0 } else { m.denoise_db.abs() };
        let noise = match () {
            _ if !self.saved.params.denoise => "Noise removal is off".into(),
            _ if bypassed => "Bypassed".into(),
            _ if noise_db < 0.5 => "Nothing right now".into(),
            _ => format!("Strength {:.0}%", self.saved.params.denoise_strength * 100.0),
        };
        let facts = [
            ("Average voice", or_none(heard, level_text(s.out_peak)), if heard { verdict(s.out_peak).3 } else { unknown }.into()),
            ("Noise removed now", or_none(running, format!("{noise_db:.0} dB")), noise),
            ("Limiter at work", or_none(heard, format!("{:.0}%", s.lim_busy * 100.0)), if bypassed { unknown } else { "Of the time you talk" }.into()),
            ("Delay", or_none(self.engine.is_some(), format!("{:.0} ms", self.delay_ms())), format!("Processor {:.1}%", m.dsp_load * 100.0)),
        ];
        let p = ui::pal(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FACTS_H), Sense::hover());
        ui.painter().rect(rect, 4.0, p.card, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
        let (color, color2) = if running && !self.saved.muted { (p.text, p.text2) } else { (p.text3, p.text3) };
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

    /// Smart setup: start it, and what it chose. Also in Setup. While it listens, [Self::smart_dialog]
    /// leads through it.
    pub fn smart_card(&mut self, ui: &mut egui::Ui) {
        let desc = match self.saved.smart {
            Some(_) => "Set for your voice. Run it again after a new mic or a new room",
            None => "Listens to your room, then to you reading a few lines, and sets every step for your voice",
        };
        let chosen = self.saved.smart.as_ref().map(chosen_values);
        let control = |ui: &mut egui::Ui| self.smart_button(ui);
        match chosen {
            Some(chosen) => {
                ui::expander(ui, icon::SETUP, "Smart setup", desc, control, |ui| {
                    for (what, value) in chosen {
                        ui::row(ui, what, |ui| {
                            ui.label(value);
                        });
                    }
                });
            }
            None => ui::setting(ui, icon::SETUP, "Smart setup", desc, control),
        }
    }

    /// What Smart setup did, with its Undo, or why it didn't: on the pages it starts from.
    pub fn smart_notes(&mut self, ui: &mut egui::Ui) {
        let has_undo = self.smart_undo.is_some();
        if !has_undo && self.smart_report.is_empty() {
            return;
        }
        let (mut undo, mut save, mut dismiss) = (false, false, false);
        let control = |ui: &mut egui::Ui| {
            dismiss = ui::Btn::new("Hide these notes").icon(icon::CLOSE).subtle().icon_only(true).show(ui).on_hover_text("Smart setup's settings stay").clicked();
            undo = has_undo
                && ui::icon_button(ui, true, icon::UNDO, "Undo").on_hover_text("Puts every setting back to how it was before Smart setup").clicked();
            save = has_undo && ui::icon_button(ui, true, icon::SAVE, "Save...").on_hover_text("Keep this as your default or as a new preset").clicked();
        };
        let title = if has_undo { "What Smart setup did" } else { "Smart setup" };
        let card = ui.scope(|ui| {
            ui::group(ui, icon::INFO, title, "", control, |ui| notes(ui, |ui| {
                for line in &self.smart_report {
                    ui::caption(ui, line.as_str());
                }
            }));
        });
        // They come while the page may be scrolled to the button that started it.
        if self.calib.is_none() && ui.data_mut(|d| d.remove_temp::<bool>(egui::Id::unique(SMART_RAN))).is_some() {
            ui.scroll_to_rect(card.response.rect, None);
        }
        self.ask_save |= save;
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
        let can_start = self.running() && !self.saved.params.bypass && !self.occupied();
        let text = if self.saved.smart.is_some() { "Run again" } else { "Start" };
        let why = if self.saved.params.bypass { "Turn Bypass off first" } else { "Needs audio running, and no recording running or playing" };
        let resp = ui::button(ui, can_start, text).on_hover_text("Others hear silence while it listens").on_disabled_hover_text(why);
        if resp.clicked() {
            self.start_smart();
        }
    }

    pub fn start_smart(&mut self) {
        self.calib = Some(Calib::new());
        let mut sh = self.shared.lock().unwrap();
        // What the last run left in it.
        sh.tap.iter_mut().for_each(|t| _ = t.clear());
    }

    /// Over every page while Smart setup listens: what to do now, and the text with how far you are.
    /// After it, whether to keep what it did.
    pub fn smart_dialog(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.calib else { return self.save_question(ctx) };
        let (word, read) = c.words();
        let (voice, deaf) = (c.held_up(), !c.reading && c.deaf());
        let warn = voice || deaf;
        let title = match () {
            _ if voice || c.needs_quiet() => "Stop talking for a moment",
            _ if deaf => "We can't hear your mic",
            _ if !c.reading => "Stay quiet for a moment",
            _ if read && !c.enough() => "Keep talking a little longer",
            _ if read => "One moment",
            _ => "Read this out loud",
        };
        let part = if c.reading { word as f32 / PASSAGE.split_whitespace().count() as f32 } else { c.part };
        let mut title = RichText::new(title).font(ui::title_font(28.0));
        if warn {
            title = title.color(ui::pal_ctx(ctx).warn);
        }
        // A longer name takes a line more than there's place for.
        let mic = Some(frame::short_device(&self.saved.devices.input)).filter(|m| m.chars().count() <= 20).unwrap_or("your mic");
        let check = format!("Is {mic} on, and is it the right mic?");
        let (mut go_on, mut done) = (false, false);
        let pressed = ui::dialog_sized(ctx, "smart setup", title, &["Cancel"], 680.0, |ui| {
            let text = passage(ui, if c.reading { word } else { 0 });
            // The text's place is there from the start, so nothing moves when it comes.
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), text.size().y), Sense::hover());
            let p = ui::pal(ui);
            let usual = "Tacet listens to your room first. Then you read a few lines to it, as slowly as you like.";
            let says = match () {
                _ if c.reading => PASSAGE,
                _ if voice => "We hear a voice.\nIt goes on by itself once it's quiet.",
                _ if deaf => &format!("{check}\nIt goes on by itself once we hear it."),
                _ => usual,
            };
            // Painted by hand, so a screen reader has to be told.
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, says));
            if c.reading {
                ui.painter().galley(rect.min, text, p.text);
                ui::spot(ui, PASSAGE, rect);
            } else {
                let line = |text: &str| ui.painter().layout(text.into(), FontId::proportional(20.0), p.text, rect.width());
                let below = rect.with_min_y(rect.top() + line(usual).size().y);
                ui.painter().galley(rect.min, line(says), p.text);
                ui.painter().text(below.center(), Align2::CENTER_CENTER, icon::MIC, ui::icon_font(56.0), if warn { p.warn } else { p.accent });
            }
            ui.add_space(8.0);
            progress(ui, part);
            ui.add_space(4.0);
            // As high as the tallest of these, for the same reason.
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), UNDER_TEXT), Sense::hover());
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                let mut bar = |severity, title, desc: &str, button: Option<(&str, &mut bool)>| {
                    ui::info_bar(ui, severity, title, desc, false, |ui| {
                        if let Some((name, pressed)) = button {
                            *pressed = ui::Btn::new(name).show(ui).clicked();
                        }
                    });
                };
                match () {
                    _ if deaf && c.may_go_on() => bar(Severity::Info, "", "Some mics are silent while you don't talk. That's fine.", Some(("Go on anyway", &mut go_on))),
                    _ if !c.reading && c.may_go_on() => bar(Severity::Info, "", "A TV or other people? They then count as part of your room.", Some(("Go on anyway", &mut go_on))),
                    _ if !c.reading || read && c.enough() => _ = ui::caption(ui, "Others hear silence until it's done."),
                    _ if c.needs_quiet() => _ = ui::caption(ui, "It goes on by itself once it's quiet."),
                    _ if word == 0 && c.talk.is_empty() && c.voice.elapsed() >= Duration::from_secs(8) => bar(Severity::Warning, "We can't hear you yet", &check, None),
                    _ if c.deaf() && !c.gates => bar(Severity::Warning, "We can't hear you any more", &check, None),
                    _ if !c.enough() && c.stands() && c.vain >= 10 * SEC => bar(Severity::Warning, "Your voice is hardly louder than the room", "Come closer to the mic.", (c.talk.len() >= LEAST).then_some(("I've read it all", &mut done))),
                    _ if c.enough() && !read && c.stands() => bar(Severity::Info, "Take your time", "Read on from the marked word.", Some(("I've read it all", &mut done))),
                    _ if read => _ = ui::caption(ui, "Say anything you like. It ends by itself."),
                    _ => _ = ui::caption(ui, "Take your time. It waits for you at the marked word. Others hear silence until it's done."),
                }
            });
            true
        });
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique(SMART_RAN), true));
        if let Some(c) = &mut self.calib {
            c.done |= done;
            if go_on {
                c.start_reading(true);
            }
        }
        if pressed.is_some() {
            self.calib = None;
        }
    }

    /// Whether to keep what Smart setup did as a preset. It is on already, and Undo stays.
    fn save_question(&mut self, ctx: &egui::Context) {
        if !self.ask_save {
            return;
        }
        let steps = self.smart_undo.as_ref().map_or(0, |old| smart::changes(old, &self.saved.params).len());
        // Also true once you changed some yourself: "Save..." asks this again later.
        let done = match steps {
            0 => "Nothing is different from before Smart setup.".into(),
            1 => "1 step is different from before Smart setup.".into(),
            n => format!("{n} steps are different from before Smart setup."),
        };
        let had = self.saved.presets.iter().any(|p| p.name == MY_DEFAULT);
        let pressed = ui::dialog(ctx, "smart setup save", "Save this setup?", &["Save as my default", "Save as a new preset", "Not now"], |ui| {
            ui.label(done);
            let back = if self.saved.easy { "You get it back under Presets, in Detailed view." } else { "You get it back under Presets, whatever you change later." };
            ui.label(back);
            if had {
                ui::caption(ui, "Saving as your default replaces the one from before.");
            }
        });
        match pressed {
            None => return,
            Some(0) => frame::save_preset(&mut self.saved, MY_DEFAULT, true),
            Some(1) => {
                let free = |name: &String| self.saved.presets.iter().all(|p| p.name != *name);
                let names = std::iter::once("Smart setup".into()).chain((2..).map(|n| format!("Smart setup {n}")));
                self.preset_edit = names.into_iter().find(free).map(|name| (frame::PresetEdit::New { whole: true }, name));
            }
            Some(_) => {}
        }
        self.ask_save = false;
    }
}

/// The place for what Smart setup says under the text.
const UNDER_TEXT: f32 = 76.0;

/// The text to read, as big as there is room for: the words you've read are dimmed and the one
/// you're at is marked. Only colours change, so nothing moves.
fn passage(ui: &egui::Ui, word: usize) -> Arc<egui::Galley> {
    let p = ui::pal(ui);
    let start = word.checked_sub(1).map_or(0, |n| PASSAGE.match_indices(' ').nth(n).map_or(PASSAGE.len(), |(i, _)| i + 1));
    let end = PASSAGE[start..].find(' ').map_or(PASSAGE.len(), |i| start + i);
    // What the dialog has around it.
    let (width, room) = (ui.available_width(), ui.ctx().content_rect().height() - 220.0 - UNDER_TEXT);
    let sizes: &[f32] = if width > 560.0 { &[26.0, 22.0, 20.0, 18.0, 16.0] } else { &[22.0, 20.0, 18.0, 16.0] };
    let layout = |size: f32| {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = width;
        let mut add = |text, color, underline| job.append(text, 0.0, egui::TextFormat { underline, ..egui::TextFormat::simple(FontId::proportional(size), color) });
        add(&PASSAGE[..start], p.text4, egui::Stroke::NONE);
        add(&PASSAGE[start..end], p.accent, egui::Stroke::new(2.0, p.accent));
        add(&PASSAGE[end..], p.text, egui::Stroke::NONE);
        ui.painter().layout_job(job)
    };
    sizes.iter().map(|&s| layout(s)).find(|g| g.size().y <= room).unwrap_or_else(|| layout(sizes[sizes.len() - 1]))
}

/// What your average level going out means: the headline, what to do about it, how good it is, and
/// the same in a few words. Good is the marked band of the meters and the graph.
fn verdict(average: f32) -> (&'static str, &'static str, Severity, &'static str) {
    match average.round() {
        db if db < ui::GOOD.0 - 6.0 => ("You are too quiet", "Turn Loudness up, or run Smart setup.", Severity::Warning, "Too quiet"),
        db if db < ui::GOOD.0 => ("You are a little quiet", "Turn Loudness up a little, or run Smart setup.", Severity::Info, "A little quiet"),
        db if db > ui::GOOD.1 => ("You are too loud", "Turn Loudness down a little.", Severity::Warning, "Too loud"),
        _ => ("Your mic sounds good", "Your level is in the good range.", Severity::Good, "On target"),
    }
}

/// Set while Smart setup listens, so its notes come into view after it.
pub(super) const SMART_RAN: &str = "smart setup ran";

/// What Smart setup picked, for the list under its card.
fn chosen_values(p: &Params) -> Vec<(&'static str, String)> {
    let bands = p.bands().map_or(0, |b| b.iter().flatten().filter(|x| x.on).count());
    let db = smart::signed_db;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What you've read is dimmed, the word you're at stands out, and every letter keeps its place.
    #[test]
    fn the_text_follows_you_word_by_word() {
        egui::__run_test_ui(|ui| {
            ui.set_width(632.0);
            let p = ui::pal(ui);
            let words: Vec<_> = PASSAGE.split(' ').collect();
            let places = |g: &egui::Galley| -> Vec<_> { g.rows.iter().flat_map(|r| r.glyphs.iter().map(|g| (g.chr, r.pos + g.pos.to_vec2()))).collect() };
            let start = places(&passage(ui, 0));
            for n in 0..=words.len() {
                let g = passage(ui, n);
                let part = |color| g.job.sections.iter().filter(|s| s.format.color == color).map(|s| &g.job.text[s.byte_range.start.0..s.byte_range.end.0]).collect::<String>();
                assert_eq!(part(p.text4).split_whitespace().collect::<Vec<_>>(), words[..n]);
                assert_eq!(part(p.accent), words.get(n).copied().unwrap_or_default());
                assert_eq!(part(p.text).split_whitespace().collect::<Vec<_>>(), words[(n + 1).min(words.len())..]);
                assert!(places(&g) == start, "word {n} moves the text");
            }
        });
    }
}
