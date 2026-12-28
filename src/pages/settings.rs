//! Settings: how Tacet looks and starts, updates, backups, plugins, and what it's made of.

use super::*;

impl App {
    pub fn settings(&mut self, ui: &mut egui::Ui) {
        let news = self.settings_msg.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(4)).map(|(text, _)| text.clone());
        frame::header(ui, "Settings", news.as_deref().unwrap_or("How Tacet itself behaves"), |_| {});
        frame::scroll(ui, |ui| {
            rows(ui, |ui| {
                section(ui, "General");
                self.autostart_row(ui);
                let stay = format!("Stay in the {}", os::TRAY);
                ui::setting(ui, icon::CLOSE, "When I close the window", "Your mic only stays clean while Tacet runs", |ui| {
                    ui::choice(ui, &mut self.saved.close_quits, &[(false, stay.as_str()), (true, "Quit")]);
                });
            });
            rows(ui, |ui| {
                section(ui, "Look");
                self.look(ui);
            });
            rows(ui, |ui| {
                section(ui, "Updates, backups and plugins");
                self.updates(ui);
                self.backups(ui);
                self.plugin_folders(ui);
            });
            rows(ui, |ui| {
                section(ui, "About");
                self.about(ui);
            });
        });
    }

    fn settings_toast(&mut self, msg: impl Into<String>) {
        self.settings_msg = Some((msg.into(), Instant::now()));
    }

    fn look(&mut self, ui: &mut egui::Ui) {
        use egui::ThemePreference as Theme;
        let themes = [(Theme::System, if cfg!(windows) { "Like Windows" } else { "Like the Mac" }), (Theme::Light, "Light"), (Theme::Dark, "Dark")];
        ui::setting(ui, icon::THEME, "Theme", "Light or dark", |ui| {
            ui::choice(ui, &mut self.saved.theme, &themes);
        });
        let accents = [(ui::Accent::Blue, "Blue"), (ui::Accent::Mint, "Mint"), (ui::Accent::Graphite, "Graphite")];
        ui::setting(ui, icon::ACCENT, "Accent colour", "For what's picked, what's on, and what goes out", |ui| {
            ui::choice(ui, &mut self.saved.accent, &accents);
        });
    }

    /// Also in Setup.
    pub fn autostart_row(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let desc = format!("Opens hidden in the {} when you sign in, so voice apps never listen to a silent cable", os::TRAY);
        ui::setting(ui, icon::POWER, os::AUTOSTART, &desc, |ui| {
            changed = ui::switch(ui, &mut self.autostart, os::AUTOSTART).changed();
        });
        if changed && !autostart::set(self.autostart) {
            self.autostart = autostart::enabled();
            self.settings_toast("Couldn't change whether Tacet starts by itself");
            self.status = if cfg!(windows) || self.installed {
                "Couldn't change the startup entry.".into()
            } else {
                "Move Tacet into Applications first, then turn this on.".into()
            };
        }
    }

    fn updates(&mut self, ui: &mut egui::Ui) {
        use update::State;
        let st = self.updater.state();
        let installed = self.installed;
        let (status, busy) = match &st {
            _ if !installed => ("This copy isn't installed, so it can't update itself".to_string(), false),
            State::Idle => ("Not checked yet".to_string(), false),
            State::Checking => ("Checking".to_string(), true),
            State::UpToDate => (format!("You have the newest version ({})", update::VERSION), false),
            State::Available(r) => (format!("Version {} is available", r.version), false),
            State::Installing => ("Downloading and installing".to_string(), true),
            State::Restarting => ("Restarting into the new version".to_string(), true),
            State::Failed(e) => (format!("The update failed: {e}"), false),
        };
        let (mut install, mut check) = (None, false);
        let button = |ui: &mut egui::Ui| match &st {
            State::Available(r) if installed => {
                let verb = if update::ONE_CLICK { "Update to" } else { "Download" };
                if ui::accent_button(ui, true, format!("{verb} {}", r.version)).clicked() {
                    install = Some(r.clone());
                }
            }
            _ => check = ui::button(ui, installed && !busy, "Check now").clicked(),
        };
        let saved = &mut self.saved;
        ui::expander(ui, icon::UPDATE, "Updates", &status, button, |ui| {
            for (name, off) in [("Look for updates once a day", &mut saved.update_check_off), ("Tell me when one is ready", &mut saved.update_popup_off)] {
                let mut on = !*off;
                ui::row(ui, name, |ui| {
                    ui::switch(ui, &mut on, name);
                });
                *off = !on;
            }
            if update::ONE_CLICK {
                let name = "Install updates automatically";
                ui::row(ui, name, |ui| {
                    ui::switch(ui, &mut saved.auto_update, name).on_hover_text("Waits until you've been quiet for a while");
                });
            }
        });
        if let Some(r) = install {
            self.start_update(r);
        }
        if check {
            self.updater.check();
        }
    }

    fn backups(&mut self, ui: &mut egui::Ui) {
        let (mut now, mut open, mut restore) = (false, false, None);
        let desc = if self.backup_msg.is_empty() { "The last 10 versions of your settings are kept" } else { &self.backup_msg };
        let buttons = |ui: &mut egui::Ui| {
            now = ui::button(ui, true, "Back up now").clicked();
            open = ui::icon_button(ui, true, icon::FOLDER, "Open folder").clicked();
        };
        ui::expander(ui, icon::BACKUP, "Backups", desc, buttons, |ui| {
            let list = backup::list();
            if list.is_empty() {
                ui::caption(ui, "None yet");
            }
            for b in list.iter().take(10) {
                ui::row(ui, &backup::label(b), |ui| {
                    if ui::button(ui, true, "Restore").on_hover_text("Your current settings are backed up first").clicked() {
                        restore = Some(b.clone());
                    }
                });
            }
        });
        if now {
            self.backup_msg = match self.back_up() {
                Ok(()) => "Backed up just now".into(),
                Err(e) => format!("Couldn't back up: {e}"),
            };
        }
        if open {
            let dir = backup::dir();
            let _ = std::fs::create_dir_all(&dir);
            os::open(dir);
        }
        if let Some(b) = restore {
            self.load_settings_file(&b);
        }
    }

    fn plugin_folders(&mut self, ui: &mut egui::Ui) {
        if !plugins::SUPPORTED {
            ui::setting(ui, icon::PLUGIN, "Plugins", "Plugins run on Windows only", |_| {});
            return;
        }
        let list = &self.saved.plugin_list;
        let count = |f| list.iter().filter(|i| i.format == f).count();
        let (vst3, vst2, clap) = (count(plugins::Format::Vst3), count(plugins::Format::Vst2), count(plugins::Format::Clap));
        let desc = if list.is_empty() { "No plugins found".into() } else { format!("{} found ({vst3} VST3, {vst2} VST2, {clap} CLAP)", list.len()) };
        let scanning = self.search.is_some();
        let (mut scan, mut add, mut remove) = (false, false, None);
        let buttons = |ui: &mut egui::Ui| {
            scan = ui::button(ui, !scanning, if scanning { "Scanning" } else { "Scan again" }).clicked();
        };
        ui::expander(ui, icon::FOLDER, "Plugin folders", &desc, buttons, |ui| {
            let standard = standard_plugin_folders().into_iter().filter(|(path, _)| !self.saved.hidden_plugin_dirs.contains(path));
            let folders = standard.chain(self.saved.plugin_dirs.iter().map(|d| (d.clone(), "Yours")));
            for (path, kind) in folders {
                let name = path.display().to_string();
                ui.push_id(&name, |ui| {
                    ui::row(ui, &name, |ui| {
                        if ui::Btn::new("Remove folder").icon(icon::DELETE).subtle().icon_only(true).show(ui).clicked() {
                            remove = Some(path.clone());
                        }
                        ui::caption(ui, if path.is_dir() { kind.to_string() } else { format!("{kind}, not there") });
                    });
                });
            }
            add = ui::Btn::new("Add folder").icon(icon::ADD).subtle().show(ui).clicked();
        });
        if let Some(path) = remove {
            let own = self.saved.plugin_dirs.len();
            self.saved.plugin_dirs.retain(|d| *d != path);
            if self.saved.plugin_dirs.len() == own {
                self.saved.hidden_plugin_dirs.push(path);
            }
        }
        if add && let Some(d) = plugins::pick_folder(self.hwnd) {
            self.saved.hidden_plugin_dirs.retain(|p| p != &d);
            if !self.saved.plugin_dirs.contains(&d) && !plugins::default_dirs().iter().any(|(p, _)| p == &d) {
                self.saved.plugin_dirs.push(d);
            }
            scan = true;
        }
        if scan {
            self.first_scan = false;
            self.start_search();
        }
    }

    fn about(&mut self, ui: &mut egui::Ui) {
        ui::setting(ui, icon::INFO, &format!("Tacet {}", update::VERSION), "Your own mic cleaner", |ui| {
            if ui::button(ui, true, "Licenses").clicked() {
                self.show_notices = true;
            }
            if ui::button(ui, true, "Open log file").clicked() {
                os::reveal(&logfile::path());
            }
        });
        let desc = "The mic, effects and loudness go back to how a new copy sounds. Presets and devices stay";
        ui::setting(ui, icon::UNDO, "Reset all settings", desc, |ui| {
            if self.reset_armed {
                if ui::accent_button(ui, true, "Reset everything").clicked() {
                    self.reset_armed = false;
                    self.reset_undo = Some(std::mem::take(&mut self.saved.params));
                    self.saved.hidden_plugin_dirs.clear();
                    self.settings_toast("Every setting is back to how it came");
                }
                if ui::button(ui, true, "Cancel").clicked() {
                    self.reset_armed = false;
                }
                return;
            }
            self.reset_armed = ui::button(ui, true, "Reset").clicked();
            if self.reset_undo.is_some() && ui::button(ui, true, "Undo").clicked() {
                self.saved.params = self.reset_undo.take().unwrap_or_default();
                self.settings_toast("Your settings are back");
            }
        });
    }

    /// The licenses of every library in the exe, a visible screenful at a time.
    pub fn notices(&mut self, ctx: &egui::Context) {
        static LINES: OnceLock<Vec<&str>> = OnceLock::new();
        let lines = LINES.get_or_init(|| NOTICES.lines().collect());
        let mut close = false;
        let resp = egui::Modal::new(egui::Id::unique("notices")).show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 80.0).clamp(300.0, 760.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Open-source licenses").font(ui::title_font(20.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui::Btn::new("Close").icon(icon::CLOSE).subtle().icon_only(true).show(ui).clicked();
                });
            });
            ui.add_space(8.0);
            let row = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::both().max_height(size.y - 160.0).auto_shrink(false).show_rows(ui, row, lines.len(), |ui, range| {
                for line in &lines[range] {
                    ui.add(egui::Label::new(RichText::new(*line).monospace()).extend());
                }
            });
        });
        if close || resp.should_close() {
            self.show_notices = false;
        }
    }
}
