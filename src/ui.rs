//! Terminal-pane look for Tacet (Windows 11 / Windows Terminal idiom): Segoe UI typography,
//! dark and light palettes, mint accent, custom borderless chrome helpers, Logo A (rest-bar mark),
//! Win11 pill switches, segmented level meters, and reduced-motion check.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Layout, Margin, Pos2, Rect, Response, RichText, Role, Sense, Stroke, StrokeKind, TextStyle,
    Theme, Ui, Vec2, WidgetInfo,
};
use eframe::egui::epaint::text::{FontTweak, VariationCoords};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(windows)]
pub use segoe as icon;
#[cfg(not(windows))]
pub use symbols as icon;

/// Cached reduced-motion flag (Windows SPI_GETCLIENTAREAANIMATION == 0).
static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

pub fn reduced_motion() -> bool {
    REDUCED_MOTION.load(Ordering::Relaxed)
}

/// Refreshes the OS reduced-motion preference.
pub fn refresh_reduced_motion() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
        };
        let mut anim: i32 = 1;
        // SAFETY: writes one BOOL (i32) into `anim`.
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut anim as *mut i32).cast(),
                0,
            )
        };
        if ok != 0 {
            REDUCED_MOTION.store(anim == 0, Ordering::Relaxed);
        }
    }
}

/// Returns `secs` normally, or `0.0` when OS reduced-motion is active.
pub fn anim_time(secs: f32) -> f32 {
    if reduced_motion() { 0.0 } else { secs }
}

/// A live level's bar, eased by the window's own 30 frames a second. egui's animate_value redraws
/// at the monitor's full rate while the target moves, and with sound a level always moves.
pub fn eased(ui: &Ui, id: egui::Id, target: f32, tau_secs: f32) -> f32 {
    let dt = ui.input(|i| i.unstable_dt);
    ui.data_mut(|d| ease_towards(d.get_temp_mut_or(id, target), target, dt, tau_secs))
}

/// Eases a scalar toward `target` over `tau_secs` (instant under reduced motion).
pub fn ease_towards(current: &mut f32, target: f32, dt: f32, tau_secs: f32) -> f32 {
    if reduced_motion() || tau_secs <= 0.0 || !current.is_finite() {
        *current = target;
    } else {
        let a = 1.0 - (-dt.clamp(0.0, 0.25) / tau_secs).exp();
        *current += (target - *current) * a;
    }
    *current
}

/// The same icons as Unicode symbols, for macOS (no Segoe there). egui's built-in fonts have
/// every one (a test checks).
#[cfg_attr(windows, allow(dead_code))]
pub mod symbols {
    pub const HOME: &str = "🏠";
    pub const MIC: &str = "🎤";
    pub const SPEAKERS: &str = "🔊";
    pub const HEADPHONE: &str = "🎧";
    pub const VOLUME: &str = "🔉";
    pub const MUTE: &str = "🔇";
    pub const LEARN: &str = "🎓";
    pub const EQ: &str = "📊";
    pub const RECORD: &str = "⏺";
    pub const PLAY: &str = "▶";
    pub const STOP: &str = "⏹";
    pub const SETTINGS: &str = "⚙";
    pub const DELETE: &str = "🗑";
    pub const REFRESH: &str = "🔄";
    pub const INFO: &str = "ℹ";
    pub const MUSIC: &str = "🎵";
    pub const POWER: &str = "🔌";
    pub const MENU: &str = "☰";
    pub const CLOSE: &str = "✖";
    pub const WARNING: &str = "⚠";
    pub const FOLDER: &str = "📁";
    pub const SMART: &str = "💡";
    pub const SETUP: &str = "🔧";
    pub const CHECK: &str = "✔";
    pub const CHEVRON_DOWN: &str = "⏷";
    pub const CHEVRON_UP: &str = "⏶";
    pub const ADD: &str = "➕";
    pub const CHEVRON_RIGHT: &str = "⏵";

    #[cfg(test)]
    pub fn all() -> [&'static str; 28] {
        [
            HOME, MIC, SPEAKERS, HEADPHONE, VOLUME, MUTE, LEARN, EQ, RECORD, PLAY, STOP, SETTINGS,
            DELETE, REFRESH, INFO, MUSIC, POWER, MENU, CLOSE, WARNING, FOLDER, SMART, SETUP, CHECK,
            CHEVRON_DOWN, CHEVRON_UP, ADD, CHEVRON_RIGHT,
        ]
    }
}

/// Segoe Fluent Icons code points.
#[allow(dead_code)]
pub mod segoe {
    pub const HOME: &str = "\u{E80F}";
    pub const MIC: &str = "\u{E720}";
    pub const SPEAKERS: &str = "\u{E7F5}";
    pub const HEADPHONE: &str = "\u{E7F6}";
    pub const VOLUME: &str = "\u{E767}";
    pub const MUTE: &str = "\u{E74F}";
    pub const LEARN: &str = "\u{E7BE}";
    pub const EQ: &str = "\u{E9E9}";
    pub const RECORD: &str = "\u{E7C8}";
    pub const PLAY: &str = "\u{E768}";
    pub const STOP: &str = "\u{E71A}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const DELETE: &str = "\u{E74D}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const INFO: &str = "\u{E946}";
    pub const MUSIC: &str = "\u{E8D6}";
    pub const POWER: &str = "\u{E7E8}";
    pub const MENU: &str = "\u{E700}";
    pub const CLOSE: &str = "\u{E711}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const FOLDER: &str = "\u{E838}";
    pub const SMART: &str = "\u{E82F}";
    pub const SETUP: &str = "\u{E90F}";
    pub const CHECK: &str = "\u{E73E}";
    pub const CHEVRON_DOWN: &str = "\u{E70D}";
    pub const CHEVRON_UP: &str = "\u{E70E}";
    pub const ADD: &str = "\u{E710}";
    pub const CHEVRON_RIGHT: &str = "\u{E76C}";
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bar: Color32,
    pub bg: Color32,
    pub card: Color32,
    pub card_stroke: Color32,
    pub knob: Color32,
    pub seg: Color32,
    pub stroke2: Color32,
    pub control: Color32,
    pub control_hover: Color32,
    pub control_pressed: Color32,
    pub control_stroke: Color32,
    pub field: Color32,
    pub divider: Color32,
    pub text: Color32,
    pub text_mu: Color32,
    pub text2: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub warn: Color32,
    pub on_warn: Color32,
    pub good: Color32,
    pub danger: Color32,
}

impl Palette {
    pub fn of(dark: bool) -> Self {
        if dark {
            Self {
                bar: Color32::from_rgb(0x20, 0x20, 0x20),
                bg: Color32::from_rgb(0x0f, 0x0f, 0x10),
                card: Color32::from_rgb(0x18, 0x18, 0x1a),
                card_stroke: Color32::from_rgba_unmultiplied(255, 255, 255, 26), // 10%
                knob: Color32::from_rgb(0x2e, 0x2e, 0x31),
                seg: Color32::from_rgba_unmultiplied(255, 255, 255, 51), // 20%
                stroke2: Color32::from_rgba_unmultiplied(255, 255, 255, 153), // 60%
                control: Color32::from_rgba_unmultiplied(255, 255, 255, 18), // 7%
                control_hover: Color32::from_rgba_unmultiplied(255, 255, 255, 31), // 12%
                control_pressed: Color32::from_rgba_unmultiplied(255, 255, 255, 42),
                control_stroke: Color32::from_rgba_unmultiplied(255, 255, 255, 26), // 10%
                field: Color32::from_rgb(0x0f, 0x0f, 0x10),
                divider: Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                text: Color32::from_rgb(0xf2, 0xf2, 0xf2),
                text_mu: Color32::from_rgba_unmultiplied(255, 255, 255, 204), // 80%
                text2: Color32::from_rgba_unmultiplied(255, 255, 255, 163), // 64%
                accent: Color32::from_rgb(0x7e, 0xdc, 0xb0),
                on_accent: Color32::from_rgb(0x0b, 0x1a, 0x13),
                warn: Color32::from_rgb(0xf2, 0xc6, 0x61),
                on_warn: Color32::from_rgb(0x0b, 0x1a, 0x13),
                good: Color32::from_rgb(0x7e, 0xdc, 0xb0),
                danger: Color32::from_rgb(0xe8, 0x5d, 0x5d),
            }
        } else {
            Self {
                bar: Color32::from_rgb(0xe6, 0xe6, 0xe6),
                bg: Color32::from_rgb(0xfa, 0xfa, 0xfa),
                card: Color32::from_rgb(0xff, 0xff, 0xff),
                card_stroke: Color32::from_rgba_unmultiplied(0, 0, 0, 31), // 12%
                knob: Color32::from_rgb(0xff, 0xff, 0xff),
                seg: Color32::from_rgba_unmultiplied(0, 0, 0, 51), // 20%
                stroke2: Color32::from_rgba_unmultiplied(0, 0, 0, 153), // 60%
                control: Color32::from_rgba_unmultiplied(0, 0, 0, 13), // 5%
                control_hover: Color32::from_rgba_unmultiplied(0, 0, 0, 26), // 10%
                control_pressed: Color32::from_rgba_unmultiplied(0, 0, 0, 38),
                control_stroke: Color32::from_rgba_unmultiplied(0, 0, 0, 31), // 12%
                field: Color32::from_rgb(0xf4, 0xf4, 0xf5),
                divider: Color32::from_rgba_unmultiplied(0, 0, 0, 31),
                text: Color32::from_rgb(0x1b, 0x1b, 0x1b),
                text_mu: Color32::from_rgba_unmultiplied(0, 0, 0, 194), // 76%
                text2: Color32::from_rgba_unmultiplied(0, 0, 0, 163), // 64%
                // color-mix(in srgb, #7edcb0 42%, #0b1a13) for readable contrast on light
                accent: Color32::from_rgb(0x3b, 0x6c, 0x55),
                on_accent: Color32::from_rgb(0xff, 0xff, 0xff),
                warn: Color32::from_rgb(0x9a, 0x67, 0x00),
                on_warn: Color32::from_rgb(0xff, 0xff, 0xff),
                good: Color32::from_rgb(0x3b, 0x6c, 0x55),
                danger: Color32::from_rgb(0xc4, 0x2b, 0x1c),
            }
        }
    }
}

pub fn pal(ui: &Ui) -> Palette {
    Palette::of(ui.visuals().dark_mode)
}

pub fn pal_ctx(ctx: &egui::Context) -> Palette {
    Palette::of(ctx.theme() == egui::Theme::Dark)
}

/// Fonts (Segoe UI) and Terminal-pane dark/light styles. Regular and semibold must be the same
/// typeface: a picked row turns semibold, and with two typefaces its text changes size.
pub fn install(ctx: &egui::Context) {
    refresh_reduced_motion();

    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let dirs: Vec<std::path::PathBuf> = if cfg!(windows) {
        let mut d = vec![std::path::PathBuf::from(r"C:\Windows\Fonts")];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            d.push(std::path::PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
        }
        d
    } else {
        vec![std::path::PathBuf::from("/System/Library/Fonts")]
    };
    let mut add = |key: &str, files: &[&str], weight: f32| -> Vec<String> {
        let found = files.iter().find_map(|f| {
            dirs.iter().find_map(|dir| std::fs::read(dir.join(f)).ok())
        });
        let mut list = fallback.clone();
        if let Some(bytes) = found {
            // Fonts without a weight axis ignore this.
            let tweak = FontTweak { coords: VariationCoords::new([(b"wght", weight)]), ..Default::default() };
            fonts.font_data.insert(key.into(), Arc::new(FontData::from_owned(bytes).tweak(tweak)));
            list.insert(0, key.into());
        }
        list
    };
    // Windows 11's variable font holds every weight; Windows 10 has a file for each.
    let body = add("body", &["SegUIVar.ttf", "segoeui.ttf", "SFNS.ttf"], 400.0);
    let bold = add("bold", &["SegUIVar.ttf", "seguisb.ttf", "SFNS.ttf"], 600.0);
    let mono = add("mono", &["CascadiaMono.ttf", "consola.ttf", "SFNSMono.ttf", "Menlo.ttc"], 400.0);
    let icons = add("icons", &["SegoeIcons.ttf", "segmdl2.ttf"], 400.0);
    fonts.families.insert(FontFamily::Proportional, body);
    fonts.families.insert(FontFamily::Monospace, mono);
    fonts.families.insert(FontFamily::Name("semibold".into()), bold);
    fonts.families.insert(FontFamily::Name("icons".into()), icons);
    ctx.set_fonts(fonts);

    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |s| {
            let p = Palette::of(theme == Theme::Dark);
            s.text_styles = [
                (TextStyle::Small, FontId::proportional(12.0)),
                (TextStyle::Body, FontId::proportional(13.0)),
                (TextStyle::Button, FontId::proportional(13.0)),
                (TextStyle::Monospace, FontId::monospace(13.0)),
                (TextStyle::Heading, FontId::new(20.0, FontFamily::Name("semibold".into()))),
            ]
            .into();
            s.spacing.item_spacing = Vec2::new(8.0, 6.0);
            s.spacing.button_padding = Vec2::new(12.0, 5.0);
            s.spacing.interact_size.y = 30.0;
            s.spacing.slider_width = 180.0;
            s.spacing.slider_rail_height = 4.0;
            s.spacing.combo_width = 240.0;

            let v = &mut s.visuals;
            v.dark_mode = theme == Theme::Dark;
            v.panel_fill = p.bg;
            v.window_fill = p.card;
            v.window_stroke = Stroke::new(1.0, p.card_stroke);
            v.window_corner_radius = 8.into();
            v.menu_corner_radius = 8.into();
            v.extreme_bg_color = p.field;
            v.text_edit_bg_color = Some(p.field);
            v.selection.bg_fill = p.accent;
            v.selection.stroke = Stroke::new(1.0, p.on_accent);
            v.hyperlink_color = p.accent;
            v.slider_trailing_fill = true;
            v.override_text_color = Some(p.text);
            let w = &mut v.widgets;
            for (wv, fill) in [
                (&mut w.noninteractive, p.card),
                (&mut w.inactive, p.control),
                (&mut w.hovered, p.control_hover),
                (&mut w.active, p.control_pressed),
                (&mut w.open, p.control_hover),
            ] {
                wv.bg_fill = fill;
                wv.weak_bg_fill = fill;
                wv.bg_stroke = Stroke::new(1.0, p.control_stroke);
                wv.fg_stroke = Stroke::new(1.0, p.text);
                wv.corner_radius = 4.into();
                wv.expansion = 0.0;
            }
            w.noninteractive.bg_stroke = Stroke::new(1.0, p.divider);
        });
    }
}

/// Applies Win11 dark/light caption attribute and rounded corners.
#[cfg(windows)]
pub fn setup_window(hwnd: isize, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    let bar = Palette::of(dark).bar;
    let dark_i = dark as i32;
    let colorref = bar.r() as u32 | (bar.g() as u32) << 8 | (bar.b() as u32) << 16;
    let round = DWMWCP_ROUND;
    // SAFETY: valid top-level HWND owned by this process; DWM attributes ignore unsupported builds.
    unsafe {
        DwmSetWindowAttribute(
            hwnd as _,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark_i as *const i32).cast(),
            4,
        );
        DwmSetWindowAttribute(
            hwnd as _,
            DWMWA_CAPTION_COLOR as u32,
            (&colorref as *const u32).cast(),
            4,
        );
        DwmSetWindowAttribute(
            hwnd as _,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&round as *const i32).cast(),
            4,
        );
    }
}

#[cfg(not(windows))]
pub fn setup_window(_hwnd: isize, _dark: bool) {}

/// Physical screen coordinates of the client area's top-left corner `(0, 0)`.
#[cfg(windows)]
pub fn client_origin(hwnd: isize) -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { ClientToScreen(hwnd as _, &mut pt) } != 0 {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn client_origin(_hwnd: isize) -> Option<(i32, i32)> {
    None
}

/// Physical screen work area `(left, top, right, bottom)` of the monitor holding `hwnd`.
#[cfg(windows)]
pub fn monitor_work_area(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    unsafe {
        let hmon = MonitorFromWindow(hwnd as _, MONITOR_DEFAULTTONEAREST);
        if hmon.is_null() {
            return None;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmon, &mut info) != 0 {
            let r = info.rcWork;
            Some((r.left, r.top, r.right, r.bottom))
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn monitor_work_area(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    None
}

/// Physical screen outer rect `(left, top, right, bottom)` of `hwnd`.
#[cfg(windows)]
pub fn window_outer_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetWindowRect(hwnd as _, &mut r) } != 0 {
        Some((r.left, r.top, r.right, r.bottom))
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn window_outer_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    None
}

/// True if `hwnd` or one of Tacet's out-of-process plugin windows is the foreground window.
#[cfg(windows)]
pub fn is_foreground_or_plugin(hwnd: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        if fg as isize == hwnd {
            return true;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32) as usize;
        if n > 0 {
            let name = String::from_utf16_lossy(&buf[..n]);
            return name == "MicCleanPlugin";
        }
        false
    }
}

#[cfg(not(windows))]
pub fn is_foreground_or_plugin(_hwnd: isize) -> bool {
    true
}

/// Primary monitor work area `(left, top, right, bottom)` in physical pixels.
#[cfg(windows)]
pub fn primary_work_area() -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut r as *mut RECT).cast(), 0) } != 0 {
        Some((r.left, r.top, r.right, r.bottom))
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn primary_work_area() -> Option<(i32, i32, i32, i32)> {
    None
}

/// Looks up a top-level window by exact title (used to apply the DWM attributes to the tray popup).
#[cfg(windows)]
pub fn find_window_by_title(title: &str) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let h = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
    if h.is_null() { None } else { Some(h as isize) }
}

#[cfg(not(windows))]
pub fn find_window_by_title(_title: &str) -> Option<isize> {
    None
}

/// Kept as an alias for compatibility with call sites.
pub fn title_bar(hwnd: isize, dark: bool) {
    setup_window(hwnd, dark);
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Draws a 2 px high-contrast keyboard focus ring around `rect` when `resp` has keyboard focus.
pub fn focus_ring(ui: &Ui, resp: &Response, radius: f32) {
    if resp.has_focus() {
        let p = pal(ui);
        ui.painter().rect_stroke(
            resp.rect.expand(2.0),
            radius + 2.0,
            Stroke::new(2.0, p.text),
            StrokeKind::Outside,
        );
    }
}

/// Logo A: the rest-bar-on-a-staff mark in a rounded mint square (`size` px, default 20 px).
/// Coordinates match the SVG spec (`0..32`, `rx=8`, bar `9.5..22.5, 15..19`, posts `12.2..21.8`).
pub fn draw_logo(ui: &mut Ui, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = pal(ui);
        let painter = ui.painter();
        let s = size / 32.0;
        let pt = |x: f32, y: f32| Pos2::new(rect.left() + x * s, rect.top() + y * s);
        painter.rect_filled(rect, 8.0 * s, p.accent);
        let bar = Rect::from_min_max(pt(9.5, 15.0), pt(22.5, 19.0));
        painter.rect_filled(bar, 0.0, p.on_accent);
        let st = Stroke::new((1.7 * s).max(1.0), p.on_accent);
        painter.line_segment([pt(9.5, 12.2), pt(9.5, 21.8)], st);
        painter.line_segment([pt(22.5, 12.2), pt(22.5, 21.8)], st);
    }
    resp
}

/// Windows 11 pill switch: 40x20, 12 px knob, accent fill when on, keyboard accessible.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(40.0, 20.0), Sense::click());
    let key_toggle = resp.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::Enter));
    if resp.clicked() || key_toggle {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), *on, ""));
    if ui.is_rect_visible(rect) {
        let p = pal(ui);
        let t = if reduced_motion() {
            if *on { 1.0 } else { 0.0 }
        } else {
            ui.ctx().animate_bool_with_time(resp.id, *on, 0.18)
        };
        let r = rect.height() / 2.0;
        let painter = ui.painter();
        let opacity = if ui.is_enabled() { 1.0 } else { 0.45 };
        if *on {
            painter.rect_filled(rect, r, p.accent.gamma_multiply(opacity));
        } else {
            painter.rect(
                rect,
                r,
                Color32::TRANSPARENT,
                Stroke::new(1.0, p.stroke2.gamma_multiply(opacity)),
                StrokeKind::Inside,
            );
        }
        let knob_col = if *on { p.on_accent } else { p.text_mu }.gamma_multiply(opacity);
        let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
        let kr = if resp.hovered() && ui.is_enabled() { 6.5 } else { 6.0 };
        painter.circle_filled(Pos2::new(x, rect.center().y), kr, knob_col);
        focus_ring(ui, &resp, r);
    }
    resp
}

/// Segmented level meter (`-60..0 dB`) with optional marked good zone (e.g. `(-20.0, -6.0)`).
pub fn segmented_meter(
    ui: &mut Ui,
    width: f32,
    height: f32,
    db: f32,
    zone: Option<(f32, f32)>,
    color: Color32,
) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(40.0), height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, p.control);
    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    let fill_w = rect.width() * frac;
    if fill_w > 0.5 {
        let mut x = rect.left();
        let right = rect.left() + fill_w;
        while x < right {
            let seg_r = (x + 6.0).min(right);
            let seg = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(seg_r, rect.bottom()));
            painter.rect_filled(seg, 1.0, color);
            x += 8.0;
        }
    }
    if let Some((z0, z1)) = zone {
        let f0 = ((z0 + 60.0) / 60.0).clamp(0.0, 1.0);
        let f1 = ((z1 + 60.0) / 60.0).clamp(0.0, 1.0);
        let zr = Rect::from_min_max(
            Pos2::new(rect.left() + rect.width() * f0, rect.top() - 3.0),
            Pos2::new(rect.left() + rect.width() * f1, rect.bottom() + 3.0),
        );
        painter.rect_stroke(zr, 5.0, Stroke::new(1.0, p.stroke2), StrokeKind::Outside);
    }
}

/// Rounded card on the window background (8 px radius, 1 px stroke).
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_with(ui, Margin::symmetric(16, 12), false, add)
}

/// Detail pane card with a 2 px accent outline (8 px radius). Returns the outer card response.
pub fn accent_card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> Response {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(2.0, p.accent))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        })
        .response
}

/// A card with less padding, for rows of a list (6 px radius).
#[allow(dead_code)]
pub fn slim_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn card_with<R>(ui: &mut Ui, margin: Margin, accent_outline: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    let stroke = if accent_outline {
        Stroke::new(2.0, p.accent)
    } else {
        Stroke::new(1.0, p.card_stroke)
    };
    egui::Frame::new()
        .fill(p.card)
        .stroke(stroke)
        .corner_radius(8)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Settings-style row: icon, title and secondary description on the left, control on the right.
pub fn header(ui: &mut Ui, icon: &str, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), 42.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            control(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if !icon.is_empty() {
                    ui.label(RichText::new(icon).font(icon_font(16.0)).color(p.accent));
                    ui.add_space(6.0);
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(egui::Label::new(title).truncate());
                    if !desc.is_empty() {
                        ui.add(egui::Label::new(RichText::new(desc).small().color(p.text2)).wrap());
                    }
                });
            });
        },
    );
}

pub fn setting(ui: &mut Ui, icon: &str, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    card(ui, |ui| header(ui, icon, title, desc, control));
}

#[allow(dead_code)]
pub fn group(
    ui: &mut Ui,
    icon: &str,
    title: &str,
    desc: &str,
    on: Option<&mut bool>,
    body: impl FnOnce(&mut Ui),
) {
    card(ui, |ui| {
        let mut enabled = true;
        header(ui, icon, title, desc, |ui| {
            if let Some(on) = on {
                toggle(ui, on);
                enabled = *on;
            }
        });
        ui.add_enabled_ui(enabled, body);
    });
}

pub fn row(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    let top = ui.cursor().top();
    let x = ui.max_rect().x_range();
    ui.painter().hline(x, top, Stroke::new(1.0, p.divider));
    ui.add_space(2.0);
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), 34.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            control(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(label).truncate())
            });
        },
    );
}

/// Filled accent button for primary actions.
pub fn accent_button(ui: &mut Ui, enabled: bool, text: impl Into<String>) -> Response {
    let p = pal(ui);
    let resp = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).color(p.on_accent).font(semibold(13.0)))
            .fill(p.accent)
            .stroke(Stroke::NONE)
            .corner_radius(4),
    );
    focus_ring(ui, &resp, 4.0);
    resp
}

/// Standard 4 px radius button with keyboard focus ring.
pub fn button(ui: &mut Ui, enabled: bool, text: impl Into<String>) -> Response {
    let resp = ui.add_enabled(enabled, egui::Button::new(text.into()).corner_radius(4));
    focus_ring(ui, &resp, 4.0);
    resp
}

/// A button for something that lasts while it's pressed; amber while `held` says it does.
pub fn hold_button(ui: &mut Ui, enabled: bool, held: bool, label: &str) -> Response {
    let p = pal(ui);
    let btn = egui::Button::new(RichText::new(label).color(if held { p.on_warn } else { p.text }))
        .fill(if held { p.warn } else { p.control })
        .corner_radius(4);
    let resp = ui.add_enabled(enabled, btn);
    focus_ring(ui, &resp, 4.0);
    resp
}

/// Icon + text button.
pub fn icon_button(ui: &mut Ui, enabled: bool, icon: &str, text: &str) -> Response {
    let resp = ui.add_enabled(enabled, egui::Button::new(icon_text(ui, icon, text)).corner_radius(4));
    focus_ring(ui, &resp, 4.0);
    resp
}

pub fn icon_text(ui: &Ui, icon: &str, text: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let color = ui.visuals().text_color();
    job.append(icon, 0.0, egui::TextFormat::simple(icon_font(13.0), color));
    job.append(text, 7.0, egui::TextFormat::simple(FontId::proportional(13.0), color));
    job
}

/// Thin rounded level meter, -60..0 dB.
pub fn level(ui: &mut Ui, db: f32) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, p.control);
    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    if frac > 0.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new(rect.width() * frac, rect.height()));
        let col = if db > -1.0 { p.danger } else { p.accent };
        ui.painter().rect_filled(fill, 3.0, col);
    }
}

/// Small rounded status label / badge.
pub fn pill(ui: &mut Ui, text: &str, fill: Color32, color: Color32) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| ui.label(RichText::new(text).small().color(color)));
}

/// Terminal-style titlebar tab (32 px tall, top 8 px rounded corners, active tab = `bg` fill).
pub fn term_tab(
    ui: &mut Ui,
    prefix: Option<&str>,
    label: &str,
    active: bool,
    show_label: bool,
) -> Response {
    let p = pal(ui);
    let text = match (prefix, show_label) {
        (Some(n), true) => format!("{n} {label}"),
        (Some(n), false) => n.to_string(),
        (None, true) => label.to_string(),
        (None, false) => icon::SETTINGS.to_string(),
    };
    let font = if active { semibold(13.0) } else { FontId::proportional(13.0) };
    let galley = ui.painter().layout_no_wrap(text, font.clone(), p.text);
    let width = (galley.size().x + 28.0).max(40.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, active, label));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let cr = CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
        let fill = if active {
            p.bg
        } else if resp.hovered() {
            p.control_hover
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, cr, fill);
        let mut x = rect.left() + 14.0;
        let cy = rect.center().y;
        if let Some(n) = prefix {
            let ng = painter.layout_no_wrap(n.to_string(), font.clone(), p.text2);
            let nw = ng.size().x;
            painter.galley(Pos2::new(x, cy - ng.size().y / 2.0), ng, p.text2);
            x += nw + 7.0;
        }
        if show_label {
            let col = if active { p.text } else { p.text_mu };
            let lg = painter.layout_no_wrap(label.to_string(), font, col);
            painter.galley(Pos2::new(x, cy - lg.size().y / 2.0), lg, col);
        } else if prefix.is_none() {
            let col = if active { p.text } else { p.text_mu };
            painter.text(rect.center(), Align2::CENTER_CENTER, icon::SETTINGS, icon_font(14.0), col);
        }
        focus_ring(ui, &resp, 6.0);
    }
    if show_label { resp } else { resp.on_hover_text(label) }
}

/// Custom Windows 11 caption button (46x40) with vector glyph: 0 = min, 1 = max/restore, 2 = close.
pub fn caption_button(ui: &mut Ui, kind: u8, maximized: bool) -> Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0, 40.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let (fill, fg) = if kind == 2 && resp.hovered() {
            (Color32::from_rgb(0xc4, 0x2b, 0x1c), Color32::WHITE)
        } else if resp.hovered() {
            (p.control_hover, p.text)
        } else {
            (Color32::TRANSPARENT, p.text_mu)
        };
        if fill != Color32::TRANSPARENT {
            painter.rect_filled(rect, 0.0, fill);
        }
        let c = rect.center();
        let st = Stroke::new(1.1, fg);
        match kind {
            0 => {
                painter.line_segment([Pos2::new(c.x - 4.5, c.y), Pos2::new(c.x + 4.5, c.y)], st);
            }
            1 => {
                if maximized {
                    let back = Rect::from_center_size(Pos2::new(c.x + 1.5, c.y - 1.5), Vec2::splat(7.0));
                    let front = Rect::from_center_size(Pos2::new(c.x - 1.5, c.y + 1.5), Vec2::splat(7.0));
                    painter.rect_stroke(back, 0.0, st, StrokeKind::Middle);
                    painter.rect_filled(front, 0.0, if fill == Color32::TRANSPARENT { p.bar } else { fill });
                    painter.rect_stroke(front, 0.0, st, StrokeKind::Middle);
                } else {
                    let r = Rect::from_center_size(c, Vec2::splat(8.0));
                    painter.rect_stroke(r, 0.0, st, StrokeKind::Middle);
                }
            }
            _ => {
                painter.line_segment([Pos2::new(c.x - 4.0, c.y - 4.0), Pos2::new(c.x + 4.0, c.y + 4.0)], st);
                painter.line_segment([Pos2::new(c.x + 4.0, c.y - 4.0), Pos2::new(c.x - 4.0, c.y + 4.0)], st);
            }
        }
        focus_ring(ui, &resp, 2.0);
    }
    resp
}

/// Footer keycap button: `[F5] Presets` with active accent outline when open.
pub fn keycap_button(ui: &mut Ui, key: &str, label: &str, active: bool) -> Response {
    let p = pal(ui);
    let key_font = semibold(12.0);
    let lbl_font = FontId::proportional(12.0);
    let kg = ui.painter().layout_no_wrap(key.to_string(), key_font, if active { p.on_accent } else { p.text });
    let lg = ui.painter().layout_no_wrap(label.to_string(), lbl_font, if active { p.accent } else { p.text_mu });
    let kw = kg.size().x + 12.0;
    let total_w = kw + 6.0 + lg.size().x + 4.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, 26.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let krect = Rect::from_min_size(
            Pos2::new(rect.left(), rect.center().y - 10.0),
            Vec2::new(kw, 20.0),
        );
        let kfill = if active {
            p.accent
        } else if resp.hovered() {
            p.control_hover
        } else {
            p.control
        };
        let kstroke = if active { p.accent } else { p.card_stroke };
        painter.rect(krect, 4.0, kfill, Stroke::new(1.0, kstroke), StrokeKind::Inside);
        painter.galley(
            Pos2::new(krect.center().x - kg.size().x / 2.0, krect.center().y - kg.size().y / 2.0),
            kg,
            if active { p.on_accent } else { p.text },
        );
        painter.galley(
            Pos2::new(krect.right() + 6.0, rect.center().y - lg.size().y / 2.0),
            lg,
            if active { p.accent } else if resp.hovered() { p.text } else { p.text_mu },
        );
        focus_ring(ui, &resp, 4.0);
    }
    resp
}

/// Size presets for analog hardware rotary knobs (mixed sizes per faceplate).
#[derive(Clone, Copy)]
pub enum KnobSize {
    Large,
    Medium,
    Small,
}

impl KnobSize {
    pub fn px(self) -> f32 {
        match self {
            Self::Large => 84.0,
            Self::Medium => 70.0,
            Self::Small => 56.0,
        }
    }

    pub fn col_width(self) -> f32 {
        match self {
            Self::Large => 104.0,
            Self::Medium => 92.0,
            Self::Small => 82.0,
        }
    }
}

/// Configuration for a single rotary hardware knob.
pub struct Knob<'a> {
    pub label: &'a str,
    pub value: &'a mut f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub default: f32,
    pub unit: &'a str,
    pub size: KnobSize,
    pub beside: KnobSize,
    pub log: bool,
    pub bipolar: bool,
    pub percent: bool,
    pub decimals: usize,
}

impl<'a> Knob<'a> {
    pub fn new(label: &'a str, value: &'a mut f32, min: f32, max: f32, step: f32, default: f32, unit: &'a str) -> Self {
        Self {
            label,
            value,
            min,
            max,
            step,
            default,
            unit,
            size: KnobSize::Medium,
            beside: KnobSize::Small,
            log: false,
            bipolar: min < 0.0 && max > 0.0,
            percent: false,
            decimals: if step < 1.0 { 1 } else { 0 },
        }
    }

    pub fn size(mut self, size: KnobSize) -> Self {
        self.size = size;
        self
    }

    /// The biggest knob in its row, to line up with its dial and value.
    pub fn beside(mut self, size: KnobSize) -> Self {
        self.beside = size;
        self
    }

    pub fn log(mut self) -> Self {
        self.log = true;
        self
    }

    pub fn percent(mut self) -> Self {
        self.percent = true;
        self.bipolar = false;
        self
    }

    pub fn decimals(mut self, d: usize) -> Self {
        self.decimals = d;
        self
    }

    fn format(&self, v: f32) -> String {
        if self.percent {
            return format!("{:.0}%", (v * 100.0).round());
        }
        if self.unit == "Hz" {
            return if v >= 1000.0 {
                format!("{:.2} kHz", v / 1000.0)
            } else {
                format!("{:.0} Hz", v)
            };
        }
        let d = self.decimals;
        let abs = v.abs();
        let num = format!("{abs:.d$}");
        let sign = if v < -0.0005 {
            "−"
        } else if self.bipolar && v > 0.0005 {
            "+"
        } else {
            ""
        };
        match self.unit {
            "" => format!("{sign}{num}"),
            ":1" if v >= 99.95 => "∞:1".into(),
            ":1" => format!("{num}:1"),
            "Q" => format!("Q {num}"),
            u => format!("{sign}{num} {u}"),
        }
    }

    fn to_norm(&self, v: f32) -> f32 {
        let v = v.clamp(self.min, self.max);
        if self.log && self.min > 0.0 && self.max > self.min {
            ((v / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0)
        } else {
            ((v - self.min) / (self.max - self.min).max(1e-6)).clamp(0.0, 1.0)
        }
    }

    fn from_norm(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let raw = if self.log && self.min > 0.0 && self.max > self.min {
            self.min * (self.max / self.min).powf(t)
        } else {
            self.min + t * (self.max - self.min)
        };
        if self.step > 0.0 && !self.log {
            ((raw / self.step).round() * self.step).clamp(self.min, self.max)
        } else {
            raw.clamp(self.min, self.max)
        }
    }

    fn nudge(&mut self, dir: f32) {
        let next = if self.log {
            let t = (self.to_norm(*self.value) + dir * 0.04).clamp(0.0, 1.0);
            self.from_norm(t)
        } else {
            (*self.value + dir * self.step).clamp(self.min, self.max)
        };
        *self.value = next;
    }

    /// What someone typed, in this knob's unit: "-12", "1.2k", "35%", "4:1".
    fn parse(&self, text: &str) -> Option<f32> {
        let t = text.trim().to_lowercase().replace('−', "-").replace(',', ".");
        let t = t.trim_start_matches('q').trim_start();
        if t.starts_with('∞') || t.starts_with("inf") {
            return Some(self.max);
        }
        let end = t.find(|c: char| !(c.is_ascii_digit() || "+-.".contains(c))).unwrap_or(t.len());
        let v: f32 = t[..end].parse().ok()?;
        let k = if t[end..].trim_start().starts_with('k') { 1000.0 } else { 1.0 };
        let v = if self.percent { v / 100.0 } else { v * k };
        v.is_finite().then(|| v.clamp(self.min, self.max))
    }

    /// The text box in place of the value while one is typed. True while it's open.
    fn typed(&mut self, ui: &mut Ui, id: egui::Id) -> bool {
        let id = id.with("typing");
        let Some(mut text) = ui.data(|d| d.get_temp::<String>(id)) else { return false };
        let edit = egui::TextEdit::singleline(&mut text).id(id.with("box")).font(semibold(12.0)).align(egui::Align2::CENTER_TOP);
        ui.spacing_mut().interact_size.y = 0.0; // as tall as the value it stands in for
        let r = ui.add(edit.margin(Margin::symmetric(7, 3)).desired_width(self.size.col_width()));
        if !r.has_focus() && !r.lost_focus() {
            r.request_focus();
            let mut state = egui::TextEdit::load_state(ui.ctx(), r.id).unwrap_or_default();
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), r.id);
        }
        if r.lost_focus() {
            // Left as it was it stays exact: the text is rounded.
            if !ui.input(|i| i.key_pressed(egui::Key::Escape))
                && text != self.format(*self.value).replace('−', "-")
                && let Some(v) = self.parse(&text)
            {
                *self.value = v;
            }
            ui.data_mut(|d| d.remove::<String>(id));
        } else {
            ui.data_mut(|d| d.insert_temp(id, text));
        }
        true
    }

    pub fn show(mut self, ui: &mut Ui) -> Response {
        let p = pal(ui);
        let d = self.size.px();
        let col_w = self.size.col_width();
        let enabled = ui.is_enabled();

        // A column doesn't wrap by itself: it would run out of the bay.
        if ui.layout().main_wrap() && ui.available_size_before_wrap().x < col_w {
            ui.end_row();
        }
        ui.vertical(|ui| {
            ui.set_width(col_w);
            ui.spacing_mut().item_spacing.y = 5.0;

            // Uppercase 11 px label
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(self.label.to_uppercase())
                            .size(11.0)
                            .color(if enabled { p.text2 } else { p.text2.gamma_multiply(0.5) }),
                    )
                    .truncate(),
                );

                // Rotary dial + segmented LED ring
                let pad = ((self.beside.px() - d) / 2.0).max(0.0);
                ui.add_space(pad);
                let (rect, mut resp) = ui.allocate_exact_size(Vec2::splat(d), Sense::click_and_drag());
                let drag_id = resp.id.with("knob_drag");
                let mut changed = false;

                if enabled {
                    if resp.drag_started() {
                        let start_norm = self.to_norm(*self.value);
                        ui.ctx().data_mut(|data| data.insert_temp(drag_id, (start_norm, 0.0f32)));
                    }
                    if resp.dragged() {
                        let fine = ui.input(|i| i.modifiers.shift);
                        let dy = -resp.drag_delta().y;
                        let sens = if fine { 600.0 } else { 150.0 };
                        let (start_norm, mut accum) = ui
                            .ctx()
                            .data(|data| data.get_temp::<(f32, f32)>(drag_id))
                            .unwrap_or_else(|| (self.to_norm(*self.value), 0.0));
                        accum += dy;
                        ui.ctx().data_mut(|data| data.insert_temp(drag_id, (start_norm, accum)));
                        let next = self.from_norm(start_norm + accum / sens);
                        if (next - *self.value).abs() > 1e-6 {
                            *self.value = next;
                            changed = true;
                        }
                    }
                    if resp.double_clicked() {
                        *self.value = self.default.clamp(self.min, self.max);
                        changed = true;
                    } else if resp.clicked()
                        && let Some(pos) = resp.interact_pointer_pos()
                    {
                        let dir = if pos.x < rect.center().x { -1.0 } else { 1.0 };
                        self.nudge(dir);
                        changed = true;
                    }
                    if resp.has_focus() {
                        let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp) || i.key_pressed(egui::Key::ArrowRight));
                        let dn = ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowLeft));
                        if up {
                            self.nudge(1.0);
                            changed = true;
                        } else if dn {
                            self.nudge(-1.0);
                            changed = true;
                        }
                    }
                }
                if changed {
                    resp.mark_changed();
                }

                let val_text = self.format(*self.value);
                resp.widget_info(|| {
                    WidgetInfo::slider(enabled, *self.value as f64, format!("{}, {val_text}", self.label))
                });
                if enabled && (resp.hovered() || resp.dragged()) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }

                if ui.is_rect_visible(rect) {
                    let painter = ui.painter();
                    let center = rect.center();
                    let ring_r = d * 0.44;
                    let target_norm = self.to_norm(*self.value);
                    let norm = if reduced_motion() || resp.dragged() {
                        target_norm
                    } else {
                        ui.ctx().animate_value_with_time(resp.id.with("rot"), target_norm, 0.10)
                    };
                    let opacity = if enabled { 1.0 } else { 0.4 };

                    // 13 segmented LED arcs across -135°..+135°
                    let n_seg = 13usize;
                    let lit_count = (norm * n_seg as f32).round() as usize;
                    let zero_seg = if self.bipolar {
                        (self.to_norm(0.0) * n_seg as f32).round() as usize
                    } else {
                        0
                    };
                    let seg_span = 270.0_f32 / n_seg as f32;
                    let gap_deg = 3.2_f32;
                    let stroke_w = (d * 0.062).clamp(3.0, 4.5);

                    for i in 0..n_seg {
                        let a0 = -135.0 + i as f32 * seg_span + gap_deg * 0.5;
                        let a1 = -135.0 + (i + 1) as f32 * seg_span - gap_deg * 0.5;
                        let is_lit = if self.bipolar {
                            if lit_count >= zero_seg {
                                i >= zero_seg && i < lit_count
                            } else {
                                i >= lit_count && i < zero_seg
                            }
                        } else {
                            i < lit_count
                        };
                        let col = if is_lit { p.accent } else { p.seg }.gamma_multiply(opacity);
                        let steps = 4;
                        let pts: Vec<Pos2> = (0..=steps)
                            .map(|k| {
                                let deg = a0 + (a1 - a0) * (k as f32 / steps as f32);
                                let rad = (deg - 90.0).to_radians();
                                Pos2::new(center.x + ring_r * rad.cos(), center.y + ring_r * rad.sin())
                            })
                            .collect();
                        painter.add(egui::Shape::line(pts, Stroke::new(stroke_w, col)));
                    }

                    // Knob cap (64% diameter) + subtle shadow + border
                    let cap_r = d * 0.31;
                    painter.circle_filled(
                        center + Vec2::new(0.0, 2.0),
                        cap_r,
                        Color32::from_rgba_unmultiplied(0, 0, 0, if ui.visuals().dark_mode { 95 } else { 35 }),
                    );
                    let cap_stroke = if resp.hovered() || resp.dragged() {
                        Stroke::new(1.5, p.accent.gamma_multiply(opacity))
                    } else {
                        Stroke::new(1.0, p.card_stroke)
                    };
                    painter.circle(center, cap_r, p.knob, cap_stroke);

                    // Rotating indicator line
                    let angle_rad = (-135.0 + norm * 270.0 - 90.0).to_radians();
                    let dir = Vec2::new(angle_rad.cos(), angle_rad.sin());
                    let p0 = center + dir * (cap_r * 0.25);
                    let p1 = center + dir * (cap_r * 0.84);
                    painter.line_segment(
                        [p0, p1],
                        Stroke::new(2.8, p.accent.gamma_multiply(opacity)),
                    );

                    focus_ring(ui, &resp, d * 0.5);
                }

                // Value badge underneath: click it to type a value
                ui.add_space(pad);
                let was = *self.value;
                if enabled && self.typed(ui, resp.id) {
                    if *self.value != was {
                        resp.mark_changed();
                    }
                    return resp;
                }
                let badge = egui::Frame::new()
                    .fill(p.bg)
                    .stroke(Stroke::new(1.0, p.card_stroke))
                    .corner_radius(4)
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.set_min_width((col_w - 16.0).max(58.0));
                        ui.with_layout(Layout::top_down(Align::Center), |ui| {
                            ui.label(
                                RichText::new(val_text)
                                    .font(semibold(12.0))
                                    .color(if enabled { p.accent } else { p.text2 }),
                            );
                        });
                    })
                    .response;
                if enabled {
                    let badge = badge.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::Text);
                    if badge.on_hover_text("Click to type a value").clicked() {
                        let start = self.format(*self.value).replace('−', "-");
                        ui.ctx().data_mut(|d| d.insert_temp(resp.id.with("typing"), start));
                    }
                }

                resp
            })
            .inner
        })
        .inner
    }
}

#[test]
fn a_typed_value_is_read_in_the_knobs_unit() {
    let mut v = 0.0;
    let mut read = |min, max, unit, text: &str| Knob::new("", &mut v, min, max, 1.0, 0.0, unit).parse(text);
    assert_eq!(read(-60.0, 0.0, "dB", " −12.5 dB"), Some(-12.5));
    assert_eq!(read(20.0, 20000.0, "Hz", "1,2k"), Some(1200.0));
    assert_eq!(read(20.0, 20000.0, "Hz", "3.40 kHz"), Some(3400.0));
    assert_eq!(read(1.0, 100.0, ":1", "4:1"), Some(4.0));
    assert_eq!(read(1.0, 100.0, ":1", "∞:1"), Some(100.0));
    assert_eq!(read(0.1, 18.0, "Q", "Q 0.7"), Some(0.7));
    assert_eq!(read(-60.0, 0.0, "dB", "99"), Some(0.0));
    assert_eq!(read(-60.0, 0.0, "dB", "loud"), None);
    assert_eq!(Knob::new("", &mut v, 0.0, 1.0, 0.05, 0.0, "%").percent().parse("35%"), Some(0.35));
}

/// Hardware faceplate bay inside an effect detail pane.
pub fn faceplate_bay<R>(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.control)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(RichText::new(title.to_uppercase()).size(11.0).color(p.text2));
                ui.add_space(6.0);
            }
            body(ui)
        })
        .inner
}

/// Segmented mode selector (e.g. RNNoise / DeepFilterNet, Left / Right / Both, Stay in tray / Quit).
pub fn seg_choice<T: Copy + PartialEq>(ui: &mut Ui, val: &mut T, choices: &[(T, &str)]) -> bool {
    seg_choice_tips(ui, val, &choices.iter().map(|&(v, label)| (v, label, "")).collect::<Vec<_>>())
}

/// `seg_choice` with a word on each choice while the mouse is on it.
pub fn seg_choice_tips<T: Copy + PartialEq>(ui: &mut Ui, val: &mut T, choices: &[(T, &str, &str)]) -> bool {
    let p = pal(ui);
    let mut changed = false;
    egui::Frame::new()
        .fill(p.control)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(6)
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                for &(opt, label, tip) in choices {
                    let sel = *val == opt;
                    let text = if sel {
                        RichText::new(label).font(semibold(12.0)).color(p.on_accent)
                    } else {
                        RichText::new(label).size(12.0).color(p.text_mu)
                    };
                    let btn = egui::Button::new(text)
                        .fill(if sel { p.accent } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(4)
                        .min_size(Vec2::new(0.0, 26.0));
                    let resp = ui.add(btn);
                    focus_ring(ui, &resp, 4.0);
                    let resp = if tip.is_empty() { resp } else { resp.on_hover_text(tip) };
                    if resp.clicked() && !sel {
                        *val = opt;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Signal-chain step row in the left column of Clean up / Effects:
/// 42 px tall, 6 px radius, 2 px accent outline when selected (never filled highlight),
/// 40x20 switch, name, eased 44x6 activity bar, 64 px readout, and optional remove button.
pub struct StepRowResp {
    pub clicked: bool,
    pub drag_started: bool,
    pub removed: bool,
    pub rect: Rect,
}

#[allow(clippy::too_many_arguments)]
pub fn step_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    on: Option<&mut bool>,
    locked: bool,
    name: &str,
    activity: f32,
    readout: &str,
    selected: bool,
    removable: bool,
    outline_t: f32,
) -> StepRowResp {
    let p = pal(ui);
    let enabled_row = on.as_ref().is_none_or(|b| **b);
    let border_col = if selected {
        p.accent.gamma_multiply(outline_t.clamp(0.15, 1.0))
    } else {
        Color32::TRANSPARENT
    };

    let mut clicked = false;
    let mut drag_started = false;
    let mut removed = false;

    let frame = egui::Frame::new()
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(2.0, border_col))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(10, 4));

    let resp = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(34.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if let Some(on_ref) = on {
                ui.add_enabled_ui(!locked, |ui| {
                    toggle(ui, on_ref);
                });
            } else {
                let mut always = true;
                ui.add_enabled_ui(false, |ui| {
                    toggle(ui, &mut always);
                });
            }

            let rm_w = if removable { 32.0 } else { 0.0 };
            let click_w = (ui.available_width() - rm_w).max(80.0);
            let (rect, row_resp) =
                ui.allocate_exact_size(Vec2::new(click_w, 32.0), Sense::click_and_drag());
            if row_resp.clicked() {
                clicked = true;
            }
            if row_resp.drag_started() {
                drag_started = true;
            }
            if row_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }

            if ui.is_rect_visible(rect) {
                let painter = ui.painter();
                let fg = if selected {
                    p.accent
                } else if enabled_row {
                    p.text
                } else {
                    p.text2
                };
                let font = if selected { semibold(13.0) } else { FontId::proportional(13.0) };
                let cy = rect.center().y;

                // Right-aligned readout (64 px)
                let read_col = if selected { p.accent } else { p.text2 };
                painter.text(
                    Pos2::new(rect.right(), cy),
                    Align2::RIGHT_CENTER,
                    readout,
                    FontId::proportional(12.0),
                    read_col,
                );

                // Eased 44x6 activity bar left of readout
                let bar_right = rect.right() - 72.0;
                let bar_left = bar_right - 44.0;
                if bar_left > rect.left() + 60.0 {
                    let bar_rect = Rect::from_min_max(
                        Pos2::new(bar_left, cy - 3.0),
                        Pos2::new(bar_right, cy + 3.0),
                    );
                    painter.rect_filled(bar_rect, 3.0, p.control);
                    let target = if enabled_row { activity.clamp(0.0, 1.0) } else { 0.0 };
                    let eased = eased(ui, ui.scope_id().with(&id_salt).with("act"), target, 0.28);
                    if eased > 0.01 {
                        let fill = Rect::from_min_size(
                            bar_rect.min,
                            Vec2::new(bar_rect.width() * eased, bar_rect.height()),
                        );
                        painter.rect_filled(fill, 3.0, fg);
                    }
                }

                // Truncated name on left
                let name_max_w = (bar_left - rect.left() - 10.0).max(40.0);
                let mut job = egui::text::LayoutJob::single_section(
                    name.to_string(),
                    egui::TextFormat::simple(font, fg),
                );
                job.wrap = egui::text::TextWrapping {
                    max_width: name_max_w,
                    max_rows: 1,
                    break_anywhere: true,
                    overflow_character: Some('…'),
                };
                let galley = painter.layout_job(job);
                painter.galley(Pos2::new(rect.left(), cy - galley.size().y / 2.0), galley, fg);
                focus_ring(ui, &row_resp, 4.0);
            }

            if removable {
                let xbtn = egui::Button::new(RichText::new(icon::CLOSE).font(icon_font(12.0)).color(p.text2))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(4)
                    .min_size(Vec2::new(28.0, 28.0));
                let xr = ui.add(xbtn).on_hover_text(format!("Remove {name}"));
                focus_ring(ui, &xr, 4.0);
                if xr.clicked() {
                    removed = true;
                }
            }
        });
    });

    StepRowResp { clicked, drag_started, removed, rect: resp.response.rect }
}

/// Handles borderless window edge/corner resizing on Windows/macOS.
pub fn handle_window_resize(ctx: &egui::Context) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let rect = ctx.content_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let b = 5.0;
    let left = pos.x - rect.left() < b;
    let right = rect.right() - pos.x < b;
    let top = pos.y - rect.top() < b;
    let bottom = rect.bottom() - pos.y < b;
    use egui::ResizeDirection;
    let dir = match (left, right, top, bottom) {
        (true, _, true, _) => Some(ResizeDirection::NorthWest),
        (_, true, true, _) => Some(ResizeDirection::NorthEast),
        (true, _, _, true) => Some(ResizeDirection::SouthWest),
        (_, true, _, true) => Some(ResizeDirection::SouthEast),
        (true, _, _, _) => Some(ResizeDirection::West),
        (_, true, _, _) => Some(ResizeDirection::East),
        (_, _, true, _) => Some(ResizeDirection::North),
        (_, _, _, true) => Some(ResizeDirection::South),
        _ => None,
    };
    if let Some(dir) = dir {
        let icon = match dir {
            ResizeDirection::North | ResizeDirection::South => egui::CursorIcon::ResizeVertical,
            ResizeDirection::East | ResizeDirection::West => egui::CursorIcon::ResizeHorizontal,
            ResizeDirection::NorthWest | ResizeDirection::SouthEast => egui::CursorIcon::ResizeNwSe,
            ResizeDirection::NorthEast | ResizeDirection::SouthWest => egui::CursorIcon::ResizeNeSw,
        };
        ctx.set_cursor_icon(icon);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Picking a row turns its name semibold: same height, never narrower.
    #[test]
    fn semibold_never_shrinks_text() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut sizes = Vec::new();
        let _ = ctx.run_ui(Default::default(), |ui| {
            let size = |f: FontId| ui.painter().layout_no_wrap("Tame loud parts".into(), f, Color32::WHITE).size();
            sizes = vec![size(FontId::proportional(13.0)), size(semibold(13.0))];
        });
        let [regular, bold] = sizes[..] else { panic!("not laid out") };
        assert!(bold.x >= regular.x && bold.x < regular.x * 1.15 && bold.y == regular.y, "{regular} -> {bold}");
    }

    /// A Mac has no Segoe: every icon there must come from egui's built-in fonts.
    #[test]
    fn mac_icons_are_in_eguis_own_fonts() {
        let mut fonts = egui::epaint::text::Fonts::new(Default::default(), FontDefinitions::default());
        assert!(fonts.has_glyphs(&FontId::proportional(13.0), "a"), "fonts not loaded");
        let missing: Vec<&str> = symbols::all()
            .into_iter()
            .filter(|i| !fonts.has_glyphs(&FontId::proportional(13.0), i))
            .collect();
        assert!(missing.is_empty(), "no glyph for {missing:?}");
    }

    /// A moving level glides to its target without asking for frames of its own.
    #[test]
    fn a_live_level_asks_for_no_frames() {
        let ctx = egui::Context::default();
        let mut last = 0.0;
        for i in 0..40 {
            let input = egui::RawInput { time: Some(i as f64 / 30.0), ..Default::default() };
            let (target, mut shown) = (if i < 10 { 0.0 } else { 1.0 }, 0.0);
            let mut out = ctx.run_ui(input, |ui| shown = eased(ui, egui::Id::unique("level"), target, 0.25));
            out.textures_delta.clear(); // nothing paints here; dropped unread it panics in a debug build
            // A new context asks for a few frames by itself.
            if i >= 10 {
                let wants_frame = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay.is_zero();
                assert!(shown > last && !wants_frame, "frame {i}: {last} to {shown}, wants a frame: {wants_frame}");
                last = shown;
            }
        }
        assert!(last > 0.97, "{last} after a second");
    }
}
