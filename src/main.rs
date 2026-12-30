#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appicon;
mod audio;
mod backup;
mod clips;
mod dfn;
mod dsp;
mod follow;
mod frame;
mod graphs;
mod hear;
#[cfg(windows)]
mod install;
mod logfile;
mod os;
mod pages;
mod panels;
mod plugins;
mod rnn;
mod search;
mod smart;
#[cfg(test)]
mod shot;
mod ui;
mod update;

use appicon::Look;
use audio::{Devices, Engine, Shared, Stats};
use dsp::{Band, BandKind, Denoiser, Fx, FxKind, FxMeter, Kind, Listen, Meters, NoiseProfile, Params, Profiles, SPEC_BINS, SPEC_LO, SPEC_SPAN};
use eframe::egui::{self, Align, Color32, Layout, Pos2, Rect, RichText, Stroke, ViewportCommand};
use frame::Page;
use pages::tray;
use ringbuf::traits::Consumer;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use os::autostart;
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use ui::icon;

/// "Show your window" pings from a second launch go to this localhost port plus the Windows
/// session number (the user id on a Mac), so each signed-in user has their own.
const INSTANCE_PORT: u16 = 47391;
const RECORD_SECS: usize = 10;
/// Set when a second launch or the tray asks for the window.
static SHOW: AtomicBool = AtomicBool::new(false);
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// Runs logic() soon, from any thread: with the window hidden it sleeps up to a second. Never
/// request_repaint for this, which runs it twice.
pub fn wake() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint_after_for(Duration::from_millis(1), egui::ViewportId::ROOT);
    }
}

/// A thread that calls `f` when it's unparked, at most once per `every`; the last unpark always
/// gets its call. So the audio thread can wake the GUI without touching its locks.
fn relay(every: Duration, f: impl Fn() + Send + 'static) -> Option<std::thread::Thread> {
    let run = move || loop {
        std::thread::park();
        f();
        std::thread::sleep(every);
    };
    std::thread::Builder::new().name("micclean gate watch".into()).spawn(run).ok().map(|h| h.thread().clone())
}

fn main() -> eframe::Result {
    // Velopack's installer and updater run this exe for their hooks: answered, then it exits.
    update::startup();
    // A plugin search runs each plugin file in a copy of this exe, which only lists it.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--scan-plugin") {
        plugins::scan_main(&args[2..]);
        return Ok(());
    }
    // Each plugin in the rack runs in a copy of this exe of its own.
    if args.get(1).is_some_and(|a| a == "--plugin-host") {
        plugins::host_main(&args[2..]);
        return Ok(());
    }
    // Hear myself straight from the mic, in a copy of this exe too.
    if hear::helper(&args[1..]) {
        return Ok(());
    }
    // Settings -> Apps -> Uninstall runs this, before the single-instance check below.
    #[cfg(windows)]
    if std::env::args().any(|a| a == "--uninstall") {
        install::uninstall(std::env::args().any(|a| a == "--silent"));
        return Ok(());
    }
    let mut first = os::first_copy();
    if !first && std::env::args().any(|a| a == "--updated") {
        // Started by setup after an update: the old copy may still be closing.
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(200));
            first = os::first_copy();
            if first {
                break;
            }
        }
    }
    let test_build = if os::TEST_FEED.is_some() { 100 } else { 0 };
    let port = INSTANCE_PORT + test_build + (os::session() % 100) as u16;
    if !first {
        // Already running: that copy shows its window, this one leaves. Two copies would
        // both grab the mic and double the audio going to Discord.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        return Ok(());
    }
    // Only for the window pings: if another program holds the port, the lock still works.
    if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
        std::thread::spawn(move || {
            for _ in listener.incoming().flatten() {
                SHOW.store(true, Ordering::Relaxed);
                wake();
            }
        });
    }

    backup::run(&os::settings_dir());
    // Looked at before the window is made, so a first start opens in Easy view's size.
    let first = first_start(&os::settings_dir());
    let hidden = std::env::args().any(|a| a == "--minimized");
    let options = eframe::NativeOptions {
        // eframe's own default on Windows; on a Mac it would skip the data folder.
        persistence_path: Some(os::settings_dir().join("app.ron")),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(if first { EASY } else { FULL })
            // Easy view's. The view it opens in sets its own.
            .with_min_inner_size([EASY.x, 400.0])
            .with_decorations(false)
            .with_title(APP_NAME)
            // None of eframe's: ui::setup_window takes the exe's, a Mac the app's.
            .with_icon(Arc::new(egui::IconData::default()))
            .with_visible(!hidden)
            // eframe shows it for a moment even so: then at least not in front of a game.
            .with_active(!hidden),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc, first);
            if hidden {
                app.start_hidden();
            }
            Ok(Box::new(app))
        }),
    )
}

/// The window's size in points, in Easy view (always this, lower on a low screen) and at first in
/// Detailed view.
const EASY: egui::Vec2 = egui::vec2(440.0, 690.0);
const FULL: egui::Vec2 = egui::vec2(1320.0, 820.0);
const FULL_MIN: egui::Vec2 = egui::vec2(720.0, 520.0);

/// Nothing was ever saved here. A settings file that can't be read is no first start, also once
/// backup::run has put it aside.
fn first_start(settings_dir: &std::path::Path) -> bool {
    ["app.ron", "settings.ron", "app.broken.ron"].iter().all(|f| !settings_dir.join(f).exists())
}

/// Everything that survives a restart (eframe stores it in os::settings_dir).
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    devices: Devices,
    params: Params,
    profiles: Profiles,
    /// Stored inverted so a save from before this existed (and Default) means "check".
    update_check_off: bool,
    /// Skip the "update available" popup (Settings still shows it).
    update_popup_off: bool,
    /// Install updates without asking, once the gate is closed.
    auto_update: bool,
    presets: Vec<Preset>,
    /// Starter presets were made once (from the settings at the time). Deleting them sticks.
    presets_seeded: bool,
    /// Legacy field kept for save compatibility.
    nav_compact: bool,
    /// What the last Smart setup chose, for each box's Suggest button.
    smart: Option<Params>,
    /// Setup has been seen.
    setup_done: bool,
    /// Plugins in the rack and in presets, by key, with their settings.
    plugins: Vec<plugins::Entry>,
    /// What the plugin searches found, and the files it came from.
    plugin_list: Vec<plugins::Info>,
    plugin_files: Vec<plugins::File>,
    /// Folders you added for the plugin search, on top of the usual ones.
    plugin_dirs: Vec<std::path::PathBuf>,
    /// Closing the window quits the app instead of hiding to the tray.
    close_quits: bool,
    /// Legacy field kept for save compatibility.
    hide_labels: bool,
    /// True once the initial automatic plugin scan has completed.
    plugins_scanned: bool,
    /// Default plugin folders the user explicitly removed in Settings.
    hidden_plugin_dirs: Vec<std::path::PathBuf>,
    /// (Test builds before 0.14.0 had an `accent`, blue unless changed. It's left unread.)
    accent_color: ui::Accent,
    hear: hear::Hear,
    theme: egui::ThemePreference,
    /// The preset picked last, by name: the title bar shows it, and whether it was changed since.
    last_preset: String,
    /// The menu button folded the list to its icons.
    list_folded: bool,
    /// You pressed Mute. It outlives a restart: an update must not put you back on air.
    muted: bool,
    /// The small window with just the basics (pages/easy.rs) instead of the whole one.
    easy: bool,
    /// How big the whole window was, and whether maximized, when Easy view took its place.
    full_size: Option<[f32; 2]>,
    full_max: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Preset {
    name: String,
    params: Params,
    /// Saved after Smart setup: brings back all of `params` but Bypass. The others are a style.
    #[serde(default)]
    whole: bool,
}

/// The preset that Smart setup's "Save as my default" keeps, first in the list.
const MY_DEFAULT: &str = "My default";

/// The gate counts as muting you from here down; above, it only turns you down (a low Ratio or a
/// high floor).
const SHUT_DB: f32 = -20.0;

/// `current` with a preset picked: a preset is a style (its rack included), so what Smart
/// setup measured for your mic and voice (input gain, gate level, the first Tone, the first
/// compressor's level, loudness) stays, and so does Bypass (a listening aid, not part of
/// a preset). A whole preset sets everything but Bypass.
fn with_preset(current: &Params, preset: &Preset) -> Params {
    if preset.whole {
        return Params { bypass: current.bypass, ..preset.params.clone() };
    }
    let mut p = Params {
        bypass: current.bypass,
        input_gain_db: current.input_gain_db,
        gate_threshold_db: current.gate_threshold_db,
        output_gain_db: current.output_gain_db,
        ..preset.params.clone()
    };
    // The whole Tone: its output and auto gain are set for its bands.
    if let (Some(t), Some(dsp::Slot { fx: Fx::Eq(mine), .. })) = (p.tone_mut(), current.first(FxKind::Eq)) {
        *t = *mine;
    }
    if let (Some(c), Some(mine)) = (p.comp_mut(), current.comp()) {
        (c.threshold_db, c.makeup_db, c.auto_gain) = (mine.threshold_db, mine.makeup_db, mine.auto_gain);
    }
    p
}

/// The current settings are this preset's.
fn same_preset(preset: &Preset, current: &Params) -> bool {
    with_preset(current, preset) == *current
}

/// Talking = your settings as they are; Singing and Gaming are small changes from there,
/// so your EQ and gains carry into all three.
fn starter_presets(current: &Params) -> Vec<Preset> {
    let talking = Params { bypass: false, ..current.clone() };
    let mut singing = Params { gate_hold_ms: 900.0, gate_hysteresis_db: 10.0, ..talking.clone() };
    if let Some(c) = singing.comp_mut() {
        c.ratio = 2.0;
    }
    if let Some(d) = singing.deess_mut() {
        d.threshold_db += 4.0;
        d.relative_db += 4.0;
    }
    let gaming = Params { denoise_strength: 1.0, gate_hold_ms: 250.0, vad_threshold: 0.6, ..talking.clone() };
    [("Talking", talking), ("Singing", singing), ("Gaming", gaming)]
        .into_iter()
        .map(|(name, params)| Preset { name: name.into(), params, whole: false })
        .collect()
}

/// One effect that the "hold to hear it off" button can bypass.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Denoise,
    Gate,
    Agc,
    /// A rack effect, by position.
    Fx(usize),
}

impl Stage {
    fn turn_off(self, p: &mut Params) {
        match self {
            Stage::Denoise => p.denoise = false,
            Stage::Gate => p.gate = false,
            Stage::Agc => p.agc = false,
            Stage::Fx(i) => {
                if let Some(s) = &mut p.rack[i] {
                    s.on = false;
                }
            }
        }
    }
}

/// The fixed 4-filter EQ that saves had before the parametric one.
#[derive(Deserialize)]
struct OldEq {
    low_cut_hz: f32,
    low_gain_db: f32,
    mid_freq_hz: f32,
    mid_gain_db: f32,
    high_gain_db: f32,
}

#[derive(Deserialize)]
struct OldSave {
    params: OldEq,
}

/// Before the rack (0.10 and older), the effects in it were fixed fields, in this order. Read
/// from a save that has no rack yet; their defaults are the old ones. Air (new with the rack)
/// joins them, off.
#[derive(Deserialize)]
#[serde(default)]
struct OldFx {
    /// The save has a rack: nothing to convert.
    #[serde(deserialize_with = "present")]
    rack: bool,
    eq: bool,
    bands: dsp::Bands,
    deess: bool,
    deess_threshold_db: f32,
    warmth: bool,
    warmth_amount: f32,
    comp: bool,
    comp_threshold_db: f32,
    comp_ratio: f32,
    comp_attack_ms: f32,
    comp_release_ms: f32,
    comp_makeup_db: f32,
}

impl Default for OldFx {
    fn default() -> Self {
        let comp = dsp::Comp::default();
        let Fx::Eq(tone) = FxKind::Eq.new() else { unreachable!() };
        Self {
            rack: false,
            eq: true,
            bands: tone.bands,
            deess: true,
            deess_threshold_db: -24.0,
            warmth: false,
            warmth_amount: 0.3,
            comp: true,
            comp_threshold_db: comp.threshold_db,
            comp_ratio: comp.ratio,
            comp_attack_ms: comp.attack_ms,
            comp_release_ms: comp.release_ms,
            comp_makeup_db: comp.makeup_db,
        }
    }
}

impl OldFx {
    /// `p` with these as its rack, if the save had none.
    fn convert(&self, p: &mut Params) {
        if self.rack {
            return;
        }
        let comp = dsp::Comp {
            threshold_db: self.comp_threshold_db,
            ratio: self.comp_ratio,
            attack_ms: self.comp_attack_ms,
            release_ms: self.comp_release_ms,
            makeup_db: self.comp_makeup_db,
            ..Default::default()
        };
        let fx = [
            (self.eq, Fx::Eq(dsp::Tone { bands: self.bands, ..Default::default() })),
            (false, FxKind::Air.new()),
            (self.deess, Fx::Deess(dsp::Deess { threshold_db: self.deess_threshold_db, ..Default::default() })),
            (self.warmth, Fx::Warmth(dsp::Warmth { amount: self.warmth_amount, ..Default::default() })),
            (self.comp, Fx::Comp(comp)),
        ];
        p.rack = [None; dsp::RACK];
        for (i, (on, fx)) in fx.into_iter().enumerate() {
            p.rack[i] = Some(dsp::Slot { id: i as u32 + 1, on, fx });
        }
    }
}

/// For `OldFx::rack`: true when the field is there at all.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(d).map(|_| true)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct OldRack {
    params: OldFx,
    presets: Vec<OldPreset>,
    smart: Option<OldFx>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct OldPreset {
    params: OldFx,
}

fn load(storage: &dyn eframe::Storage) -> Saved {
    parse_saved(storage.get_string(eframe::APP_KEY).as_deref()).unwrap_or_else(|e| {
        // The file itself is still in the backups.
        logfile::line(&format!("Couldn't read the settings, so they're back to defaults: {e}"));
        parse_saved(None).unwrap_or_default()
    })
}

/// Settings from their saved text (eframe's "app" value; restoring a backup uses it too),
/// turning an old fixed EQ into the same filters as bands, old fixed effects into a rack, old
/// learned-sound floors into ones before input gain, and every value into its slider's range.
/// The next save writes the new forms, so each converts once.
// ponytail: drop OldEq once nobody has a pre-parametric save left.
fn parse_saved(text: Option<&str>) -> Result<Saved, ron::error::SpannedError> {
    // On a thread of its own: reading the big rack takes ron half a megabyte of stack (over two
    // in a debug build), and the window's thread has one in all on Windows.
    std::thread::scope(|s| {
        let big = std::thread::Builder::new().stack_size(16 << 20);
        big.spawn_scoped(s, || read_saved(text)).expect("a thread to read the settings").join().unwrap()
    })
}

fn read_saved(text: Option<&str>) -> Result<Saved, ron::error::SpannedError> {
    let mut saved: Saved = text.map(ron::from_str).transpose()?.unwrap_or_default();
    if let Some(old) = text.and_then(|t| ron::from_str::<OldRack>(t).ok()) {
        old.params.convert(&mut saved.params);
        for (p, o) in saved.presets.iter_mut().zip(&old.presets) {
            o.params.convert(&mut p.params);
        }
        if let (Some(s), Some(o)) = (&mut saved.smart, &old.smart) {
            o.convert(s);
        }
    }
    if let Some(OldSave { params: o }) = text.and_then(|t| ron::from_str(t).ok())
        && let Some(bands) = saved.params.bands_mut()
    {
        let band = |kind, freq, q, gain_db| Some(Band::new(kind, freq, q, gain_db));
        let boost = |kind, freq, q, gain_db: f32| if gain_db != 0.0 { band(kind, freq, q, gain_db) } else { None };
        *bands = dsp::Bands::from(&[
            band(BandKind::LowCut, o.low_cut_hz, 0.707, 0.0),
            boost(BandKind::LowShelf, 200.0, 0.707, o.low_gain_db),
            boost(BandKind::Bell, o.mid_freq_hz, 1.0, o.mid_gain_db),
            boost(BandKind::HighShelf, 5000.0, 0.707, o.high_gain_db),
        ][..]);
    }
    saved.params.sanitize();
    saved.presets.iter_mut().for_each(|p| p.params.sanitize());
    saved.smart.iter_mut().for_each(Params::sanitize);
    saved.profiles.migrate_floors(saved.params.input_gain_db);
    if !saved.presets_seeded {
        saved.presets = starter_presets(&saved.params);
        saved.presets_seeded = true;
    }
    // A listening aid: left on, it would send the raw mic after the next reboot.
    saved.params.bypass = false;
    Ok(saved)
}

/// Visible application name (internal storage/mutex/updater stay MicClean for compatibility).
const APP_NAME: &str = if os::TEST_FEED.is_some() { "TacetTest" } else { "Tacet" };
/// An echo reference's name as shown: EVERYTHING's saved text still has the old app name.
fn echo_label(name: &str) -> String {
    if name == audio::EVERYTHING {
        name.replace("MicClean", "Tacet")
    } else {
        name.to_string()
    }
}

/// What a problem banner's button does.
#[derive(Clone, Copy)]
enum Fix {
    Setup,
    Restart,
    BypassOff,
    SoundSettings,
    Quieter,
    Louder,
    EchoEverything,
    /// Start a plugin that crashed again, by its slot's id.
    Plugin(u32),
    /// Easy view's own: the first steps from the cable on, start the plugins that stopped in this
    /// run again, go back on air, stop hearing yourself.
    Cable,
    Plugins,
    Unmute,
    MonitorOff,
}

/// A problem's id (for dismissing), title, detail and button.
type Problem = (&'static str, String, String, Option<Fix>);

/// Playing to this one goes into the cable, not to your ears. (On Windows only VB-Cable's CABLE
/// ends: Voicemeeter's "VB-Audio" outputs are real listening.)
fn plays_into_cable(name: &str) -> bool {
    if cfg!(windows) { name.contains("CABLE") } else { audio::is_cable(name) }
}

/// What you listen on: the system's default playback device, unless that's the cable.
fn listen_device(outputs: &[String]) -> Option<String> {
    audio::default_output_name().filter(|n| !plays_into_cable(n)).or_else(|| outputs.iter().find(|n| !plays_into_cable(n)).cloned())
}

/// A window of this size at `at`, made smaller and moved only as far as its screen needs.
fn place(at: Pos2, size: egui::Vec2, screen: Rect) -> Rect {
    let size = size.min(screen.size());
    Rect::from_min_size(at.min(screen.max - size).max(screen.min), size)
}

/// What echo cancellation can listen to: every app but Tacet (the default), or one device.
fn echo_choices(outputs: &[String]) -> Vec<String> {
    std::iter::once(audio::EVERYTHING.to_string()).chain(outputs.iter().cloned()).collect()
}

/// A step in the signal chain, each with its row in the list and its page.
#[derive(Clone, Copy, PartialEq)]
pub enum Node {
    Input,
    Echo,
    Noise,
    Gate,
    Level,
    /// A rack effect, by position.
    Fx(usize),
    Limiter,
    Output,
}

impl Node {
    fn title(self) -> &'static str {
        match self {
            Node::Input => "Microphone",
            Node::Echo => "Echo cancellation",
            Node::Noise => "Noise removal",
            Node::Gate => "Gate",
            Node::Level => "Auto level",
            Node::Fx(_) => "Effect",
            Node::Limiter => "Limiter",
            Node::Output => "Output",
        }
    }

    /// Its title, a rack effect's by its kind ("EQ 2" for the second one), a plugin's by its own
    /// name.
    fn name(self, p: &Params, plugins: &[plugins::Entry]) -> String {
        let Node::Fx(i) = self else { return self.title().into() };
        match p.rack[i] {
            Some(dsp::Slot { fx: Fx::Plugin { key }, .. }) => plugins.iter().find(|e| e.key == key).map_or("Plugin".into(), |e| e.info.name.clone()),
            Some(s) => {
                let kind = s.fx.kind();
                match p.rack[..i].iter().flatten().filter(|s| s.fx.kind() == kind).count() {
                    0 => kind.title().into(),
                    n => format!("{} {}", kind.title(), n + 1),
                }
            }
            None => self.title().into(),
        }
    }

    fn icon(self, p: &Params) -> &'static str {
        match self {
            Node::Input => icon::MIC,
            Node::Echo => icon::ECHO,
            Node::Noise => icon::NOISE,
            Node::Gate => icon::GATE,
            Node::Level => icon::LEVEL,
            Node::Fx(i) => p.rack[i].map_or(icon::PLUGIN, |s| frame::kind_icon(s.fx.kind())),
            Node::Limiter => icon::LIMITER,
            Node::Output => icon::SPEAKERS,
        }
    }

    /// Puts this box's settings back to the defaults. Its on/off switch stays as it is.
    fn reset(self, p: &mut Params) {
        let d = Params::default();
        match self {
            Node::Input => p.input_gain_db = d.input_gain_db,
            Node::Echo => {}
            Node::Noise => {
                (p.denoise_strength, p.denoise_limit_db, p.denoise_bands) = (d.denoise_strength, d.denoise_limit_db, d.denoise_bands);
                (p.denoise_guard, p.denoise_strict) = (d.denoise_guard, d.denoise_strict);
                (p.denoise_auto_level, p.denoise_level_db) = (d.denoise_auto_level, d.denoise_level_db);
            }
            Node::Gate => {
                (p.gate_threshold_db, p.gate_hysteresis_db, p.vad_threshold) = (d.gate_threshold_db, d.gate_hysteresis_db, d.vad_threshold);
                (p.gate_hold_ms, p.gate_attack_ms, p.gate_release_ms) = (d.gate_hold_ms, d.gate_attack_ms, d.gate_release_ms);
                (p.gate_mode, p.gate_floor_db, p.gate_ratio, p.gate_knee_db) = (d.gate_mode, d.gate_floor_db, d.gate_ratio, d.gate_knee_db);
                (p.gate_lookahead_ms, p.gate_sc_lo_hz, p.gate_sc_hi_hz) = (d.gate_lookahead_ms, d.gate_sc_lo_hz, d.gate_sc_hi_hz);
                p.learn_match = d.learn_match;
            }
            Node::Level => {
                (p.agc_target_db, p.agc_tolerance_db, p.agc_loudness) = (d.agc_target_db, d.agc_tolerance_db, d.agc_loudness);
                (p.agc_max_gain_db, p.agc_max_cut_db, p.agc_speed_db_s) = (d.agc_max_gain_db, d.agc_max_cut_db, d.agc_speed_db_s);
            }
            Node::Fx(i) => {
                // A plugin's settings are its own (in its window).
                if let Some(s) = p.rack[i].as_mut().filter(|s| s.fx.kind() != FxKind::Plugin) {
                    s.fx = s.fx.kind().new();
                }
            }
            Node::Limiter => p.limiter = d.limiter,
            Node::Output => p.output_gain_db = d.output_gain_db,
        }
    }

    /// Smart setup chooses settings for this box: the fixed steps it sets, and the first rack
    /// effect of each kind it sets.
    fn smart(self, p: &Params) -> bool {
        match self {
            Node::Input | Node::Noise | Node::Gate | Node::Output => true,
            Node::Fx(i) => p.rack[i].is_some_and(|s| s.fx.kind() != FxKind::Plugin && p.first(s.fx.kind()).is_some_and(|f| f.id == s.id)),
            Node::Echo | Node::Level | Node::Limiter => false,
        }
    }

    /// The boxes Smart setup chooses settings for in `p`.
    fn smart_nodes(p: &Params) -> Vec<Node> {
        let fixed = [Node::Input, Node::Noise, Node::Gate, Node::Output];
        fixed.into_iter().chain((0..dsp::RACK).map(Node::Fx)).filter(|n| n.smart(p)).collect()
    }

    /// Copies what Smart setup chose (`s`) for this box. Other boxes are left alone.
    fn suggest(self, p: &mut Params, s: &Params) {
        match self {
            Node::Input => p.input_gain_db = s.input_gain_db,
            Node::Noise => p.denoise_strength = s.denoise_strength,
            // Chosen for the suggested input gain, so it follows the gain you actually have.
            Node::Gate => p.gate_threshold_db = (s.gate_threshold_db + p.input_gain_db - s.input_gain_db).clamp(-80.0, -10.0),
            Node::Fx(i) => {
                let Some(mine) = &mut p.rack[i] else { return };
                let Some(chosen) = s.first(mine.fx.kind()) else { return };
                match (&mut mine.fx, chosen.fx) {
                    (Fx::Eq(t), Fx::Eq(ts)) => t.bands = ts.bands,
                    (Fx::Deess(d), Fx::Deess(ds)) => d.threshold_db = ds.threshold_db,
                    (Fx::Warmth(w), Fx::Warmth(ws)) => (mine.on, w.amount) = (chosen.on, ws.amount),
                    // Attack and release stay yours.
                    (Fx::Comp(c), Fx::Comp(cs)) => (c.threshold_db, c.ratio, c.makeup_db) = (cs.threshold_db, cs.ratio, cs.makeup_db),
                    _ => {}
                }
            }
            Node::Output => p.output_gain_db = s.output_gain_db,
            Node::Echo | Node::Level | Node::Limiter => {}
        }
    }
}

/// Smart setup in progress: your room first, then you reading. Both go by the sound that came in and
/// not by the clock, so neither hurries you.
struct Calib {
    /// The mic since the last pass, before the chain.
    sound: Vec<f32>,
    hears: follow::Talk,
    follow: follow::Follow,
    /// Made up for tests and pictures: the word you're at, and whether someone talks.
    #[cfg(test)]
    fake: (Option<usize>, Option<bool>),
    /// When this part began, and when the mic last gave anything at all.
    start: Instant,
    alive: Instant,
    /// Samples since there was a voice.
    hush: usize,
    /// Samples with a voice that were no use: in the room part while it held it up, in the reading
    /// too faint.
    vain: usize,
    /// The room so far: each look, how much sound it stands for, and whether it counts.
    room: Vec<(smart::Quiet, usize, bool)>,
    /// How full that part's bar is. It never goes back.
    part: f32,

    reading: bool,
    /// The last meters frame taken, so none counts twice.
    frame: u64,
    quiet: Vec<smart::Quiet>,
    talk: Vec<smart::Take>,
    /// The room part went on with a voice in it: what was no louder than that since.
    faint: Option<Vec<smart::Take>>,
    /// You reading, with long pauses closed up, to try the chosen settings on.
    audio: Vec<f32>,
    /// The word you're at, since when, and when all was read, or you were last heard after that.
    word: usize,
    moved: Instant,
    read: Option<Instant>,
    /// When there last was a voice or a new word; in the room part, when that began.
    voice: Instant,
    /// You said that was all of it.
    done: bool,
    /// The mic gives nothing at all while you're quiet, and you said to go on: no reason to worry.
    gates: bool,
    /// Since when the window is minimized.
    unseen: Option<Instant>,
}

impl Calib {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            sound: Vec::new(),
            hears: follow::Talk::new(),
            follow: follow::Follow::new(),
            #[cfg(test)]
            fake: (None, None),
            start: now,
            alive: now,
            hush: 0,
            vain: 0,
            room: Vec::new(),
            part: 0.0,
            reading: false,
            frame: 0,
            quiet: Vec::new(),
            talk: Vec::new(),
            faint: None,
            audio: Vec::new(),
            word: 0,
            moved: now,
            read: None,
            voice: now,
            done: false,
            gates: false,
            unseen: None,
        }
    }

    /// What came from the mic since the last pass, and the meters now.
    fn step(&mut self, m: &Meters, p: &Params) {
        let sound = std::mem::take(&mut self.sound);
        if sound.is_empty() {
            return; // what the meters and Talk say is old then
        }
        let alive = sound.iter().any(|&x| x != 0.0);
        if alive {
            self.alive = Instant::now();
        }
        self.hears.feed(&sound);
        let voice = self.hears.now();
        #[cfg(test)]
        let voice = self.fake.1.unwrap_or(voice);
        if self.reading {
            self.listen_to_you(&sound, voice, m, p);
        } else {
            self.listen_to_the_room(sound.len(), voice, alive, m);
        }
    }

    fn listen_to_the_room(&mut self, samples: usize, voice: bool, alive: bool, m: &Meters) {
        // A look never stands for more than that, so there are always enough of them.
        let samples = samples.min(SEC / 10);
        self.hush = if voice { 0 } else { self.hush + samples };
        // It starts with this wait too, for the click of the button.
        let waits = self.hush < SEC / 2;
        if voice || waits && self.vain > 0 {
            self.vain += samples;
        }
        // Just restarted, the audio's meters say 0 dB until its first bit of sound is through.
        if m.frames > 0 {
            self.room.push((smart::Quiet { level: m.gate_level_db, peak: m.in_db, bands: m.bands_db }, samples, alive && !waits));
        }
        if voice {
            self.drop_late();
        }
        let have: usize = self.room.iter().filter(|r| r.2).map(|r| r.1).sum();
        self.part = self.part.max(have as f32 / (ROOM + LATE) as f32);
        if have >= ROOM + LATE {
            self.drop_late();
            self.start_reading(false);
        }
    }

    /// A voice is noticed a moment after it starts: what came just before doesn't count.
    fn drop_late(&mut self) {
        let mut late = 0;
        for (_, samples, counts) in self.room.iter_mut().rev() {
            if late >= LATE {
                break;
            }
            late += *samples;
            *counts = false;
        }
    }

    /// `anyway`: with all the room part heard, voices too.
    fn start_reading(&mut self, anyway: bool) {
        self.quiet = self.room.drain(..).filter(|r| r.2 || anyway).map(|r| r.0).collect();
        (self.reading, self.gates) = (true, self.deaf());
        self.faint = anyway.then(Vec::new);
        (self.hush, self.vain) = (0, 0);
        let now = Instant::now();
        (self.start, self.moved, self.voice) = (now, now, now);
    }

    fn listen_to_you(&mut self, sound: &[f32], voice: bool, m: &Meters, p: &Params) {
        self.follow.feed(sound);
        let (word, read) = self.words();
        let moved = word > self.word;
        if moved {
            (self.word, self.moved) = (word, Instant::now());
        }
        // Talking, not the pauses between words.
        let sure = m.vad >= 0.5;
        let clear = sure && m.gate_level_db >= smart::room(&self.quiet) + smart::OVER_ROOM;
        if read && (self.read.is_none() || clear && self.enough()) {
            self.read = Some(Instant::now());
        }
        // Every 30 ms, however often the window draws. A restart of the audio counts from 0 again.
        if m.frames >= self.frame + 3 || m.frames < self.frame {
            self.frame = m.frames;
            let to = if clear { Some(&mut self.talk) } else { self.faint.as_mut().filter(|_| sure) };
            if let Some(to) = to && to.len() < MOST {
                // What the first effect of a kind measures (-120: there's none).
                let fx = |k| p.rack.iter().position(|s| s.is_some_and(|s| s.fx.kind() == k)).map_or(-120.0, |i| m.fx[i].level_db);
                let (level, peak, agc, deess, comp) = (m.gate_level_db, m.in_db, m.agc_db, fx(FxKind::Deess), fx(FxKind::Comp));
                to.push(smart::Take { level, loud: m.loud_db, peak, agc, deess, comp, pitch: m.pitch_hz, bands: m.bands_db });
            }
        }
        if voice && !clear {
            self.vain += sound.len();
        }
        if voice || clear || moved {
            (self.voice, self.hush) = (Instant::now(), 0);
            self.drop_late();
        } else {
            self.hush += sound.len();
        }
        if self.faint.is_some() {
            if self.hush >= SEC / 2 && sound.iter().any(|&x| x != 0.0) {
                self.room.push((smart::Quiet { level: m.gate_level_db, peak: m.in_db, bands: m.bands_db }, sound.len(), true));
            }
            self.it_was_you();
        }
        if self.audio.len() < 30 * SEC {
            self.audio.extend(sound);
            // Of a pause its last second stays, with the start of the word after it.
            let over = self.hush.saturating_sub(SEC).min(sound.len());
            let end = self.audio.len() - if over > 0 { SEC } else { 0 };
            self.audio.drain(end - over..end);
        }
    }

    /// After "Go on anyway": you've read, but hardly any of it was louder than the room. Then the voice in
    /// the room part was likely yours, and the room is what's heard while you say nothing.
    fn it_was_you(&mut self) {
        let few = self.talk.len() < if self.words().1 { ENOUGH } else { LEAST };
        let quiet = self.room.iter().filter(|r| r.2);
        if few && self.word > 0 && self.stands() && quiet.clone().count() >= 30 && let Some(faint) = self.faint.take() {
            (self.quiet, self.vain) = (quiet.map(|r| r.0).collect(), 0);
            self.talk.extend(faint);
            let over = smart::room(&self.quiet) + smart::OVER_ROOM;
            self.talk.retain(|t| t.level >= over);
        }
    }

    /// How many words you've read, and whether that's all of them.
    fn words(&self) -> (usize, bool) {
        #[cfg(test)]
        if let Some(n) = self.fake.0 {
            return (n, n >= PASSAGE.split_whitespace().count());
        }
        (self.follow.word(), self.follow.done())
    }

    /// The mic has given nothing at all for a while: it's unplugged, or muted by a switch.
    fn deaf(&self) -> bool {
        self.alive.elapsed() >= Duration::from_secs(3)
    }

    /// A voice holds the room part up.
    fn held_up(&self) -> bool {
        !self.reading && self.vain > 0 && self.hush < SEC / 2 && !self.deaf()
    }

    /// It can go on with the room as it is: a TV that never stops, or a mic that gives nothing at all
    /// in a quiet room.
    fn may_go_on(&self) -> bool {
        self.room.len() >= 20 && (self.vain >= 8 * SEC || self.alive.elapsed() >= Duration::from_secs(8))
    }

    /// You've read it all, or no new word has come for a while: you're through, or can't be followed.
    fn stands(&self) -> bool {
        self.words().1 || self.moved.elapsed() >= Duration::from_secs(5)
    }

    /// You've read it all, but your voice seems to be the room: a pause shows what the room is, see
    /// it_was_you. If that doesn't come within ten seconds, a TV talks on.
    fn needs_quiet(&self) -> bool {
        self.read.is_some() && !self.enough() && self.faint.as_ref().is_some_and(|f| f.len() > self.talk.len()) && self.moved.elapsed() < Duration::from_secs(10)
    }

    /// There's enough of your voice to go by.
    fn enough(&self) -> bool {
        self.talk.len() >= ENOUGH
    }

    /// Half a second after the last word with enough of your voice, or when you say so. Someone who
    /// goes on talking gets five seconds more, and so does one who read it too fast.
    fn over(&self) -> bool {
        let Some(read) = self.read else { return self.done };
        let late = self.talk.len() >= LEAST && self.moved.elapsed() >= Duration::from_secs(5);
        self.done || late || self.enough() && read.elapsed() >= Duration::from_millis(500)
    }
}

/// A second of sound.
const SEC: usize = dsp::SR as usize;
/// The sound of your room it needs, and how much it drops before a voice it noticed.
const ROOM: usize = SEC * 5 / 2;
const LATE: usize = SEC * 2 / 5;
/// With no voice and no new word for that long nobody is there: it stops by itself, or the others
/// would hear silence for hours. With a voice, a TV's for one, it takes five times that.
const LEFT_ALONE: Duration = Duration::from_secs(180);
/// Looks at your voice (about 30 for each second of it) that Smart setup's choices rest on. Any 200
/// in a row of a recorded voice chose the same as all of it to 0.5 dB (de-esser 2 dB), any 60, the
/// least it takes, only to 3 dB (6 dB).
const ENOUGH: usize = 200;
const LEAST: usize = 60;
/// More than five minutes of talking change nothing any more.
const MOST: usize = 10_000;
/// Read aloud during Smart setup: plenty of S sounds for the de-esser, and a range of pitch.
const PASSAGE: &str = "Some days start slowly. I sip my coffee, check the schedule, and see what's waiting for us. \
    Six messages, a missed call, and a song stuck in my head since Sunday. \
    So let's get started: say hello, share the plan, and keep it simple.";

/// Every library license compiled into the exe, written by licenses.ps1.
const NOTICES: &str = include_str!("../THIRD-PARTY-NOTICES.txt");

struct App {
    saved: Saved,
    shared: Arc<Mutex<Shared>>,
    engine: Option<Engine>,
    engine_devices: Devices,
    inputs: Vec<String>,
    outputs: Vec<String>,
    status: String,
    glitches: (u32, String),
    eq_ui: panels::EqEditor,
    /// The open step's moving graph.
    trace: panels::Trace,
    /// The meters as words and numbers show them.
    slow: panels::Slow,
    /// Shared::scope.
    scope: Arc<dsp::Scope>,
    learn_msg: String,
    meters: Meters,
    last_frames: u64,
    last_beat: Instant,
    next_check: Instant,
    /// When to save again while nothing is drawn.
    next_save: Instant,
    needs_restart: bool,
    noise_name: String,
    pending_noise_name: String,
    clip: Option<Vec<f32>>,
    record_progress: Option<f32>,
    playback: Option<(cpal::Stream, Instant)>,
    tray: Option<TrayIcon>,
    /// The tray's logo per Look.
    tray_icons: [Option<tray_icon::Icon>; 2],
    /// When it may change again.
    next_dot: Instant,
    tray_events: Receiver<TrayIconEvent>,
    menu_events: Receiver<MenuEvent>,
    tray_shows: Look,
    show_id: MenuId,
    quit_id: MenuId,
    quitting: bool,
    autostart: bool,
    updater: update::Updater,
    /// Only the installed copy can replace itself, so only it checks.
    installed: bool,
    next_update_check: Instant,
    update_prompt: bool,
    /// Version the user said "Later" to; it isn't offered again until the next launch.
    update_dismissed: Option<String>,
    /// You asked for the update that is downloading, so it doesn't wait for a quiet moment.
    update_now: bool,
    /// A/B: the stage being held off this frame, and the one the audio got (and the button shows).
    ab_hold: Option<Stage>,
    ab_shown: Option<Stage>,
    /// The same for a button that plays one part of an effect by itself.
    listen_hold: Listen,
    listen_shown: Listen,
    /// Slot::id of the open effect, for the meters only its panel shows.
    fx_shown: u32,
    /// The window drew last frame, so the display-only spectra are worth computing.
    viz: bool,
    /// Device delays in microseconds: mic capture, Discord output.
    latency_us: (u32, u32),
    agc_hist: graphs::History<f32, 300>,
    pitch_hist: graphs::History<(f32, bool), 180>,
    /// Frames until a --minimized start hides the window.
    hide_in: u8,
    /// The window is hidden in the tray, so an update starts the new copy there too.
    hidden: bool,
    /// Last logic() pass, for the falling peak holds.
    last_tick: Instant,
    /// Last time you were talking, so an automatic update waits for a pause.
    last_voice: Instant,
    /// Settings' Reset asks once more; then Undo has the settings from before.
    reset_armed: bool,
    reset_undo: Option<Params>,
    page: Page,
    /// Where a tool's Close goes.
    back: Page,
    /// The folded list is open over the page.
    list_over: bool,
    /// What echo cancellation listened to when it was switched off.
    echo_was: Option<String>,
    /// A key asked for the preset picker.
    open_presets: bool,
    /// The preset dialog that is open, and the name typed in it.
    preset_edit: Option<(frame::PresetEdit, String)>,
    /// "Find a setting" in the title bar.
    find: search::Find,
    /// Bypass is held down.
    bypass_hold: bool,
    /// `saved.muted` as last written to disk.
    muted_kept: bool,
    /// Smoothed levels for the live bar's meters (dBFS).
    meter_in_smooth: f32,
    meter_out_smooth: f32,
    /// A text field had the keyboard on the last pass.
    typing: bool,
    /// What the last backup, reset, restore or dropped file did, for Settings and Setup to say.
    settings_msg: Option<(ui::Severity, String, Instant)>,
    calib: Option<Calib>,
    /// What the last Smart setup changed (or why it couldn't), and the settings from before it.
    smart_report: Vec<String>,
    smart_undo: Option<Params>,
    /// Smart setup's question is open: keep what it did as a preset?
    ask_save: bool,
    hearing: hear::Hearing,
    by_hand: pages::output::ByHand,
    side: hear::Side,
    /// Windows' rate for the input and output, looked up on each restart.
    rates: [Option<u32>; 2],
    /// How many channels the input device has, for its channel picker.
    in_channels: u16,
    /// Falling peak holds for the meters (dBFS): each input channel and the input before
    /// Tacet's gain, and what gets sent.
    chan_hold: [f32; audio::MAX_CH],
    raw_hold: f32,
    out_hold: f32,
    stats: Stats,
    /// Problem banners closed until the next start.
    dismissed: Vec<&'static str>,
    show_notices: bool,
    /// What the log file already has, so it gets changes only.
    logged_status: String,
    logged_glitches: u32,
    next_glitch_log: Instant,
    logged_update: Option<std::mem::Discriminant<update::State>>,
    hwnd: Option<isize>,
    title_dark: Option<bool>,
    /// The loaded plugins (GUI side), a search in progress, and the plugins that stopped in this
    /// run: key, name and why.
    plugins: plugins::Host,
    search: Option<Arc<Mutex<plugins::Search>>>,
    /// The last search, which may still open files again unseen, and whether to start another one
    /// after the search in progress.
    searched: Option<Arc<Mutex<plugins::Search>>>,
    search_again: bool,
    plugin_crash: Vec<(u32, String)>,
    /// What the plugin list in "Add effect" is filtered by.
    plugin_filter: String,
    /// When the last plugin search ended, and how many effects it found.
    search_done: Option<(Instant, usize)>,
    /// True if the active/recent scan was the automatic first-start scan.
    first_scan: bool,
    /// Plugin key docked inside the detail pane on the current frame.
    active_docked_plugin: Option<u32>,
    /// Tray popup state (secondary borderless viewport anchored to the tray icon).
    tray_popup_open: bool,
    tray_popup_closing: bool,
    tray_popup_anim_at: Instant,
    tray_popup_anchor: Pos2,
    tray_popup_hwnd: Option<isize>,
    tray_popup_dark: Option<bool>,
    tray_popup_had_focus: bool,
    /// The settings as last written to the safe copy (backup::keep).
    kept: String,
    /// The recording being cleaned up for "Cleaned", off the GUI thread.
    rendering: Option<std::thread::JoinHandle<Vec<f32>>>,
    /// The playback is the recording cleaned, not as it was.
    plays_cleaned: bool,
    /// Easy view: noise removal (on, strength) as it was found, when that's none of its choices.
    own_noise: Option<(bool, f32)>,
    /// Easy view: the settings were backed up before a tuning since the start.
    backed_up: bool,
    /// The window's sizes were set for the view it opened in.
    sized: bool,
    /// When the mic last gave any sound at all.
    heard: Instant,
    /// The PC plays its sound into the cable (Easy view looks, on Windows).
    default_is_cable: bool,
    /// Nothing was saved before this start.
    first_start: bool,
    /// Easy view's first steps, in this run: you said what you listen on.
    listen_picked: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext, first_start: bool) -> Self {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let _ = CTX.set(cc.egui_ctx.clone());
        ui::install(&cc.egui_ctx);
        let hwnd = cc.window_handle().ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
            _ => None,
        });
        logfile::line(&format!("Tacet {} started", update::VERSION));
        let mut saved = cc.storage.map(load).unwrap_or_default();
        let last = cc.storage.and_then(|_| std::fs::read_to_string(os::settings_dir().join("settings.ron")).ok());
        saved.hear.at_start(last.and_then(|t| parse_saved(Some(&backup::settings_in(&t)?)).ok()).map(|s| s.hear));
        if first_start {
            // New people get the small window, and on Windows updates by themselves: its last step
            // shows the switch, and nothing installs before that.
            (saved.easy, saved.auto_update) = (true, cfg!(windows));
        }
        let shared = Shared {
            params: saved.params.clone(),
            profiles: saved.profiles.clone(),
            mute_sent: saved.muted, // from the first sample on
            gate_moved: relay(Duration::from_millis(250), wake),
            ..Default::default()
        };

        let show = MenuItem::new("Show Tacet", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        let _ = menu.append(&show);
        let _ = menu.append(&quit);
        // Tray clicks wake the GUI. The press too, not just the release logic() acts on: with the
        // window hidden a wake-up takes eframe 100 ms, and this gives it a head start.
        let (tx, tray_events) = std::sync::mpsc::channel();
        TrayIconEvent::set_event_handler(Some(move |e| {
            if matches!(e, TrayIconEvent::Click { .. } | TrayIconEvent::DoubleClick { .. }) {
                let _ = tx.send(e);
                wake();
            }
        }));
        let (tx, menu_events) = std::sync::mpsc::channel();
        MenuEvent::set_event_handler(Some(move |e| {
            let _ = tx.send(e);
            wake();
        }));
        let tray_icons = [Look::Plain, Look::Muted].map(|look| {
            let n = os::tray_px();
            tray_icon::Icon::from_rgba(appicon::rgba(look, n), n, n).ok()
        });
        let tray_shows = if saved.muted { Look::Muted } else { Look::Plain };
        // No tray (e.g. no shell running) just means closing the window quits.
        let mut tray = TrayIconBuilder::new().with_tooltip(tray_tip(tray_shows)).with_menu(Box::new(menu)).with_menu_on_left_click(false);
        if let Some(icon) = &tray_icons[tray_shows as usize] {
            tray = tray.with_icon(icon.clone());
        }
        // Tests make no tray icon.
        let tray = match if cfg!(test) { Err("not in tests".into()) } else { tray.build().map_err(|e| e.to_string()) } {
            Ok(t) => Some(t),
            Err(e) => {
                logfile::line(&format!("Tray icon unavailable: {e}"));
                None
            }
        };

        let now = Instant::now();
        let updater = update::Updater::new();
        let installed = updater.installed();
        let muted_kept = saved.muted;
        let mut app = Self {
            saved,
            scope: shared.scope.clone(),
            shared: Arc::new(Mutex::new(shared)),
            engine: None,
            engine_devices: Devices::default(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            status: String::new(),
            glitches: (0, String::new()),
            eq_ui: Default::default(),
            trace: Default::default(),
            slow: Default::default(),
            learn_msg: String::new(),
            meters: Meters::default(),
            last_frames: 0,
            last_beat: now,
            next_check: now,
            next_save: now,
            needs_restart: false,
            noise_name: String::new(),
            pending_noise_name: String::new(),
            clip: None,
            record_progress: None,
            playback: None,
            tray,
            tray_icons,
            next_dot: now,
            tray_events,
            menu_events,
            tray_shows,
            show_id: show.id().clone(),
            quit_id: quit.id().clone(),
            quitting: false,
            autostart: autostart::enabled(),
            updater,
            installed,
            next_update_check: now + Duration::from_secs(3), // after the audio has started
            update_prompt: false,
            update_dismissed: None,
            update_now: false,
            ab_hold: None,
            ab_shown: None,
            listen_hold: Listen::Off,
            listen_shown: Listen::Off,
            fx_shown: 0,
            viz: false,
            latency_us: (0, 0),
            agc_hist: graphs::History::new(0.0, 100),                    // 30 s
            pitch_hist: graphs::History::new((f32::NAN, false), 33), // 6 s
            hide_in: 0,
            hidden: false,
            last_tick: now,
            last_voice: now,
            reset_armed: false,
            reset_undo: None,
            page: Page::Overview,
            back: Page::Overview,
            list_over: false,
            echo_was: None,
            open_presets: false,
            preset_edit: None,
            find: Default::default(),
            bypass_hold: false,
            muted_kept,
            meter_in_smooth: -60.0,
            meter_out_smooth: -60.0,
            typing: false,
            settings_msg: None,
            calib: None,
            smart_report: Vec::new(),
            smart_undo: None,
            ask_save: false,
            hearing: Default::default(),
            by_hand: Default::default(),
            side: Default::default(),
            rates: [None; 2],
            in_channels: 1,
            chan_hold: [-120.0; audio::MAX_CH],
            raw_hold: -120.0,
            out_hold: -120.0,
            stats: Stats::default(),
            dismissed: Vec::new(),
            show_notices: false,
            logged_status: String::new(),
            logged_glitches: 0,
            next_glitch_log: now,
            logged_update: None,
            hwnd,
            title_dark: None,
            plugins: plugins::Host::default(),
            search: None,
            searched: None,
            search_again: false,
            plugin_crash: Vec::new(),
            plugin_filter: String::new(),
            search_done: None,
            first_scan: false,
            active_docked_plugin: None,
            tray_popup_open: false,
            tray_popup_closing: false,
            tray_popup_anim_at: now - Duration::from_secs(5),
            tray_popup_anchor: Pos2::new(100.0, 100.0),
            tray_popup_hwnd: None,
            tray_popup_dark: None,
            tray_popup_had_focus: false,
            kept: String::new(),
            rendering: None,
            plays_cleaned: false,
            own_noise: None,
            backed_up: false,
            sized: false,
            heard: now,
            default_is_cable: false,
            first_start,
            listen_picked: false,
        };
        if app.installed {
            // The install from before Velopack (0.11 and older), if it's still there.
            #[cfg(windows)]
            if let Ok(exe) = std::env::current_exe() {
                install::remove_legacy(&exe).iter().for_each(|n| logfile::line(n));
            }
            // MicClean.app became Tacet.app, and the login item names the app's path: this copy's.
            #[cfg(not(windows))]
            if app.autostart {
                autostart::set(true);
            }
            // An update to this version didn't take: it isn't installed on its own again or
            // offered in a popup (Settings can still try).
            match update::failed_version() {
                Some(version) => {
                    if update::restarted() {
                        // Velopack's updater started this copy again just now: say so (and log_changes logs it).
                        let why = format!("version {version} didn't install, so you still have {}", update::VERSION);
                        app.updater.set(update::State::Failed(why));
                        app.next_update_check = now + Duration::from_secs(24 * 3600);
                    }
                    app.update_dismissed = Some(version);
                }
                None if update::restarted() => logfile::line(&format!("Updated to {}", update::VERSION)),
                None => {}
            }
        }
        app.refresh_devices();
        // A save with a mic in it is from before Setup existed: that person is set up.
        // Not in Easy view: its first steps pick one, and end by themselves.
        app.saved.setup_done |= !app.saved.devices.input.is_empty() && !app.saved.easy;
        // Without a place to save it would do this at each start.
        if first_start && cc.storage.is_some() && app.installed && !app.autostart {
            // On unless turned off (Setup's last step and Settings have the switch): Discord
            // listens to the cable from sign-in, and a silent one sounds like a broken mic.
            app.autostart = autostart::set(true);
        }
        if !app.saved.setup_done {
            app.page = Page::Setup;
        }
        app.pick_devices();
        app.restart();
        app.first_search();
        if !app.saved.plugin_list.is_empty() || !app.saved.plugins.is_empty() {
            // The rack's load now anyway.
            let rack: Vec<u32> = app.saved.params.plugins().collect();
            app.plugins.warm_up(app.saved.plugins.iter().filter(|e| !rack.contains(&e.key)).map(|e| e.info.path.clone()).collect());
        }
        app
    }

    /// For a start in the tray. eframe shows the window after its first paint whatever with_visible
    /// says, so this hides it again on frame 2. ponytail: costs a one-frame flash.
    /// It stays when Easy view still has its first steps to show.
    fn start_hidden(&mut self) {
        if self.saved.setup_done || !self.saved.easy {
            self.hide_in = 2;
        }
    }

    /// A mic and the cable, where none is picked.
    fn pick_devices(&mut self) {
        let d = &mut self.saved.devices;
        if d.input.is_empty() {
            d.input = audio::first_mic(&self.inputs).unwrap_or_default();
        }
        if d.output.is_empty() {
            // VB-Cable's playback side is what Discord then picks up as "CABLE Output".
            d.output = self.outputs.iter().find(|n| os::cable::is_send(n)).cloned().unwrap_or_default();
            // Who put the cable off in Easy view still has its last step to do.
            if self.saved.easy && self.saved.setup_done && !self.saved.devices.output.is_empty() {
                (self.saved.setup_done, self.listen_picked) = (false, true);
            }
        }
    }

    /// Looks through the plugin folders once by itself (a bar over the page shows it). Easy view
    /// has no plugins: it waits until you leave that. One that was cut short goes on.
    fn first_search(&mut self) {
        let s = &self.saved;
        if plugins::SUPPORTED && !s.easy && !s.plugins_scanned && (s.plugin_list.is_empty() || !s.plugin_files.is_empty()) && os::TEST_FEED.is_none() && !cfg!(test) {
            self.first_scan = s.plugin_files.is_empty();
            self.start_search();
        }
    }

    /// Swaps between Easy view and the whole window. The sound stays as it is.
    fn set_easy(&mut self, ctx: &egui::Context, on: bool) {
        if on == self.saved.easy || self.occupied() {
            return;
        }
        if on && self.smart_undo.is_none() {
            self.smart_report.clear(); // only "Undone"
        }
        self.saved.easy = on;
        (self.list_over, self.preset_edit, self.find, self.own_noise) = (false, None, Default::default(), None);
        self.next_check = Instant::now(); // looks at the default playback device
        self.size_window(ctx, true);
        if !on {
            self.first_search();
            if !self.saved.setup_done {
                self.goto(Page::Setup);
            }
        }
    }

    /// The window's limits for the view it shows and, unless it only just opened in Detailed view,
    /// its size: with its top left corner where it is, or as near as the whole window fits its screen.
    fn size_window(&mut self, ctx: &egui::Context, switched: bool) {
        let send = |c| ctx.send_viewport_cmd(c);
        let (easy, max) = (self.saved.easy, self.saved.full_max);
        // Limits make a maximized window smaller than its screen: they wait until it isn't.
        if !easy && !switched && ctx.input(|i| i.viewport().maximized == Some(true)) {
            return;
        }
        self.sized = true;
        send(ViewportCommand::EnableButtons { close: true, minimized: true, maximize: !easy });
        if !easy {
            send(ViewportCommand::MaxInnerSize(egui::Vec2::INFINITY));
            send(ViewportCommand::MinInnerSize(FULL_MIN));
            send(ViewportCommand::Resizable(true));
            if !switched {
                return;
            }
        }
        let ppp = ctx.pixels_per_point();
        let screen = self.hwnd.and_then(ui::monitor_work_area).map(|(l, t, r, b)| Rect::from_min_max(Pos2::new(l as f32, t as f32), Pos2::new(r as f32, b as f32)) / ppp);
        let mut size = if easy { EASY } else { self.saved.full_size.map_or(FULL, |s| egui::vec2(s[0], s[1]).max(FULL_MIN)) };
        if let Some(s) = screen.filter(|_| easy) {
            size.y = size.y.min(s.height() - 16.0);
        }
        // From maximized, Windows puts it back where it was before that.
        let at = ctx.input(|i| i.viewport().outer_rect.filter(|_| i.viewport().maximized != Some(true))).map(|r| r.min);
        let to = screen.zip(at).map(|(screen, at)| place(at, size, screen));
        size = to.map_or(size, |r| r.size());
        if easy {
            send(ViewportCommand::Maximized(false));
            send(ViewportCommand::Resizable(false));
            send(ViewportCommand::MinInnerSize(size));
            send(ViewportCommand::MaxInnerSize(size));
        }
        send(ViewportCommand::InnerSize(size));
        if let Some(r) = to.filter(|r| Some(r.min) != at) {
            send(ViewportCommand::OuterPosition(r.min));
        }
        if !easy && max {
            send(ViewportCommand::Maximized(true));
        }
    }

    fn refresh_devices(&mut self) {
        if cfg!(test) {
            return; // tests keep their own list, not this PC's
        }
        self.inputs = audio::device_names(true);
        self.outputs = audio::device_names(false);
        // The Mac device was called MicClean: once it's installed again as Tacet, your output follows.
        if cfg!(not(windows)) && self.saved.devices.output == "MicClean" && !self.outputs.iter().any(|n| n == "MicClean") && self.outputs.iter().any(|n| n == os::cable::SEND) {
            self.saved.devices.output = os::cable::SEND.into();
        }
    }

    fn restart(&mut self) {
        self.engine = None; // stop old streams before opening the devices again
        self.plugins.resend = true; // the new chain starts without them
        self.engine_devices = self.saved.devices.engine();
        let mut sh = self.shared.lock().unwrap();
        // The echo reference can break along with the mic: that's over with the old streams.
        (sh.stats, sh.error) = (Stats::default(), None);
        drop(sh);
        (self.last_beat, self.heard) = (Instant::now(), Instant::now());
        self.needs_restart = false;
        if cfg!(test) {
            return; // tests never open a device
        }
        if os::TEST_FEED.is_some() && !audio::test_cables_only(&self.engine_devices) {
            // Beside the real Tacet, a test build would take the mic and the cable from it.
            self.status = "Test build: no audio (it plays only into the test cables CABLE-A to CABLE-D).".into();
            return;
        }
        let d = &self.saved.devices;
        let format = |input, name: &str| if name.is_empty() { None } else { audio::device_format(input, name) };
        let mic = format(true, &d.input);
        self.in_channels = mic.map_or(1, |f| f.1);
        let rate = |name: &str| format(false, name).map(|f| f.0);
        self.rates = [mic.map(|f| f.0), rate(&d.output)];
        if self.saved.devices.input.is_empty() {
            self.status = "Pick your mic in Setup.".into();
            return;
        }
        match audio::start(&self.engine_devices, self.shared.clone()) {
            Ok(e) => {
                self.status = format!("{} → {} · {}", self.saved.devices.input, self.saved.devices.output, e.info);
                self.engine = Some(e);
            }
            Err(e) => self.status = format!("{e} (retrying)"),
        }
    }

    /// Restarts audio when the mic stream dies, a device errors, or a missing one comes back.
    fn watchdog(&mut self) {
        let now = Instant::now();
        if self.meters.frames != self.last_frames {
            self.last_frames = self.meters.frames;
            self.last_beat = now;
        }
        if now < self.next_check {
            return;
        }
        self.next_check = now + Duration::from_secs(3);
        if self.saved.easy {
            // It has no page to pick the cable on, and promises to find a mic that's plugged in.
            if self.saved.devices.input.is_empty() || self.saved.devices.output.is_empty() {
                self.refresh_devices();
                self.pick_devices();
            }
            if cfg!(windows) && !cfg!(test) && !self.hidden {
                self.default_is_cable = audio::default_output_name().is_some_and(|n| plays_into_cable(&n));
            }
        }
        if self.saved.devices.input.is_empty() {
            return;
        }
        let stalled = self.engine.is_some() && now - self.last_beat > Duration::from_secs(2);
        let waiting_for_device = self.engine.as_ref().is_none_or(|e| !e.missing.is_empty());
        if waiting_for_device || self.side.missing.is_some() {
            self.refresh_devices();
        }
        // Like a device change, it waits for Smart setup, a recording or a learn to finish.
        let came_back = !self.busy()
            && self
                .engine
                .as_ref()
                .is_some_and(|e| e.missing.iter().any(|m| self.outputs.contains(m)));
        if stalled {
            logfile::line("No sound from the input for 2 s, restarting audio");
            self.side.broke.get_or_insert(self.last_beat);
        }
        if came_back {
            logfile::line("A missing device is back, restarting audio");
        }
        if self.engine.is_none() || stalled || came_back || self.needs_restart {
            self.refresh_devices();
            let down = self.engine.is_none();
            self.restart();
            // Down for longer than one pass: a driver that plays may be what keeps it down.
            self.side.down = down && self.engine.is_none();
        }
    }

    /// A device change restarts audio, which would cut Smart setup, a recording or a learn
    /// short without a word: it waits for them to finish. Without audio those can't finish
    /// (and their state is stale), so nothing waits then.
    fn busy(&self) -> bool {
        self.running() && (self.calib.is_some() || self.record_progress.is_some() || self.meters.learning.is_some())
    }

    /// An update may install by itself: never before you're set up (who put the cable off hasn't
    /// seen the switch for it yet), in the middle of a sentence, nor while Smart setup or its
    /// question, a recording, a learn or a playback is going.
    fn may_update(&self) -> bool {
        let set_up = self.saved.setup_done && !(self.saved.easy && self.saved.devices.output.is_empty());
        let asking = self.ask_save || self.preset_edit.is_some();
        self.installed && set_up && !self.occupied() && !asking && self.last_voice.elapsed() > Duration::from_secs(10)
    }

    /// The recording plays, or is being cleaned to play.
    fn playing(&self) -> bool {
        self.playback.is_some() || self.rendering.is_some()
    }

    /// Something is under way that swapping the view would lose sight of.
    fn occupied(&self) -> bool {
        self.busy() || self.playing()
    }

    /// Loads and unloads plugins as the rack changes, hands the list to the audio thread and
    /// runs their GUI-thread chores. What a plugin search found comes in here too.
    fn plugin_tick(&mut self) {
        // A plugin whose process crashed or hung stays off (and unloaded) until "Try again".
        for (key, why) in self.plugins.idle(&mut self.saved.plugins) {
            if let Some(e) = self.saved.plugins.iter_mut().find(|e| e.key == key) {
                e.crashed = true;
                self.plugin_crash.push((key, format!("{} ({why})", e.info.name)));
                self.dismissed.retain(|d| *d != "plugin_crash");
            }
            for s in self.saved.params.rack.iter_mut().flatten().filter(|s| s.fx == Fx::Plugin { key }) {
                s.on = false;
            }
        }
        // After it: what's ready now goes to the audio thread at once.
        let wanted: Vec<u32> = self.saved.params.plugins().collect();
        if let Some(list) = self.plugins.sync(&wanted, &mut self.saved.plugins) {
            self.shared.lock().unwrap().new_plugins = Some(list);
        }
        if let Some(search) = self.search.clone().or_else(|| self.searched.clone()) {
            let mut s = search.lock().unwrap();
            let unseen = self.search.is_none();
            if std::mem::take(&mut s.news) {
                let old = std::mem::replace(&mut self.saved.plugin_list, s.list.clone());
                self.saved.plugin_files = s.files.clone();
                // New ones come last until "+" is pressed: nothing moves under the pointer.
                let place: std::collections::HashMap<_, _> = old.iter().enumerate().map(|(n, i)| ((&i.path, &i.uid), n)).collect();
                self.saved.plugin_list.sort_by_cached_key(|i| place.get(&(&i.path, &i.uid)).copied().unwrap_or(usize::MAX));
                if unseen && old.len() != s.list.len() {
                    self.search_done = Some((Instant::now(), s.list.len()));
                }
            }
            if s.done && !unseen {
                logfile::line(&format!("Plugin search opened {} new files, {} effects in all", s.progress.0, s.list.len()));
                self.search_done = Some((Instant::now(), s.list.len()));
                self.saved.plugins_scanned = true;
                self.searched = self.search.take();
                if self.search_again {
                    self.start_search();
                }
            }
        }
    }

    /// Plays the cleaned recording once it's done.
    fn rendered_tick(&mut self) {
        if let Some(h) = self.rendering.take_if(|h| h.is_finished())
            && let Ok(clip) = h.join()
        {
            self.start_playback(clip);
        }
    }

    /// The tray's logo is mint, and says when you're muted, also while something else is wrong.
    fn tray_look(&self) -> Look {
        if self.saved.muted || self.held_back().is_some() { Look::Muted } else { Look::Plain }
    }

    /// Why nothing goes out although nobody pressed Mute.
    pub fn held_back(&self) -> Option<&'static str> {
        if self.calib.is_some() {
            Some("Muted during Smart setup")
        } else if self.viz && self.listen_shown != Listen::Off {
            Some("Muted while you listen")
        } else if self.saved.easy && self.playing() {
            Some("Muted while it plays")
        } else {
            None
        }
    }

    /// `fall`: how far the peak holds drop since the last pass (dB).
    fn sync(&mut self, fall: f32) {
        if self.saved.params.denoiser == Denoiser::DeepFilterNet {
            dfn::preload();
        }
        let mut sh = self.shared.lock().unwrap();
        let mut want = self.saved.params.clone();
        // Only while the window draws: hidden with a button held, nothing would let go of it.
        want.bypass |= self.bypass_hold && self.viz;
        if let Some(s) = self.ab_shown.filter(|_| self.viz) {
            s.turn_off(&mut want);
        }
        if self.calib.is_some() {
            // Smart setup needs every stage's meter on your voice: nothing bypassed, the gate
            // open, the (first) de-esser and compressor running.
            (want.bypass, want.gate) = (false, false);
            for k in [FxKind::Deess, FxKind::Comp] {
                if let Some(s) = want.first_mut(k) {
                    s.on = true;
                }
            }
        }
        if sh.params != want {
            sh.params = want;
            sh.params_ver += 1;
        }
        sh.viz = self.viz || self.calib.is_some();
        sh.listen = if self.viz { self.listen_shown } else { Listen::Off };
        sh.watch = self.fx_shown;
        sh.mute_sent = self.saved.muted || self.held_back().is_some();
        self.latency_us = (sh.latency.capture_us.load(Ordering::Relaxed), sh.latency.output_us.load(Ordering::Relaxed));
        // Dropped here, on the GUI thread: the audio thread never frees anything.
        (sh.old_profiles, sh.discarded, sh.old_plugins) = (None, None, None);
        if let Some(l) = sh.learned.take() {
            match l.finish() {
                Err(why) => self.learn_msg = why.into(),
                Ok(profile) if l.kind == Kind::Keep => {
                    self.saved.profiles.keep = Some(profile);
                    self.learn_msg = "Learned your voice.".into();
                }
                Ok(profile) => {
                    let name = std::mem::take(&mut self.pending_noise_name);
                    self.learn_msg = format!("Learned \"{name}\".");
                    let noises = &mut self.saved.profiles.noises;
                    match noises.iter_mut().find(|n| n.name == name) {
                        Some(n) => {
                            n.profile = profile;
                            n.enabled = true;
                        }
                        None => noises.push(NoiseProfile { name, enabled: true, profile }),
                    }
                }
            }
        }
        if sh.profiles != self.saved.profiles {
            sh.profiles = self.saved.profiles.clone();
            sh.new_profiles = Some(self.saved.profiles.clone());
        }
        if let Some(clip) = sh.recorded.take() {
            let taps = sh.recorded_taps.take();
            if clips::keep() {
                clips::save("test", clip.clone(), taps, self.saved.params.clone(), self.saved.profiles.clone());
            }
            self.clip = Some(clip);
        }
        sh.tapping = self.calib.is_some();
        if let (Some(c), Some(tap)) = (&mut self.calib, &mut sh.tap) {
            c.sound.extend(tap.pop_iter());
        }
        self.record_progress = sh.record_progress;
        let peaks = std::mem::take(&mut sh.channel_peak);
        // Even a quiet mic has noise. This is before echo cancellation, which adds some of its own.
        self.side.heard |= peaks.iter().any(|&p| p > 0.0);
        for (h, p) in self.chan_hold.iter_mut().zip(peaks) {
            *h = (20.0 * p.max(1e-6).log10()).max(*h - fall);
        }
        if let Some(e) = sh.error.take() {
            self.status = format!("Audio error: {e} (reconnecting)");
            self.needs_restart = true;
            self.side.broke.get_or_insert_with(Instant::now);
        }
        if sh.glitches != self.glitches.0 {
            self.glitches = (sh.glitches, sh.glitch_dev.clone());
        }
        self.stats = sh.stats;
        self.meters = sh.meters.clone();
    }

    fn play(&mut self, processed: bool) {
        self.stop_playback();
        self.plays_cleaned = processed;
        let Some(raw) = &self.clip else { return };
        if processed {
            // What friends get with cleaning on, whatever Bypass is set to right now. On its
            // own thread: a long recording takes a while.
            let (raw, prof) = (raw.clone(), self.saved.profiles.clone());
            let p = Params { bypass: false, ..self.saved.params.clone() };
            self.rendering = Some(std::thread::spawn(move || dsp::render(&raw, &p, &prof)));
        } else {
            self.start_playback(raw.clone());
        }
    }

    fn start_playback(&mut self, clip: Vec<f32>) {
        let end = Instant::now() + Duration::from_secs_f32(clip.len() as f32 / dsp::SR);
        if cfg!(test) {
            return; // tests make no sound
        }
        // Easy view can't say why you hear nothing when the PC plays into the cable.
        let monitor = self.saved.devices.monitor.clone().or_else(|| listen_device(&self.outputs).filter(|_| self.saved.easy));
        self.shared.lock().unwrap().mute_sent |= self.saved.easy; // sync() holds it from here on
        match audio::play(monitor.as_deref(), clip) {
            Ok(s) => {
                self.playback = Some((s, end));
            }
            Err(e) => self.status = format!("Playback failed: {e}"),
        }
    }

    fn stop_playback(&mut self) {
        self.playback = None;
        self.rendering = None;
    }

    /// Plays a brief 1 kHz sine test tone (-18 dBFS, smooth fade) on the monitor or default output.
    fn play_test_tone(&mut self) {
        self.stop_playback();
        if os::TEST_FEED.is_some() && !audio::test_cables_only(&self.saved.devices) {
            self.status = "Test build: test tone only plays into test cables.".into();
            return;
        }
        let secs = 1.5_f32;
        let total = (secs * dsp::SR) as usize;
        let fade = (0.02 * dsp::SR) as usize;
        let amp = dsp::db2lin(-18.0);
        let clip: Vec<f32> = (0..total)
            .map(|i| {
                let env = if i < fade {
                    0.5 - 0.5 * (std::f32::consts::PI * i as f32 / fade as f32).cos()
                } else if i + fade >= total {
                    let k = total - 1 - i;
                    0.5 - 0.5 * (std::f32::consts::PI * k as f32 / fade as f32).cos()
                } else {
                    1.0
                };
                (std::f32::consts::TAU * 1000.0 * i as f32 / dsp::SR).sin() * amp * env
            })
            .collect();
        self.start_playback(clip);
    }

    fn learn(&mut self, kind: Kind, secs: f32) {
        self.learn_msg.clear();
        self.shared.lock().unwrap().learn = Some(dsp::Learner::new(kind, secs, self.saved.params.input_gain_db));
    }

    /// Status changes, glitches (at most a line a minute) and update steps go to the log file.
    fn log_changes(&mut self, update: &update::State, now: Instant) {
        if self.status != self.logged_status {
            logfile::line(&self.status);
            self.logged_status.clone_from(&self.status);
        }
        if self.glitches.0 != self.logged_glitches && now >= self.next_glitch_log {
            logfile::line(&format!("{} glitches so far, last on {}", self.glitches.0, self.glitches.1));
            (self.logged_glitches, self.next_glitch_log) = (self.glitches.0, now + Duration::from_secs(60));
        }
        let kind = std::mem::discriminant(update);
        if self.logged_update != Some(kind) {
            self.logged_update = Some(kind);
            match update {
                update::State::Available(r) => logfile::line(&format!("Update {} available", r.version)),
                update::State::Downloading => logfile::line("Downloading the update"),
                update::State::Ready(r) => logfile::line(&format!("Update {} downloaded", r.version)),
                update::State::Restarting => logfile::line("Closing so Velopack can install the update"),
                update::State::Failed(e) => logfile::line(&format!("Update failed: {e}")),
                _ => {}
            }
        }
    }

    /// Falling peak holds for the meters.
    fn watch(&mut self, fall: f32) {
        let m = &self.meters;
        let running = self.running();
        let (raw, out) = if running { (m.in_db - self.saved.params.input_gain_db, m.out_db) } else { (-120.0, -120.0) };
        self.raw_hold = raw.max(self.raw_hold - fall);
        self.out_hold = out.max(self.out_hold - fall);
        if self.raw_hold >= -80.0 || !running {
            self.heard = Instant::now();
        }
        self.last_voice = self.stats.last_voice.map_or(self.last_voice, |t| t.max(self.last_voice));
    }

    /// The most pressing thing to fix, if any.
    fn problem(&self) -> Option<Problem> {
        self.problems().into_iter().next()
    }

    /// Everything there is to fix, the most pressing first. Easy view has its own words and order
    /// for these (pages/easy.rs).
    fn problems(&self) -> Vec<Problem> {
        let (d, s) = (&self.saved.devices, &self.stats);
        let open = |id| !self.dismissed.contains(&id);
        let mut all: Vec<Problem> = Vec::new();
        if d.input.is_empty() {
            return vec![("no_input", "Pick your mic".into(), "Setup walks you through it.".into(), Some(Fix::Setup))];
        }
        if d.output.is_empty() {
            let desc = format!("Pick where the cleaned sound goes, like {} for your voice or streaming apps.", os::cable::NAME);
            return vec![("no_output", "Nothing is being sent".into(), desc, Some(Fix::Setup))];
        }
        if !self.running() {
            // Unplugged or renamed: Restart would only try the same device again.
            let gone = [(&d.input, &self.inputs), (&d.output, &self.outputs)].into_iter().find(|(n, list)| !n.is_empty() && !list.contains(n));
            if let Some((name, _)) = gone {
                let desc = format!("{name} isn't connected. Plug it back in, or pick another one in Setup.");
                return vec![("stopped", "A device is missing".into(), desc, Some(Fix::Setup))];
            }
            return vec![("stopped", "Audio isn't running".into(), self.status.clone(), Some(Fix::Restart))];
        }
        if self.saved.params.bypass {
            let stays = if d.echo_ref.is_some() { "echo cancellation and the limiter stay" } else { "the limiter stays" };
            let desc = format!("Your mic is sent without cleaning. Only {stays} on.");
            all.push(("bypass", "Bypass is on".into(), desc, Some(Fix::BypassOff)));
        }
        let crashed = |key| self.saved.plugins.iter().any(|e| e.key == key && e.crashed);
        // Its page says so itself, and removed from the list it's no problem any more.
        let slot = |key: u32| self.saved.params.rack.iter().flatten().find(|s| s.fx == Fx::Plugin { key } && crashed(key));
        if open("plugin_crash")
            && let Some((slot, name)) = self.plugin_crash.iter().rev().find_map(|(key, name)| Some((slot(*key)?, name)))
            && (self.saved.easy || self.page != Page::Fx(slot.id))
        {
            let desc = "Tacet kept running without it. It stays off until you try it again on its page.".into();
            all.push(("plugin_crash", format!("Plugin {name} stopped"), desc, Some(Fix::Plugin(slot.id))));
        }
        if audio::is_cable(&d.input) && open("mic_cable") {
            let desc = "Tacet would hear its own output and loop it back. Pick your real mic in Setup.".into();
            all.push(("mic_cable", format!("Your mic is set to {}", os::cable::NAME), desc, Some(Fix::Setup)));
        }
        if s.clipping.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) && open("clipping") {
            let desc = format!("It distorts before Tacet gets it, and nothing after can undo that. Turn down the gain knob on your mic or audio interface, or the mic level in {}.", os::SOUND_SETTINGS);
            all.push(("clipping", "Your mic is clipping".into(), desc, Some(Fix::SoundSettings)));
        }
        if let Some((name, why)) = self.engine.as_ref().and_then(|e| e.failed.first())
            && open("failed")
        {
            let desc = format!("{name} is plugged in but wouldn't start: {why}. Close other apps using it, then Restart.");
            all.push(("failed", "A device couldn't start".into(), desc, Some(Fix::Restart)));
        }
        let paused = self.side.missing.as_ref().map(|name| (name, "Hear myself"));
        if let Some((name, what)) = paused.or(self.engine.as_ref().and_then(|e| e.missing.first()).map(|name| (name, "Echo cancellation")))
            && open("missing")
        {
            let desc = format!("{name} isn't connected, so {what} is paused. It starts again when the device is back.");
            all.push(("missing", format!("{what} is paused"), desc, None));
        }
        // On a Mac "Everything you hear" can't leave Tacet out yet, so it hears Hear myself too.
        let hears_monitor = d.monitor == d.echo_ref || (cfg!(not(windows)) && d.echo_ref.as_deref() == Some(audio::EVERYTHING));
        if d.monitor.is_some() && hears_monitor && open("echo_monitor") {
            let title = "Hear myself is cutting into your voice".into();
            if cfg!(not(windows)) {
                let desc = "Echo cancellation hears your own voice played back, and removes part of it. Turn off Hear myself (Output) while you talk.".into();
                all.push(("echo_monitor", title, desc, None));
            } else {
                let desc = "Echo cancellation hears your own voice played back on the same device, and removes part of it. \"Everything you hear\" leaves Tacet out.".into();
                all.push(("echo_monitor", title, desc, Some(Fix::EchoEverything)));
            }
        }
        if let Some(why) = self.engine.as_ref().and_then(|e| e.shared_output.as_ref())
            && open("shared_output")
        {
            let desc = format!("Tacet couldn't take {} for itself: {why}. A screen share may send your voice twice.", d.output);
            all.push(("shared_output", "Screen shares may repeat your voice".into(), desc, Some(Fix::SoundSettings)));
        }
        if let Some((name, r)) = [&d.input, &d.output].into_iter().zip(self.rates).find_map(|(n, r)| Some((n, r.filter(|&r| r != dsp::SR as u32)?)))
            && open("rate")
        {
            let desc = format!("{name} runs at {r} Hz, which adds delay. {}", os::SET_48K);
            all.push(("rate", "A device isn't at 48000 Hz".into(), desc, Some(Fix::SoundSettings)));
        }
        if s.voiced >= 300 && s.raw_peak < -42.0 && open("quiet") {
            let desc = "Turn up the gain knob on your mic or audio interface. It's cleaner than adding gain here.".into();
            all.push(("quiet", "Your mic is very quiet".into(), desc, None));
        }
        if s.voiced >= 300 && s.lim_busy > 0.15 && open("limiter") {
            let desc = "The limiter is squashing them, which sounds like clipping. Turn Loudness down.".into();
            all.push(("limiter", "Your loud words are too loud".into(), desc, Some(Fix::Quieter)));
        }
        all
    }

    /// Smart setup hears what came in since the last pass. Once it's over, what it chose is applied
    /// and the old settings are kept for Undo.
    fn smart_step(&mut self) {
        let Some(c) = &mut self.calib else { return };
        c.step(&self.meters, &self.saved.params);
        // Nobody sees it any more, and the others can't hear you talk to them. A window that is only
        // minimized for a moment is fine.
        let gone = self.hidden || c.unseen.is_some_and(|at| at.elapsed() >= Duration::from_secs(20));
        let left = gone || c.voice.elapsed() >= LEFT_ALONE || c.moved.elapsed() >= LEFT_ALONE * 5;
        if left || c.over() {
            let c = self.calib.take().expect("checked above");
            let chosen = match c.reading {
                _ if gone => Err("Smart setup stopped: its window was closed or minimized. Nothing changed.".into()),
                _ if !left => smart::analyse(&self.saved.params, &c.quiet, &c.talk),
                _ if c.deaf() => Err("Smart setup stopped: nothing came from your mic. Nothing changed.".into()),
                true => Err("Smart setup stopped: nobody was reading. Nothing changed.".into()),
                false => Err("Smart setup stopped: there was a voice all the time. Nothing changed.".into()),
            };
            match chosen {
                Ok(mut o) => {
                    // Easy view shows no presets and no backups: the way back is there all the same.
                    if self.saved.easy && !std::mem::replace(&mut self.backed_up, true)
                        && let Err(e) = self.back_up()
                    {
                        logfile::line(&format!("No backup before Smart setup: {e}"));
                    }
                    let words = PASSAGE.split_whitespace().count();
                    logfile::line(&format!("Smart setup {}, followed you to word {} of {words} in {:.1} s", o.measured, c.word, c.start.elapsed().as_secs_f32()));
                    let before = o.params.output_gain_db;
                    o.params.output_gain_db = smart::output_gain(&o.params, &self.saved.profiles, &c.audio);
                    if o.params.output_gain_db < before {
                        o.notes.push("Loudness turned down so your loudest words stay clear of the limiter. Working on every word, it squashes them and sounds like clipping.".into());
                    }
                    let old = self.saved.params.clone();
                    for n in Node::smart_nodes(&self.saved.params) {
                        n.suggest(&mut self.saved.params, &o.params);
                    }
                    self.smart_report = smart::changes(&old, &self.saved.params);
                    if self.smart_report.is_empty() {
                        self.smart_report.push("Your settings already suit your voice. Nothing changed.".into());
                    }
                    self.smart_report.extend(o.notes);
                    // Suggest offers the full EQ, even where setup kept your own bands.
                    let mut chosen = o.params;
                    if let Some(b) = chosen.bands_mut() {
                        *b = o.full_eq;
                    }
                    self.saved.smart = Some(chosen);
                    self.smart_undo = Some(old);
                    self.ask_save = true;
                }
                // The Undo of an earlier run doesn't belong to this one.
                Err(e) => (self.smart_report, self.smart_undo) = (vec![e], None),
            }
            logfile::line(&format!("Smart setup: {}", self.smart_report.join(" / ")));
            if clips::keep() && !c.audio.is_empty() {
                clips::save("smart", c.audio, None, self.saved.params.clone(), self.saved.profiles.clone());
            }
        }
    }

    /// Audio is running (in tests, shot.rs plays a recording instead of a device).
    fn running(&self) -> bool {
        self.engine.is_some() || cfg!(test) && !self.needs_restart
    }

    fn live_meters(&self) -> Meters {
        if self.running() {
            self.meters.clone()
        } else {
            let quiet = -120.0;
            Meters { in_db: quiet, out_db: quiet, gate_level_db: quiet, reason: "no audio", ..Default::default() }
        }
    }

    fn active_plugin_folder_count(&self) -> usize {
        let std_cnt = standard_plugin_folders()
            .into_iter()
            .filter(|(d, _)| !self.saved.hidden_plugin_dirs.contains(d))
            .count();
        std_cnt + self.saved.plugin_dirs.len()
    }

    /// The search in progress has its list of files already: with a folder added since, another one
    /// comes after it.
    fn start_search(&mut self) {
        self.search_again = self.search.is_some();
        if !self.search_again {
            self.searched = None; // what it still opens, the new one opens again
            let s = &self.saved;
            self.search = Some(plugins::search(s.plugin_dirs.clone(), s.hidden_plugin_dirs.clone(), s.plugin_list.clone(), s.plugin_files.clone()));
        }
    }

    fn back_up(&mut self) -> Result<(), String> {
        self.plugins.store(&mut self.saved.plugins, Duration::from_secs(1));
        backup::save(&ron::to_string(&self.saved).map_err(|e| e.to_string())?)
    }

    /// Loads a backup or a settings file someone sent, keeping this PC's devices. The current
    /// settings are backed up first, so a wrong file is one Restore away from undone.
    fn load_settings_file(&mut self, path: &std::path::Path) {
        let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let Some(settings) = std::fs::read_to_string(path).ok().and_then(|t| backup::settings_in(&t)) else {
            self.settings_toast(ui::Severity::Warning, format!("{name} isn't a Tacet settings file."));
            return;
        };
        let mut loaded = match parse_saved(Some(&settings)) {
            Ok(s) => s,
            Err(e) => {
                self.settings_toast(ui::Severity::Warning, format!("Didn't load {name}: this version of Tacet can't read it ({e})."));
                return;
            }
        };
        if let Err(e) = self.back_up() {
            self.settings_toast(ui::Severity::Warning, format!("Didn't load {name}: couldn't back up your current settings first ({e})."));
            return;
        }
        loaded.devices = self.saved.devices.clone();
        loaded.muted = self.saved.muted;
        loaded.hear.fast = self.saved.hear.fast.clone(); // it was tried on this PC, or wasn't
        loaded.setup_done = true;
        (loaded.easy, loaded.full_size, loaded.full_max) = (self.saved.easy, self.saved.full_size, self.saved.full_max);
        self.plugins.put_away();
        self.saved = loaded;
        (self.smart_report, self.smart_undo, self.ask_save, self.reset_undo, self.preset_edit) = (Vec::new(), None, false, None, None);
        self.settings_toast(ui::Severity::Info, format!("Loaded {name}. Your settings from before are the newest backup."));
        logfile::line(&format!("Loaded settings from {}", path.display()));
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let now = Instant::now();
        let gap = now.duration_since(std::mem::replace(&mut self.last_tick, now));
        let fall = 15.0 * gap.as_secs_f32();
        self.plugin_tick();
        self.rendered_tick();
        self.sync(fall);
        let look = self.tray_look();
        self.viz = false; // set again by ui() if the window still draws
        self.watchdog();
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        // Auto level moves slowly: the graph's points since the last pass (one a second while
        // hidden) get the gain it has now. The pitch would be wrong, so it starts over.
        for k in 1..(gap.as_millis() / 100).min(300) as u32 {
            self.agc_hist.push(self.meters.agc_db, now - gap + Duration::from_millis(100) * k);
        }
        self.agc_hist.push(self.meters.agc_db, now);
        if self.hidden || minimized {
            self.pitch_hist = graphs::History::new((f32::NAN, false), 33);
        } else {
            self.pitch_hist.push((self.meters.pitch_hz.unwrap_or(f32::NAN), self.meters.gate_open), now);
        }
        if let Some(c) = &mut self.calib {
            c.unseen = if minimized { c.unseen.or(Some(now)) } else { None };
        }
        self.smart_step();
        self.watch(fall);
        if self.installed && !self.saved.update_check_off && now >= self.next_update_check {
            self.next_update_check = now + Duration::from_secs(24 * 3600);
            self.updater.check();
        }
        let st = self.updater.state();
        self.log_changes(&st, now);
        if let update::State::Available(r) = &st
            && self.update_dismissed.as_deref() != Some(&r.version)
        {
            // On a Mac without one-click updates, an update is a download you drag in, so it's
            // never started for you.
            if update::ONE_CLICK && self.saved.auto_update {
                if self.may_update() {
                    self.update_now = false;
                    self.updater.download(r.clone());
                }
            } else if !self.saved.update_popup_off {
                self.update_prompt = true;
            }
        }
        // The download took a while, so what counts is what you're doing now.
        if let update::State::Ready(r) = &st
            && (self.update_now || self.saved.auto_update && self.may_update())
        {
            self.updater.apply(r, self.hidden);
        }
        if st == update::State::Restarting && !self.quitting {
            // The updater waits for this copy to close; closing normally saves your settings first.
            self.quitting = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if self.saved.devices.engine() != self.engine_devices && !self.busy() {
            self.restart();
        }
        self.hear_tick();

        let dark = ctx.theme() == egui::Theme::Dark;
        if self.title_dark != Some(dark) {
            ui::refresh_reduced_motion();
            if let Some(h) = self.hwnd {
                ui::setup_window(h, dark);
            }
            self.title_dark = Some(dark);
        }

        if self.hide_in > 0 {
            self.hide_in -= 1;
            if self.hide_in == 0 {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                self.hidden = true;
            }
        }
        let mut show = SHOW.swap(false, Ordering::Relaxed);
        while let Ok(e) = self.tray_events.try_recv() {
            match e {
                TrayIconEvent::DoubleClick { .. } => {
                    show = true;
                    if self.tray_popup_open {
                        self.tray_popup_open = false;
                        self.tray_popup_closing = false;
                        ctx.send_viewport_cmd_to(tray::viewport_id(), ViewportCommand::Visible(false));
                    }
                }
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, position, .. } => {
                    if self.tray_popup_open && !self.tray_popup_closing {
                        self.tray_popup_closing = true;
                        self.tray_popup_anim_at = Instant::now();
                        ctx.request_repaint_of(tray::viewport_id());
                    } else {
                        let ppp = ctx.pixels_per_point().max(1.0);
                        let work = self
                            .hwnd
                            .and_then(ui::monitor_work_area)
                            .or_else(ui::primary_work_area);
                        let (wl, wt, wr, wb) = match work {
                            Some((l, t, r, b)) => (l as f32 / ppp, t as f32 / ppp, r as f32 / ppp, b as f32 / ppp),
                            None => (0.0, 0.0, 1920.0, 1040.0),
                        };
                        let click_x = position.x as f32 / ppp;
                        let click_y = position.y as f32 / ppp;
                        let x = (click_x - tray::SIZE.x * 0.5).clamp(wl + 8.0, (wr - tray::SIZE.x - 8.0).max(wl + 8.0));
                        let y = if click_y >= wb - 20.0 {
                            (wb - tray::SIZE.y - 8.0).max(wt + 8.0)
                        } else {
                            (click_y - tray::SIZE.y - 8.0).clamp(wt + 8.0, (wb - tray::SIZE.y - 8.0).max(wt + 8.0))
                        };
                        self.tray_popup_anchor = Pos2::new(x, y);
                        self.tray_popup_open = true;
                        self.tray_popup_closing = false;
                        self.tray_popup_anim_at = Instant::now();
                        self.tray_popup_had_focus = false;
                        let start_h = if ui::reduced_motion() { tray::SIZE.y } else { 28.0 };
                        let start_pos = Pos2::new(x, y + (tray::SIZE.y - start_h));
                        ctx.send_viewport_cmd_to(tray::viewport_id(), ViewportCommand::OuterPosition(start_pos));
                        ctx.send_viewport_cmd_to(tray::viewport_id(), ViewportCommand::InnerSize(egui::vec2(tray::SIZE.x, start_h)));
                        ctx.send_viewport_cmd_to(tray::viewport_id(), ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd_to(tray::viewport_id(), ViewportCommand::Focus);
                        ctx.request_repaint_of(tray::viewport_id());
                    }
                }
                _ => {}
            }
        }
        while let Ok(e) = self.menu_events.try_recv() {
            if e.id == self.show_id {
                show = true;
            } else if e.id == self.quit_id {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        // Handle close requests in logic(), not ui(): when the window is minimized, occluded,
        // or its redraw is overdue (e.g. holding the X button >250ms), eframe runs logic-only
        // and exits if CancelClose isn't returned from logic().
        let closing = ctx.input(|i| i.viewport().close_requested());
        if closing && self.tray.is_some() && !self.quitting && !self.saved.close_quits {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.hidden = true;
        } else if closing {
            self.quitting = true;
            self.side.quit(); // before the last save, which tells the next start how it ended
        }
        if show {
            self.hidden = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }

        // At most five changes of the tray's logo a second: each one is a call into Explorer.
        if let Some(tray) = self.tray.as_ref().filter(|_| look != self.tray_shows && now >= self.next_dot) {
            let _ = tray.set_icon(self.tray_icons[look as usize].clone());
            if tray_tip(look) != tray_tip(self.tray_shows) {
                let _ = tray.set_tooltip(Some(tray_tip(look)));
            }
            (self.tray_shows, self.next_dot) = (look, now + Duration::from_millis(200));
        }
        if self.playback.as_ref().is_some_and(|(_, end)| Instant::now() >= *end) {
            self.stop_playback();
        }
        let unseen = self.hidden || minimized;
        if unseen {
            self.plugins.hide_all_docked_except(None);
        }
        // eframe saves every 30 s, but only when it draws. Mute is kept at once: after a crash
        // you're still muted. So is how a faster way for Hear myself did.
        if (unseen && now >= self.next_save || self.saved.muted != self.muted_kept || self.side.on_disk && !self.side.tries())
            && let Some(storage) = frame.storage_mut()
        {
            self.next_save = now + Duration::from_secs(30);
            self.save(storage);
            storage.flush();
        }
        // Something on screen or under way: 30 a second (eframe makes that 10 with no window up), and as
        // often as the screen can while you read to Smart setup, so each word lights up at once.
        // Otherwise a housekeeping pass a second, and the watchdog's on time; the tray, audio
        // errors, plugins, the updater, the gate and a second launch wake() it in between.
        let live = !unseen
            || self.hide_in > 0
            || self.tray_popup_open
            || self.calib.is_some()
            || self.record_progress.is_some()
            || self.meters.learning.is_some()
            || self.playback.is_some()
            || self.side.busy()
            || self.rendering.is_some()
            || self.search.is_some()
            || self.plugins.settling()
            || look != self.tray_shows && self.tray.is_some();
        ctx.request_repaint_after(match self.next_check.saturating_duration_since(now) {
            _ if !unseen && self.calib.as_ref().is_some_and(|c| c.reading) => Duration::from_millis(8),
            _ if live => Duration::from_millis(33),
            check if !check.is_zero() => check.min(Duration::from_secs(1)),
            _ => Duration::from_secs(1),
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui::after_dialogs(&ctx);
        if !self.sized {
            self.size_window(&ctx, false);
        }
        if !self.saved.easy {
            ui::handle_window_resize(&ctx);
            // What Easy view goes back to. A maximized window doesn't say what size it had before.
            let (window, max) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().maximized == Some(true)));
            self.saved.full_max = max;
            if let Some(r) = window.filter(|r| !max && r.width() >= FULL_MIN.x) {
                self.saved.full_size = Some(r.size().into());
            }
        }
        // A settings file dropped on the window (a backup, or one a friend sent) loads.
        if !self.saved.easy
            && let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
        {
            self.load_settings_file(&path);
            self.goto(Page::Settings);
        }
        if ctx.options(|o| o.theme_preference) != self.saved.theme {
            ctx.set_theme(self.saved.theme);
        }
        ui::set_accent(&ctx, self.saved.accent_color);

        self.viz = !self.hidden;
        let dt = ctx.input(|i| i.unstable_dt);
        let m = self.live_meters();
        let out_db = self.out_db(&m);
        ui::ease_towards(&mut self.meter_out_smooth, out_db, dt, 0.14);
        ui::ease_towards(&mut self.meter_in_smooth, m.in_db.clamp(-60.0, 0.0), dt, 0.14);

        // Always keep the secondary tray popup viewport registered so logic() can show it
        // instantaneously even while the main window is hidden in the tray.
        if !cfg!(test) {
            self.tray_popup_viewport(&ctx, &m);
        }
        if self.hidden {
            self.plugins.hide_all_docked_except(None);
            return;
        }
        self.slow.look(&m, ctx.input(|i| i.time));

        // Whatever was held down last frame is what the audio hears now; buttons re-arm it.
        self.ab_shown = self.ab_hold.take();
        self.listen_shown = std::mem::take(&mut self.listen_hold);
        self.fx_shown = 0;

        if self.update_prompt {
            self.update_popup(&ctx);
        }
        if self.show_notices {
            self.notices(&ctx);
        }

        self.active_docked_plugin = None;
        if self.saved.easy {
            self.easy_window(ui);
        } else {
            self.window(ui, &m);
        }
        self.plugins.hide_all_docked_except(self.active_docked_plugin);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // The last save waits for them longer.
        self.plugins.store(&mut self.saved.plugins, Duration::from_millis(if self.quitting { 1000 } else { 20 }));
        // Plugins nothing uses any more (not the rack, a preset, Smart setup or an Undo).
        let s = &self.saved;
        let used: Vec<u32> = [Some(&s.params), s.smart.as_ref(), self.reset_undo.as_ref(), self.smart_undo.as_ref()]
            .into_iter()
            .flatten()
            .chain(s.presets.iter().map(|p| &p.params))
            .flat_map(|p| p.plugins())
            .collect();
        self.saved.plugins.retain(|e| used.contains(&e.key));
        // To the next start, one that's being tried means Tacet went down with it.
        let waits = self.saved.hear.fast.take_if(|f| f.went == hear::Went::Trying && !self.side.tries());
        self.side.on_disk = self.side.tries();
        eframe::set_value(storage, eframe::APP_KEY, &self.saved);
        self.muted_kept = self.saved.muted;
        // eframe saves every 30 s; the safe copy is only rewritten when something changed.
        if let Ok(text) = ron::to_string(&self.saved)
            && text != self.kept
        {
            match backup::keep(&text) {
                Ok(()) => self.kept = text,
                Err(e) => logfile::line(&format!("Couldn't save the settings' safe copy: {e}")),
            }
        }
        self.saved.hear.fast = waits.or(self.saved.hear.fast.take());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Audio first: nothing may still be processing a plugin when it unloads.
        self.engine = None;
        self.side.quit();
        self.plugins.shutdown();
        self.side.wait();
    }
}

/// The folders a scan searches (labelled by format), pre-filled in Settings -> Plugins.
fn standard_plugin_folders() -> Vec<(std::path::PathBuf, &'static str)> {
    plugins::default_dirs().into_iter().map(|(d, f)| (d, f.name())).collect()
}

/// What the tray's logo says when pointed at.
fn tray_tip(look: Look) -> &'static str {
    match look {
        Look::Muted => "Tacet: muted, nobody hears you",
        _ => APP_NAME,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem(String);

    impl eframe::Storage for Mem {
        fn get_string(&self, _: &str) -> Option<String> {
            Some(self.0.clone())
        }
        fn set_string(&mut self, _: &str, value: String) {
            self.0 = value;
        }
        fn remove_string(&mut self, _: &str) {}
        fn flush(&mut self) {}
    }

    /// The gate can flip a hundred times a second; the GUI hears of it a few times, and always
    /// of the last one.
    #[test]
    fn the_gate_wakes_the_gui_a_few_times_a_second_and_never_misses_the_last_change() {
        use std::sync::atomic::AtomicU32;
        let (gate, seen, calls) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (g, s, c) = (gate.clone(), seen.clone(), calls.clone());
        let t = relay(Duration::from_millis(100), move || {
            s.store(g.load(Ordering::SeqCst), Ordering::SeqCst);
            c.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let start = Instant::now();
        for i in 1..=30 {
            gate.store(i, Ordering::SeqCst);
            t.unpark();
            std::thread::sleep(Duration::from_millis(10));
        }
        while seen.load(Ordering::SeqCst) != 30 && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen.load(Ordering::SeqCst), 30);
        // By the clock: a busy machine stretches the loop above.
        let (n, most) = (calls.load(Ordering::SeqCst), start.elapsed().as_millis() as u32 / 100 + 1);
        assert!((2..=most).contains(&n), "{n} calls for 30 changes, at most {most}");
    }

    #[test]
    fn suggested_gate_follows_the_input_gain_you_kept() {
        let s = Params { input_gain_db: 12.0, gate_threshold_db: -49.0, ..Params::default() };
        let mut p = Params { input_gain_db: 6.0, ..Params::default() };
        Node::Gate.suggest(&mut p, &s);
        assert_eq!(p.gate_threshold_db, -55.0, "6 dB less gain than suggested: threshold 6 dB lower");
        assert_eq!(p.input_gain_db, 6.0, "the gate's Suggest leaves the gain alone");
    }

    /// Mint is the default since 0.14.0; the test builds before it saved a blue nobody had picked.
    #[test]
    fn an_older_test_build_turns_mint_and_keeps_the_rest() {
        let s: Saved = ron::from_str("(accent:Blue,theme:Dark,muted:true)").unwrap();
        assert!(s.accent_color == ui::Accent::Mint && s.theme == egui::ThemePreference::Dark && s.muted);
        let s: Saved = ron::from_str("(accent_color:Windows,hear:(raw:true))").unwrap();
        assert!(s.accent_color == ui::Accent::Windows && s.hear == hear::Hear { raw: true, ..Default::default() });
    }

    #[test]
    fn a_preset_changes_the_style_but_keeps_what_smart_setup_measured() {
        // Presets made on a first start, before Smart setup ran.
        let presets = starter_presets(&Params::default());
        let mut tuned = Params { input_gain_db: 18.0, gate_threshold_db: -38.0, output_gain_db: -4.0, ..Params::default() };
        (tuned.comp_mut().unwrap().makeup_db, tuned.comp_mut().unwrap().auto_gain) = (2.0, true);
        tuned.bands_mut().unwrap()[1] = Some(Band::new(BandKind::Bell, 300.0, 1.0, -3.0));
        tuned.tone_mut().unwrap().output_db = 1.5;
        let singing = with_preset(&tuned, &presets[1]);
        assert_eq!((singing.input_gain_db, singing.gate_threshold_db, singing.output_gain_db), (18.0, -38.0, -4.0));
        assert_eq!((singing.bands(), singing.comp().unwrap().makeup_db), (tuned.bands(), 2.0));
        assert_eq!((singing.first(FxKind::Eq).unwrap().fx, singing.comp().unwrap().auto_gain), (tuned.first(FxKind::Eq).unwrap().fx, true), "what goes with them too");
        assert_eq!((singing.gate_hold_ms, singing.comp().unwrap().ratio), (900.0, 2.0), "the Singing style itself");
        assert!(same_preset(&presets[1], &singing) && !same_preset(&presets[2], &singing));
    }

    #[test]
    fn old_fixed_eq_save_loads_as_bands() {
        // A real save from before the parametric EQ.
        let old = r#"(devices:(input:"Test Microphone",output:"CABLE Input (VB-Audio Virtual Cable)",monitor:None,echo_ref:None),params:(bypass:false,input_gain_db:0.0,denoise:true,denoise_strength:1.0,sing_protect:0.3,gate:false,gate_threshold_db:-50.0,vad_threshold:0.5,gate_hold_ms:400.0,gate_floor_db:-60.0,learn_match:3.0,agc:true,agc_target_db:-14.0,agc_max_gain_db:15.0,eq:true,low_cut_hz:165.0,low_gain_db:0.0,mid_freq_hz:300.0,mid_gain_db:2.8,high_gain_db:3.0,deess:true,deess_threshold_db:-24.0,comp:true,comp_threshold_db:-24.0,comp_ratio:3.0,comp_attack_ms:5.0,comp_release_ms:120.0,comp_makeup_db:4.0,output_gain_db:6.0),profiles:(noises:[],keep:None))"#;
        let mut store = Mem(old.into());
        let s = load(&store);
        assert_eq!(s.devices.input, "Test Microphone", "settings were thrown away");
        assert_eq!(s.params.output_gain_db, 6.0);
        let b = *s.params.bands().unwrap();
        assert_eq!(b[0].map(|b| (b.kind, b.freq)), Some((BandKind::LowCut, 165.0)));
        assert!(b[1].is_none(), "0 dB low shelf should not become a band");
        assert_eq!(b[2].map(|b| (b.kind, b.freq, b.gain_db)), Some((BandKind::Bell, 300.0, 2.8)));
        assert_eq!(b[3].map(|b| (b.kind, b.gain_db)), Some((BandKind::HighShelf, 3.0)));
        // Starter presets are built from these settings, so the EQ carries into all of them.
        let names: Vec<&str> = s.presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Talking", "Singing", "Gaming"]);
        assert!(same_preset(&s.presets[0], &s.params), "Talking should match the loaded settings");
        assert!(s.presets.iter().all(|p| p.params.bands() == s.params.bands()));

        // After one save the file has bands only, and editing them sticks.
        let mut edited = s;
        edited.params.bands_mut().unwrap()[4] = Some(Band::new(BandKind::Notch, 60.0, 8.0, 0.0));
        eframe::set_value(&mut store, eframe::APP_KEY, &edited);
        assert!(!store.0.contains("low_cut_hz"));
        assert_eq!(load(&store).params.bands(), edited.params.bands());
    }

    /// The app as it starts with this in its settings file.
    fn start(first_start: bool, saved: &str) -> App {
        let store = Mem(saved.into());
        let mut cc = eframe::CreationContext::_new_kittest(Default::default());
        cc.storage = Some(&store);
        App::new(&cc, first_start)
    }

    /// Only who has nothing saved gets the small window and its first steps.
    #[test]
    fn only_a_first_start_opens_in_easy_view() {
        let root = std::env::temp_dir().join(format!("tacet-first-start-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        backup::run(&data);
        assert!(first_start(&data));
        for (name, text) in [("app.ron", "{}"), ("settings.ron", "{}"), ("app.ron", "cut o")] {
            std::fs::write(data.join(name), text).unwrap();
            backup::run(&data);
            assert!(!first_start(&data), "{name}: {text}");
            std::fs::remove_dir_all(&root).unwrap();
            std::fs::create_dir_all(&data).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();

        let app = start(true, "");
        assert!(app.saved.easy && !app.saved.setup_done && app.first_step() == Some(1));
        assert_eq!(app.saved.auto_update, cfg!(windows));
        // Settings that can't be read, and a save from before Setup was through.
        for old in ["cut o", &ron::to_string(&Saved::default()).unwrap()] {
            let app = start(false, old);
            assert!(!app.saved.easy && !app.saved.auto_update && app.page == Page::Setup, "{old}");
        }
    }

    /// The PC restarted for the cable: Tacet starts in the tray, but its steps aren't through.
    #[test]
    fn a_hidden_start_shows_the_first_steps() {
        for (easy, setup_done, hides) in [(true, false, false), (true, true, true), (false, false, true), (false, true, true)] {
            let devices = Devices { input: "Microphone".into(), ..Default::default() };
            let mut app = start(false, &ron::to_string(&Saved { easy, setup_done, devices, ..Default::default() }).unwrap());
            app.start_hidden();
            assert_eq!(app.hide_in > 0, hides, "easy {easy}, set up {setup_done}");
            assert_eq!(easy && app.first_step() == Some(1), !hides);
        }
    }

    /// An update restarts the app by itself: whoever pressed Mute before is still muted, from the
    /// first sample, and the tray says so.
    #[test]
    fn mute_outlives_a_restart() {
        let start = |saved: &Saved| start(false, &ron::to_string(saved).unwrap());
        let app = start(&Saved { muted: true, setup_done: true, ..Default::default() });
        assert!(app.saved.muted && app.shared.lock().unwrap().mute_sent && app.tray_shows == Look::Muted);
        let app = start(&Saved::default());
        assert!(!app.saved.muted && !app.shared.lock().unwrap().mute_sent && app.tray_shows == Look::Plain);
        // Someone's settings file, or a backup, neither mutes you nor puts you on air.
        let path = std::env::temp_dir().join("tacet-mute-test.ron");
        let file = std::collections::HashMap::from([(eframe::APP_KEY, ron::to_string(&Saved::default()).unwrap())]);
        std::fs::write(&path, ron::to_string(&file).unwrap()).unwrap();
        let mut app = start(&Saved { muted: true, ..Default::default() });
        app.load_settings_file(&path);
        assert!(app.saved.muted && app.saved.setup_done);
    }

    /// A faster way for Hear myself that waits for its turn isn't one Tacet went down with.
    #[test]
    fn only_a_try_under_way_is_saved_as_one() {
        use hear::{Fast, Went};
        let mut app = start(false, &ron::to_string(&Saved::default()).unwrap());
        for (went, kept) in [(Went::Trying, false), (Went::Well { blip: false }, true)] {
            app.saved.hear.fast = Some(Fast { went, ..Default::default() });
            let (mut store, fast) = (Mem(String::new()), app.saved.hear.fast.clone());
            eframe::App::save(&mut app, &mut store);
            assert!(parse_saved(Some(&store.0)).unwrap().hear.fast == fast.clone().filter(|_| kept) && app.saved.hear.fast == fast);
        }
    }

    #[test]
    fn the_echo_choice_keeps_its_saved_text_and_shows_the_new_name() {
        if cfg!(windows) {
            assert_eq!(audio::EVERYTHING, "Everything you hear (except MicClean)", "people's settings hold it");
            assert_eq!(echo_label(audio::EVERYTHING), "Everything you hear (except Tacet)");
        }
        assert_eq!(echo_label("MicClean"), "MicClean", "a device keeps its own name");
    }

    #[test]
    fn a_window_moves_only_as_far_as_its_screen_needs() {
        let screen = Rect::from_min_max(Pos2::new(-1920.0, 0.0), Pos2::new(0.0, 1040.0));
        let at = |x, y, w, h| {
            let r = place(Pos2::new(x, y), egui::vec2(w, h), screen);
            [r.min.x, r.min.y, r.width(), r.height()]
        };
        assert_eq!(at(-1000.0, 100.0, 440.0, 620.0), [-1000.0, 100.0, 440.0, 620.0]);
        assert_eq!(at(-300.0, 900.0, 1320.0, 820.0), [-1320.0, 220.0, 1320.0, 820.0]);
        assert_eq!(at(-2000.0, -9.0, 2560.0, 1400.0), [-1920.0, 0.0, 1920.0, 1040.0], "never larger than the screen");
    }

    #[test]
    fn a_0_8_save_keeps_every_setting() {
        // A real 0.8.0 save (presets cut to one). Any field that changes type must still read
        // this, or the whole file fails and every setting goes back to defaults.
        let old = r#"(devices:(input:"Loop-back 1/2 (Audient iD24)",input_channel:None,output:"CABLE Input (VB-Audio Virtual Cable)",monitor:None,echo_ref:Some("Analogue 1/2 (Audient iD24)"),exclusive_output:true),params:(bypass:false,input_gain_db:16.0,denoise:true,denoise_strength:1.0,sing_protect:0.75,gate:false,gate_threshold_db:-66.0,vad_threshold:0.5,gate_hold_ms:400.0,gate_floor_db:-60.0,gate_attack_ms:3.0,gate_release_ms:60.0,gate_hysteresis_db:6.0,learn_match:3.9,agc:true,agc_target_db:-22.0,agc_max_gain_db:15.0,eq:true,bands:(Some((kind:LowCut,freq:170.0,gain_db:0.0,q:0.71,on:true)),None,None,Some((kind:Bell,freq:3200.0,gain_db:1.0,q:1.0,on:true)),None),deess:true,deess_threshold_db:-39.0,comp:true,comp_threshold_db:-30.0,comp_ratio:3.0,comp_attack_ms:5.0,comp_release_ms:120.0,comp_makeup_db:4.0,output_gain_db:4.0),profiles:(noises:[],keep:None),update_check_off:false,update_popup_off:false,auto_update:true,presets:[(name:"Talking",params:(bypass:false,input_gain_db:16.0,denoise:true,denoise_strength:1.0,sing_protect:0.3,gate:true,gate_threshold_db:-67.0,vad_threshold:0.5,gate_hold_ms:400.0,gate_floor_db:-12.0,gate_attack_ms:2.0,gate_release_ms:60.0,gate_hysteresis_db:6.0,learn_match:3.0,agc:true,agc_target_db:-14.0,agc_max_gain_db:15.0,eq:true,bands:(Some((kind:LowCut,freq:165.0,gain_db:0.0,q:0.71,on:true)),None,Some((kind:Bell,freq:300.0,gain_db:2.8,q:1.0,on:true)),Some((kind:HighShelf,freq:4271.0,gain_db:3.0,q:0.71,on:true)),None),deess:true,deess_threshold_db:-24.0,comp:true,comp_threshold_db:-21.0,comp_ratio:3.0,comp_attack_ms:5.0,comp_release_ms:120.0,comp_makeup_db:0.0,output_gain_db:6.0))],presets_seeded:true,nav_compact:false,smart:Some((bypass:false,input_gain_db:16.0,denoise:true,denoise_strength:0.85,sing_protect:0.3,gate:true,gate_threshold_db:-66.0,vad_threshold:0.5,gate_hold_ms:400.0,gate_floor_db:-60.0,gate_attack_ms:3.0,gate_release_ms:60.0,gate_hysteresis_db:6.0,learn_match:3.9,agc:false,agc_target_db:-18.7,agc_max_gain_db:15.0,eq:true,bands:(Some((kind:LowCut,freq:170.0,gain_db:0.0,q:0.707,on:true)),None,None,None,Some((kind:HighShelf,freq:8000.0,gain_db:-2.0,q:0.707,on:true))),deess:true,deess_threshold_db:-39.0,comp:true,comp_threshold_db:-30.0,comp_ratio:3.0,comp_attack_ms:5.0,comp_release_ms:120.0,comp_makeup_db:4.0,output_gain_db:4.0)),setup_done:true)"#;
        let s = parse_saved(Some(old)).unwrap();
        let app = start(false, old);
        assert!(!app.saved.easy && app.first_step().is_none(), "who has settings keeps the whole window");
        assert_eq!(s.devices.echo_ref.as_deref(), Some("Analogue 1/2 (Audient iD24)"));
        assert_eq!((s.params.input_gain_db, s.params.learn_match, s.params.agc_target_db), (16.0, 3.9, -22.0));
        assert_eq!((s.presets.len(), s.presets[0].params.gate_floor_db), (1, -12.0));
        assert!(s.setup_done && s.auto_update && s.smart.is_some());
        // Its fixed effects became a rack, in their old order, with their settings: in the
        // settings, the preset and the Smart setup record alike.
        let kinds: Vec<(FxKind, bool)> = s.params.rack.iter().flatten().map(|f| (f.fx.kind(), f.on)).collect();
        assert_eq!(kinds, [(FxKind::Eq, true), (FxKind::Air, false), (FxKind::Deess, true), (FxKind::Warmth, false), (FxKind::Comp, true)]);
        assert_eq!(s.params.bands().unwrap()[3].map(|b| (b.freq, b.gain_db)), Some((3200.0, 1.0)));
        assert_eq!((s.params.deess_threshold(), s.params.comp().unwrap().threshold_db), (-39.0, -30.0));
        let talking = &s.presets[0].params;
        assert_eq!((talking.bands().unwrap()[2].map(|b| b.freq), talking.comp().unwrap().threshold_db), (Some(300.0), -21.0));
        assert_eq!(s.smart.as_ref().unwrap().bands().unwrap()[4].map(|b| b.gain_db), Some(-2.0));
        // One from before bands were saved gets the 80 Hz low cut every EQ starts with.
        assert_eq!(OldFx::default().bands[0].map(|b| (b.kind, b.freq)), Some((BandKind::LowCut, 80.0)));
        // Saved again, it has a rack and loads as it is.
        let again = ron::to_string(&s).unwrap();
        assert!(!again.contains("deess_threshold_db"));
        assert!(parse_saved(Some(&again)).unwrap().params == s.params);
        // One that can't be read starts from the defaults, starter presets included.
        let bad = load(&Mem("(setup_done:Some(true))".into()));
        assert_eq!((bad.devices.input.as_str(), bad.presets.len()), ("", 3));
    }
}
