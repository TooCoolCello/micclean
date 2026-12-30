//! The Windows 11 look: colours, type, icons and every control, plus the borderless window's
//! helpers. Sizes and colours are the approved mock-up's (WinUI 3 dark and light).

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Layout, Margin, Pos2, Rect, Response, RichText, Role, Sense, Stroke, StrokeKind, TextStyle,
    Theme, Ui, Vec2, WidgetInfo,
};
use eframe::egui::epaint::text::{FontTweak, VariationCoords};
use crate::{appicon, os};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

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

/// Every icon by name: Segoe Fluent Icons on Windows, a Unicode symbol on macOS (no Segoe there;
/// egui's built-in fonts have every one, a test checks).
macro_rules! icons {
    ($($name:ident $segoe:literal $mac:literal)*) => {
        #[cfg(windows)]
        #[allow(dead_code)]
        pub mod icon {
            $(pub const $name: &str = $segoe;)*
        }
        #[cfg(not(windows))]
        #[allow(dead_code)]
        pub mod icon {
            $(pub const $name: &str = $mac;)*
        }
        #[cfg(test)]
        const MAC_ICONS: &[&str] = &[$($mac),*];
    };
}
icons! {
    HOME "\u{E80F}" "🏠"
    MIC "\u{E720}" "🎤"
    MIC_OFF "\u{EC54}" "🔇"
    ECHO "\u{E95A}" "🔁"
    NOISE "\u{EA99}" "💨"
    GATE "\u{F61F}" "🚪"
    LEVEL "\u{E8CB}" "↕"
    EQ "\u{E9E9}" "📊"
    AIR "\u{E753}" "☁"
    DEESS "\u{E8C6}" "✂"
    WARMTH "\u{ECAD}" "🔥"
    COMP "\u{E73F}" "📉"
    PLUGIN "\u{EA86}" "🔌"
    LIMITER "\u{EA18}" "🛡"
    SPEAKERS "\u{E7F5}" "🔊"
    HEADPHONE "\u{E7F6}" "🎧"
    VOLUME "\u{E767}" "🔉"
    TOOLS "\u{E90F}" "🔧"
    SETTINGS "\u{E713}" "⚙"
    MENU "\u{E700}" "☰"
    PRESET "\u{E728}" "⭐"
    SEARCH "\u{E721}" "🔍"
    ADD "\u{E710}" "➕"
    LOCK "\u{E72E}" "🔒"
    SMART "\u{EA80}" "💡"
    COMPARE "\u{E8AB}" "🔀"
    UNDO "\u{E7A7}" "⮪"
    REDO "\u{E7A6}" "⮫"
    MORE "\u{E712}" "…"
    REFRESH "\u{E72C}" "🔄"
    RECORD "\u{E7C8}" "⏺"
    PLAY "\u{E768}" "▶"
    PAUSE "\u{E769}" "⏸"
    STOP "\u{E71A}" "⏹"
    SETUP "\u{E9F5}" "🔧"
    HELP "\u{E897}" "❓"
    LEARN "\u{E7BE}" "🎓"
    SCOPE "\u{E9D9}" "📈"
    POWER "\u{E7E8}" "🔘"
    THEME "\u{E706}" "☀"
    ACCENT "\u{E790}" "🎨"
    UPDATE "\u{E895}" "🔄"
    BACKUP "\u{E81C}" "🕘"
    CLOCK "\u{E823}" "🕘"
    FOLDER "\u{E838}" "📁"
    DELETE "\u{E74D}" "🗑"
    UP "\u{E74A}" "⬆"
    DOWN "\u{E74B}" "⬇"
    CHECK "\u{E73E}" "✔"
    COPY "\u{E8C8}" "📋"
    PASTE "\u{E77F}" "📋"
    CLEAR "\u{E894}" "✖"
    SAVE "\u{E74E}" "💾"
    SAVE_AS "\u{E792}" "💾"
    RENAME "\u{E70F}" "✏"
    INFO "\u{E946}" "ℹ"
    ERROR "\u{E783}" "⚠"
    WARNING "\u{E7BA}" "⚠"
    MUSIC "\u{E8D6}" "🎵"
    SCREEN "\u{E7F4}" "🖥"
    POP_OUT "\u{E8A7}" "🗗"
    CLOSE "\u{E711}" "✖"
    CHEVRON_DOWN "\u{E70D}" "⏷"
    CHEVRON_UP "\u{E70E}" "⏶"
    CHEVRON_RIGHT "\u{E76C}" "⏵"
    WIN_MIN "\u{E921}" "–"
    WIN_MAX "\u{E922}" "🗖"
    WIN_RESTORE "\u{E923}" "🗗"
    WIN_CLOSE "\u{E8BB}" "✖"
}

/// The accent colour, picked in Settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Accent {
    #[default]
    Mint,
    /// The one picked in Windows, also when it changes.
    Windows,
    Blue,
    Graphite,
}

/// An accent, and what's written on it: in dark, then in light.
type Hues = [(u32, u32); 2];

impl Accent {
    fn hues(self) -> Hues {
        let (dark, light) = match self {
            Accent::Mint => (0x7edcb0, 0x2f6b50),
            Accent::Blue => (0x4cc2ff, 0x005fb8),
            Accent::Graphite => (0xd0d0d0, 0x4c4c4c),
            Accent::Windows => match os::accent() {
                // A black or gray one: the graphs need it to stand out from their own grays.
                Some([c, _]) if [16, 8].iter().all(|s| (c >> s & 255).abs_diff(c & 255) < 24) => return Accent::Graphite.hues(),
                Some([dark, light]) => return [readable(dark, 0x202020), readable(light, 0xf3f3f3)],
                None => return Accent::Mint.hues(),
            },
        };
        [(dark, 0x000000), (light, 0xffffff)]
    }
}

fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// How well one colour reads on another: 1 to 21, as WCAG counts it.
fn contrast(a: u32, b: u32) -> f32 {
    let light = |c: u32| {
        let c = egui::Rgba::from(rgb(c));
        0.05 + 0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

/// Any colour, moved away from the window's until text in it can be read there (Windows allows a
/// black accent), and black or white, whichever reads better on it.
fn readable(color: u32, window: u32) -> (u32, u32) {
    let away = if contrast(window, 0xffffff) > contrast(window, 0) { 255.0 } else { 0.0 };
    let mix = |t: f32| [16, 8, 0].iter().map(|s| ((color >> s & 255) as f32 * (1.0 - t) + away * t).round() as u32 * (1 << s)).sum();
    let c = (0..=20).map(|i| mix(i as f32 / 20.0)).find(|&c| contrast(c, window) >= 4.5).unwrap_or(color);
    (c, if contrast(c, 0) > contrast(c, 0xffffff) { 0 } else { 0xffffff })
}

/// The colours of one theme and accent. Many are see-through: they go over mica or a card.
pub struct Palette {
    /// The window itself: title bar, list, live bar.
    pub mica: Color32,
    /// The page's layer, already laid over mica.
    pub layer: Color32,
    pub card: Color32,
    /// A card in a card.
    pub card2: Color32,
    pub card_stroke: Color32,
    pub control: Color32,
    pub control_hover: Color32,
    pub control_pressed: Color32,
    pub control_stroke: Color32,
    /// The darker bottom edge of a control.
    pub control_edge: Color32,
    /// Outline of a check box or a switch that is off.
    pub strong: Color32,
    /// Fill of a hovered or picked row.
    pub subtle: Color32,
    pub subtle_pressed: Color32,
    pub divider: Color32,
    pub text: Color32,
    /// Captions and readings.
    pub text2: Color32,
    /// Hints, and the empty part of a slider's track.
    pub text3: Color32,
    /// Off.
    pub text4: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub good_bg: Color32,
    pub warn_bg: Color32,
    pub danger_bg: Color32,
    pub graph: Color32,
    pub grid: Color32,
    /// Flyouts, menus, dialogs, tooltips.
    pub flyout: Color32,
    /// The empty part of a meter.
    pub track: Color32,
    /// The disc under a slider's dot.
    pub thumb: Color32,
}

/// The accent in use with its two palettes, dark and light. One window, one accent.
static PALETTES: LazyLock<RwLock<(Hues, &'static [Palette; 2])>> = LazyLock::new(|| RwLock::new(palettes(Accent::default().hues())));

/// Never freed: a few hundred bytes each time someone picks another colour.
fn palettes(hues: Hues) -> (Hues, &'static [Palette; 2]) {
    (hues, Box::leak(Box::new([Palette::make(true, hues[0]), Palette::make(false, hues[1])])))
}

impl Palette {
    pub fn of(dark: bool) -> &'static Self {
        &PALETTES.read().unwrap().1[if dark { 0 } else { 1 }]
    }

    fn make(dark: bool, (accent, on_accent): (u32, u32)) -> Self {
        let a = |alpha: f32| (alpha * 255.0).round() as u8;
        let white = |alpha: f32| Color32::from_white_alpha(a(alpha));
        let black = |alpha: f32| Color32::from_black_alpha(a(alpha));
        let (accent, on_accent) = (rgb(accent), rgb(on_accent));
        if dark {
            Self {
                mica: rgb(0x202020),
                layer: rgb(0x282828), // #3A3A3A at 30% over mica
                card: white(0.0512),
                card2: white(0.0326),
                card_stroke: black(0.10),
                control: white(0.0605),
                control_hover: white(0.0837),
                control_pressed: white(0.0326),
                control_stroke: white(0.0698),
                control_edge: white(0.093),
                strong: white(0.5442),
                subtle: white(0.0605),
                subtle_pressed: white(0.0419),
                divider: white(0.0837),
                text: rgb(0xffffff),
                text2: white(0.786),
                text3: white(0.5442),
                text4: white(0.3628),
                accent,
                on_accent,
                good: rgb(0x6ccb5f),
                warn: rgb(0xfce100),
                danger: rgb(0xff99a4),
                good_bg: rgb(0x393d1b),
                warn_bg: rgb(0x433519),
                danger_bg: rgb(0x442726),
                graph: rgb(0x1a1a1a),
                grid: white(0.07),
                flyout: rgb(0x2c2c2c),
                track: white(0.12),
                thumb: rgb(0x454545),
            }
        } else {
            Self {
                mica: rgb(0xf3f3f3),
                layer: rgb(0xf9f9f9), // white at 50% over mica
                card: white(0.7),
                card2: Color32::from_rgba_unmultiplied(246, 246, 246, 128),
                card_stroke: black(0.0578),
                control: white(0.7),
                control_hover: Color32::from_rgba_unmultiplied(249, 249, 249, 128),
                control_pressed: Color32::from_rgba_unmultiplied(249, 249, 249, 77),
                control_stroke: black(0.0578),
                control_edge: black(0.1622),
                strong: black(0.4458),
                subtle: black(0.0373),
                subtle_pressed: black(0.0241),
                divider: black(0.0803),
                text: black(0.8956),
                text2: black(0.6063),
                text3: black(0.4458),
                text4: black(0.3614),
                accent,
                on_accent,
                good: rgb(0x0f7b0f),
                warn: rgb(0x9d5d00),
                danger: rgb(0xc42b1c),
                good_bg: rgb(0xdff6dd),
                warn_bg: rgb(0xfff4ce),
                danger_bg: rgb(0xfde7e9),
                graph: rgb(0xfbfbfb),
                grid: black(0.07),
                flyout: rgb(0xfbfbfb),
                track: black(0.10),
                thumb: rgb(0xffffff),
            }
        }
    }
}

pub fn pal(ui: &Ui) -> &'static Palette {
    Palette::of(ui.visuals().dark_mode)
}

pub fn pal_ctx(ctx: &egui::Context) -> &'static Palette {
    Palette::of(ctx.theme() == Theme::Dark)
}

/// Fonts and both themes' styles. Regular and semibold must be the same typeface, or text changes
/// size where a weight changes.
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
    // Windows 11's variable font holds every weight and size of drawing (small text to display);
    // Windows 10 has a file for each weight. Fonts without an axis ignore it.
    let mut add = |key: &str, files: &[&str], weight: f32, optical: f32| {
        let found = files.iter().find_map(|f| dirs.iter().find_map(|dir| std::fs::read(dir.join(f)).ok()));
        let mut list = fallback.clone();
        if let Some(mut bytes) = found {
            tabular_digits(&mut bytes);
            if cfg!(windows) && key != "mono" && key != "icons" {
                line_height(&mut bytes);
            }
            let coords = VariationCoords::new([(b"wght", weight), (b"opsz", optical)]);
            let tweak = FontTweak { coords, ..Default::default() };
            fonts.font_data.insert(key.into(), Arc::new(FontData::from_owned(bytes).tweak(tweak)));
            list.insert(0, key.into());
        }
        let family = match key {
            "body" => FontFamily::Proportional,
            "mono" => FontFamily::Monospace,
            _ => FontFamily::Name(key.into()),
        };
        fonts.families.insert(family, list);
    };
    let semibold = ["SegUIVar.ttf", "seguisb.ttf", "SFNS.ttf"];
    add("body", &["SegUIVar.ttf", "segoeui.ttf", "SFNS.ttf"], 400.0, 10.5);
    add("semibold", &semibold, 600.0, 10.5);
    add("title", &semibold, 600.0, 36.0);
    add("mono", &["CascadiaMono.ttf", "consola.ttf", "SFNSMono.ttf", "Menlo.ttc"], 400.0, 10.5);
    add("icons", &["SegoeIcons.ttf", "segmdl2.ttf"], 400.0, 10.5);
    ctx.set_fonts(fonts);
    restyle(ctx);
}

/// A big-endian number in a font file.
fn int(font: &[u8], at: usize, len: usize) -> Option<usize> {
    Some(font.get(at..at + len)?.iter().fold(0, |n, b| n << 8 | *b as usize))
}

/// Where one of a font file's tables starts.
fn font_table(font: &[u8], tag: &[u8; 4]) -> Option<usize> {
    let entry = (0..int(font, 4, 2)?).map(|i| 12 + 16 * i).find(|at| font.get(*at..*at + 4) == Some(tag))?;
    int(font, entry + 8, 4)
}

/// Segoe UI on lines as tall as Windows' own (20 px for 14 px text) and centred in them: with the
/// font's own numbers egui sets it a pixel or two below the icon beside it.
fn line_height(font: &mut [u8]) -> Option<()> {
    let em = int(font, font_table(font, b"head")? + 18, 2)? as f32;
    let (up, down) = ((em * 15.0 / 14.0) as i16, -(em * 5.0 / 14.0) as i16);
    for at in [font_table(font, b"hhea")? + 4, font_table(font, b"OS/2")? + 68] {
        let lines = font.get_mut(at..at + 6)?;
        lines[..2].copy_from_slice(&up.to_be_bytes());
        lines[2..4].copy_from_slice(&down.to_be_bytes());
        lines[4..].fill(0);
    }
    Some(())
}

/// Digits of one width, so live numbers don't jitter. egui can't ask a font for its "tnum" feature,
/// so the copy in memory calls it "rclt", which text shaping always applies and no font here uses.
fn tabular_digits(font: &mut [u8]) -> Option<()> {
    let gsub = font_table(font, b"GSUB")?;
    let features = gsub + int(font, gsub + 6, 2)?;
    for i in 0..int(font, features, 2)? {
        let tag = features + 2 + 6 * i;
        if font.get(tag..tag + 4)? == b"tnum" {
            font[tag..tag + 4].copy_from_slice(b"rclt");
        }
    }
    Some(())
}

/// Picks the accent, for our own controls and for stray stock ones.
pub fn set_accent(ctx: &egui::Context, accent: Accent) {
    let hues = accent.hues();
    if PALETTES.read().unwrap().0 != hues {
        *PALETTES.write().unwrap() = palettes(hues);
        restyle(ctx);
    }
}

fn restyle(ctx: &egui::Context) {
    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |s| style(s, theme == Theme::Dark));
    }
}

fn style(s: &mut egui::Style, dark: bool) {
    let p = Palette::of(dark);
    s.text_styles = [
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
        (TextStyle::Heading, semibold(20.0)),
    ]
    .into();
    s.animation_time = anim_time(0.1);
    s.interaction.selectable_labels = false;
    s.spacing.item_spacing = Vec2::new(8.0, 6.0);
    s.spacing.button_padding = Vec2::new(12.0, 5.0);
    s.spacing.interact_size.y = 32.0;
    s.spacing.slider_width = 180.0;
    s.spacing.slider_rail_height = 4.0;
    s.spacing.combo_width = 240.0;
    s.spacing.icon_width = 20.0;
    s.spacing.menu_margin = Margin::same(8);
    // Windows 11's: a thin line that widens under the pointer and takes no room.
    s.spacing.scroll = egui::style::ScrollStyle {
        bar_width: 6.0,
        floating_width: 2.0,
        floating_allocated_width: 0.0,
        bar_outer_margin: 3.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 0.54,
        active_handle_opacity: 0.54,
        interact_handle_opacity: 0.7,
        ..egui::style::ScrollStyle::floating()
    };

    let shadow = egui::Shadow { offset: [0, 8], blur: 16, spread: 0, color: Color32::from_black_alpha(66) };
    let v = &mut s.visuals;
    v.dark_mode = dark;
    v.panel_fill = p.mica;
    v.window_fill = p.flyout;
    v.window_stroke = Stroke::new(1.0, p.control_edge);
    v.window_corner_radius = 8.into();
    v.menu_corner_radius = 8.into();
    v.window_shadow = shadow;
    v.popup_shadow = shadow;
    v.extreme_bg_color = p.graph;
    v.text_edit_bg_color = Some(p.control);
    v.faint_bg_color = p.card2;
    v.selection.bg_fill = p.accent.gamma_multiply(0.4);
    v.selection.stroke = Stroke::new(1.0, p.text); // egui draws the picked text with it
    v.text_cursor.stroke = Stroke::new(1.5, p.text);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.danger;
    v.slider_trailing_fill = true;
    v.striped = false;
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
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Page titles: the same typeface, drawn for large sizes.
pub fn title_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("title".into()))
}

/// The last control with the keyboard focus, and whether it got it from the mouse.
const RING: &str = "focus ring";

/// Draws a 2 px high-contrast ring around the control with the keyboard focus, and brings one the
/// keyboard just reached into view. One that got it from the mouse has no ring until a key is pressed.
pub fn focus_ring(ui: &Ui, resp: &Response, radius: f32) {
    if !resp.has_focus() {
        return;
    }
    let last = egui::Id::unique(RING);
    let (was, mut mouse) = ui.data(|d| d.get_temp(last)).unwrap_or((egui::Id::NULL, false));
    if resp.is_pointer_button_down_on() {
        mouse = true;
    } else if was != resp.id || ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))) {
        mouse = false;
    }
    if was != resp.id && !mouse {
        ui.scroll_to_rect(resp.rect.expand(8.0), None);
    }
    ui.data_mut(|d| d.insert_temp(last, (resp.id, mouse)));
    if !mouse {
        let stroke = Stroke::new(2.0, pal(ui).text);
        ui.painter().rect_stroke(resp.rect.expand(1.0), radius + 1.0, stroke, StrokeKind::Outside);
    }
}

/// One line of text, cut with "…" at this width. Paint it with [line_at].
pub fn one_line(ui: &Ui, text: impl Into<String>, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// Paints one line of text in a rectangle, cut with "…" where it ends.
pub fn line_at(ui: &Ui, rect: Rect, align: Align2, text: impl Into<String>, font: FontId, color: Color32) -> Rect {
    let galley = one_line(ui, text, font, color, rect.width());
    let at = align.align_size_within_rect(galley.size(), rect);
    ui.painter().galley(at.min, galley, color);
    at
}

/// A caption: 12 px, secondary.
pub fn caption(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(RichText::new(text.into()).size(12.0).color(pal(ui).text2))
}

/// A caption that stays on one line.
pub fn caption_line(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(egui::Label::new(RichText::new(text.into()).size(12.0).color(pal(ui).text2)).truncate())
}

/// A live reading: right-aligned in a slot of a fixed width, so nothing beside it moves.
pub fn reading(ui: &mut Ui, width: f32, text: impl Into<String>) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::hover());
    line_at(ui, rect, Align2::RIGHT_CENTER, text, FontId::proportional(14.0), pal(ui).text);
    resp
}

/// The Tacet logo, `size` points wide: mint whatever the accent colour is.
pub fn draw_logo(ui: &mut Ui, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let ppp = ui.pixels_per_point();
    let n = (size * ppp).round() as usize;
    let id = egui::Id::unique(("logo", n));
    let logo = ui.data(|d| d.get_temp::<egui::TextureHandle>(id)).unwrap_or_else(|| {
        let px = appicon::rgba(appicon::Look::Plain, n as u32);
        let image = egui::ColorImage::from_rgba_unmultiplied([n, n], &px);
        let logo = ui.ctx().load_texture("logo", image, egui::TextureOptions::NEAREST);
        ui.data_mut(|d| d.insert_temp(id, logo.clone()));
        logo
    });
    // On whole pixels, or its staff blurs.
    let min = Pos2::new((rect.min.x * ppp).round() / ppp, (rect.min.y * ppp).round() / ppp);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    ui.painter().image(logo.id(), Rect::from_min_size(min, Vec2::splat(n as f32 / ppp)), whole, Color32::WHITE);
    resp
}

/// The control a search result leads to. Every control tells [spot] its name and place; the one
/// asked for scrolls into view and flashes.
#[derive(Clone)]
struct Flash {
    name: String,
    /// When it was found, in egui's time.
    since: Option<f64>,
    asked: u64,
}

const FLASH_SECS: f64 = 1.6;

fn flash_id() -> egui::Id {
    egui::Id::unique("flash")
}

/// Flash the control with this name on the page that is painted next.
pub fn flash(ctx: &egui::Context, name: &str) {
    let flash = Flash { name: name.into(), since: None, asked: ctx.cumulative_frame_nr() };
    ctx.data_mut(|d| d.insert_temp(flash_id(), flash));
    ctx.request_repaint();
}

/// The name still looked for, once the page had one whole frame without it: "More" rows open
/// themselves to look.
pub fn still_looking(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<Flash>(flash_id())).is_some_and(|f| f.since.is_none() && frame > f.asked + 1)
}

/// Whether the control asked for was painted.
#[cfg(test)]
pub fn flash_found(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Flash>(flash_id())).is_some_and(|f| f.since.is_some())
}

/// Names a place on the page, so the search can lead to it. Our controls do it themselves, by
/// their label; graphs and other painted things call it.
pub fn spot(ui: &Ui, name: &str, rect: Rect) {
    let Some(mut f) = ui.data(|d| d.get_temp::<Flash>(flash_id())).filter(|f| f.name == name) else { return };
    let now = ui.input(|i| i.time);
    let since = *f.since.get_or_insert_with(|| {
        ui.scroll_to_rect(rect, Some(Align::Center));
        now
    });
    let t = (now - since) / FLASH_SECS;
    if t < 1.0 {
        let fade = if reduced_motion() { 1.0 } else { (1.0 - t as f32) * (1.0 + (t * 25.0).cos() as f32) / 2.0 };
        let stroke = Stroke::new(2.0, pal(ui).accent.gamma_multiply(fade.clamp(0.0, 1.0)));
        ui.painter().rect_stroke(rect.expand(4.0), 6.0, stroke, StrokeKind::Outside);
        ui.ctx().request_repaint_after_secs(1.0 / 30.0);
        ui.data_mut(|d| d.insert_temp(flash_id(), f));
    } else if !cfg!(test) {
        ui.data_mut(|d| d.remove::<Flash>(flash_id()));
    }
}

/// A switch that turns a whole thing on or off: 40x20.
pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(40.0, 20.0), Sense::click());
    switch_in(ui, rect, resp, on, name, false)
}

/// The list's smaller switch (32x16), in a place the row already has. Quiet: its accent is a tint
/// until the row is under the pointer.
pub fn quiet_switch(ui: &Ui, rect: Rect, on: &mut bool, name: &str, lit: bool) -> Response {
    let resp = ui.interact(rect, ui.scope_id().with(("switch", name)), Sense::click());
    let rect = Rect::from_center_size(rect.center(), Vec2::new(32.0, 16.0));
    let quiet = !(lit || resp.hovered() || resp.has_focus());
    switch_in(ui, rect, resp, on, name, quiet)
}

pub fn switch_in(ui: &Ui, rect: Rect, mut resp: Response, on: &mut bool, name: &str, quiet: bool) -> Response {
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), *on, name));
    let p = pal(ui);
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, anim_time(0.13));
    let painter = ui.painter();
    let r = rect.height() / 2.0;
    let (fill, knob) = match (*on, quiet) {
        (true, true) => (p.accent.gamma_multiply(0.26), p.accent),
        (true, false) => (p.accent.gamma_multiply(if resp.hovered() { 0.9 } else { 1.0 }), p.on_accent),
        (false, _) => (if resp.hovered() { p.subtle } else { Color32::TRANSPARENT }, p.text2),
    };
    let edge = if *on { Color32::TRANSPARENT } else { p.strong };
    painter.rect(rect, r, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
    let grow = if resp.is_pointer_button_down_on() || resp.hovered() { 1.0 } else { 0.0 };
    painter.circle_filled(Pos2::new(x, rect.center().y), r * 0.6 + grow, knob);
    focus_ring(ui, &resp, r);
    spot(ui, name, rect);
    resp
}

/// A check box with its label: an option in an editor.
pub fn check(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let font = FontId::proportional(14.0);
    let p = pal(ui);
    let galley = one_line(ui, label, font, p.text, ui.available_width() - 28.0);
    let gap = if label.is_empty() { 0.0 } else { 8.0 + galley.size().x };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(20.0 + gap, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, label));
    let square = Rect::from_center_size(Pos2::new(rect.left() + 10.0, rect.center().y), Vec2::splat(20.0));
    let painter = ui.painter();
    if *on {
        painter.rect_filled(square, 4.0, p.accent.gamma_multiply(if resp.hovered() { 0.9 } else { 1.0 }));
        painter.text(square.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(12.0), p.on_accent);
    } else {
        let fill = if resp.hovered() { p.control_hover } else { p.control_pressed };
        painter.rect(square, 4.0, fill, Stroke::new(1.0, p.strong), StrokeKind::Inside);
    }
    painter.galley(Pos2::new(square.right() + 8.0, rect.center().y - galley.size().y / 2.0), galley, p.text);
    focus_ring(ui, &resp, 4.0);
    spot(ui, label, rect);
    resp
}

/// One choice of a few, side by side. The picked one gets a fill and an accent line: its text
/// stays as it is.
pub fn choice<T: Copy + PartialEq>(ui: &mut Ui, val: &mut T, choices: &[(T, &str)]) -> bool {
    choice_with(ui, val, &choices.iter().map(|&(v, l)| (v, l, "")).collect::<Vec<_>>(), false)
}

/// The same with a tooltip per choice, and as wide as there is room if fill.
pub fn choice_with<T: Copy + PartialEq>(ui: &mut Ui, val: &mut T, choices: &[(T, &str, &str)], fill: bool) -> bool {
    let p = pal(ui);
    let widths: Vec<f32> = choices
        .iter()
        .map(|c| ui.painter().layout_no_wrap(c.1.into(), FontId::proportional(14.0), p.text).size().x + 24.0)
        .collect();
    let (want, room) = (widths.iter().sum::<f32>(), ui.available_width());
    // Too wide: every one gives up the same share. Fill: every one gets the same width.
    let total = if fill { room } else { want.min(room) };
    let (all, group) = ui.allocate_exact_size(Vec2::new(total, 32.0), Sense::hover());
    ui.painter().rect(all, 4.0, p.control_pressed, Stroke::new(1.0, p.control_stroke), StrokeKind::Inside);
    let mut changed = false;
    let mut x = all.left();
    for (i, &(v, label, tip)) in choices.iter().enumerate() {
        let w = if fill { total / choices.len() as f32 } else { widths[i] * total / want };
        let rect = Rect::from_min_size(Pos2::new(x, all.top()), Vec2::new(w, 32.0));
        x += w;
        let mut resp = ui.interact(rect, group.id.with(i), Sense::click());
        if resp.clicked() && *val != v {
            *val = v;
            changed = true;
        }
        let picked = *val == v;
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), picked, label));
        let painter = ui.painter();
        if picked {
            painter.rect(rect, 4.0, p.control_hover, Stroke::new(1.0, p.control_stroke), StrokeKind::Inside);
        } else if resp.hovered() {
            painter.rect_filled(rect, 4.0, p.subtle);
        }
        let color = if picked || resp.hovered() { p.text } else { p.text2 };
        line_at(ui, rect.shrink2(Vec2::new(6.0, 0.0)), Align2::CENTER_CENTER, label, FontId::proportional(14.0), color);
        if picked {
            picked_line(ui, rect);
        }
        focus_ring(ui, &resp, 4.0);
        if !tip.is_empty() {
            resp = resp.on_hover_text(tip);
        }
        spot(ui, label, resp.rect);
    }
    changed
}

/// The 16x3 accent line under a picked choice or a held button.
pub fn picked_line(ui: &Ui, rect: Rect) {
    let line = Rect::from_center_size(Pos2::new(rect.center().x, rect.bottom() - 1.5), Vec2::new(16.0, 3.0));
    ui.painter().rect_filled(line, 1.5, pal(ui).accent);
}

#[derive(Clone, Copy, PartialEq)]
enum Fill {
    Standard,
    Accent,
    Subtle,
}

/// A button. "Btn::new(text)" and what it needs, then "show".
#[must_use]
pub struct Btn<'a> {
    text: &'a str,
    icon: &'a str,
    fill: Fill,
    enabled: bool,
    on: bool,
    chevron: bool,
    icon_only: bool,
    tip: &'a str,
    min_width: f32,
    left: bool,
    tip_up: bool,
    note: &'a str,
    note_w: f32,
    corners: CornerRadius,
}

impl<'a> Btn<'a> {
    pub fn new(text: &'a str) -> Self {
        let corners = CornerRadius::same(4);
        Self { text, icon: "", fill: Fill::Standard, enabled: true, on: false, chevron: false, icon_only: false, tip: "", min_width: 0.0, left: false, tip_up: false, note: "", note_w: 0.0, corners }
    }
    pub fn icon(mut self, icon: &'a str) -> Self {
        self.icon = icon;
        self
    }
    /// The one main action.
    pub fn accent(mut self) -> Self {
        self.fill = Fill::Accent;
        self
    }
    /// No fill until the pointer is over it: commands in a header or a toolbar.
    pub fn subtle(mut self) -> Self {
        self.fill = Fill::Subtle;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Held or switched on: a fill and an accent line. With an arrow, that points up instead.
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
    /// Opens a menu.
    pub fn chevron(mut self) -> Self {
        self.chevron = true;
        self
    }
    /// Only the icon; the text becomes its tooltip and its name for screen readers.
    pub fn icon_only(mut self, only: bool) -> Self {
        self.icon_only = only;
        self
    }
    /// What its tooltip says. With `icon_only` it goes under the name, in the same box.
    pub fn tip(mut self, tip: &'a str) -> Self {
        self.tip = tip;
        self
    }
    pub fn min_width(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }
    /// Its icon and text start at the left, so they stay put when the text changes.
    pub fn left(mut self) -> Self {
        self.left = true;
        self
    }
    /// Its tooltip opens over it: a plugin's own window under it would hide it.
    pub fn tip_up(mut self, up: bool) -> Self {
        self.tip_up = up;
        self
    }
    /// Quieter words after its text, in a slot this wide: nothing moves when they change.
    pub fn note(mut self, note: &'a str, width: f32) -> Self {
        (self.note, self.note_w) = (note, width);
        self
    }
    /// For a button joined to another one: no round corners there.
    pub fn corners(mut self, corners: CornerRadius) -> Self {
        self.corners = corners;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let p = pal(ui);
        let enabled = self.enabled && ui.is_enabled();
        let galley = (!self.icon_only).then(|| {
            ui.painter().layout_no_wrap(self.text.into(), FontId::proportional(14.0), Color32::PLACEHOLDER)
        });
        let icon_w = if self.icon.is_empty() { 0.0 } else { 16.0 };
        let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
        let gap = if icon_w > 0.0 && text_w > 0.0 { 8.0 } else { 0.0 };
        let chevron_w = if self.chevron { 20.0 } else { 0.0 };
        let note_w = if self.note_w > 0.0 { 8.0 + self.note_w } else { 0.0 };
        let content = icon_w + gap + text_w + note_w + chevron_w;
        let width = if self.icon_only { 36.0 + chevron_w } else { content + 24.0 }.max(self.min_width);
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), sense);
        resp.widget_info(|| WidgetInfo::selected(Role::Button, enabled, self.on, self.text));
        if ui.is_rect_visible(rect) {
            let (hot, down) = (enabled && resp.hovered(), enabled && resp.is_pointer_button_down_on());
            let painter = ui.painter();
            let mut text = if enabled { p.text } else { p.text4 };
            match self.fill {
                Fill::Accent => {
                    let shade = if !enabled { 0.3 } else if down { 0.8 } else if hot { 0.9 } else { 1.0 };
                    painter.rect_filled(rect, self.corners, p.accent.gamma_multiply(shade));
                    text = if enabled { p.on_accent } else { p.text2 };
                }
                Fill::Standard => {
                    let fill = if down { p.control_pressed } else if hot || self.on { p.control_hover } else { p.control };
                    painter.rect(rect, self.corners, fill, Stroke::new(1.0, p.control_stroke), StrokeKind::Inside);
                    if !down {
                        painter.hline(rect.x_range().shrink(3.0), rect.bottom() - 0.5, Stroke::new(1.0, p.control_edge));
                    }
                }
                Fill::Subtle => {
                    let fill = if down { p.subtle_pressed } else if hot || self.on { p.subtle } else { Color32::TRANSPARENT };
                    painter.rect_filled(rect, self.corners, fill);
                }
            }
            let mut x = if self.left { rect.left() + 12.0 } else { rect.center().x - content / 2.0 };
            let y = rect.center().y;
            if icon_w > 0.0 {
                painter.text(Pos2::new(x + 8.0, y), Align2::CENTER_CENTER, self.icon, icon_font(16.0), text);
                x += icon_w + gap;
            }
            if let Some(g) = galley {
                painter.galley(Pos2::new(x, y - g.size().y / 2.0), g, text);
                x += text_w;
            }
            if note_w > 0.0 {
                let slot = Rect::from_min_size(Pos2::new(x + 8.0, rect.top()), Vec2::new(self.note_w, rect.height()));
                line_at(ui, slot, Align2::LEFT_CENTER, self.note, FontId::proportional(12.0), if enabled { p.text2 } else { text });
                x += note_w;
            }
            if self.chevron {
                let color = if enabled && self.fill != Fill::Accent { p.text2 } else { text };
                let arrow = if self.on { icon::CHEVRON_UP } else { icon::CHEVRON_DOWN };
                painter.text(Pos2::new(x + 14.0, y), Align2::CENTER_CENTER, arrow, icon_font(10.0), color);
            }
            if self.on && !self.chevron {
                picked_line(ui, rect);
            }
        }
        // Also when it's out of view: that is what brings it back in.
        focus_ring(ui, &resp, 4.0);
        spot(ui, self.text, rect);
        let name = if self.icon_only { self.text } else { "" };
        // Not while it is pressed or held: it would hide what the press does.
        if name.is_empty() && self.tip.is_empty() || ui.input(|i| i.pointer.any_down()) {
            return resp;
        }
        let says = |ui: &mut Ui| {
            ui.set_max_width(ui.spacing().tooltip_width);
            ui.spacing_mut().item_spacing.y = 2.0;
            for text in [name, self.tip].into_iter().filter(|t| !t.is_empty()) {
                ui.label(text);
            }
        };
        for mut tip in [egui::Tooltip::for_enabled(&resp), egui::Tooltip::for_disabled(&resp)] {
            if self.tip_up {
                tip.popup = tip.popup.align(egui::RectAlign::TOP_START);
            }
            tip.show(says);
        }
        resp
    }
}

/// A frequency, in as few characters as say it well.
pub fn hz(f: f32) -> String {
    match f {
        ..1000.0 => format!("{f:.0} Hz"),
        ..9995.0 => format!("{:.2} kHz", f / 1000.0),
        _ => format!("{:.1} kHz", f / 1000.0),
    }
}

pub fn button(ui: &mut Ui, enabled: bool, text: impl AsRef<str>) -> Response {
    Btn::new(text.as_ref()).enabled(enabled).show(ui)
}

pub fn accent_button(ui: &mut Ui, enabled: bool, text: impl AsRef<str>) -> Response {
    Btn::new(text.as_ref()).accent().enabled(enabled).show(ui)
}

pub fn icon_button(ui: &mut Ui, enabled: bool, icon: &str, text: &str) -> Response {
    Btn::new(text).icon(icon).enabled(enabled).show(ui)
}

/// A button that works while it is held down. True while it is.
pub fn hold_button(ui: &mut Ui, btn: Btn, tip: &str) -> bool {
    // It is drawn before this frame's press is known.
    let was = was_held(ui, ui.next_auto_id());
    let name = btn.text;
    let resp = btn.on(was).tip(tip).show(ui);
    spot(ui, name, resp.rect);
    held(ui, &resp)
}

/// Whether something that works while it is held is held: from the press until the button comes up,
/// wherever the pointer went meanwhile (egui lets go of a click after a moment), or by Space.
pub fn held(ui: &Ui, resp: &Response) -> bool {
    let (down, space) = ui.input(|i| (i.pointer.primary_down(), i.key_down(egui::Key::Space)));
    let pressed = down && (resp.is_pointer_button_down_on() || was_held(ui, resp.id));
    let held = resp.sense.senses_click() && (pressed || space && resp.has_focus());
    if held {
        let now = ui.ctx().cumulative_pass_nr();
        ui.data_mut(|d| d.insert_temp(resp.id.with("held"), now));
    }
    held
}

fn was_held(ui: &Ui, id: egui::Id) -> bool {
    ui.data(|d| d.get_temp::<u64>(id.with("held"))).is_some_and(|at| at + 1 >= ui.ctx().cumulative_pass_nr())
}

/// The title bar's minimise (0), maximise (1) and close (2): 46 wide, as tall as the bar.
pub fn caption_button(ui: &mut Ui, kind: u8, maximized: bool, height: f32) -> Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0, height), Sense::click());
    let (glyph, name) = match (kind, maximized) {
        (0, _) => (icon::WIN_MIN, "Minimise"),
        (1, false) => (icon::WIN_MAX, "Maximise"),
        (1, true) => (icon::WIN_RESTORE, "Restore"),
        _ => (icon::WIN_CLOSE, "Close"),
    };
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let (fill, fg) = match (kind, resp.hovered()) {
        (2, true) => (Color32::from_rgb(0xc4, 0x2b, 0x1c), Color32::WHITE),
        (_, true) => (p.subtle, p.text),
        (_, false) => (Color32::TRANSPARENT, p.text),
    };
    ui.painter().rect_filled(rect, 0.0, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icon_font(10.0), fg);
    focus_ring(ui, &resp, 0.0);
    resp
}

/// A value: its name left, the value right (click it to type), the slider under both. Drag, wheel,
/// arrow keys; Shift drags fine, a double click goes back to the default. The fill starts at zero
/// for a range around zero.
#[must_use]
pub struct Slider<'a> {
    label: &'a str,
    value: &'a mut f32,
    min: f32,
    max: f32,
    step: f32,
    default: f32,
    unit: &'a str,
    log: bool,
    bipolar: bool,
    percent: bool,
    decimals: usize,
    width: f32,
    top: Option<&'a str>,
}

impl<'a> Slider<'a> {
    pub fn new(label: &'a str, value: &'a mut f32, min: f32, max: f32, step: f32, default: f32, unit: &'a str) -> Self {
        Self {
            label,
            value,
            min,
            max,
            step,
            default,
            unit,
            log: false,
            bipolar: min < 0.0 && max > 0.0,
            percent: false,
            decimals: if step < 1.0 { 1 } else { 0 },
            width: f32::INFINITY,
            top: None,
        }
    }

    /// What the highest value is called, like "No limit".
    pub fn top(mut self, text: &'a str) -> Self {
        self.top = Some(text);
        self
    }

    pub fn log(mut self) -> Self {
        self.log = true;
        self
    }

    /// 0 to 1 shown as 0% to 100%.
    pub fn percent(mut self) -> Self {
        self.percent = true;
        self.bipolar = false;
        self
    }

    pub fn decimals(mut self, d: usize) -> Self {
        self.decimals = d;
        self
    }

    /// Narrower than the room there is.
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    /// The value as it reads next to the slider.
    pub fn text(&self) -> String {
        self.format(*self.value)
    }

    fn format(&self, v: f32) -> String {
        if v >= self.max && let Some(top) = self.top {
            return top.into();
        }
        if self.percent {
            return format!("{:.0}%", (v * 100.0).round());
        }
        if self.unit == "Hz" {
            return hz(v);
        }
        let d = self.decimals;
        let abs = v.abs();
        let num = format!("{abs:.d$}");
        let sign = match v {
            _ if num.bytes().all(|c| b"0.".contains(&c)) => "",
            ..0.0 => "−",
            _ if self.bipolar => "+",
            _ => "",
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

    /// What someone typed, in this slider's unit: "-12", "1.2k", "1,250", "35%", "4:1", "0.2 s".
    fn parse(&self, text: &str) -> Option<f32> {
        let t = text.trim().to_lowercase().replace('−', "-");
        let t = t.trim_start_matches('q').trim_start();
        if t.starts_with('∞') || t.starts_with("inf") {
            return Some(self.max);
        }
        let end = t.find(|c: char| !(c.is_ascii_digit() || "+-.,e".contains(c))).unwrap_or(t.len());
        let (num, unit) = (&t[..end], t[end..].trim_start());
        // "1,250" is over a thousand where the slider goes that far, any other comma a decimal point.
        let thousands = self.max >= 1000.0
            && !unit.starts_with('k')
            && num.split_once(',').is_some_and(|(whole, rest)| !["", "0"].contains(&whole) && rest.len() == 3 && !rest.contains('.'));
        let v: f32 = num.replace(',', if thousands { "" } else { "." }).parse().ok()?;
        let k = if unit.starts_with('k') || self.unit == "ms" && unit.starts_with('s') { 1000.0 } else { 1.0 };
        let v = if self.percent { v / 100.0 } else { v * k };
        v.is_finite().then(|| v.clamp(self.min, self.max))
    }

    /// The value's text; a click turns it into a text box. True if a typed value came in: it counts
    /// while it is typed, so leaving the page keeps it.
    fn value_text(&mut self, ui: &mut Ui, id: egui::Id, rect: Rect, align: Align2, size: f32, color: Color32) -> bool {
        let id = id.with("typing");
        let pass = ui.ctx().cumulative_pass_nr();
        // What is in the box, the value from before and when the box was painted: not a pass ago,
        // then its page was left with it open.
        let typing = ui.data(|d| d.get_temp::<(String, f32, u64)>(id)).filter(|t| t.2 + 1 >= pass);
        let Some((mut text, old, _)) = typing else {
            let galley = one_line(ui, self.text(), FontId::proportional(size), Color32::PLACEHOLDER, rect.width());
            let at = align.align_size_within_rect(galley.size(), rect);
            let resp = ui.interact(at.expand2(Vec2::new(6.0, 1.0)).intersect(rect.expand(6.0)), id, Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), format!("Type {}", self.label)));
            if resp.hovered() {
                ui.painter().rect_filled(resp.rect, 4.0, pal(ui).subtle);
            }
            ui.painter().galley(at.min, galley, if resp.hovered() { pal(ui).text } else { color });
            focus_ring(ui, &resp, 4.0);
            if resp.on_hover_cursor(egui::CursorIcon::Text).on_hover_text("Click to type a value").clicked() {
                ui.data_mut(|d| d.insert_temp(id, (self.text(), *self.value, pass)));
            }
            return false;
        };
        let left = if align == Align2::RIGHT_CENTER { rect.right() - 84.0 } else { rect.left() };
        let box_rect = rect.with_min_x(left).expand2(Vec2::new(0.0, 2.0));
        let p = pal(ui);
        ui.painter().rect(box_rect, 4.0, p.graph, Stroke::new(1.0, p.control_stroke), StrokeKind::Inside);
        ui.painter().hline(box_rect.x_range().shrink(2.0), box_rect.bottom() - 1.0, Stroke::new(2.0, p.accent));
        let edit = egui::TextEdit::singleline(&mut text)
            .id(id.with("box"))
            .align(align)
            .font(FontId::proportional(size))
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(6, 2)))
            .desired_width(box_rect.width() - 12.0);
        // In a place of its own, or what follows moves. egui makes a field as tall as a button.
        let mut place = ui.new_child(egui::UiBuilder::new().max_rect(box_rect));
        place.spacing_mut().interact_size.y = box_rect.height();
        let r = place.put(box_rect, edit);
        if !r.has_focus() && !r.lost_focus() {
            r.request_focus();
            let mut state = egui::TextEdit::load_state(ui.ctx(), r.id).unwrap_or_default();
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), r.id);
        }
        let before = *self.value;
        // Left as it was it stays exact: the text is rounded.
        if r.changed() && let Some(v) = self.parse(&text) {
            *self.value = v;
        }
        if r.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                *self.value = old;
            }
            ui.data_mut(|d| d.remove::<(String, f32, u64)>(id));
        } else {
            ui.data_mut(|d| d.insert_temp(id, (text, old, pass)));
        }
        *self.value != before
    }

    /// Pointer, wheel and keys on the slider's track. True if the value changed.
    fn moved(&mut self, ui: &Ui, resp: &Response, vertical: bool) -> bool {
        let before = *self.value;
        let rect = resp.rect;
        let grab = resp.id.with("grab");
        if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()) && let Some(pos) = resp.interact_pointer_pos() {
            // The arrow keys go on from where the mouse left it.
            if !resp.has_focus() {
                resp.request_focus();
            }
            let at = match vertical {
                true => (rect.bottom() - 10.0 - pos.y) / (rect.height() - 20.0).max(1.0),
                false => (pos.x - rect.left() - 10.0) / (rect.width() - 20.0).max(1.0),
            };
            // Where the pointer was, and where the slider is. A press on the thumb keeps it there,
            // one beside it brings it to the pointer.
            let now = self.to_norm(*self.value);
            let span = if vertical { rect.height() } else { rect.width() } - 20.0;
            let start = if (at - now).abs() * span <= 10.0 { now } else { at };
            let (was, place) = ui.data(|d| d.get_temp::<(f32, f32)>(grab)).unwrap_or((at, start));
            let fine = if ui.input(|i| i.modifiers.shift) { 0.1 } else { 1.0 };
            let place_now = place + (at - was) * fine;
            ui.data_mut(|d| d.insert_temp(grab, (at, place_now)));
            if place_now != now {
                *self.value = self.from_norm(place_now);
            }
        } else {
            ui.data_mut(|d| d.remove::<(f32, f32)>(grab));
        }
        if resp.double_clicked() {
            *self.value = self.default.clamp(self.min, self.max);
        }
        if resp.has_focus() {
            let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, filter));
            use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, End, Home};
            let count = |a, b| ui.input(|i| i.num_presses(a) + i.num_presses(b)) as f32;
            let steps = count(ArrowUp, ArrowRight) - count(ArrowDown, ArrowLeft);
            if steps != 0.0 {
                self.nudge(steps);
            }
            if ui.input(|i| i.key_pressed(Home)) {
                *self.value = self.min;
            }
            if ui.input(|i| i.key_pressed(End)) {
                *self.value = self.max;
            }
        }
        self.wheel(ui, resp.id, resp.hovered());
        *self.value != before
    }

    /// The wheel belongs to the page until the pointer itself moved over this control, so a page that
    /// scrolls by under the pointer changes no setting.
    fn wheel(&mut self, ui: &Ui, id: egui::Id, hovered: bool) {
        let wheel = egui::Id::unique("wheel slider");
        if !hovered {
            return;
        }
        if ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
            ui.data_mut(|d| d.insert_temp(wheel, id));
        }
        let turned = ui.input(|i| i.smooth_scroll_delta().y);
        if turned != 0.0 && ui.data(|d| d.get_temp(wheel)) == Some(id) {
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
            let notch = id.with("notch");
            let sum = ui.data(|d| d.get_temp::<f32>(notch)).unwrap_or(0.0) + turned / 20.0;
            self.nudge(sum.trunc());
            ui.data_mut(|d| d.insert_temp(notch, sum.fract()));
        }
    }

    fn paint_track(&self, ui: &Ui, resp: &Response, vertical: bool, hot: bool) {
        let p = pal(ui);
        let rect = resp.rect;
        let (on, off) = match ui.is_enabled() {
            true => (if hot { p.accent } else { p.text2 }, p.text4),
            false => (p.text4, p.track),
        };
        let place = |t: f32| match vertical {
            true => Pos2::new(rect.center().x, egui::lerp((rect.bottom() - 10.0)..=(rect.top() + 10.0), t)),
            false => Pos2::new(egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t), rect.center().y),
        };
        let t = self.to_norm(*self.value);
        let zero = if self.bipolar { self.to_norm(0.0) } else { 0.0 };
        let thumb = place(t);
        let painter = ui.painter();
        // Two pieces beside the thumb, not one under it: the colours are see-through.
        let gap = if vertical { Vec2::new(0.0, -10.0) } else { Vec2::new(10.0, 0.0) };
        // From a up to b; with the thumb at an end there is no room for that piece.
        let bar = |a: Pos2, b: Pos2, color: Color32| {
            if (b - a).dot(gap) > 0.0 {
                painter.rect_filled(Rect::from_two_pos(a, b).expand(2.0), 2.0, color);
            }
        };
        let ends = if vertical { (Pos2::new(rect.center().x, rect.bottom() - 2.0), Pos2::new(rect.center().x, rect.top() + 2.0)) } else { (Pos2::new(rect.left() + 2.0, rect.center().y), Pos2::new(rect.right() - 2.0, rect.center().y)) };
        bar(ends.0, thumb - gap, off);
        bar(thumb + gap, ends.1, off);
        let from = if self.bipolar { place(zero) } else { ends.0 };
        if t > zero {
            bar(from, thumb - gap, on);
        } else {
            bar(thumb + gap, from, on);
        }
        let down = resp.is_pointer_button_down_on();
        let ring = Stroke::new(1.0, if ui.visuals().dark_mode { Color32::from_black_alpha(46) } else { p.control_edge });
        painter.circle(thumb, 10.0, p.thumb, ring);
        painter.circle_filled(thumb, if down { 5.0 } else if resp.hovered() { 7.0 } else { 5.5 }, on);
        focus_ring(ui, resp, 4.0);
    }

    fn sense(ui: &Ui) -> Sense {
        if ui.is_enabled() { Sense::click_and_drag() } else { Sense::hover() }
    }

    pub fn show(mut self, ui: &mut Ui) -> Response {
        let p = pal(ui);
        let width = ui.available_width().min(self.width);
        let (block, _) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::hover());
        let id = ui.scope_id().with(("slider", self.label));
        let mut resp = ui.interact(block.with_min_y(block.top() + 24.0), id, Self::sense(ui));
        let mut changed = self.moved(ui, &resp, false);

        let line = Rect::from_min_size(block.min, Vec2::new(width, 20.0));
        let text = if ui.is_enabled() { p.text } else { p.text4 };
        // The value keeps its width whatever it is, so the name never moves or shrinks.
        let value_w = if width < 150.0 { 58.0 } else { 76.0 };
        let name = line.with_max_x(line.right() - value_w);
        line_at(ui, name, Align2::LEFT_CENTER, self.label, FontId::proportional(14.0), text);
        changed |= self.value_text(ui, id, line.with_min_x(line.right() - value_w), Align2::RIGHT_CENTER, 14.0, text);

        self.announce(ui, &resp);
        let hot = ui.is_enabled() && (resp.is_pointer_button_down_on() || ui.rect_contains_pointer(block) && !ui.input(|i| i.pointer.any_down()));
        self.paint_track(ui, &resp, false, hot);
        spot(ui, self.label, block);
        if changed {
            resp.mark_changed();
        }
        resp
    }

    /// Standing up, for a row of them: the name over it, the value under it.
    pub fn vertical(mut self, ui: &mut Ui) -> Response {
        let p = pal(ui);
        let width = ui.available_width().min(self.width).min(72.0);
        let (block, _) = ui.allocate_exact_size(Vec2::new(width, 20.0 + 112.0 + 20.0), Sense::hover());
        let id = ui.scope_id().with(("slider", self.label));
        let track = Rect::from_center_size(block.center(), Vec2::new(20.0, 112.0));
        let mut resp = ui.interact(track, id, Self::sense(ui));
        let mut changed = self.moved(ui, &resp, true);
        let text = if ui.is_enabled() { p.text2 } else { p.text4 };
        line_at(ui, block.with_max_y(track.top()), Align2::CENTER_CENTER, self.label, FontId::proportional(12.0), text);
        changed |= self.value_text(ui, id, block.with_min_y(track.bottom()), Align2::CENTER_CENTER, 12.0, text);
        self.announce(ui, &resp);
        let hot = ui.is_enabled() && (resp.is_pointer_button_down_on() || resp.hovered());
        self.paint_track(ui, &resp, true, hot);
        spot(ui, self.label, block);
        if changed {
            resp.mark_changed();
        }
        resp
    }

    /// Only the track, for a bar that names the value itself.
    pub fn bare(mut self, ui: &mut Ui) -> Response {
        let width = ui.available_width().min(self.width);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::hover());
        let mut resp = ui.interact(rect, ui.scope_id().with(("slider", self.label)), Self::sense(ui));
        let changed = self.moved(ui, &resp, false);
        self.announce(ui, &resp);
        let hot = resp.hovered() || resp.is_pointer_button_down_on();
        self.paint_track(ui, &resp, false, hot);
        spot(ui, self.label, rect);
        if changed {
            resp.mark_changed();
        }
        resp
    }

    /// A number box: the value in a field. Click to type, the wheel steps it, a right click resets it.
    pub fn number_box(mut self, ui: &mut Ui) -> Response {
        let p = pal(ui);
        let width = ui.available_width().min(self.width).min(120.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::hover());
        let id = ui.scope_id().with(("number", self.label));
        let steps = rect.with_min_x(rect.right() - 24.0);
        ui.painter().rect(rect, 4.0, p.control, Stroke::new(1.0, p.control_stroke), StrokeKind::Inside);
        ui.painter().hline(rect.x_range().shrink(3.0), rect.bottom() - 0.5, Stroke::new(1.0, p.strong));
        let before = *self.value;
        let mut resp = ui.interact(rect, id, Sense::hover());
        for (i, (glyph, name)) in [(icon::CHEVRON_UP, "more"), (icon::CHEVRON_DOWN, "less")].into_iter().enumerate() {
            let half = Rect::from_min_size(steps.min + Vec2::new(0.0, 16.0 * i as f32), Vec2::new(24.0, 16.0));
            let r = ui.interact(half, id.with(i), Sense::click());
            r.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), format!("{} {name}", self.label)));
            if r.hovered() {
                ui.painter().rect_filled(half.shrink(1.0), 3.0, p.subtle);
            }
            ui.painter().text(half.center(), Align2::CENTER_CENTER, glyph, icon_font(8.0), p.text2);
            focus_ring(ui, &r, 3.0);
            if r.clicked() {
                self.nudge(if i == 0 { 1.0 } else { -1.0 });
            }
        }
        let over = ui.is_enabled() && resp.contains_pointer();
        self.wheel(ui, id, over);
        if over && ui.input(|i| i.pointer.secondary_clicked()) {
            *self.value = self.default.clamp(self.min, self.max);
        }
        let field = Rect::from_min_max(rect.min + Vec2::new(10.0, 6.0), Pos2::new(steps.left() - 2.0, rect.bottom() - 6.0));
        let text = if ui.is_enabled() { p.text } else { p.text4 };
        self.value_text(ui, id, field, Align2::LEFT_CENTER, 14.0, text);
        self.announce(ui, &resp);
        spot(ui, self.label, rect);
        if *self.value != before {
            resp.mark_changed();
        }
        resp
    }

    fn announce(&self, ui: &Ui, resp: &Response) {
        let (value, text) = (*self.value as f64, self.text());
        resp.widget_info(|| WidgetInfo::slider(ui.is_enabled(), value, format!("{}, {text}", self.label)));
    }
}

/// Card with padding; its height follows its content.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_with(ui, Margin { left: 20, right: 20, top: 12, bottom: 14 }, add)
}

pub fn card_with<R>(ui: &mut Ui, margin: Margin, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(4)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui)
        })
        .inner
}

/// Heading of a column or a group: semibold body text.
pub fn heading(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
    line_at(ui, rect, Align2::LEFT_CENTER, text, semibold(14.0), pal(ui).text);
    spot(ui, text, rect);
}

/// One card with columns, each with its heading ("" for none). They wrap into fewer columns when
/// one would get narrower than min_width; add paints column i.
pub fn columns(ui: &mut Ui, titles: &[&str], min_width: f32, add: impl FnMut(&mut Ui, usize)) {
    card_with(ui, COLUMNS, |ui| bare_columns(ui, titles, min_width, add));
}

const COLUMNS: Margin = Margin { left: 20, right: 20, top: 12, bottom: 12 };

/// A card whose parts go from edge to edge: [padded_columns], then a [more_row].
pub fn sheet<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_with(ui, Margin::ZERO, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui)
    })
}

pub fn padded_columns(ui: &mut Ui, titles: &[&str], min_width: f32, add: impl FnMut(&mut Ui, usize)) {
    egui::Frame::new().inner_margin(COLUMNS).show(ui, |ui| bare_columns(ui, titles, min_width, add));
}

/// The columns without the card, for inside one ("More").
pub fn bare_columns(ui: &mut Ui, titles: &[&str], min_width: f32, mut add: impl FnMut(&mut Ui, usize)) {
    let gap = if ui.available_width() < 760.0 { 24.0 } else { 32.0 };
    let width = ui.available_width();
    let fit = (((width + gap) / (min_width + gap)) as usize).clamp(1, titles.len().max(1));
    // Two rows of two look better than three and one.
    let fit = if fit < titles.len() && titles.len().is_multiple_of(2) && fit > 1 && !fit.is_multiple_of(2) { fit - 1 } else { fit };
    let col = (width - gap * (fit - 1) as f32) / fit as f32;
    let mut top = ui.cursor().top();
    for (row, titles_row) in titles.chunks(fit).enumerate() {
        let mut bottom = top;
        for (k, title) in titles_row.iter().enumerate() {
            let at = Pos2::new(ui.min_rect().left() + (col + gap) * k as f32, top);
            let place = Rect::from_min_size(at, Vec2::new(col, f32::INFINITY));
            let i = row * fit + k;
            let used = ui.scope_builder(egui::UiBuilder::new().id_salt(("column", i)).max_rect(place).layout(Layout::top_down(Align::Min)), |ui| {
                ui.set_width(col);
                ui.spacing_mut().item_spacing.y = 4.0;
                if !title.is_empty() {
                    heading(ui, title);
                }
                add(ui, i);
                ui.min_rect().bottom()
            });
            bottom = bottom.max(used.inner);
        }
        top = bottom + 16.0;
    }
    ui.advance_cursor_after_rect(Rect::from_min_max(ui.min_rect().min, Pos2::new(ui.min_rect().left() + width, top - 16.0)));
}

/// Label left, control right, on one line of a card.
pub fn row(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    let resp = ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 36.0), Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_height(36.0);
        control(ui);
        ui.add_space(8.0);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add(egui::Label::new(label).truncate());
        });
    });
    if !label.is_empty() {
        spot(ui, label, resp.response.rect);
    }
}

/// Icon, title and caption left, the control right: what a settings card and a group start with.
pub fn header(ui: &mut Ui, icon: &str, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    let resp = ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 42.0), Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_height(42.0);
        control(ui);
        ui.add_space(12.0);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if !icon.is_empty() {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(20.0, 20.0), Sense::hover());
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, icon_font(20.0), p.text);
                ui.add_space(12.0);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                // Centred against the control: a column starts at the top by itself.
                let wide = ui.available_width();
                let caption = ui.painter().layout(desc.into(), FontId::proportional(12.0), p.text2, wide);
                let height = 20.0 + if desc.is_empty() { 0.0 } else { caption.size().y };
                ui.add_space(((ui.available_height().max(42.0) - height) / 2.0).max(0.0));
                // A click on them belongs to the card.
                ui.add(egui::Label::new(title).truncate().selectable(false));
                if !desc.is_empty() {
                    ui.add(egui::Label::new(caption).selectable(false));
                }
            });
        });
    });
    spot(ui, title, resp.response.rect);
}

/// A settings card: icon, title, caption, and the control on the right.
pub fn setting(ui: &mut Ui, icon: &str, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    card_with(ui, Margin { left: 20, right: 16, top: 10, bottom: 10 }, |ui| header(ui, icon, title, desc, control));
}

/// A settings card with more under it, always open.
pub fn group<R>(ui: &mut Ui, icon: &str, title: &str, desc: &str, control: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> R {
    card_with(ui, Margin { left: 20, right: 16, top: 10, bottom: 12 }, |ui| {
        header(ui, icon, title, desc, control);
        body(ui)
    })
}

/// Where the folding parts that are open add up how high they are (an f32), for a page whose graph
/// takes what its controls leave.
pub fn folded_out() -> egui::Id {
    egui::Id::unique("folded out")
}

/// Whether this folding part is open, and the click or search that changes it.
fn folding<R>(ui: &mut Ui, id: egui::Id, clicked: bool, body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let mut open = ui.data_mut(|d| *d.get_temp_mut_or(id, false));
    if clicked {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    // The search looks in here too, and leaves it open if it found its control.
    let look = !open && still_looking(ui.ctx());
    let shown = (open || look).then(|| {
        let closed = ui.min_rect().height();
        let part = ui.scope(body);
        let more = ui.min_rect().height() - closed;
        ui.data_mut(|d| *d.get_temp_mut_or_default::<f32>(folded_out()) += more);
        if clicked {
            ui.scroll_to_rect(part.response.rect, None);
        }
        part.inner
    });
    if look && !still_looking(ui.ctx()) {
        ui.data_mut(|d| d.insert_temp(id, true));
    }
    shown
}

/// A settings card that opens: a click on it shows what is under it.
pub fn expander<R>(ui: &mut Ui, icon: &str, title: &str, desc: &str, control: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let id = ui.scope_id().with(("expander", title));
    card_with(ui, Margin { left: 20, right: 16, top: 10, bottom: 10 }, |ui| {
        let open = ui.data(|d| d.get_temp(id)).unwrap_or(false);
        // Where its header was the last time: asked for before the header, so its buttons come first.
        let head = id.with("head");
        let area = ui.data(|d| d.get_temp(head)).unwrap_or(Rect::NOTHING);
        let mut clicked = ui.interact(area, head, Sense::CLICK).clicked();
        header(ui, icon, title, desc, |ui| {
            let glyph = if open { icon::CHEVRON_UP } else { icon::CHEVRON_DOWN };
            let name = if open { "Show less" } else { "Show more" };
            clicked |= Btn::new(name).icon(glyph).subtle().icon_only(true).show(ui).clicked();
            control(ui);
        });
        let area = ui.min_rect().expand2(Vec2::new(16.0, 10.0));
        ui.data_mut(|d| d.insert_temp(head, area));
        folding(ui, id, clicked, |ui| {
            ui.add_space(8.0);
            body(ui)
        })
    })
}

/// The "More" row: what is behind it in a caption, a click opens it. For the bottom of a page.
pub fn more<R>(ui: &mut Ui, label: &str, about: &str, body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    card_with(ui, Margin::ZERO, |ui| more_row(ui, label, about, body))
}

/// The "More" row without its card, for the bottom of one.
pub fn more_row<R>(ui: &mut Ui, label: &str, about: &str, body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let id = ui.scope_id().with(("more", label));
    let p = pal(ui);
    let open = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), open, label));
    spot(ui, label, rect);
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, p.subtle);
    }
    if rect.top() > ui.min_rect().top() {
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p.divider));
    }
    let text = Rect::from_min_max(rect.min + Vec2::new(20.0, 0.0), rect.max - Vec2::new(44.0, 0.0));
    let name = line_at(ui, text, Align2::LEFT_CENTER, label, FontId::proportional(14.0), p.text);
    if !open {
        line_at(ui, text.with_min_x(name.right() + 12.0), Align2::LEFT_CENTER, about, FontId::proportional(12.0), p.text2);
    }
    let glyph = if open { icon::CHEVRON_UP } else { icon::CHEVRON_DOWN };
    ui.painter().text(rect.right_center() - Vec2::new(22.0, 0.0), Align2::CENTER_CENTER, glyph, icon_font(12.0), p.text2);
    focus_ring(ui, &resp, 4.0);
    folding(ui, id, resp.clicked(), |ui| {
        egui::Frame::new().inner_margin(Margin { left: 20, right: 20, top: 4, bottom: 14 }).show(ui, body).inner
    })
}

fn popup<'a>(anchor: &Response) -> egui::Popup<'a> {
    let style = anchor.ctx.global_style();
    egui::Popup::menu(anchor).gap(4.0).frame(egui::Frame::popup(&style).inner_margin(4))
}

/// A menu under a button: fill it with [menu_item]s, a click on one closes it.
pub fn menu<R>(anchor: &Response, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    popup(anchor).show(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui)
    }).map(|r| r.inner)
}

/// The same menu at the pointer after a right click.
pub fn context_menu<R>(anchor: &Response, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let style = anchor.ctx.global_style();
    let popup = egui::Popup::context_menu(anchor).frame(egui::Frame::popup(&style).inner_margin(4));
    popup.show(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui)
    }).map(|r| r.inner)
}

/// A flyout under a button, with controls: it stays open until a click outside or Escape.
pub fn flyout<R>(anchor: &Response, width: f32, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    flyout_at(anchor, egui::RectAlign::BOTTOM_START, width, add)
}

/// The same on another side of the button, when there is room.
pub fn flyout_at<R>(anchor: &Response, side: egui::RectAlign, width: f32, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    // Not a menu's stretched layout: a button would take clicks beside it.
    let popup = popup(anchor).align(side).width(width).layout(Layout::top_down(Align::Min)).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    popup.show(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui)
    }).map(|r| r.inner)
}

/// Answers under a text box while it keeps the focus. Whoever calls it closes it.
pub fn suggestions(anchor: &Response, width: f32, add: impl FnOnce(&mut Ui)) -> Option<Response> {
    let popup = popup(anchor).open(true).width(width).close_behavior(egui::PopupCloseBehavior::IgnoreClicks);
    popup.show(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    }).map(|r| r.response)
}

/// One line of a menu: icon ("" keeps its room empty when others have one: pass " "), text and,
/// on the right, its key or a note.
pub fn menu_item(ui: &mut Ui, enabled: bool, icon: &str, text: &str, note: &str) -> Response {
    item(ui, enabled, false, icon, text, note)
}

/// One line of a list to pick from; the picked one has the accent bar.
pub fn pick_item(ui: &mut Ui, picked: bool, text: &str) -> Response {
    item(ui, true, picked, "", text, "")
}

/// Both in one: what the other two are made of.
pub fn item(ui: &mut Ui, enabled: bool, picked: bool, icon: &str, text: &str, note: &str) -> Response {
    item_with(ui, enabled, picked, icon, text, note, 0.0)
}

/// The same with this much room free at the right, for buttons on the line.
pub fn item_with(ui: &mut Ui, enabled: bool, picked: bool, icon: &str, text: &str, note: &str, room: f32) -> Response {
    let p = pal(ui);
    let enabled = enabled && ui.is_enabled();
    let color = if enabled { p.text } else { p.text4 };
    let text_x = if icon.is_empty() { 12.0 } else { 40.0 };
    let note_color = if enabled { p.text2 } else { p.text4 };
    let note_g = ui.painter().layout_no_wrap(note.into(), FontId::proportional(12.0), note_color);
    let note_w = room + if note.is_empty() { 0.0 } else { note_g.size().x + 24.0 };
    let want = text_x + ui.painter().layout_no_wrap(text.into(), FontId::proportional(14.0), color).size().x + note_w + 16.0;
    // Never wider than the window. In a drop-down a longer name goes on in a second line.
    let width = if ui.is_sizing_pass() { want.min(ui.ctx().content_rect().width() - 64.0).max(168.0) } else { ui.available_width() };
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(14.0), color);
    let text_w = width - text_x - note_w - 12.0;
    job.wrap = if ui.style().wrap_mode == Some(egui::TextWrapMode::Wrap) {
        egui::text::TextWrapping { max_rows: 2, ..egui::text::TextWrapping::wrap_at_width(text_w) }
    } else {
        egui::text::TextWrapping::truncate_at_width(text_w)
    };
    let words = ui.painter().layout_job(job);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, words.size().y.max(20.0) + 16.0), sense);
    resp.widget_info(|| WidgetInfo::selected(Role::MenuItem, enabled, picked, text));
    let painter = ui.painter();
    if enabled && (resp.hovered() || resp.has_focus()) || picked {
        painter.rect_filled(rect.shrink2(Vec2::new(0.0, 1.0)), 4.0, p.subtle);
    }
    if picked {
        accent_bar(ui, rect);
    }
    if !icon.trim().is_empty() {
        painter.text(rect.left_center() + Vec2::new(20.0, 0.0), Align2::CENTER_CENTER, icon, icon_font(16.0), color);
    }
    let cut = words.elided;
    painter.galley(Align2::LEFT_CENTER.anchor_size(rect.left_center() + Vec2::new(text_x, 0.0), words.size()).min, words, color);
    painter.galley(Pos2::new(rect.right() - 12.0 - note_g.size().x, rect.center().y - note_g.size().y / 2.0), note_g, note_color);
    if cut { resp.on_hover_text(text) } else { resp }
}

/// The 3x16 accent bar at the left of a picked row.
pub fn accent_bar(ui: &Ui, rect: Rect) {
    let bar = Rect::from_center_size(rect.left_center() + Vec2::new(1.5, 0.0), Vec2::new(3.0, 16.0));
    ui.painter().rect_filled(bar, 1.5, pal(ui).accent);
}

pub fn menu_line(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(if ui.is_sizing_pass() { 0.0 } else { ui.available_width() }, 9.0), Sense::hover());
    ui.painter().hline(rect.x_range().expand(4.0), rect.center().y, Stroke::new(1.0, pal(ui).divider));
}

/// A drop-down: shows what is picked; add fills its list with [pick_item]s.
pub fn combo(ui: &mut Ui, name: &str, picked: &str, width: f32, add: impl FnOnce(&mut Ui)) -> Response {
    combo_after(ui, name, picked, width, 0.0, add)
}

/// The same with this much room before the text, for whoever calls it to draw in.
pub fn combo_after(ui: &mut Ui, name: &str, picked: &str, width: f32, room: f32, add: impl FnOnce(&mut Ui)) -> Response {
    let p = pal(ui);
    let width = width.min(ui.available_width());
    let sense = if ui.is_enabled() { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), sense);
    resp.widget_info(|| WidgetInfo::labeled(Role::ComboBox, ui.is_enabled(), format!("{name}: {picked}")));
    let fill = if resp.hovered() { p.control_hover } else { p.control };
    ui.painter().rect(rect, 4.0, fill, Stroke::new(1.0, p.control_stroke), StrokeKind::Inside);
    ui.painter().hline(rect.x_range().shrink(3.0), rect.bottom() - 0.5, Stroke::new(1.0, p.control_edge));
    let text = Rect::from_min_max(rect.min + Vec2::new(12.0 + room, 0.0), rect.max - Vec2::new(32.0, 0.0));
    let color = if ui.is_enabled() { p.text } else { p.text4 };
    let words = one_line(ui, picked, FontId::proportional(14.0), color, text.width());
    let cut = words.elided;
    ui.painter().galley(Align2::LEFT_CENTER.align_size_within_rect(words.size(), text).min, words, color);
    ui.painter().text(rect.right_center() - Vec2::new(17.0, 0.0), Align2::CENTER_CENTER, icon::CHEVRON_DOWN, icon_font(12.0), p.text2);
    focus_ring(ui, &resp, 4.0);
    spot(ui, name, rect);
    // As wide as the box: 4 on each side are the frame's.
    let list = popup(&resp).width(width - 8.0).show(|ui| {
        ui.set_min_width(width - 8.0);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, add);
    });
    if cut && list.is_none() { resp.on_hover_text(picked) } else { resp }
}

/// A line of text to type in, with a hint while it is empty.
pub fn text_box(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let p = pal(ui);
    let width = width.min(ui.available_width());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::hover());
    let id = ui.scope_id().with(("text box", hint));
    let focused = ui.memory(|m| m.has_focus(id));
    let fill = if focused { p.graph } else { p.control };
    ui.painter().rect(rect, 4.0, fill, Stroke::new(1.0, p.control_stroke), StrokeKind::Inside);
    let line = if focused { Stroke::new(2.0, p.accent) } else { Stroke::new(1.0, p.strong) };
    ui.painter().hline(rect.x_range().shrink(2.0), rect.bottom() - line.width / 2.0, line);
    let edit = egui::TextEdit::singleline(text)
        .id(id)
        .frame(egui::Frame::NONE)
        .hint_text(RichText::new(hint).color(p.text3))
        .align(Align2::LEFT_CENTER);
    ui.put(rect.shrink2(Vec2::new(11.0, 0.0)), edit)
}

/// A dialog over the smoked window: title, body, then one button per name side by side, the first
/// in accent. The number of the button pressed; Escape or a click outside is the last one. With
/// Cancel alone something is running: a click outside doesn't end it.
pub fn dialog(ctx: &egui::Context, id: &str, title: &str, buttons: &[&str], body: impl FnOnce(&mut Ui)) -> Option<usize> {
    dialog_when(ctx, id, title, buttons, |ui| {
        body(ui);
        true
    })
}

/// The same with a first button that only works when the body says so.
pub fn dialog_when(ctx: &egui::Context, id: &str, title: &str, buttons: &[&str], body: impl FnOnce(&mut Ui) -> bool) -> Option<usize> {
    dialog_sized(ctx, id, RichText::new(title).font(semibold(20.0)), buttons, 440.0, body)
}

/// The same as wide as `width`, where the window has room for that.
pub fn dialog_sized(ctx: &egui::Context, id: &str, title: RichText, buttons: &[&str], width: f32, body: impl FnOnce(&mut Ui) -> bool) -> Option<usize> {
    let p = pal_ctx(ctx);
    let width = width.min(ctx.content_rect().width() - 32.0);
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(0).corner_radius(8);
    let modal = egui::Modal::new(egui::Id::unique(id)).backdrop_color(Color32::from_black_alpha(102)).frame(frame);
    // Opened with the keyboard, the dialog takes it over, and [after_dialogs] gives it back.
    let opens = !ctx.memory(|m| m.areas().visible_last_frame(&modal.area.layer()));
    let from = ctx.memory(|m| m.focused()).filter(|&id| opens && ctx.data(|d| d.get_temp(egui::Id::unique(RING))) == Some((id, false)));
    if let Some(from) = from {
        ctx.data_mut(|d| _ = d.get_temp_mut_or(egui::Id::unique(BEFORE), from));
        ctx.memory_mut(|m| m.surrender_focus(from));
    }
    let shown = modal.show(ctx, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        let ready = egui::Frame::new().inner_margin(24).show(ui, |ui| {
            ui.set_width(width - 48.0);
            // A screen reader says it, also when it changes.
            let title = ui.label(title);
            ctx.accesskit_node_builder(title.id, |n| n.set_live(egui::accesskit::Live::Polite));
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            body(ui)
        }).inner;
        let foot = egui::Frame::new().fill(p.mica).inner_margin(24).corner_radius(CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 });
        foot.show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let all = width - 48.0;
            let mut each = (all - 8.0 * (buttons.len() as f32 - 1.0)) / buttons.len() as f32;
            let mut layout = Layout::left_to_right(Align::Center);
            // One under the other when a name is too long for its place in the row.
            if buttons.iter().any(|b| one_line(ui, *b, FontId::proportional(14.0), p.text, f32::INFINITY).size().x + 24.0 > each) {
                (each, layout) = (all, Layout::top_down(Align::Min));
                ui.spacing_mut().item_spacing.y = 8.0;
            }
            ui.allocate_ui_with_layout(Vec2::new(all, 32.0), layout, |ui| {
                let mut pressed = None;
                for (i, text) in buttons.iter().enumerate() {
                    let btn = Btn::new(text).min_width(each).enabled(i > 0 || ready);
                    let resp = if i == 0 && buttons.len() > 1 { btn.accent() } else { btn }.show(ui);
                    if resp.clicked() {
                        pressed = Some(i);
                    }
                    // The last one changes nothing, unless the body has something to type in.
                    if from.is_some() && i + 1 == buttons.len() && ui.memory(|m| m.focused().is_none()) {
                        resp.request_focus();
                    }
                }
                pressed
            }).inner
        }).inner
    });
    let missed = buttons.len() == 1 && shown.backdrop_response.clicked();
    let left = (!missed && shown.should_close()).then(|| buttons.len() - 1);
    shown.inner.or(left)
}

/// The control that had the keyboard before a dialog.
const BEFORE: &str = "before the dialog";

/// Once no dialog is open any more, the keyboard is back where it was.
pub fn after_dialogs(ctx: &egui::Context) {
    if ctx.memory(|m| m.top_modal_layer()).is_none()
        && let Some(id) = ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::unique(BEFORE)))
    {
        ctx.data_mut(|d| d.remove::<egui::Id>(egui::Id::unique(BEFORE)));
        if ctx.memory(|m| m.focused()).is_none() {
            ctx.memory_mut(|m| m.request_focus(id));
            // Not scrolled to: what the dialog left behind may have to come into view now.
            ctx.data_mut(|d| d.insert_temp(egui::Id::unique(RING), (id, false)));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Severity {
    Info,
    Good,
    Warning,
    Critical,
}

/// A message across the page: what is wrong, why, and its buttons. True when it was dismissed.
pub fn info_bar(ui: &mut Ui, severity: Severity, title: &str, desc: &str, can_dismiss: bool, buttons: impl FnOnce(&mut Ui)) -> bool {
    let p = pal(ui);
    let (fill, color, glyph) = match severity {
        Severity::Info => (p.card, p.accent, icon::INFO),
        Severity::Good => (p.good_bg, p.good, icon::CHECK),
        Severity::Warning => (p.warn_bg, p.warn, icon::WARNING),
        Severity::Critical => (p.danger_bg, p.danger, icon::ERROR),
    };
    let mut dismissed = false;
    let frame = egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, p.card_stroke)).corner_radius(4);
    frame.inner_margin(Margin { left: 16, right: 8, top: 7, bottom: 7 }).show(ui, |ui| {
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
            if can_dismiss {
                dismissed = Btn::new("Hide until Tacet restarts").icon(icon::CLOSE).subtle().icon_only(true).show(ui).clicked();
            }
            buttons(ui);
            ui.add_space(8.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_height(32.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icon_font(16.0), color);
                ui.add_space(4.0);
                let mut job = egui::text::LayoutJob::default();
                job.append(title, 0.0, egui::TextFormat::simple(semibold(14.0), p.text));
                job.append(desc, if title.is_empty() { 0.0 } else { 8.0 }, egui::TextFormat::simple(FontId::proportional(14.0), p.text));
                let says = if title.is_empty() { desc.into() } else { format!("{title}. {desc}") };
                let resp = ui.add(egui::Label::new(job).wrap());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &says));
                ui.accesskit_node_builder(resp.id, |n| n.set_live(egui::accesskit::Live::Polite));
            });
        });
    });
    dismissed
}

/// How a legend marks one thing in a graph.
#[derive(Clone, Copy, PartialEq)]
pub enum Mark {
    Fill,
    Line,
    Dash,
}

/// What the colours in a graph mean: 12 px, marks before the words.
pub fn legend(ui: &mut Ui, keys: &[(Mark, Color32, &str)]) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 18.0; // or the row is as tall as a button
        ui.horizontal_wrapped(|ui| legend_keys(ui, keys));
    });
}

fn legend_keys(ui: &mut Ui, keys: &[(Mark, Color32, &str)]) {
    ui.spacing_mut().item_spacing = Vec2::new(16.0, 2.0);
    for &(mark, color, text) in keys {
        let galley = ui.painter().layout_no_wrap(text.into(), FontId::proportional(12.0), pal(ui).text2);
        let mark_w = if mark == Mark::Fill { 10.0 } else { 14.0 };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(mark_w + 8.0 + galley.size().x, 18.0), Sense::hover());
        let y = rect.center().y;
        let painter = ui.painter();
        let line = [Pos2::new(rect.left(), y), Pos2::new(rect.left() + mark_w, y)];
        match mark {
            Mark::Fill => { painter.rect_filled(Rect::from_center_size(Pos2::new(rect.left() + 5.0, y), Vec2::splat(10.0)), 2.0, color); }
            Mark::Line => { painter.line_segment(line, Stroke::new(2.0, color)); }
            Mark::Dash => { painter.extend(egui::Shape::dashed_line(&line, Stroke::new(1.5, color), 4.0, 3.0)); }
        }
        painter.galley(Pos2::new(rect.left() + mark_w + 8.0, y - galley.size().y / 2.0), galley, pal(ui).text2);
    }
}

/// Where a level sits on a meter that goes from -60 to 0 dB.
pub fn meter_at(db: f32) -> f32 {
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Where the voice you send should peak, dB.
pub const GOOD: (f32, f32) = (-20.0, -6.0);

/// A level meter from -60 to 0 dB. A zone (see [GOOD]) shows in the track; over it the fill turns
/// to the warning colour.
pub fn meter(ui: &Ui, rect: Rect, db: f32, zone: Option<(f32, f32)>) {
    let p = pal(ui);
    let r = rect.height() / 2.0;
    let painter = ui.painter();
    let x = |db: f32| egui::lerp(rect.x_range(), meter_at(db));
    painter.rect_filled(rect, r, p.track);
    if let Some((lo, hi)) = zone {
        painter.rect_filled(Rect::from_x_y_ranges(x(lo)..=x(hi), rect.y_range()), 0.0, p.text4);
    }
    if db > -59.5 {
        let color = if db > -1.0 { p.danger } else if zone.is_some_and(|z| db > z.1) { p.warn } else { p.accent };
        painter.rect_filled(rect.with_max_x(x(db).max(rect.left() + rect.height())), r, color);
    }
}

/// Applies Win11 dark/light caption attribute and rounded corners, and the exe's icon in the size
/// Windows asks for (eframe would scale one drawing).
#[cfg(windows)]
pub fn setup_window(hwnd: isize, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
    };
    let bar = Palette::of(dark).mica;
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
        for (kind, n) in [(ICON_BIG, GetSystemMetrics(SM_CXICON)), (ICON_SMALL, GetSystemMetrics(SM_CXSMICON))] {
            // Resource 1 is build.rs's .ico; shared icons are never freed.
            let icon = LoadImageW(GetModuleHandleW(std::ptr::null()), 1 as _, IMAGE_ICON, n, n, LR_SHARED);
            SendMessageW(hwnd as _, WM_SETICON, kind as usize, icon as isize);
        }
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

    /// Windows' accent can be anything, black too.
    #[test]
    fn any_accent_can_be_read() {
        assert!((contrast(0x0000ff, 0xffffff) - 8.59).abs() < 0.01 && (contrast(0xff0000, 0xffffff) - 4.0).abs() < 0.01, "not as WCAG counts it");
        for c in [0x000000, 0xffffff, 0x767676, 0xffff00, 0x0000ff, 0x6b6b6b, 0xe81123, 0xbb00ee] {
            for window in [0x202020, 0xf3f3f3] {
                let (accent, on) = readable(c, window);
                assert!(contrast(accent, window) >= 4.5 && contrast(accent, on) >= 4.5, "{c:06x} on {window:06x}: {accent:06x}, {on:06x}");
            }
        }
        assert_eq!(readable(0x4cc2ff, 0x202020), (0x4cc2ff, 0), "one that reads well stays as it is");
        let mint = Accent::default().hues();
        assert!([Accent::Mint, Accent::Blue, Accent::Graphite].iter().all(|a| a.hues().iter().zip([0x202020, 0xf3f3f3]).all(|(h, w)| contrast(h.0, w) >= 4.5)));
        assert_eq!(mint, Accent::Mint.hues());
        // On Windows it is there to be read, and never keeps the window from its colours.
        Accent::Windows.hues();
        #[cfg(windows)]
        assert!(os::accent().is_some() || std::env::var_os("CI").is_some()); // a build machine has nobody signed in
    }

    #[test]
    fn a_typed_value_is_read_in_the_sliders_unit() {
        let mut v = 0.0;
        let mut read = |min, max, unit, text: &str| Slider::new("", &mut v, min, max, 1.0, 0.0, unit).parse(text);
        assert_eq!(read(-60.0, 0.0, "dB", " −12.5 dB"), Some(-12.5));
        assert_eq!(read(20.0, 20000.0, "Hz", "1,2k"), Some(1200.0));
        assert_eq!(read(20.0, 20000.0, "Hz", "3.40 kHz"), Some(3400.0));
        assert_eq!(read(1.0, 100.0, ":1", "4:1"), Some(4.0));
        assert_eq!(read(1.0, 100.0, ":1", "∞:1"), Some(100.0));
        assert_eq!(read(0.1, 18.0, "Q", "Q 0.7"), Some(0.7));
        assert_eq!(read(-60.0, 0.0, "dB", "99"), Some(0.0));
        assert_eq!(read(-60.0, 0.0, "dB", "loud"), None);
        assert_eq!(read(20.0, 20000.0, "Hz", "1,250"), Some(1250.0));
        assert_eq!(read(20.0, 20000.0, "Hz", "1e3"), Some(1000.0));
        assert_eq!(read(1.0, 500.0, "ms", "0.2 s"), Some(200.0));
        assert_eq!(Slider::new("", &mut v, 0.0, 1.0, 0.05, 0.0, "%").percent().parse("35%"), Some(0.35));
        v = -0.01;
        assert_eq!(Slider::new("", &mut v, -20.0, 20.0, 0.5, 0.0, "dB").text(), "0.0 dB", "nothing has no sign");
    }

    /// Lays texts out in the installed fonts and gives their sizes.
    fn sizes(texts: &[(&str, FontId)]) -> Vec<Vec2> {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut sizes = Vec::new();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let size = |(t, f): &(&str, FontId)| ui.painter().layout_no_wrap(t.to_string(), f.clone(), Color32::WHITE).size();
            sizes = texts.iter().map(size).collect();
        });
        out.textures_delta.clear(); // nothing paints here; dropped unread it panics in a debug build
        sizes
    }

    /// Regular and semibold are one typeface: same height, never narrower.
    #[test]
    fn semibold_never_shrinks_text() {
        let s = sizes(&[("Noise removal", FontId::proportional(14.0)), ("Noise removal", semibold(14.0))]);
        let (regular, bold) = (s[0], s[1]);
        assert!(bold.x >= regular.x && bold.x < regular.x * 1.15 && bold.y == regular.y, "{regular} -> {bold}");
    }

    /// Live numbers sit still: every digit has the same width.
    #[test]
    fn digits_are_all_as_wide() {
        let digits: Vec<_> = ["0000", "1111", "4444", "7777", "8888"].map(|t| (t, FontId::proportional(14.0))).into();
        let s = sizes(&digits);
        assert!(s.iter().all(|x| (x.x - s[0].x).abs() < 0.5), "{s:?}");
    }

    /// A Mac has no Segoe: every icon there must come from egui's built-in fonts.
    #[test]
    fn mac_icons_are_in_eguis_own_fonts() {
        let mut fonts = egui::epaint::text::Fonts::new(Default::default(), FontDefinitions::default());
        assert!(fonts.has_glyphs(&FontId::proportional(13.0), "a"), "fonts not loaded");
        let missing: Vec<&&str> = MAC_ICONS.iter().filter(|i| !fonts.has_glyphs(&FontId::proportional(13.0), i)).collect();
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
