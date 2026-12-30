//! A plugin's page: its own window docked in ours, or what keeps it from running.

use super::*;
use ui::Severity;

const SAFE: &str = "If it crashes, Tacet keeps it off and carries on.";
const NO_NEED: &str = "The plugin works without it.";

impl App {
    /// A plugin's window lies over everything we paint, so it makes room for menus, dialogs and the
    /// answers of the search.
    fn can_dock(&self, ctx: &egui::Context) -> bool {
        !self.update_prompt && !self.show_notices && !self.list_over && self.preset_edit.is_none() && !self.find.open && !egui::Popup::is_any_open(ctx)
    }

    pub fn plugin(&mut self, ui: &mut egui::Ui, node: Node, key: u32) {
        self.plugins.window_ahead(key, self.hwnd, ui.visuals().dark_mode);
        let can_dock = self.can_dock(ui.ctx()) && self.hwnd.is_some_and(ui::is_foreground_or_plugin);
        let entry = self.saved.plugins.iter_mut().find(|e| e.key == key);
        let (mut retry, mut again) = (false, false);
        match (entry, self.plugins.get_mut(key)) {
            (Some(e), _) if e.crashed => {
                let why = "It crashed or stopped answering, so it is kept off. Tacet kept running without it.";
                ui::info_bar(ui, Severity::Warning, "This plugin stopped", why, false, |ui| {
                    again = ui::button(ui, true, "Try again").clicked();
                });
            }
            (_, Some(Ok(inst))) => {
                let out = inst.is_popped_out();
                let (title, about) = match &inst.editor_error {
                    Some(why) if why == plugins::NO_WINDOW => (plugins::NO_WINDOW, NO_NEED),
                    Some(why) => {
                        ui::info_bar(ui, Severity::Warning, "Its window has a problem", why, false, |_| {});
                        ("No window to show", NO_NEED)
                    }
                    None if out => ("It is open in its own window", SAFE),
                    None => ("The plugin's own window goes here", SAFE),
                };
                let mut dock = can_dock;
                let rect = place(ui, title, about, |ui| {
                    if out {
                        ui.add_space(8.0);
                        dock = ui::accent_button(ui, true, "Bring it back").clicked();
                    }
                });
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
                place(ui, "Loading the plugin", SAFE, |_| {});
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

/// The place of the plugin's window, with what there is to say in its middle.
fn place(ui: &mut egui::Ui, title: &str, about: &str, add: impl FnOnce(&mut egui::Ui)) -> Rect {
    let p = ui::pal(ui);
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    ui.painter().rect(rect, 4.0, p.graph, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
    let middle = Rect::from_center_size(rect.center(), vec2(rect.width().min(400.0), 96.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(middle).layout(Layout::top_down(Align::Center)), |ui| {
        ui.label(title);
        ui::caption(ui, about);
        add(ui);
    });
    rect
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::dsp::{Params, Slot};
    use crate::plugins::{Entry, Format, Info};
    use crate::shot::Shot;

    const KEY: u32 = 7;

    fn info() -> Info {
        Info { format: Format::Vst3, path: "C:/Plugins/Example.vst3".into(), uid: "0".into(), name: "Example".into(), vendor: "Someone".into() }
    }

    /// The page of a plugin that runs, or didn't start and why.
    fn shot(runs: Result<(), &str>) -> Shot {
        let mut params = Params { rack: Default::default(), ..Params::default() };
        params.rack[0] = Some(Slot { id: 1, on: true, fx: Fx::Plugin { key: KEY } });
        let plugins = vec![Entry { key: KEY, info: info(), state: String::new(), crashed: false }];
        let devices = Devices { input: "Microphone".into(), output: "CABLE Input".into(), ..Devices::default() };
        let mut s = Shot::new(Saved { params, plugins, devices, ..Default::default() }, vec![0.0; 48_000], [1320, 820], true);
        s.app.plugins.pretend(KEY, &info(), runs);
        s.app.goto(Page::Fx(1));
        s.run(0.3, vec![]);
        s
    }

    fn click(s: &mut Shot, text: &str) {
        let p = s.find(text).unwrap_or_else(|| panic!("no {text} in view")).center();
        s.act(&format!("click {},{}; wait 0.3", p.x, p.y));
    }

    /// Held, the engine leaves the plugin out; the setting stays, so the plugin stays loaded.
    #[test]
    fn hold_to_compare_leaves_the_plugin_out() {
        let mut s = shot(Ok(()));
        s.app.saved.devices.monitor = Some("Headphones".into());
        s.run(0.3, vec![]);
        let p = s.find("Hold to compare").unwrap().center();
        let on = |s: &Shot| (s.app.shared.lock().unwrap().params.rack[0].unwrap().on, s.app.saved.params.rack[0].unwrap().on);
        s.act(&format!("press {},{}; wait 0.3", p.x, p.y));
        assert_eq!(on(&s), (false, true));
        s.act(&format!("release {},{}; wait 0.3", p.x, p.y));
        assert_eq!(on(&s), (true, true));
    }

    /// Its window would lie over them.
    #[test]
    fn the_plugin_makes_room_for_the_answers_of_the_search() {
        let mut s = shot(Ok(()));
        assert!(s.app.can_dock(&s.ctx));
        s.app.find.focus = true;
        s.run(0.2, vec![]);
        s.act("type gate; wait 0.3");
        assert!(s.app.find.open && !s.app.can_dock(&s.ctx));
        s.act("key Escape; wait 0.3");
        assert!(s.app.can_dock(&s.ctx));
    }

    /// What's wrong with its window is said once, and only a plugin that has one can pop it out.
    #[test]
    fn a_window_that_does_not_open_is_not_promised() {
        for (why, says, pops) in [(plugins::NO_WINDOW, plugins::NO_WINDOW, false), ("It took too long", "No window to show", true)] {
            let mut s = shot(Ok(()));
            s.app.plugins.get_mut(KEY).unwrap().as_mut().unwrap().editor_error = Some(why.into());
            s.run(0.3, vec![]);
            assert!(s.find(says).is_some() && s.find("The plugin's own window goes here").is_none(), "{why}");
            assert_eq!((s.find("Its window has a problem").is_some(), s.find("Pop out").is_some()), (pops, pops), "{why}");
        }
    }

    #[test]
    fn the_page_says_how_the_plugin_is_and_helps() {
        let mut s = shot(Ok(()));
        assert!(s.find("VST3 plugin by Someone").is_some() && s.find("The plugin's own window goes here").is_some());
        click(&mut s, "Pop out");
        assert!(s.find("It is open in its own window").is_some() && s.find("Bring it back").is_some() && s.find("Pop out").is_none());

        // It crashes: it's off and out of the list.
        for again in ["Try again", "Turn on"] {
            s.app.plugins = Default::default();
            (s.app.saved.plugins[0].crashed, s.app.saved.params.rack[0].as_mut().unwrap().on) = (true, false);
            s.run(0.3, vec![]);
            assert!(s.find("This plugin stopped").is_some(), "{again}");
            click(&mut s, again);
            assert!(!s.app.saved.plugins[0].crashed && s.app.saved.params.rack[0].unwrap().on, "{again}");
            assert!(s.find("Loading the plugin").is_some(), "{again}");
        }

        let mut s = shot(Err("The file is gone"));
        assert!(s.find("It didn't load").is_some() && s.find("The file is gone").is_some());
        click(&mut s, "Try again");
        assert!(s.find("Loading the plugin").is_some());

        s.app.saved.plugins.clear();
        s.run(0.3, vec![]);
        assert!(s.find("This plugin isn't in your settings any more").is_some());
    }
}
