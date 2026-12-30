//! The little window over the tray icon: the state, Mute, Hear myself and how, the loudness, Open
//! and Quit.

use super::*;

pub const TITLE: &str = if os::TEST_FEED.is_some() { "TacetTestTray" } else { "TacetTray" };
pub const SIZE: egui::Vec2 = vec2(320.0, 360.0);

pub fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("tacet_tray_popup")
}

impl App {
    pub fn tray_popup_viewport(&mut self, ctx: &egui::Context, m: &Meters) {
        let id = viewport_id();
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_visible(self.tray_popup_open)
            .with_inner_size(SIZE)
            .with_position(self.tray_popup_anchor);
        // Told once that it's hidden, or eframe would keep painting for its sake while the main
        // window is hidden or minimised (vendor/egui-winit).
        if ctx.cumulative_frame_nr() < 2 {
            ctx.send_viewport_cmd_to(id, ViewportCommand::Visible(false));
        }
        // Closed and set up, it only has to exist: an immediate one is cleared and swapped with
        // each frame of the main window. When that goes to the tray it's immediate again, so that
        // a click there draws it at once.
        if !self.tray_popup_open && !self.hidden && self.tray_popup_dark == Some(ctx.theme() == egui::Theme::Dark) {
            ctx.show_viewport_deferred(id, builder, |_, _| {});
            return;
        }

        let (mut open_main, mut quit_app, mut start_close) = (false, false, false);
        let dark = ctx.theme() == egui::Theme::Dark;

        ctx.show_viewport_immediate(id, builder, |ui, _class| {
            // The tray popup window gets the DWM rounded corners too.
            if self.tray_popup_hwnd.is_none() {
                self.tray_popup_hwnd = ui::find_window_by_title(TITLE);
            }
            if let Some(h) = self.tray_popup_hwnd
                && self.tray_popup_dark != Some(dark)
            {
                ui::setup_window(h, dark);
                self.tray_popup_dark = Some(dark);
            }

            if !self.tray_popup_open {
                return;
            }

            let vctx = ui.ctx().clone();
            let elapsed = self.tray_popup_anim_at.elapsed().as_secs_f32();
            if ui::reduced_motion() {
                if self.tray_popup_closing {
                    self.tray_popup_open = false;
                    self.tray_popup_closing = false;
                    vctx.send_viewport_cmd_to(id, ViewportCommand::Visible(false));
                    return;
                }
            } else if self.tray_popup_closing {
                let t = (elapsed / 0.14).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(2);
                let h = (SIZE.y - (SIZE.y - 28.0) * eased).max(28.0);
                let pos = Pos2::new(self.tray_popup_anchor.x, self.tray_popup_anchor.y + (SIZE.y - h));
                if t >= 1.0 {
                    self.tray_popup_open = false;
                    self.tray_popup_closing = false;
                    vctx.send_viewport_cmd_to(id, ViewportCommand::Visible(false));
                    return;
                } else {
                    vctx.send_viewport_cmd_to(id, ViewportCommand::OuterPosition(pos));
                    vctx.send_viewport_cmd_to(id, ViewportCommand::InnerSize(vec2(SIZE.x, h)));
                    vctx.request_repaint_of(id);
                }
            } else {
                let t = (elapsed / 0.18).clamp(0.0, 1.0);
                if t < 1.0 {
                    let eased = 1.0 - (1.0 - t).powi(3);
                    let h = 28.0 + (SIZE.y - 28.0) * eased;
                    let pos = Pos2::new(self.tray_popup_anchor.x, self.tray_popup_anchor.y + (SIZE.y - h));
                    vctx.send_viewport_cmd_to(id, ViewportCommand::OuterPosition(pos));
                    vctx.send_viewport_cmd_to(id, ViewportCommand::InnerSize(vec2(SIZE.x, h)));
                    vctx.request_repaint_of(id);
                } else {
                    vctx.send_viewport_cmd_to(id, ViewportCommand::OuterPosition(self.tray_popup_anchor));
                    vctx.send_viewport_cmd_to(id, ViewportCommand::InnerSize(SIZE));
                }
            }

            let focused = vctx.input(|i| i.viewport().focused.unwrap_or(false));
            if focused {
                self.tray_popup_had_focus = true;
            }
            if !self.tray_popup_closing
                && (vctx.input(|i| i.key_pressed(egui::Key::Escape))
                    || (self.tray_popup_had_focus && !focused)
                    || (elapsed > 0.45 && !focused))
            {
                start_close = true;
            }

            (open_main, quit_app) = self.tray_flyout(ui, m);
        });

        if start_close {
            self.tray_popup_closing = true;
            self.tray_popup_anim_at = Instant::now();
            ctx.request_repaint_of(id);
        }
        if open_main || quit_app {
            self.tray_popup_open = false;
            self.tray_popup_closing = false;
            ctx.send_viewport_cmd_to(id, ViewportCommand::Visible(false));
        }
        if open_main {
            self.hidden = false;
            for cmd in [ViewportCommand::Visible(true), ViewportCommand::Minimized(false), ViewportCommand::Focus] {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, cmd);
            }
        }
        if quit_app {
            self.quitting = true;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
        }
    }

    /// What's in it. Returns whether Open or Quit was pressed.
    pub fn tray_flyout(&mut self, ui: &mut egui::Ui, m: &Meters) -> (bool, bool) {
        let p = ui::pal(ui);
        let all = Rect::from_min_size(ui.max_rect().min, SIZE);
        ui.painter().rect(all, 8.0, p.flyout, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
        let (left, width) = (all.left() + 16.0, all.width() - 32.0);
        self.live_state(ui, m, Pos2::new(left + 20.0, all.top() + 36.0), width - 52.0);
        self.in_and_out(ui, Pos2::new(left, all.top() + 91.0), width - 92.0);
        let at = |y: f32, h: f32| egui::UiBuilder::new().max_rect(Rect::from_min_size(Pos2::new(left, all.top() + y), vec2(width, h)));

        ui.scope_builder(at(124.0, 32.0).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let half = (width - 8.0) / 2.0;
            let (text, glyph) = if self.saved.muted { ("Unmute", icon::MIC) } else { ("Mute", icon::MIC_OFF) };
            let btn = ui::Btn::new(text).icon(glyph).min_width(half);
            if if self.saved.muted { btn.accent() } else { btn }.show(ui).clicked() {
                self.saved.muted = !self.saved.muted;
            }
            let hear = self.hears();
            if ui::Btn::new("Hear myself").icon(icon::HEADPHONE).on(hear).min_width(half).show(ui).clicked() {
                self.set_hear(!hear);
            }
        });
        // Always there, or turning it on would move the button away from under the pointer.
        ui.scope_builder(at(164.0, 60.0), |ui| {
            if !self.hears() {
                ui.disable();
            }
            let row = Rect::from_min_size(ui.max_rect().min, vec2(width, 32.0));
            ui::line_at(ui, row, Align2::LEFT_CENTER, "You hear", FontId::proportional(14.0), p.text2);
            ui.scope_builder(egui::UiBuilder::new().max_rect(row.with_min_x(row.center().x + 4.0)), |ui| self.hear_way(ui, true));
            slider_row(ui, row.translate(vec2(0.0, 40.0)).with_max_y(row.top() + 60.0), "Your volume", self.hear_volume());
        });
        slider_row(ui, Rect::from_min_size(Pos2::new(left, all.top() + 240.0), vec2(width, 20.0)), "Loudness for others", self.loudness());
        ui.painter().hline(all.x_range(), all.top() + 277.5, Stroke::new(1.0, p.divider));
        let items = Rect::from_min_size(Pos2::new(all.left() + 4.0, all.top() + 282.0), vec2(all.width() - 8.0, 74.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(items), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let (open, quit) = (ui::menu_item(ui, true, " ", "Open Tacet", ""), ui::menu_item(ui, true, icon::POWER, "Quit", ""));
            // After both: what is put somewhere moves where the next item goes.
            ui.put(Rect::from_center_size(open.rect.left_center() + vec2(20.0, 0.0), vec2(16.0, 16.0)), |ui: &mut egui::Ui| ui::draw_logo(ui, 16.0));
            (open.clicked(), quit.clicked())
        })
        .inner
    }
}

/// A name, its slider and its value, one under the other in two of these.
fn slider_row(ui: &mut egui::Ui, row: Rect, name: &str, slider: ui::Slider) {
    let p = ui::pal(ui);
    ui::line_at(ui, row, Align2::LEFT_CENTER, name, FontId::proportional(14.0), p.text2);
    ui::line_at(ui, row, Align2::RIGHT_CENTER, slider.text(), FontId::proportional(14.0), p.text);
    let track = row.with_min_x(row.left() + 132.0).with_max_x(row.right() - 64.0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(track), |ui| slider.bare(ui));
}
