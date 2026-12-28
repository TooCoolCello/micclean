//! The window around the pages: the title bar, the list of everything your voice goes through, the
//! live bar, the bar for problems, and the header every page has.

use crate::*;
use egui::{Align2, FontId, Response, Sense, Ui, UiBuilder, Vec2, vec2};
use ui::Btn;

/// Everything the page area can show. An effect goes by its slot's id, so it stays the open one
/// when it moves.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Overview,
    Mic,
    Echo,
    Noise,
    Gate,
    Level,
    Fx(u32),
    Limiter,
    Output,
    Tools,
    TestMic,
    Learn,
    Scope,
    Setup,
    Settings,
}

impl Page {
    /// The step in the signal chain this page is about.
    pub fn node(self, p: &Params) -> Option<Node> {
        Some(match self {
            Page::Mic => Node::Input,
            Page::Echo => Node::Echo,
            Page::Noise => Node::Noise,
            Page::Gate => Node::Gate,
            Page::Level => Node::Level,
            Page::Fx(id) => Node::Fx(p.rack.iter().position(|s| s.is_some_and(|s| s.id == id))?),
            Page::Limiter => Node::Limiter,
            Page::Output => Node::Output,
            _ => return None,
        })
    }

    /// The pages behind Tools (Tools' row stays the picked one).
    pub fn is_tool(self) -> bool {
        matches!(self, Page::TestMic | Page::Learn | Page::Scope | Page::Setup)
    }
}

/// How much room the window has. Every part of it asks the same one.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Fit {
    /// The list is a strip of icons.
    pub rail: bool,
    /// Under 1008 wide: the live bar keeps the state, the meters, Mute and "...".
    pub small: bool,
    /// Under 1200 wide: the live bar's other buttons are icons.
    pub mid: bool,
    /// Under 640 high: lower headers, no captions, tighter gaps.
    pub low: bool,
    /// The page is under 800 wide: its commands are icons, its columns fewer.
    pub narrow: bool,
}

impl Fit {
    pub fn new(window: Vec2, folded: bool) -> Self {
        let small = window.x < 1008.0;
        let rail = small || folded;
        let page = window.x - if rail { RAIL_W } else { LIST_W };
        Self { rail, small, mid: window.x < 1200.0, low: window.y < 640.0, narrow: page < 800.0 }
    }

    /// The one the window is drawn with now.
    pub fn of(ui: &Ui) -> Self {
        ui.data(|d| d.get_temp(fit_id())).unwrap_or_default()
    }

    /// Between the parts of a page.
    pub fn gap(self) -> f32 {
        if self.low { 8.0 } else { 12.0 }
    }
}

fn fit_id() -> egui::Id {
    egui::Id::unique("fit")
}

const TITLE_H: f32 = 48.0;
const LIVE_H: f32 = 64.0;
const LIST_W: f32 = 320.0;
const RAIL_W: f32 = 48.0;
/// Where the page is in the window.
#[cfg(test)]
pub fn page_rect(window: Rect, folded: bool) -> Rect {
    let list = if Fit::new(window.size(), folded).rail { RAIL_W } else { LIST_W };
    Rect::from_min_max(window.min + vec2(list, TITLE_H), window.max - vec2(0.0, LIVE_H))
}

/// The effects the list takes.
const MAX_FX: usize = 8;

/// What is going out right now, in the live bar and the tray.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Live {
    On,
    /// The gate is shut.
    Quiet,
    Muted,
    Bypassed,
    Problem,
}

/// A change to the rack asked for by a menu, a key or a drag.
#[derive(Clone, Copy)]
pub enum Move {
    By(isize),
    To(usize),
    Remove,
}

/// The preset dialog that is open, over the name being typed.
#[derive(Clone, Copy, PartialEq)]
pub enum PresetEdit {
    New,
    Rename(usize),
    Delete(usize),
}

/// A rect inside another: from its left (or, negative, from its right), as wide as said, 32 high
/// in the middle.
fn slot(bar: Rect, x: f32, w: f32) -> Rect {
    let left = if x < 0.0 { bar.right() + x - w } else { bar.left() + x };
    Rect::from_center_size(Pos2::new(left + w / 2.0, bar.center().y), vec2(w, 32.0))
}

/// Puts something in a place of its own; what follows in `ui` stays where it was.
pub fn inside<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    add(&mut ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center))))
}

/// The title every page starts with: name, one line about it, and its commands on the right (add
/// them from the right to the left). For a page whose header has more to say than this, see the
/// overview.
pub fn header(ui: &mut Ui, title: &str, about: &str, commands: impl FnOnce(&mut Ui)) {
    let (fit, p) = (Fit::of(ui), ui::pal(ui));
    let h = if fit.low { 36.0 } else { 58.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let mut right = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
    right.spacing_mut().item_spacing.x = 4.0;
    commands(&mut right);
    let text = rect.with_max_x(right.min_rect().left().min(rect.right()) - 16.0);
    if fit.low {
        ui::line_at(ui, text, Align2::LEFT_CENTER, title, ui::title_font(28.0), p.text);
    } else {
        ui::line_at(ui, text.with_max_y(text.top() + 37.0), Align2::LEFT_CENTER, title, ui::title_font(28.0), p.text);
        ui::line_at(ui, text.with_min_y(text.top() + 36.0), Align2::LEFT_CENTER, about, FontId::proportional(14.0), p.text2);
    }
}

/// The part of a page that scrolls when the window is too low for all of it.
pub fn scroll<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let gap = Fit::of(ui).gap();
    // The bar sits in the page's margin, so the cards keep their right edge.
    let rect = ui.available_rect_before_wrap();
    let room = rect.with_max_x(rect.right() + 14.0);
    let out = ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_width(rect.width());
            ui.spacing_mut().item_spacing.y = gap;
            add(ui)
        })
    });
    out.inner.inner
}

impl App {
    pub fn page_icon(&self, page: Page) -> &'static str {
        match page {
            Page::Tools => icon::TOOLS,
            Page::TestMic => icon::RECORD,
            Page::Learn => icon::LEARN,
            Page::Scope => icon::SCOPE,
            Page::Setup => icon::SETUP,
            Page::Settings => icon::SETTINGS,
            _ => page.node(&self.saved.params).map_or(icon::HOME, |n| n.icon(&self.saved.params)),
        }
    }

    /// The one way to another page.
    pub fn goto(&mut self, page: Page) {
        self.saved.setup_done |= page != Page::Setup;
        if page.is_tool() && !self.page.is_tool() {
            self.back = self.page;
        }
        (self.page, self.list_over) = (page, false);
    }

    /// A tool's key opens it, and pressed again goes back to where you were.
    pub fn toggle(&mut self, tool: Page) {
        if self.page == tool { self.leave_tool() } else { self.goto(tool) }
    }

    pub fn leave_tool(&mut self) {
        let gone = matches!(self.back, Page::Fx(_)) && self.back.node(&self.saved.params).is_none();
        self.goto(if gone { Page::Overview } else { self.back });
    }

    /// What a page is called: in the list, in its header and in the search.
    pub fn page_name(&self, page: Page) -> String {
        let device = |name: &str, none: &str| if name.is_empty() { none.into() } else { short_device(name).to_string() };
        match page {
            Page::Overview => "Overview".into(),
            Page::Mic => device(&self.saved.devices.input, "No microphone"),
            Page::Output => device(&self.saved.devices.output, "No output"),
            Page::Tools => "Tools".into(),
            Page::TestMic => "Test mic".into(),
            Page::Learn => "Learn a sound".into(),
            Page::Scope => "Scope".into(),
            Page::Setup => "Setup".into(),
            Page::Settings => "Settings".into(),
            step => step.node(&self.saved.params).map_or("Effect".into(), |n| n.name(&self.saved.params, &self.saved.plugins)),
        }
    }

    /// What is going out, in a few words, and where.
    pub fn live(&self, m: &Meters) -> (Live, &'static str, String) {
        if !self.running() {
            (Live::Problem, "Problem", "Nothing is going out".into())
        } else if self.mute_output {
            (Live::Muted, "Muted by you", "Nothing is going out".into())
        } else if self.saved.params.bypass || self.bypass_hold {
            (Live::Bypassed, "Bypassed", "Your raw mic is going out".into())
        } else if self.gate_shut(m) {
            (Live::Quiet, "Muted while you're quiet", "Opens when you talk".into())
        } else {
            (Live::On, "Live", format!("Going to {}", self.page_name(Page::Output)))
        }
    }

    /// The level going out, nothing while muted.
    pub fn out_db(&self, m: &Meters) -> f32 {
        if self.mute_output { -60.0 } else { m.out_db.clamp(-60.0, 0.0) }
    }

    pub fn gate_shut(&self, m: &Meters) -> bool {
        !m.gate_open && self.saved.params.gate && m.gate_gain_db <= SHUT_DB
    }

    /// Whether the step is on; None for one without a switch.
    pub fn is_on(&self, n: Node) -> Option<bool> {
        match n {
            Node::Echo => Some(self.saved.devices.echo_ref.is_some()),
            Node::Noise => Some(self.saved.params.denoise),
            Node::Gate => Some(self.saved.params.gate),
            Node::Level => Some(self.saved.params.agc),
            Node::Fx(i) => self.saved.params.rack[i].map(|s| s.on),
            Node::Input | Node::Limiter | Node::Output => None,
        }
    }

    pub fn set_on(&mut self, n: Node, on: bool) {
        let p = &mut self.saved.params;
        match n {
            // Off forgets the device it listened to, on goes back to it.
            Node::Echo if on => self.saved.devices.echo_ref = Some(self.echo_was.take().unwrap_or(audio::EVERYTHING.into())),
            Node::Echo => self.echo_was = self.saved.devices.echo_ref.take(),
            Node::Noise => p.denoise = on,
            Node::Gate => p.gate = on,
            Node::Level => p.agc = on,
            Node::Fx(i) => {
                let Some(s) = &mut p.rack[i] else { return };
                s.on = on;
                // A plugin that crashed is tried again.
                if let Fx::Plugin { key } = s.fx {
                    self.saved.plugins.iter_mut().filter(|e| e.key == key).for_each(|e| e.crashed &= !on);
                }
            }
            Node::Input | Node::Limiter | Node::Output => {}
        }
    }

    /// What a step does right now, for its row. Empty when it does nothing.
    pub fn reading(&self, n: Node, m: &Meters) -> String {
        let pr = &self.saved.params;
        let ends = matches!(n, Node::Input | Node::Output | Node::Limiter);
        if !self.running() || self.is_on(n) == Some(false) || (pr.bypass || self.bypass_hold) && !ends && n != Node::Echo {
            return String::new();
        }
        let cut = |db: f32| format!("{}{:.1} dB", if db < 0.05 { "" } else { "−" }, db.abs());
        let plus = |db: f32| format!("{db:+.1} dB").replace('-', "−");
        match n {
            Node::Input => pages::level_text(m.in_db),
            Node::Output => pages::level_text(self.out_db(m)),
            Node::Echo => m.echo_erle_db.map_or("Listening".into(), cut),
            Node::Noise => cut(m.denoise_db),
            Node::Gate if m.gate_open => "Open".into(),
            // An expander may only turn it down a little.
            Node::Gate if m.gate_gain_db > SHUT_DB => cut(-m.gate_gain_db),
            Node::Gate => "Muted".into(),
            Node::Level => plus(m.agc_db),
            Node::Limiter if m.lim_db > 0.1 => cut(m.lim_db),
            Node::Limiter => "Idle".into(),
            Node::Fx(i) => match pr.rack[i].map(|s| s.fx) {
                Some(Fx::Eq(t)) => match t.bands.iter().flatten().filter(|b| b.on).count() {
                    1 => "1 band".into(),
                    n => format!("{n} bands"),
                },
                Some(Fx::Deess(_) | Fx::Comp(_)) => cut(-m.fx[i].change_db),
                Some(Fx::Warmth(dsp::Warmth { amount, .. }) | Fx::Air(dsp::Air { amount, .. })) => format!("{:.0}%", amount * 100.0),
                Some(Fx::Plugin { key }) => match self.plugins.get(key) {
                    Some(Ok(_)) => plus(m.fx[i].change_db),
                    Some(Err(_)) => "Error".into(),
                    None if self.saved.plugins.iter().any(|e| e.key == key && e.crashed) => "Kept off".into(),
                    None if !plugins::SUPPORTED => "Windows only".into(),
                    None => "Loading".into(),
                },
                None => String::new(),
            },
        }
    }

    /// The preset in use, and whether the settings moved on from it since.
    pub fn preset(&self) -> Option<(usize, bool)> {
        preset_state(&self.saved)
    }

    /// Everything the window shows; the page itself is in pages.
    pub fn window(&mut self, ui: &mut Ui, m: &Meters) {
        let p = ui::pal(ui);
        let ctx = ui.ctx().clone();
        let fit = Fit::new(ctx.content_rect().size(), self.saved.list_folded);
        ctx.data_mut(|d| d.insert_temp(fit_id(), fit));
        self.list_over &= fit.rail;
        self.shortcuts(&ctx);
        let bare = egui::Frame::new().fill(p.mica);
        let bar = |panel: egui::Panel, h| panel.exact_size(h).resizable(false).show_separator_line(false).frame(bare);
        bar(egui::Panel::top("title"), TITLE_H).show(ui, |ui| self.title_bar(ui, fit));
        bar(egui::Panel::bottom("live"), LIVE_H).show(ui, |ui| self.live_bar(ui, m, fit));
        let list_w = if fit.rail { RAIL_W } else { LIST_W };
        bar(egui::Panel::left("list"), list_w).show(ui, |ui| self.list(ui, m, fit.rail));
        let margin = match (fit.low, fit.small) {
            (true, _) => egui::Margin { left: 16, right: 16, top: 10, bottom: 10 },
            (_, true) => egui::Margin { left: 16, right: 16, top: 12, bottom: 12 },
            _ => egui::Margin { left: 24, right: 24, top: 12, bottom: 12 },
        };
        egui::CentralPanel::default().frame(bare).show(ui, |ui| {
            let r = ui.max_rect();
            let corner = egui::CornerRadius { nw: 8, ..Default::default() };
            // One pixel past the window on the right and the live bar below: only the two
            // edges beside the title bar and the list show.
            let edge = Rect::from_min_max(r.min, r.max + vec2(1.0, 0.0));
            ui.painter().rect(edge, corner, p.layer, Stroke::new(1.0, p.card_stroke), egui::StrokeKind::Inside);
            ui.scope_builder(UiBuilder::new().max_rect(r - margin), |ui| {
                ui.spacing_mut().item_spacing.y = fit.gap();
                self.info_bars(ui);
                self.show_page(ui, m);
            });
        });
        if self.list_over {
            self.list_over_page(&ctx, m);
        }
        self.preset_dialog(&ctx);
    }

    /// Keys that work everywhere.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::Key;
        const KEYS: [Key; 12] = [Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F12, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5];
        let typing = ctx.egui_wants_keyboard_input();
        let free = !egui::Popup::is_any_open(ctx) && !typing;
        // Read first: what the keys do asks egui for things itself.
        let (key, find, esc) = ctx.input_mut(|i| {
            let find = i.consume_key(egui::Modifiers::COMMAND, Key::F);
            let digits = !typing && i.modifiers.is_none();
            let key = KEYS.into_iter().find(|&k| i.key_pressed(k) && (digits || k as u8 >= Key::F1 as u8));
            (key, find, i.key_pressed(Key::Escape))
        });
        if find {
            self.find.focus = true;
        }
        if esc && self.list_over {
            self.list_over = false;
        } else if esc && free && self.page.is_tool() {
            self.leave_tool();
        }
        let first_fx = self.saved.params.rack.iter().flatten().next().map(|s| Page::Fx(s.id));
        match key {
            Some(Key::F5) => self.open_presets = true,
            Some(Key::F6) => self.toggle(Page::TestMic),
            Some(Key::F7) => self.toggle(Page::Learn),
            Some(Key::F8) => self.toggle(Page::Scope),
            Some(Key::F9) => self.toggle(Page::Setup),
            Some(Key::F10) => self.goto(Page::Settings),
            Some(Key::F12) => self.restart(),
            Some(Key::Num1) => self.goto(Page::Mic),
            Some(Key::Num2) => self.goto(Page::Echo),
            Some(Key::Num3) => self.goto(first_fx.unwrap_or(self.page)),
            Some(Key::Num4) => self.goto(Page::Limiter),
            Some(Key::Num5) => self.goto(Page::Output),
            _ => {}
        }
    }

    fn title_bar(&mut self, ui: &mut Ui, fit: Fit) {
        let p = ui::pal(ui);
        let ctx = ui.ctx().clone();
        let bar = ui.max_rect();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        // Everything the bar's controls leave free moves the window.
        let drag = ui.interact(bar, ui.scope_id().with("drag"), Sense::click_and_drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        let open = if fit.small { self.list_over } else { !self.saved.list_folded };
        let tip = if open { "Fold the list" } else { "Open the list" };
        inside(ui, slot(bar, 4.0, 40.0), |ui| {
            if Btn::new(tip).icon(icon::MENU).subtle().icon_only(true).min_width(40.0).show(ui).clicked() {
                if fit.small {
                    self.list_over = !self.list_over;
                } else {
                    self.saved.list_folded = open;
                }
            }
        });
        inside(ui, slot(bar, if fit.small { 52.0 } else { 56.0 }, 16.0), |ui| ui::draw_logo(ui, 16.0).on_hover_text(APP_NAME));
        if !fit.small {
            ui::line_at(ui, slot(bar, 84.0, 200.0), Align2::LEFT_CENTER, APP_NAME, FontId::proportional(12.0), p.text);
        }
        let picker = if fit.small { slot(bar, 84.0, 200.0) } else { slot(bar, LIST_W + 24.0, 248.0) };
        self.preset_picker(ui, picker, fit.small);
        let buttons = 3.0 * 46.0;
        let room = Rect::from_x_y_ranges(picker.right()..=bar.right() - buttons, picker.y_range());
        let find_w = if fit.small { 200.0 } else if fit.mid { 240.0 } else { 280.0 };
        self.find_box(ui, Rect::from_center_size(room.center(), vec2(find_w, 32.0)));
        let caption = Rect::from_min_max(Pos2::new(bar.right() - buttons, bar.top()), bar.right_bottom());
        inside(ui, caption, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let full = [ViewportCommand::Minimized(true), ViewportCommand::Maximized(!maximized), ViewportCommand::Close];
            for (kind, cmd) in (0..).zip(full) {
                if ui::caption_button(ui, kind, maximized, TITLE_H).clicked() {
                    ctx.send_viewport_cmd(cmd);
                }
            }
        });
    }

    fn preset_picker(&mut self, ui: &mut Ui, rect: Rect, small: bool) {
        let p = ui::pal(ui);
        let state = self.preset();
        let name = state.map_or("Presets", |(i, _)| &self.saved.presets[i].name);
        let resp = ui.interact(rect, ui.scope_id().with("presets"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, format!("Preset: {name}")));
        let fill = if resp.is_pointer_button_down_on() { p.control_pressed } else if resp.hovered() { p.control_hover } else { p.control };
        let painter = ui.painter();
        painter.rect(rect, 4.0, fill, Stroke::new(1.0, p.control_stroke), egui::StrokeKind::Inside);
        painter.text(rect.left_center() + vec2(21.0, 0.0), Align2::CENTER_CENTER, icon::PRESET, ui::icon_font(16.0), p.text);
        painter.text(rect.right_center() - vec2(17.0, 0.0), Align2::CENTER_CENTER, icon::CHEVRON_DOWN, ui::icon_font(12.0), p.text2);
        let text = Rect::from_min_max(rect.min + vec2(37.0, 0.0), rect.max - vec2(32.0, 0.0));
        let changed = state.is_some_and(|(_, changed)| changed);
        let note_w = if changed && !small { 122.0 } else { 0.0 };
        let shown = ui::line_at(ui, text.with_max_x(text.right() - note_w), Align2::LEFT_CENTER, name, FontId::proportional(14.0), p.text);
        if note_w > 0.0 {
            ui::line_at(ui, text.with_min_x(shown.right() + 12.0), Align2::LEFT_CENTER, "changed since saved", FontId::proportional(12.0), p.text2);
        }
        ui::focus_ring(ui, &resp, 4.0);
        ui::spot(ui, "Presets", rect);
        if std::mem::take(&mut self.open_presets) {
            egui::Popup::toggle_id(ui.ctx(), egui::Popup::default_response_id(&resp));
        }
        ui::flyout(&resp, 300.0, |ui| self.preset_list(ui, state));
        resp.on_hover_text(if changed { "Presets (F5). Changed since saved" } else { "Presets (F5)" });
    }

    fn preset_list(&mut self, ui: &mut Ui, state: Option<(usize, bool)>) {
        let (mut pick, mut edit) = (None, None);
        egui::ScrollArea::vertical().max_height(288.0).show(ui, |ui| {
            for (i, pr) in self.saved.presets.iter().enumerate() {
                ui.push_id(i, |ui| {
                    let resp = ui::pick_item(ui, state.is_some_and(|(k, _)| k == i), &pr.name);
                    let tools = Rect::from_min_max(Pos2::new(resp.rect.right() - 70.0, resp.rect.top()), resp.rect.max);
                    inside(ui, tools, |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if Btn::new("Rename").icon(icon::RENAME).subtle().icon_only(true).show(ui).clicked() {
                            edit = Some((PresetEdit::Rename(i), pr.name.clone()));
                        }
                        if Btn::new("Delete").icon(icon::DELETE).subtle().icon_only(true).show(ui).clicked() {
                            edit = Some((PresetEdit::Delete(i), pr.name.clone()));
                        }
                    });
                    if resp.clicked() {
                        pick = Some(i);
                    }
                });
            }
        });
        if !self.saved.presets.is_empty() {
            ui::menu_line(ui);
        }
        let save = state.map_or("Save changes".into(), |(i, _)| format!("Save changes to {}", self.saved.presets[i].name));
        if ui::menu_item(ui, state.is_some_and(|(_, changed)| changed), icon::SAVE, &save, "").clicked()
            && let Some((i, _)) = state
        {
            self.saved.presets[i].params = Params { bypass: false, ..self.saved.params.clone() };
            ui.close();
        }
        if ui::menu_item(ui, true, icon::SAVE_AS, "Save as a new preset", "").clicked() {
            edit = Some((PresetEdit::New, String::new()));
        }
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 6, bottom: 8 }).show(ui, |ui| {
            ui::caption(ui, "A preset is a style. What Smart setup measured for your mic and voice stays as it is.");
        });
        if let Some(i) = pick {
            let open = self.page.node(&self.saved.params).and_then(|n| if let Node::Fx(i) = n { self.saved.params.rack[i] } else { None });
            self.saved.params = with_preset(&self.saved.params, &self.saved.presets[i].params);
            // The rack is another one now: stay with the same kind of effect.
            if let Some(open) = open {
                self.page = self.saved.params.first(open.fx.kind()).map_or(Page::Overview, |s| Page::Fx(s.id));
            }
            self.saved.last_preset = self.saved.presets[i].name.clone();
            ui.close();
        }
        if edit.is_some() {
            self.preset_edit = edit;
            ui.close();
        }
    }

    fn preset_dialog(&mut self, ctx: &egui::Context) {
        let Some((what, mut name)) = self.preset_edit.take() else { return };
        let (title, ok) = match what {
            PresetEdit::New => ("Save as a new preset", "Save"),
            PresetEdit::Rename(_) => ("Rename the preset", "Rename"),
            PresetEdit::Delete(_) => ("Delete this preset?", "Delete"),
        };
        let mut enter = false;
        let pressed = ui::dialog(ctx, "preset dialog", title, &[ok, "Cancel"], |ui| {
            if let PresetEdit::Delete(_) = what {
                ui.label(format!("{name} is gone for good. Your settings stay as they are now."));
                return;
            }
            let hint = "Name";
            let resp = ui::text_box(ui, &mut name, hint, ui.available_width());
            enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.memory(|m| m.focused().is_none()) && !enter {
                resp.request_focus();
            }
            let taken = self.saved.presets.iter().position(|p| p.name == name.trim());
            if what == PresetEdit::New && taken.is_some() {
                ui::caption(ui, "Replaces the preset of the same name");
            } else if taken.is_some_and(|t| what != PresetEdit::Rename(t)) {
                ui::caption(ui, "Another preset has this name");
            }
        });
        let open = match if enter { Some(0) } else { pressed } {
            None => true,
            Some(0) => !edit_preset(&mut self.saved, what, name.trim()),
            Some(_) => false,
        };
        if open {
            self.preset_edit = Some((what, name));
        }
    }

    /// The list laid over the page, for a window too narrow to keep it open beside it.
    fn list_over_page(&mut self, ctx: &egui::Context, m: &Meters) {
        let p = ui::pal_ctx(ctx);
        let win = ctx.content_rect();
        let rect = Rect::from_min_max(win.min + vec2(0.0, TITLE_H), Pos2::new(win.left() + LIST_W, win.bottom() - LIVE_H));
        let area = egui::Area::new(egui::Id::unique("list over")).order(egui::Order::Foreground).fixed_pos(rect.min).constrain(false);
        area.show(ctx, |ui| {
            let corner = egui::CornerRadius { ne: 8, se: 8, ..Default::default() };
            ui.painter().add(ctx.global_style().visuals.popup_shadow.as_shape(rect, corner));
            ui.painter().rect(rect, corner, p.flyout, Stroke::new(1.0, p.control_stroke), egui::StrokeKind::Inside);
            ui.set_clip_rect(rect);
            ui.allocate_rect(rect, Sense::click());
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| self.list(ui, m, false));
        });
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|at| !rect.contains(at) && at.y > win.top() + TITLE_H));
        if outside && !egui::Popup::is_any_open(ctx) {
            self.list_over = false;
        }
    }

    /// Everything your voice goes through, top to bottom, with what each step does right now.
    fn list(&mut self, ui: &mut Ui, m: &Meters, rail: bool) {
        let p = ui::pal(ui);
        let row_h = if rail && Fit::of(ui).low { 24.0 } else { 34.0 };
        let all = ui.max_rect();
        let foot_h = 2.0 * (row_h + 1.0) + 9.0;
        let (body, foot) = all.split_top_bottom_at_y(all.bottom() - foot_h);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            let bars = if rail { egui::scroll_area::ScrollBarVisibility::AlwaysHidden } else { egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded };
            let out = egui::ScrollArea::vertical().auto_shrink(false).scroll_bar_visibility(bars).show(ui, |ui| {
                ui.set_width(all.width());
                self.list_rows(ui, m, rail, row_h);
            });
            // More below: the last row fades out.
            if out.content_size.y - out.state.clamped_offset().y > out.inner_rect.height() + 1.0 {
                let r = Rect::from_min_max(Pos2::new(body.left() + 1.0, body.bottom() - 28.0), body.max - vec2(1.0, 0.0));
                let fill = if self.list_over && !rail { p.flyout } else { p.mica };
                let mut mesh = egui::Mesh::default();
                for (at, color) in [(r.left_top(), Color32::TRANSPARENT), (r.right_top(), Color32::TRANSPARENT), (r.right_bottom(), fill), (r.left_bottom(), fill)] {
                    mesh.colored_vertex(at, color);
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                ui.painter().add(mesh);
            }
        });
        ui.scope_builder(UiBuilder::new().max_rect(foot), |ui| {
            ui.painter().hline(foot.x_range(), foot.top() + 0.5, Stroke::new(1.0, p.divider));
            ui.add_space(5.0);
            for (page, glyph, tip) in [(Page::Tools, icon::TOOLS, ""), (Page::Settings, icon::SETTINGS, "F10")] {
                let picked = self.page == page || page == Page::Tools && self.page.is_tool();
                let name = self.page_name(page);
                let look = Row { glyph, name: &name, reading: "", picked, off: false, moves: false };
                let resp = look.show(ui, page, row_h, rail).1;
                if resp.clicked() {
                    self.goto(page);
                }
                if !tip.is_empty() {
                    resp.on_hover_text(tip);
                }
            }
        });
    }

    fn list_rows(&mut self, ui: &mut Ui, m: &Meters, rail: bool, row_h: f32) {
        let rack: Vec<(usize, u32)> = self.saved.params.rack.iter().enumerate().filter_map(|(i, s)| Some((i, s.as_ref()?.id))).collect();
        ui.add_space(1.0);
        self.list_row(ui, m, Page::Overview, rail, row_h);
        section(ui, "Microphone", "1", rail);
        self.list_row(ui, m, Page::Mic, rail, row_h);
        section(ui, "Clean up", "2", rail);
        for page in [Page::Echo, Page::Noise, Page::Gate, Page::Level] {
            self.list_row(ui, m, page, rail, row_h);
        }
        let head = section(ui, "Effects", "3", rail);
        if !rail {
            inside(ui, Rect::from_center_size(Pos2::new(head.right() - 28.0, head.center().y + 4.0), Vec2::splat(28.0)), |ui| {
                let plus = Btn::new("Add an effect").icon(icon::ADD).subtle().icon_only(true).show(ui);
                ui::spot(ui, "Add an effect", plus.rect);
                ui::flyout(&plus, 300.0, |ui| self.add_list(ui));
            });
        }
        let top = ui.cursor().top();
        let mut change = None;
        for &(i, id) in &rack {
            let resp = self.list_row(ui, m, Page::Fx(id), rail, row_h);
            if resp.dragged() {
                let y = resp.interact_pointer_pos().map_or(top, |at| at.y);
                // The gap the pointer is nearest to: 0 is above the first effect.
                let gap = drop_gap(y - top, row_h + 1.0, rack.len());
                let line = Rect::from_min_size(Pos2::new(resp.rect.left() + 4.0, top + gap as f32 * (row_h + 1.0) - 1.0), vec2(resp.rect.width() - 8.0, 2.0));
                ui.painter().rect_filled(line, 1.0, ui::pal(ui).accent);
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                ui.data_mut(|d| d.insert_temp(egui::Id::unique("drop gap"), gap));
            }
            if resp.drag_stopped() && let Some(gap) = ui.data(|d| d.get_temp::<usize>(egui::Id::unique("drop gap"))) {
                change = Some((i, Move::To(if gap > i { gap - 1 } else { gap })));
            }
            if resp.has_focus() {
                let key = |mods, key| ui.input_mut(|k| k.consume_key(mods, key));
                if key(egui::Modifiers::ALT, egui::Key::ArrowUp) {
                    change = Some((i, Move::By(-1)));
                } else if key(egui::Modifiers::ALT, egui::Key::ArrowDown) {
                    change = Some((i, Move::By(1)));
                } else if key(egui::Modifiers::NONE, egui::Key::Delete) {
                    change = Some((i, Move::Remove));
                }
            }
            change = ui::context_menu(&resp, |ui| move_items(ui, i, rack.len())).flatten().map(|by| (i, by)).or(change);
        }
        if let Some((i, by)) = change {
            self.change_rack(i, by);
        }
        section(ui, "Output", "4 and 5", rail);
        self.list_row(ui, m, Page::Limiter, rail, row_h);
        self.list_row(ui, m, Page::Output, rail, row_h);
        ui.add_space(4.0);
    }

    fn list_row(&mut self, ui: &mut Ui, m: &Meters, page: Page, rail: bool, row_h: f32) -> Response {
        let node = page.node(&self.saved.params);
        let glyph = self.page_icon(page);
        let name = self.page_name(page);
        let reading = node.map(|n| self.reading(n, m)).unwrap_or_default();
        let on = node.and_then(|n| self.is_on(n));
        let look = Row { glyph, name: &name, reading: &reading, picked: self.page == page, off: on == Some(false), moves: matches!(page, Page::Fx(_)) };
        let (rect, resp) = look.show(ui, page, row_h, rail);
        if !rail {
            let end = Rect::from_center_size(Pos2::new(rect.right() - 28.0, rect.center().y), vec2(40.0, 24.0));
            match (node, on) {
                (Some(n), Some(mut on)) => {
                    let lit = resp.hovered();
                    if ui.push_id(page, |ui| ui::quiet_switch(ui, end, &mut on, &name, lit)).inner.changed() {
                        self.set_on(n, on);
                    }
                }
                (Some(Node::Limiter), _) => {
                    ui.painter().text(end.center(), Align2::CENTER_CENTER, icon::LOCK, ui::icon_font(14.0), ui::pal(ui).text3);
                    ui.interact(end, ui.scope_id().with("lock"), Sense::hover()).on_hover_text("Always on, so loud peaks never clip");
                }
                (Some(n @ (Node::Input | Node::Output)), _) => {
                    let db = if n == Node::Input { m.in_db } else { self.meter_out_smooth };
                    ui::meter(ui, Rect::from_center_size(end.center(), vec2(32.0, 4.0)), db, None);
                }
                _ => {}
            }
        }
        if resp.clicked() {
            self.goto(page);
        }
        let device = match page {
            Page::Mic => &self.saved.devices.input,
            Page::Output => &self.saved.devices.output,
            _ => return resp,
        };
        if device.is_empty() { resp } else { resp.on_hover_text(device) }
    }

    /// Moves or removes a rack effect. A removed page's neighbour takes its place.
    pub fn change_rack(&mut self, i: usize, by: Move) {
        let pr = &mut self.saved.params;
        let open = self.page.node(pr) == Some(Node::Fx(i));
        match by {
            Move::By(by) => {
                pr.move_fx(i, by);
            }
            Move::To(to) => pr.move_fx_to(i, to),
            Move::Remove => {
                pr.remove_fx(i);
                if open {
                    let next = pr.rack[i].or(i.checked_sub(1).and_then(|i| pr.rack[i]));
                    self.goto(next.map_or(Page::Overview, |s| Page::Fx(s.id)));
                }
            }
        }
    }

    /// What "+" offers: every effect of ours, then the plugins found on this computer.
    fn add_list(&mut self, ui: &mut Ui) {
        let pr = &self.saved.params;
        let full = pr.rack.iter().flatten().count() >= MAX_FX.min(dsp::RACK);
        let (mut added, mut plugin, mut scan) = (None, None, false);
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 6, bottom: 6 }).show(ui, |ui| {
            ui::caption(ui, if full { "The list is full: it takes 8 effects. Remove one first." } else { "Goes in at the end. Drag it to where you want it." });
        });
        for kind in FxKind::ALL {
            let note = if pr.first(kind).is_some() { "Adds a second" } else { "" };
            if ui::menu_item(ui, !full, kind_icon(kind), kind.title(), note).clicked() {
                added = Some(kind.new());
            }
        }
        if plugins::SUPPORTED {
            ui::menu_line(ui);
            if self.saved.plugin_list.is_empty() {
                let busy = self.search.is_some();
                let text = if busy { "Looking for plugins" } else { "Look for plugins" };
                scan = ui::menu_item(ui, !busy, icon::PLUGIN, text, "VST, VST3, CLAP").clicked();
            } else {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui::text_box(ui, &mut self.plugin_filter, "Find a plugin", 276.0);
                });
                ui.add_space(4.0);
                let q = self.plugin_filter.to_lowercase();
                egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    for (i, x) in self.saved.plugin_list.iter().enumerate() {
                        if q.is_empty() || x.name.to_lowercase().contains(&q) || x.vendor.to_lowercase().contains(&q) {
                            let resp = ui.push_id(i, |ui| ui::menu_item(ui, !full, icon::PLUGIN, &x.name, x.format.name())).inner;
                            if resp.clicked() {
                                plugin = Some(i);
                            }
                            if !x.vendor.is_empty() {
                                resp.on_hover_text(&x.vendor);
                            }
                        }
                    }
                });
            }
        }
        if scan {
            self.first_scan = false;
            self.start_search();
            ui.close();
        }
        if let Some(i) = plugin {
            let s = &mut self.saved;
            let used = s.plugins.iter().map(|e| e.key).chain(s.presets.iter().flat_map(|p| p.params.plugins())).chain(s.params.plugins());
            let key = used.max().unwrap_or(0) + 1;
            s.plugins.push(plugins::Entry { key, info: s.plugin_list[i].clone(), state: String::new(), crashed: false });
            added = Some(Fx::Plugin { key });
        }
        if let Some(fx) = added && self.saved.params.add_fx(fx) {
            let new = self.saved.params.rack.iter().flatten().last().map(|s| s.id);
            self.goto(new.map_or(self.page, Page::Fx));
            ui.close();
        }
    }

    fn live_bar(&mut self, ui: &mut Ui, m: &Meters, fit: Fit) {
        let p = ui::pal(ui);
        let bar = ui.max_rect();
        ui.painter().hline(bar.x_range(), bar.top() + 0.5, Stroke::new(1.0, p.divider));
        let disc = Pos2::new(bar.left() + if fit.small { 24.0 } else { 32.0 }, bar.center().y);
        let block = if fit.small { 224.0 } else if fit.mid { 268.0 } else { 308.0 };
        self.live_state(ui, m, disc, block - 32.0);
        let meter_w = if fit.mid { 120.0 } else { 160.0 };
        let x = if fit.small { bar.left() + 260.0 } else { bar.left() + 44.0 + block };
        self.in_and_out(ui, m, Pos2::new(x, bar.center().y), meter_w);

        self.bypass_hold = false;
        let room = Rect::from_min_max(Pos2::new(x + 32.0 + meter_w + 60.0, bar.top()), bar.max - vec2(if fit.small { 16.0 } else { 24.0 }, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(room).layout(Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if fit.small {
                let more = Btn::new("More").icon(icon::MORE).icon_only(true).min_width(40.0).show(ui);
                ui::flyout(&more, 280.0, |ui| {
                    egui::Frame::new().inner_margin(12).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        self.hear_button(ui, false);
                        self.bypass_button(ui, false);
                        self.loudness().show(ui);
                    });
                });
            } else {
                let gain = self.saved.params.output_gain_db;
                ui::reading(ui, 60.0, format!("{:+.1} dB", gain).replace('-', "−").replace("+0.0", "0.0"));
                ui.allocate_ui_with_layout(vec2(110.0, 32.0), Layout::left_to_right(Align::Center), |ui| self.loudness().bare(ui));
                ui.add_space(4.0);
                ui.label("Loudness");
                ui.add_space(16.0);
                self.bypass_button(ui, fit.mid);
                self.hear_button(ui, fit.mid);
            }
            let (text, glyph) = if self.mute_output { ("Unmute", icon::MIC) } else { ("Mute", icon::MIC_OFF) };
            let btn = Btn::new(text).icon(glyph).min_width(104.0);
            if if self.mute_output { btn.accent() } else { btn }.show(ui).clicked() {
                self.mute_output = !self.mute_output;
            }
        });
    }

    /// Whether you're live, in the bar and the tray flyout: the round mark, a word and a line.
    pub fn live_state(&self, ui: &Ui, m: &Meters, disc: Pos2, width: f32) {
        let p = ui::pal(ui);
        let (state, title, about) = self.live(m);
        let (fill, fg, glyph) = live_look(p, state);
        ui.painter().circle_filled(disc, 20.0, fill);
        ui.painter().text(disc, Align2::CENTER_CENTER, glyph, ui::icon_font(16.0), fg);
        let text = Rect::from_min_size(disc + vec2(32.0, -18.0), vec2(width, 20.0));
        ui::line_at(ui, text, Align2::LEFT_CENTER, title, ui::semibold(14.0), p.text);
        ui::line_at(ui, text.translate(vec2(0.0, 19.0)), Align2::LEFT_CENTER, about, FontId::proportional(12.0), p.text2);
    }

    /// The two levels, one line over the other around `left`'s height: 92 wider than the meters.
    pub fn in_and_out(&self, ui: &Ui, m: &Meters, left: Pos2, meter_w: f32) {
        let p = ui::pal(ui);
        for (y, name, db, bar) in [(-10.0, "In", m.in_db, m.in_db), (10.0, "Out", self.out_db(m), self.meter_out_smooth)] {
            let line = Rect::from_min_size(left + vec2(0.0, y - 9.0), vec2(32.0 + meter_w + 60.0, 18.0));
            ui::line_at(ui, line, Align2::LEFT_CENTER, name, FontId::proportional(12.0), p.text2);
            ui::meter(ui, Rect::from_center_size(Pos2::new(left.x + 32.0 + meter_w / 2.0, line.center().y), vec2(meter_w, 4.0)), bar, Some(ui::GOOD));
            ui::line_at(ui, line, Align2::RIGHT_CENTER, pages::level_text(db), FontId::proportional(12.0), p.text);
        }
    }

    fn hear_button(&mut self, ui: &mut Ui, icon_only: bool) {
        let on = self.saved.devices.monitor.is_some();
        let resp = Btn::new("Hear myself").icon(icon::HEADPHONE).on(on).icon_only(icon_only).show(ui);
        ui::spot(ui, "Hear myself", resp.rect);
        if resp.clicked() {
            self.saved.devices.monitor = if on { None } else { listen_device(&self.outputs) };
        }
        resp.on_hover_text(if on { "Stop playing your cleaned voice to you" } else { "Play your cleaned voice to you" });
    }

    fn bypass_button(&mut self, ui: &mut Ui, icon_only: bool) {
        let btn = Btn::new("Hold to bypass").icon(icon::COMPARE).icon_only(icon_only);
        self.bypass_hold |= ui::hold_button(ui, btn, "Hold to send your raw mic");
    }

    pub fn loudness(&mut self) -> ui::Slider<'_> {
        ui::Slider::new("Loudness", &mut self.saved.params.output_gain_db, -20.0, 30.0, 0.5, 0.0, "dB")
    }

    /// The first problem with its fix, on every page, and a plugin search while it runs.
    fn info_bars(&mut self, ui: &mut Ui) {
        self.scan_bar(ui);
        if self.calib.is_some() && self.page != Page::Overview {
            let mut show = false;
            ui::info_bar(ui, ui::Severity::Info, "Smart setup is listening", "Follow its steps on the overview.", false, |ui| {
                show = ui::button(ui, true, "Show").clicked();
            });
            if show {
                self.goto(Page::Overview);
            }
        }
        let Some((id, title, desc, fix)) = self.problem() else { return };
        if self.page == Page::Setup && matches!(fix, Some(Fix::Setup)) {
            return;
        }
        let severity = match id {
            "no_input" | "no_output" | "stopped" | "failed" => ui::Severity::Critical,
            _ => ui::Severity::Warning,
        };
        // Missing devices, stopped audio and Bypass can't be put off.
        let can_dismiss = !matches!(id, "no_input" | "no_output" | "stopped" | "bypass");
        let mut act = false;
        let dismissed = ui::info_bar(ui, severity, &title, &desc, can_dismiss, |ui| {
            let label = match fix {
                Some(Fix::Setup) => "Open Setup",
                Some(Fix::Restart) => "Restart",
                Some(Fix::BypassOff) => "Turn it off",
                Some(Fix::SoundSettings) => os::SOUND_SETTINGS,
                Some(Fix::Quieter) => "3 dB quieter",
                Some(Fix::EchoEverything) => "Use Everything you hear",
                Some(Fix::Plugin(_)) => "Open its page",
                None => return,
            };
            act = ui::button(ui, true, label).clicked();
        });
        if dismissed {
            self.dismissed.push(id);
        }
        match fix.filter(|_| act) {
            Some(Fix::Setup) => self.goto(Page::Setup),
            Some(Fix::Restart) => self.restart(),
            Some(Fix::BypassOff) => self.saved.params.bypass = false,
            Some(Fix::SoundSettings) => os::sound_settings(),
            Some(Fix::Quieter) => {
                let g = &mut self.saved.params.output_gain_db;
                *g = (*g - 3.0).max(-20.0);
                self.shared.lock().unwrap().stats = Stats::default(); // measure again at the new level
            }
            Some(Fix::EchoEverything) => self.saved.devices.echo_ref = Some(audio::EVERYTHING.into()),
            Some(Fix::Plugin(id)) => self.goto(Page::Fx(id)),
            None => {}
        }
    }

    /// How far the plugin search is, and for a moment after it what it found.
    fn scan_bar(&mut self, ui: &mut Ui) {
        if let Some(s) = &self.search {
            let s = s.lock().unwrap();
            let done = if s.progress.1 == 0 { 0.0 } else { (s.progress.0 as f32 / s.progress.1 as f32).clamp(0.0, 1.0) };
            let title = if self.first_scan { "First start: looking for your plugins" } else { "Looking for plugins" };
            let found = format!("{} found", s.found_count);
            ui::info_bar(ui, ui::Severity::Info, title, &found, false, |ui| {
                ui.add_space(8.0);
                let (rect, _) = ui.allocate_exact_size(vec2(160.0, 4.0), Sense::hover());
                let p = ui::pal(ui);
                ui.painter().rect_filled(rect, 2.0, p.track);
                ui.painter().rect_filled(rect.with_max_x(rect.left() + rect.width() * done), 2.0, p.accent);
            });
        } else if let Some((_, n)) = self.search_done.filter(|(t, _)| t.elapsed() < Duration::from_secs(4)) {
            let title = format!("Found {n} plugin{}", if n == 1 { "" } else { "s" });
            let about = format!("Looked in {} folders. Add one with the + in the list.", self.active_plugin_folder_count());
            ui::info_bar(ui, ui::Severity::Good, &title, &about, false, |_| {});
        }
    }

    /// The header of a step's page, with its live line and what can be done to the step.
    pub fn step_header(&mut self, ui: &mut Ui, n: Node, m: &Meters) {
        let fit = Fit::of(ui);
        let on = self.is_on(n);
        let rack = self.saved.params.rack.iter().flatten().count();
        let title = match n {
            Node::Input | Node::Output => n.title().to_string(),
            n => n.name(&self.saved.params, &self.saved.plugins),
        };
        let about = self.step_about(n, m);
        let plugin = match n {
            Node::Fx(i) => self.saved.params.rack[i].and_then(|s| if let Fx::Plugin { key } = s.fx { Some(key) } else { None }),
            _ => None,
        };
        let stage = match n {
            Node::Noise => Some(Stage::Denoise),
            Node::Gate => Some(Stage::Gate),
            Node::Level => Some(Stage::Agc),
            Node::Fx(i) if plugin.is_none() => Some(Stage::Fx(i)),
            _ => None,
        };
        let docked = plugin.is_some_and(|key| self.plugins.get_mut(key).is_some_and(|p| p.as_ref().is_ok_and(|p| !p.is_popped_out())));
        let (mut change, mut pop_out) = (None, false);
        header(ui, &title, &about, |ui| {
            if let Some(mut on) = on.filter(|_| fit.rail)
                && ui::switch(ui, &mut on, &title).changed()
            {
                self.set_on(n, on);
            }
            if let Node::Fx(i) = n {
                let more = Btn::new("More").icon(icon::MORE).subtle().icon_only(true).show(ui);
                change = if let Some(dsp::Slot { id, fx: Fx::Eq(t), .. }) = &mut self.saved.params.rack[i] {
                    // It has settings in there as well, so a click doesn't close it.
                    self.eq_ui.spots(ui, more.rect);
                    let room = ui.ctx().content_rect().bottom() - more.rect.bottom() - 24.0;
                    let can_hear = self.saved.devices.monitor.is_some();
                    ui::flyout(&more, 300.0, |ui| {
                        egui::ScrollArea::vertical().max_height(room).show(ui, |ui| {
                            self.eq_ui.whole(ui, t, *id, can_hear, self.listen_shown, &mut self.listen_hold);
                            ui::menu_line(ui);
                            move_items(ui, i, rack)
                        }).inner
                    })
                } else {
                    ui::menu(&more, |ui| {
                        pop_out |= docked && ui::menu_item(ui, true, icon::POP_OUT, "Open in its own window", "").clicked();
                        move_items(ui, i, rack)
                    })
                }
                .flatten()
                .map(|by| (i, by));
            }
            if plugin.is_none() && n != Node::Echo {
                let resp = Btn::new("Reset").icon(icon::UNDO).subtle().icon_only(fit.narrow).show(ui);
                ui::spot(ui, "Reset", resp.rect);
                if resp.on_hover_text("Puts this page's settings back to how they came").clicked() {
                    n.reset(&mut self.saved.params);
                }
            }
            if let Some(stage) = stage {
                let can_hear = self.saved.devices.monitor.is_some();
                let btn = Btn::new("Hold to compare").icon(icon::COMPARE).subtle().icon_only(fit.narrow);
                let tip = if can_hear { "Hold to hear your voice without this step" } else { "Turn on Hear myself to compare" };
                if ui::hold_button(ui, btn.enabled(can_hear && on == Some(true)).on(self.ab_shown == Some(stage)), tip) {
                    self.ab_hold = Some(stage);
                }
            }
            if n.smart(&self.saved.params) {
                let btn = Btn::new("Suggest").icon(icon::SMART).subtle().icon_only(fit.narrow).show(ui);
                ui::spot(ui, "Suggest", btn.rect);
                ui::flyout(&btn, 300.0, |ui| self.suggestion(ui, n));
                btn.on_hover_text("What Smart setup measured for this step");
            }
            if docked {
                pop_out |= Btn::new("Pop out").icon(icon::POP_OUT).subtle().icon_only(fit.narrow).show(ui).on_hover_text("Open the plugin in its own window").clicked();
            }
            if on == Some(false) && !fit.rail && Btn::new("Turn on").accent().show(ui).clicked() {
                self.set_on(n, true);
            }
        });
        if pop_out
            && let Some(key) = plugin
            && let Some(Ok(inst)) = self.plugins.get_mut(key)
        {
            inst.pop_out(self.hwnd, ui.visuals().dark_mode);
        }
        if let Some((i, by)) = change {
            self.change_rack(i, by);
        }
    }

    /// What Smart setup would change in this step, and the button that does it.
    fn suggestion(&mut self, ui: &mut Ui, n: Node) {
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let Some(smart) = &self.saved.smart else {
                ui.label("Smart setup listens to you for 18 seconds and picks this step's settings for your mic and voice.");
                if ui::accent_button(ui, true, "Go to Smart setup").clicked() {
                    self.goto(Page::Overview);
                    ui.close();
                }
                return;
            };
            let mut new = self.saved.params.clone();
            n.suggest(&mut new, smart);
            let lines = smart::changes(&self.saved.params, &new);
            if lines.is_empty() {
                ui.label("This step already has what Smart setup chose.");
                return;
            }
            ui::heading(ui, "From Smart setup");
            for line in lines {
                ui.label(line);
            }
            if ui::accent_button(ui, true, "Use them").clicked() {
                self.saved.params = new;
                ui.close();
            }
        });
    }

    /// The line under a step's title: what it is for, and what it does right now.
    fn step_about(&self, n: Node, m: &Meters) -> String {
        let p = &self.saved.params;
        if self.is_on(n) == Some(false) {
            return "Off. Your voice passes through unchanged".into();
        }
        let now = self.running() && !p.bypass && !self.bypass_hold;
        let what = match n {
            Node::Input => "Where your voice comes in",
            Node::Echo => "Keeps your speakers out of the mic",
            Node::Noise => "Takes out fan, keyboard and room noise",
            Node::Gate => "Mutes the mic between words",
            Node::Level => "Evens out your volume",
            Node::Limiter => "Always on, so nothing you send can clip",
            Node::Output => "Where your clean voice goes",
            Node::Fx(i) => match p.rack[i].map(|s| s.fx) {
                Some(Fx::Eq(_)) => "Shapes the tone of your voice",
                Some(Fx::Air(_)) => "Opens up the top end of a dull mic",
                Some(Fx::Deess(_)) => "Softens sharp S sounds",
                Some(Fx::Warmth(_)) => "Adds a little of what old studio gear does to a voice",
                Some(Fx::Comp(_)) => "Turns loud words down, so you stay at one volume",
                Some(Fx::Plugin { key }) => {
                    let info = self.saved.plugins.iter().find(|e| e.key == key).map(|e| &e.info);
                    return info.map_or("A plugin from another maker".into(), |x| {
                        let by = if x.vendor.is_empty() { String::new() } else { format!(" by {}", x.vendor) };
                        format!("{} plugin{by}", x.format.name())
                    });
                }
                None => "",
            },
        };
        let turning = |whom: &str, db: f32| match db {
            db if db > 0.05 => format!("Turning {whom} up {db:.1} dB right now"),
            db if db < -0.05 => format!("Turning {whom} down {:.1} dB right now", -db),
            _ => format!("Leaving {whom} as {} right now", if whom == "you" { "you are" } else { "they are" }),
        };
        let live = match n {
            _ if !now => None,
            Node::Echo => m.echo_erle_db.map(|db| format!("Taking out {db:.0} dB right now")),
            Node::Noise => Some(format!("Taking out {:.0} dB right now", m.denoise_db.abs())),
            Node::Gate if m.gate_open => Some("Open right now".into()),
            Node::Gate if m.gate_gain_db > SHUT_DB => Some(turning("you", m.gate_gain_db)),
            Node::Gate => Some("Muted right now".into()),
            Node::Level => Some(turning("you", m.agc_db)),
            Node::Fx(i) => match p.rack[i].map(|s| s.fx) {
                Some(Fx::Deess(_)) => Some(turning("them", m.fx[i].change_db)),
                Some(Fx::Comp(_)) => Some(turning("you", m.fx[i].change_db)),
                _ => None,
            },
            _ => None,
        };
        live.map_or(what.into(), |live| format!("{what}. {live}"))
    }
}

/// One row of the list: what it is, what it does right now, and whether its page is open.
struct Row<'a> {
    glyph: &'a str,
    name: &'a str,
    reading: &'a str,
    picked: bool,
    /// Its step is switched off.
    off: bool,
    /// It can be dragged to another place.
    moves: bool,
}

impl Row<'_> {
    /// Every text sits in a place of its own, so nothing a row does moves another one.
    fn show(self, ui: &mut Ui, page: Page, row_h: f32, rail: bool) -> (Rect, Response) {
        let p = ui::pal(ui);
        let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h + 1.0), Sense::hover());
        let rect = Rect::from_min_max(place.min + vec2(4.0, 0.0), place.max - vec2(4.0, 1.0));
        let sense = if self.moves && !rail { Sense::click_and_drag() } else { Sense::click() };
        let resp = ui.interact(rect, ui.scope_id().with(page), sense);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, self.picked, self.name));
        let fill = match (self.picked, resp.is_pointer_button_down_on(), resp.hovered()) {
            (_, true, _) | (true, _, true) => p.subtle_pressed,
            (true, ..) | (_, _, true) => p.subtle,
            _ => Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, 4.0, fill);
        if self.picked {
            ui::accent_bar(ui, rect);
        }
        let glyph_x = if rail { rect.center().x } else { place.left() + 24.0 };
        let glyph_color = match self.off {
            true if rail => p.text4,
            true => p.text2,
            false => p.text,
        };
        ui.painter().text(Pos2::new(glyph_x, rect.center().y), Align2::CENTER_CENTER, self.glyph, ui::icon_font(16.0), glyph_color);
        let mut cut = false;
        if !rail {
            let reading = place.left() + 256.0;
            let name = Rect::from_min_max(Pos2::new(place.left() + 44.0, rect.top()), Pos2::new(reading - 64.0, rect.bottom()));
            let words = ui::one_line(ui, self.name, FontId::proportional(14.0), glyph_color, name.width());
            cut = words.elided;
            ui.painter().galley(Align2::LEFT_CENTER.anchor_size(name.left_center(), words.size()).min, words, glyph_color);
            ui::line_at(ui, name.with_min_x(name.right()).with_max_x(reading), Align2::RIGHT_CENTER, self.reading, FontId::proportional(12.0), p.text2);
            if self.moves {
                let color = if resp.hovered() || resp.dragged() { p.text2 } else { p.text4 };
                for (x, y) in [(-1.5, -4.0), (1.5, -4.0), (-1.5, 0.0), (1.5, 0.0), (-1.5, 4.0), (1.5, 4.0)] {
                    ui.painter().circle_filled(Pos2::new(place.left() + 11.0 + x, rect.center().y + y), 0.9, color);
                }
            }
        }
        ui::focus_ring(ui, &resp, 4.0);
        let resp = match self.reading {
            "" if rail || cut => resp.on_hover_text(self.name),
            reading if rail => resp.on_hover_text(format!("{}: {reading}", self.name)),
            _ if cut => resp.on_hover_text(self.name),
            _ => resp,
        };
        (rect, resp)
    }
}

/// The heading of a group in the list; in the strip of icons only a line between the groups.
fn section(ui: &mut Ui, text: &str, key: &str, rail: bool) -> Rect {
    let p = ui::pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if rail { 9.0 } else { 32.0 }), Sense::hover());
    if rail {
        ui.painter().hline(rect.x_range().shrink(10.0), rect.center().y, Stroke::new(1.0, p.divider));
    } else {
        ui::line_at(ui, Rect::from_min_max(rect.min + vec2(16.0, 8.0), rect.max), Align2::LEFT_CENTER, text, FontId::proportional(12.0), p.text2);
        resp.on_hover_text(format!("Key {key}"));
    }
    rect
}

/// The gap between the rows a drag points at, 0 above the first and n under the last.
fn drop_gap(y: f32, pitch: f32, n: usize) -> usize {
    ((y / pitch).round().max(0.0) as usize).min(n)
}

/// What a rack effect's menus offer.
fn move_items(ui: &mut Ui, i: usize, count: usize) -> Option<Move> {
    let mut picked = None;
    for (enabled, glyph, text, key, by) in [
        (i > 0, icon::UP, "Move up", "Alt+Up", Move::By(-1)),
        (i + 1 < count, icon::DOWN, "Move down", "Alt+Down", Move::By(1)),
        (true, icon::DELETE, "Remove from the list", "Delete", Move::Remove),
    ] {
        if ui::menu_item(ui, enabled, glyph, text, key).clicked() {
            picked = Some(by);
            ui.close();
        }
    }
    picked
}

/// The disc beside the live state: its fill, its sign's colour and the sign.
pub fn live_look(p: &ui::Palette, live: Live) -> (Color32, Color32, &'static str) {
    match live {
        Live::On => (p.accent, p.on_accent, icon::MIC),
        Live::Quiet => (p.strong, p.on_accent, icon::MIC),
        Live::Muted => (p.danger, p.on_accent, icon::MIC_OFF),
        Live::Bypassed => (p.warn, p.on_accent, icon::COMPARE),
        Live::Problem => (p.danger, p.on_accent, icon::WARNING),
    }
}

/// "Microphone (USB mic)" is the USB mic; "CABLE Input (VB-Audio Virtual Cable)" is CABLE Input.
pub fn short_device(name: &str) -> &str {
    const KINDS: [&str; 11] = ["microphone", "mic", "array", "speakers", "speaker", "headphones", "headphone", "headset", "earphone", "line", "in"];
    match name.split_once(" (") {
        Some((kind, rest)) if kind.split(' ').all(|w| KINDS.contains(&w.to_lowercase().as_str())) => rest.strip_suffix(')').unwrap_or(rest),
        Some((outer, _)) => outer,
        None => name,
    }
}

/// The preset picked last, or without one the first that is what's set now; and whether the
/// settings are something else by now.
fn preset_state(s: &Saved) -> Option<(usize, bool)> {
    let same = |p: &Preset| same_preset(&p.params, &s.params);
    let last = s.presets.iter().position(|p| p.name == s.last_preset).map(|i| (i, !same(&s.presets[i])));
    last.or_else(|| s.presets.iter().position(same).map(|i| (i, false)))
}

/// Does what a preset dialog was opened for. False leaves it open: the name is no good.
fn edit_preset(s: &mut Saved, what: PresetEdit, name: &str) -> bool {
    let taken = s.presets.iter().position(|p| p.name == name);
    match what {
        PresetEdit::New | PresetEdit::Rename(_) if name.is_empty() => return false,
        PresetEdit::Rename(i) if taken.is_some_and(|t| t != i) => return false,
        PresetEdit::New => {
            let preset = Preset { name: name.into(), params: Params { bypass: false, ..s.params.clone() } };
            match taken {
                Some(i) => s.presets[i] = preset,
                None => s.presets.push(preset),
            }
            s.last_preset = name.into();
        }
        PresetEdit::Rename(i) => {
            let old = std::mem::replace(&mut s.presets[i].name, name.into());
            if s.last_preset == old {
                s.last_preset = name.into();
            }
        }
        PresetEdit::Delete(i) => {
            if s.presets.remove(i).name == s.last_preset {
                s.last_preset.clear();
            }
        }
    }
    true
}

pub fn kind_icon(kind: FxKind) -> &'static str {
    match kind {
        FxKind::Eq => icon::EQ,
        FxKind::Air => icon::AIR,
        FxKind::Deess => icon::DEESS,
        FxKind::Warmth => icon::WARMTH,
        FxKind::Comp => icon::COMP,
        FxKind::Plugin => icon::PLUGIN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_folds_at_the_mock_ups_sizes() {
        let usual = Fit::new(vec2(1320.0, 820.0), false);
        assert_eq!(usual, Fit::default());
        assert!(Fit::new(vec2(1320.0, 820.0), true).rail && !Fit::new(vec2(1320.0, 820.0), true).small);
        assert_eq!(Fit::new(vec2(720.0, 520.0), false), Fit { rail: true, small: true, mid: true, low: true, narrow: true });
        let mid = Fit::new(vec2(1100.0, 700.0), false);
        assert!(mid.mid && mid.narrow && !mid.rail && !mid.low);
    }

    #[test]
    fn a_dragged_row_lands_in_the_nearest_gap() {
        assert_eq!([-50.0, 10.0, 20.0, 50.0, 400.0].map(|y| drop_gap(y, 35.0, 4)), [0, 0, 1, 1, 4]);
    }

    /// A value turning into a field to type in leaves everything else where it is.
    #[test]
    fn typing_a_value_moves_nothing() {
        let mut s = crate::shot::Shot::new(Saved::default(), Vec::new(), [1320, 820], true);
        s.app.goto(Page::Noise);
        s.run(1.0, vec![]);
        let places = |s: &crate::shot::Shot| ["At most", "Keep notes", "Engine"].map(|t| s.find(t).unwrap());
        let (before, strength) = (places(&s), s.find("Strength").unwrap());
        s.act(&format!("click {},{}; type 40", before[2].left() - 340.0, strength.center().y));
        assert!(s.find("40").is_some_and(|r| (r.center().y - strength.center().y).abs() < 2.0), "no field to type in");
        assert_eq!(places(&s), before);
        s.act("key Enter");
        assert_eq!((s.app.saved.params.denoise_strength, places(&s)), (0.4, before));
    }

    #[test]
    fn devices_get_the_name_people_know_them_by() {
        assert_eq!(short_device("Microphone (USB mic)"), "USB mic");
        assert_eq!(short_device("Headset Microphone (Some (tm) headset)"), "Some (tm) headset");
        assert_eq!(short_device("CABLE Input (VB-Audio Virtual Cable)"), "CABLE Input");
        assert_eq!(short_device("BlackHole 2ch"), "BlackHole 2ch");
    }

    #[test]
    fn the_picker_knows_the_preset_and_whether_it_changed() {
        let mut s = Saved { presets: starter_presets(&Params::default()), ..Default::default() };
        // Never picked one: the one that is set already.
        assert_eq!(preset_state(&s), Some((0, false)));
        s.params = with_preset(&s.params, &s.presets[2].params);
        s.last_preset = "Gaming".into();
        assert_eq!(preset_state(&s), Some((2, false)));
        // What Smart setup measures is not part of a preset.
        s.params.input_gain_db += 3.0;
        assert_eq!(preset_state(&s), Some((2, false)));
        s.params.gate_hold_ms += 100.0;
        assert_eq!(preset_state(&s), Some((2, true)));

        assert!(!edit_preset(&mut s, PresetEdit::New, ""));
        assert!(!edit_preset(&mut s, PresetEdit::Rename(2), "Talking"));
        assert!(edit_preset(&mut s, PresetEdit::Rename(2), "Games"));
        assert_eq!(preset_state(&s), Some((2, true)));
        assert!(edit_preset(&mut s, PresetEdit::New, "Mine"));
        assert_eq!((preset_state(&s), s.presets.len()), (Some((3, false)), 4));
        assert!(edit_preset(&mut s, PresetEdit::Delete(3), "Mine"));
        assert_eq!(s.last_preset, "");
    }
}
