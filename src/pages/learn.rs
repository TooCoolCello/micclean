//! Learn a sound: noises that are always muted, and your voice, which never is.

use super::*;

pub const OUTDATED: &str = "Learned by an older version that took in the room too, so it matched almost anything. Learn it again";

impl App {
    pub fn learn_page(&mut self, ui: &mut egui::Ui) {
        self.tool_header(ui, "Teach the gate sounds to mute, and your voice, which it never cuts");
        frame::scroll(ui, |ui| {
            if self.saved.params.gate_mode == dsp::GateMode::Level {
                let mut open = false;
                ui::info_bar(ui, ui::Severity::Info, "The gate goes by level only", "What you teach here does nothing until it goes by voice.", false, |ui| {
                    open = ui::button(ui, true, "Open Gate").clicked();
                });
                if open {
                    self.goto(Page::Gate);
                }
            }
            rows(ui, |ui| {
                self.learned_noises(ui);
                self.learned_voice(ui);
                ui::setting(ui, icon::COMPARE, "Looseness", "Higher means more sounds count as the learned ones", |ui| {
                    let loose = &mut self.saved.params.learn_match;
                    ui::Slider::new("Looseness", loose, 1.0, 8.0, 0.2, 3.0, "").width(96.0).number_box(ui);
                    ui.add_space(4.0);
                    ui::Slider::new("Looseness", loose, 1.0, 8.0, 0.2, 3.0, "").width(200.0).bare(ui);
                });
            });
        });
    }

    /// How the last try went, on the card whose Learn started it.
    fn learn_news(&self, ui: &egui::Ui, kind: Kind) -> Option<String> {
        (!self.learn_msg.is_empty() && ui.data(|d| d.get_temp(egui::Id::unique(LAST))) == Some(kind)).then(|| self.learn_msg.clone())
    }

    /// Sounds are learned after noise removal, which Bypass skips.
    fn can_learn(&self) -> bool {
        self.meters.learning.is_none() && self.running() && !self.saved.params.bypass
    }

    fn learned_noises(&mut self, ui: &mut egui::Ui) {
        let (can, learning) = (self.can_learn(), self.meters.learning);
        let (mut learn, mut forget) = (false, None);
        let desc = self.learn_news(ui, Kind::Noise).unwrap_or("Name it, then make the sound for 5 seconds. Quiet moments are left out".into());
        let looseness = self.saved.params.learn_match;
        let name = &mut self.noise_name;
        let control = |ui: &mut egui::Ui| {
            learn = ui::button(ui, can, "Learn (5 s)").on_disabled_hover_text(WHY).clicked();
            ui::text_box(ui, name, "Name, like keyboard", 180.0);
        };
        let noises = &mut self.saved.profiles.noises;
        let dist = &self.meters.match_dist;
        ui::group(ui, icon::LEARN, "Learn a noise", &desc, control, |ui| {
            if let Some((Kind::Noise, part)) = learning {
                progress(ui, part);
            }
            for (i, n) in noises.iter_mut().enumerate() {
                ui::row(ui, &n.name, |ui| {
                    if ui::Btn::new("Forget").icon(icon::DELETE).subtle().icon_only(true).show(ui).clicked() {
                        forget = Some(i);
                    }
                    ui::switch(ui, &mut n.enabled, &format!("Mute {}", n.name)).on_hover_text("Off lets this sound through for now");
                    if n.profile.outdated() {
                        ui::caption_line(ui, "Learn it again").on_hover_text(OUTDATED);
                    } else if let Some(&d) = dist.get(i) {
                        match_bar(ui, d, looseness);
                    }
                });
            }
        });
        if learn {
            let n = self.noise_name.trim();
            self.pending_noise_name = if n.is_empty() { format!("Noise {}", self.saved.profiles.noises.len() + 1) } else { n.to_string() };
            self.noise_name.clear();
            self.learn(Kind::Noise, 5.0);
            ui.data_mut(|d| d.insert_temp(egui::Id::unique(LAST), Kind::Noise));
        }
        if let Some(i) = forget {
            self.learn_msg.clear();
            self.saved.profiles.noises.remove(i);
        }
    }

    fn learned_voice(&mut self, ui: &mut egui::Ui) {
        let can = self.can_learn();
        let learned = self.saved.profiles.keep.is_some();
        let outdated = self.saved.profiles.keep.as_ref().is_some_and(|k| k.outdated());
        let desc = match (learned, outdated) {
            (_, true) => OUTDATED,
            (true, _) => "Learned. Sounds like this are never muted",
            _ => "Talk and sing for 10 seconds so it never cuts you. Pauses are left out",
        };
        let news = self.learn_news(ui, Kind::Keep);
        let (mut learn, mut forget) = (false, false);
        let control = |ui: &mut egui::Ui| {
            learn = ui::button(ui, can, "Learn (10 s)").on_disabled_hover_text(WHY).clicked();
            forget = learned && ui::button(ui, true, "Forget").clicked();
        };
        ui::group(ui, icon::MUSIC, "Learn your voice", news.as_deref().unwrap_or(desc), control, |ui| {
            if let Some((Kind::Keep, part)) = self.meters.learning {
                progress(ui, part);
            }
            if learned && !outdated {
                let looseness = self.saved.params.learn_match;
                ui::row(ui, "Sounds like you right now", |ui| {
                    ui.add_space(92.0); // under the noises' meters, which have a switch and a button beside them
                    match_bar(ui, self.meters.keep_dist, looseness);
                });
            }
        });
        if learn {
            self.learn(Kind::Keep, 10.0);
            ui.data_mut(|d| d.insert_temp(egui::Id::unique(LAST), Kind::Keep));
        }
        if forget {
            self.learn_msg.clear();
            self.saved.profiles.keep = None;
        }
    }
}

/// Where the page keeps what was learned last.
const LAST: &str = "learned last";

const WHY: &str = "Needs audio running and Bypass off";

/// How close the sound right now is to a learned one. The marker is where a match starts, set by
/// Looseness; past it the bar turns accent and the sound counts as that one.
fn match_bar(ui: &mut egui::Ui, dist: f32, looseness: f32) {
    let p = ui::pal(ui);
    let part = (0.6 * looseness / dist).clamp(0.0, 1.0); // dist == looseness sits on the marker
    let color = if dist < looseness { p.accent } else { p.text2 };
    ui::reading(ui, 48.0, if dist < looseness { "Match" } else { "" });
    graphs::meter(ui, 160.0, part, 0.0, 1.0, Some(0.6), color);
}
