#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appicon;
mod audio;
mod backup;
mod clips;
mod dsp;
mod graphs;
#[cfg(windows)]
mod install;
mod logfile;
mod os;
mod plugins;
mod smart;
mod ui;
mod update;

use audio::{Devices, Engine, Shared, Stats};
use dsp::{Band, BandKind, Denoiser, Fx, FxKind, Kind, Meters, NoiseProfile, Params, Profiles, SPEC_BINS, SPEC_LO, SPEC_SPAN};
use eframe::egui::{self, Align, Color32, Layout, Pos2, Rect, RichText, Stroke, ViewportCommand};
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
    let hidden = std::env::args().any(|a| a == "--minimized");
    let app_title = if os::TEST_FEED.is_some() { "TacetTest" } else { "Tacet" };
    let options = eframe::NativeOptions {
        // eframe's own default on Windows; on a Mac it would skip the data folder.
        persistence_path: Some(os::settings_dir().join("app.ron")),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1320.0, 820.0])
            .with_min_inner_size([720.0, 520.0])
            .with_decorations(false)
            .with_title(app_title)
            .with_icon(Arc::new(egui::IconData { rgba: icon_rgba(true), width: ICON, height: ICON }))
            .with_visible(!hidden),
        ..Default::default()
    };
    eframe::run_native(
        "MicClean",
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc);
            // eframe shows the window after its first paint whatever with_visible says,
            // so a hidden start hides it again on frame 2. ponytail: costs a one-frame flash.
            app.hide_in = if hidden { 2 } else { 0 };
            Ok(Box::new(app))
        }),
    )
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
    /// What the last plugin search found.
    plugin_list: Vec<plugins::Info>,
    /// Folders you added for the plugin search, on top of the usual ones.
    plugin_dirs: Vec<std::path::PathBuf>,
    /// Closing the window quits the app instead of hiding to the tray.
    close_quits: bool,
    /// Stored inverted so Default means show labels on tabs.
    hide_labels: bool,
    /// True once the initial automatic plugin scan has completed.
    plugins_scanned: bool,
    /// Default plugin folders the user explicitly removed in Settings.
    hidden_plugin_dirs: Vec<std::path::PathBuf>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Preset {
    name: String,
    params: Params,
}

/// `current` with a preset picked: a preset is a style (its rack included), so what Smart
/// setup measured for your mic and voice (input gain, gate level, the first Tone's EQ, the
/// first compressor's level, loudness) stays, and so does Bypass (a listening aid, not part of
/// a preset).
fn with_preset(current: &Params, preset: &Params) -> Params {
    let mut p = Params {
        bypass: current.bypass,
        input_gain_db: current.input_gain_db,
        gate_threshold_db: current.gate_threshold_db,
        output_gain_db: current.output_gain_db,
        ..preset.clone()
    };
    if let (Some(b), Some(mine)) = (p.bands_mut(), current.bands()) {
        *b = *mine;
    }
    if let (Some(c), Some(mine)) = (p.comp_mut(), current.comp()) {
        (c.threshold_db, c.makeup_db) = (mine.threshold_db, mine.makeup_db);
    }
    p
}

/// The current settings are this preset's style.
fn same_preset(preset: &Params, current: &Params) -> bool {
    with_preset(current, preset) == *current
}

/// Talking = your settings as they are; Singing and Gaming are small changes from there,
/// so your EQ and gains carry into all three.
fn starter_presets(current: &Params) -> Vec<Preset> {
    let talking = Params { bypass: false, ..current.clone() };
    let mut singing = Params { sing_protect: 0.7, gate_hold_ms: 900.0, gate_hysteresis_db: 10.0, ..talking.clone() };
    if let Some(c) = singing.comp_mut() {
        c.ratio = 2.0;
    }
    if let Some(t) = singing.deess_threshold_mut() {
        *t += 4.0;
    }
    let gaming = Params { denoise_strength: 1.0, sing_protect: 0.1, gate_hold_ms: 250.0, vad_threshold: 0.6, ..talking.clone() };
    [("Talking", talking), ("Singing", singing), ("Gaming", gaming)]
        .into_iter()
        .map(|(name, params)| Preset { name: name.into(), params })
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
    bands: [Option<Band>; dsp::BANDS],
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
        let comp = dsp::Comp { threshold_db: -24.0, ratio: 3.0, attack_ms: 5.0, release_ms: 120.0, makeup_db: 4.0 };
        let Fx::Eq { bands } = FxKind::Eq.new() else { unreachable!() };
        Self {
            rack: false,
            eq: true,
            bands,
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
        };
        let fx = [
            (self.eq, Fx::Eq { bands: self.bands }),
            (false, FxKind::Air.new()),
            (self.deess, Fx::Deess { threshold_db: self.deess_threshold_db }),
            (self.warmth, Fx::Warmth { amount: self.warmth_amount }),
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
        let band = |kind, freq, q, gain_db| Some(Band { kind, freq, gain_db, q, on: true });
        let boost = |kind, freq, q, gain_db: f32| if gain_db != 0.0 { band(kind, freq, q, gain_db) } else { None };
        *bands = [
            band(BandKind::LowCut, o.low_cut_hz, 0.707, 0.0),
            boost(BandKind::LowShelf, 200.0, 0.707, o.low_gain_db),
            boost(BandKind::Bell, o.mid_freq_hz, 1.0, o.mid_gain_db),
            boost(BandKind::HighShelf, 5000.0, 0.707, o.high_gain_db),
            None,
        ];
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
const TRAY_POPUP_TITLE: &str = if os::TEST_FEED.is_some() { "TacetTestTray" } else { "TacetTray" };
const TRAY_POPUP_W: f32 = 320.0;
const TRAY_POPUP_H: f32 = 300.0;

fn tray_popup_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("tacet_tray_popup")
}

/// Displays an echo reference name with Tacet branding without changing the saved string.
fn echo_label(name: &str) -> String {
    if name == audio::EVERYTHING {
        "Everything you hear (except Tacet)".into()
    } else {
        name.to_string()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Input,
    CleanUp,
    Effects,
    Protect,
    Output,
    Settings,
}

impl Tab {
    const ALL: [Tab; 6] = [
        Tab::Input,
        Tab::CleanUp,
        Tab::Effects,
        Tab::Protect,
        Tab::Output,
        Tab::Settings,
    ];

    fn index(self) -> usize {
        match self {
            Tab::Input => 0,
            Tab::CleanUp => 1,
            Tab::Effects => 2,
            Tab::Protect => 3,
            Tab::Output => 4,
            Tab::Settings => 5,
        }
    }

    fn prefix(self) -> Option<&'static str> {
        match self {
            Tab::Input => Some("1"),
            Tab::CleanUp => Some("2"),
            Tab::Effects => Some("3"),
            Tab::Protect => Some("4"),
            Tab::Output => Some("5"),
            Tab::Settings => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tab::Input => "Input",
            Tab::CleanUp => "Clean up",
            Tab::Effects => "Effects",
            Tab::Protect => "Protect",
            Tab::Output => "Output",
            Tab::Settings => "Settings",
        }
    }
}

/// Footer / top-strip tool panel overlay.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Presets,
    TestMic,
    Learn,
    Scope,
    Setup,
    Smart,
}

/// What a problem banner's button does.
#[derive(Clone, Copy)]
enum Fix {
    Setup,
    Restart,
    BypassOff,
    SoundSettings,
    Quieter,
    EchoEverything,
}

/// What you listen on: the system's default playback device, unless that's the cable. (On
/// Windows only VB-Cable's CABLE ends: Voicemeeter's "VB-Audio" outputs are real listening.)
fn listen_device(outputs: &[String]) -> Option<String> {
    let cable = |n: &String| if cfg!(windows) { n.contains("CABLE") } else { audio::is_cable(n) };
    audio::default_output_name().filter(|n| !cable(n)).or_else(|| outputs.iter().find(|n| !cable(n)).cloned())
}

/// What echo cancellation can listen to: every app but MicClean (the default), or one device.
fn echo_choices(outputs: &[String]) -> Vec<String> {
    std::iter::once(audio::EVERYTHING.to_string()).chain(outputs.iter().cloned()).collect()
}

/// A box in the signal chain; clicking one opens its settings under the chain.
#[derive(Clone, Copy, PartialEq)]
enum Node {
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
            Node::Input => "Your mic",
            Node::Echo => "Echo cancellation",
            Node::Noise => "Noise removal",
            Node::Gate => "Mute between words",
            Node::Level => "Even out volume",
            Node::Fx(_) => "Effect",
            Node::Limiter => "Clip guard",
            Node::Output => "What gets sent",
        }
    }

    /// Its title, a rack effect's by its kind (a plugin's by its own name).
    fn name(self, p: &Params, plugins: &[plugins::Entry]) -> String {
        match self {
            Node::Fx(i) => match p.rack[i] {
                Some(dsp::Slot { fx: Fx::Plugin { key }, .. }) => plugins.iter().find(|e| e.key == key).map_or("Plugin".into(), |e| e.info.name.clone()),
                s => s.map_or("Effect", |s| s.fx.kind().title()).into(),
            },
            n => n.title().into(),
        }
    }

    /// The step's on/off switch, for those that have one.
    fn switch(self, p: &mut Params) -> Option<&mut bool> {
        match self {
            Node::Noise => Some(&mut p.denoise),
            Node::Gate => Some(&mut p.gate),
            Node::Level => Some(&mut p.agc),
            Node::Fx(i) => p.rack[i].as_mut().map(|s| &mut s.on),
            Node::Input | Node::Echo | Node::Limiter | Node::Output => None,
        }
    }

    /// Puts this box's settings back to the defaults. Its on/off switch stays as it is.
    fn reset(self, p: &mut Params) {
        let d = Params::default();
        match self {
            Node::Input => p.input_gain_db = d.input_gain_db,
            Node::Echo => {}
            Node::Noise => (p.denoise_strength, p.sing_protect) = (d.denoise_strength, d.sing_protect),
            Node::Gate => {
                (p.gate_threshold_db, p.gate_hysteresis_db, p.vad_threshold) = (d.gate_threshold_db, d.gate_hysteresis_db, d.vad_threshold);
                (p.gate_hold_ms, p.gate_attack_ms, p.gate_release_ms) = (d.gate_hold_ms, d.gate_attack_ms, d.gate_release_ms);
                p.gate_floor_db = d.gate_floor_db;
            }
            Node::Level => (p.agc_target_db, p.agc_max_gain_db) = (d.agc_target_db, d.agc_max_gain_db),
            Node::Fx(i) => {
                // A plugin's settings are its own (in its window).
                if let Some(s) = p.rack[i].as_mut().filter(|s| s.fx.kind() != FxKind::Plugin) {
                    s.fx = s.fx.kind().new();
                }
            }
            Node::Limiter | Node::Output => p.output_gain_db = d.output_gain_db,
        }
    }

    /// Smart setup chooses settings for this box: the fixed steps it sets, and the first rack
    /// effect of each kind it sets.
    fn smart(self, p: &Params) -> bool {
        match self {
            Node::Input | Node::Noise | Node::Gate | Node::Limiter | Node::Output => true,
            Node::Fx(i) => p.rack[i].is_some_and(|s| s.fx.kind() != FxKind::Plugin && p.first(s.fx.kind()).is_some_and(|f| f.id == s.id)),
            Node::Echo | Node::Level => false,
        }
    }

    /// The boxes Smart setup chooses settings for in `p`.
    fn smart_nodes(p: &Params) -> Vec<Node> {
        let fixed = [Node::Input, Node::Noise, Node::Gate, Node::Limiter, Node::Output];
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
                    (Fx::Eq { bands }, Fx::Eq { bands: b }) => *bands = b,
                    (Fx::Deess { threshold_db }, Fx::Deess { threshold_db: t }) => *threshold_db = t,
                    (Fx::Warmth { .. }, Fx::Warmth { .. }) => (mine.on, mine.fx) = (chosen.on, chosen.fx),
                    // Attack and release stay yours.
                    (Fx::Comp(c), Fx::Comp(cs)) => (c.threshold_db, c.ratio, c.makeup_db) = (cs.threshold_db, cs.ratio, cs.makeup_db),
                    _ => {}
                }
            }
            Node::Limiter | Node::Output => p.output_gain_db = s.output_gain_db,
            Node::Echo | Node::Level => {}
        }
    }
}
/// Smart setup in progress: room noise first, then you reading, one sample per audio frame.
struct Calib {
    start: Instant,
    /// Last meters frame sampled, so a frame isn't counted twice.
    frame: u64,
    quiet: Vec<smart::Quiet>,
    talk: Vec<smart::Take>,
    /// Your mic before the chain, to try the chosen settings on. Arrives just before the end.
    audio: Option<Vec<f32>>,
    /// Keep-clips only (clips.rs): the mic before echo cancellation, and its reference.
    taps: Option<(Vec<f32>, Vec<f32>)>,
}

const CALIB_QUIET: f32 = 3.0;
const CALIB_END: f32 = 18.0;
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
    eq_ui: graphs::EqEditor,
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
    /// The tray's icon with its dot off and on.
    tray_icons: [Option<tray_icon::Icon>; 2],
    /// When the dot may change again.
    next_dot: Instant,
    tray_events: Receiver<TrayIconEvent>,
    menu_events: Receiver<MenuEvent>,
    tray_open: bool,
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
    preset_name: String,
    /// A/B: the stage being held off this frame, and the one the audio got (and the button shows).
    ab_hold: Option<Stage>,
    ab_shown: Option<Stage>,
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
    /// What the last backup, restore or dropped file did.
    backup_msg: String,
    tab: Tab,
    prev_tab: Tab,
    tab_changed_at: Instant,
    tab_slide_dir: f32,
    /// Selected step inside Clean up (0..4) and Effects (rack position).
    sel_cleanup: usize,
    sel_effect: usize,
    /// Selection outline retract -> move -> extend animation state.
    sel_anim_tab: Tab,
    sel_anim_from: usize,
    sel_anim_to: usize,
    sel_anim_at: Instant,
    /// Active footer or top-strip tool drawer/overlay.
    tool: Option<Tool>,
    /// Momentary Hold bypass in the top strip.
    bypass_hold: bool,
    /// Grow the window once, on the first frame it shows, until its content fits.
    fit_window: bool,
    /// Mute output toggle (tray popup).
    mute_output: bool,
    /// Smoothed output level for the eased top-strip meter (dBFS).
    meter_out_smooth: f32,
    /// Last frame timestamp for smooth ~300 ms meter easing.
    last_ui_time: Instant,
    /// Transient status toast in Settings header.
    settings_msg: Option<(String, Instant)>,
    calib: Option<Calib>,
    /// What the last Smart setup changed (or why it couldn't), and the settings from before it.
    smart_report: Vec<String>,
    smart_undo: Option<Params>,
    /// Windows' rate for the input, output and monitor devices, looked up on each restart.
    rates: [Option<u32>; 3],
    /// How many channels the input device has, for its channel picker.
    in_channels: u16,
    /// Falling peak holds for the meters (dBFS): each input channel and the input before
    /// MicClean's gain, and what gets sent.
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
    /// The loaded plugins (GUI side), a search in progress, and the plugin the last run
    /// crashed in.
    plugins: plugins::Host,
    search: Option<Arc<Mutex<plugins::Search>>>,
    plugin_crash: Option<String>,
    /// What the plugin list in "Add effect" is filtered by.
    plugin_filter: String,
    /// The rack effect being dragged to a new place.
    drag_fx: Option<Drag>,
    /// One effect row's height plus the gap under it, as last drawn, for laying them out while
    /// one is dragged.
    row_pitch: f32,
    /// The plugin search's bar is folded down to its tab (kept for compatibility).
    #[allow(dead_code)]
    search_folded: bool,
    /// When the last plugin search ended, and how many effects it found.
    search_done: Option<(Instant, usize)>,
    /// True if the active/recent scan was the automatic first-start scan.
    first_scan: bool,
    /// Scan bar window extension / overlay state.
    scan_bar_extended: bool,
    scan_bar_overlay: bool,
    scan_last_outer_pos: Option<(i32, i32)>,
    /// Expandable "+ Add effect" accordion state under Effects list.
    add_open: bool,
    add_cat: Option<u8>,
    /// Plugin key docked inside the detail pane on the current frame.
    active_docked_plugin: Option<u32>,
    /// Tray popup state (320x300 secondary borderless viewport anchored to the tray icon).
    tray_popup_open: bool,
    tray_popup_closing: bool,
    tray_popup_anim_at: Instant,
    tray_popup_anchor: Pos2,
    tray_popup_hwnd: Option<isize>,
    tray_popup_dark: Option<bool>,
    tray_popup_had_focus: bool,
    /// The settings as last written to the safe copy (backup::keep).
    kept: String,
    /// DeepFilterNet: loading, loaded (handed to the audio), or why it couldn't load.
    deep_load: Option<std::thread::JoinHandle<Result<dsp::Deep, String>>>,
    deep_ready: bool,
    deep_error: Option<String>,
    /// The recording being cleaned up for "Cleaned", off the GUI thread.
    rendering: Option<std::thread::JoinHandle<Vec<f32>>>,
}

/// An effect being dragged: its place, where the pointer holds it (from its top), and the
/// drag's start time (a fresh set of slide animations each drag).
#[derive(Clone, Copy)]
struct Drag {
    from: usize,
    grab: f32,
    started: u64,
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let _ = CTX.set(cc.egui_ctx.clone());
        ui::install(&cc.egui_ctx);
        let hwnd = cc.window_handle().ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
            _ => None,
        });
        logfile::line(&format!("MicClean {} started", update::VERSION));
        let saved = cc.storage.map(load).unwrap_or_default();
        // Nothing saved yet. (No storage at all isn't one: it would turn autostart on each start.)
        let first_start = cc.storage.is_some_and(|s| s.get_string(eframe::APP_KEY).is_none());
        let shared = Shared {
            params: saved.params.clone(),
            profiles: saved.profiles.clone(),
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
        let tray_icons = [false, true].map(|on| tray_icon::Icon::from_rgba(icon_rgba(on), ICON, ICON).ok());
        // No tray (e.g. no shell running) just means closing the window quits.
        let mut tray = TrayIconBuilder::new().with_tooltip(APP_NAME).with_menu(Box::new(menu)).with_menu_on_left_click(false);
        if let Some(icon) = &tray_icons[0] {
            tray = tray.with_icon(icon.clone());
        }
        let tray = match tray.build() {
            Ok(t) => Some(t),
            Err(e) => {
                logfile::line(&format!("Tray icon unavailable: {e}"));
                None
            }
        };

        let now = Instant::now();
        let updater = update::Updater::new();
        let installed = updater.installed();
        let mut app = Self {
            saved,
            shared: Arc::new(Mutex::new(shared)),
            engine: None,
            engine_devices: Devices::default(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            status: String::new(),
            glitches: (0, String::new()),
            eq_ui: Default::default(),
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
            tray_open: false,
            show_id: show.id().clone(),
            quit_id: quit.id().clone(),
            quitting: false,
            autostart: autostart::enabled(),
            updater,
            installed,
            next_update_check: now + Duration::from_secs(3), // after the audio has started
            update_prompt: false,
            update_dismissed: None,
            preset_name: String::new(),
            ab_hold: None,
            ab_shown: None,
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
            backup_msg: String::new(),
            tab: Tab::Effects,
            prev_tab: Tab::Effects,
            tab_changed_at: now,
            tab_slide_dir: 0.0,
            sel_cleanup: 0,
            sel_effect: 0,
            sel_anim_tab: Tab::Effects,
            sel_anim_from: 0,
            sel_anim_to: 0,
            sel_anim_at: now - Duration::from_secs(5),
            tool: None,
            bypass_hold: false,
            fit_window: true,
            mute_output: false,
            meter_out_smooth: -60.0,
            last_ui_time: now,
            settings_msg: None,
            calib: None,
            smart_report: Vec::new(),
            smart_undo: None,
            rates: [None; 3],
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
            plugin_crash: None,
            plugin_filter: String::new(),
            drag_fx: None,
            row_pitch: 44.0,
            search_folded: false,
            search_done: None,
            first_scan: false,
            scan_bar_extended: false,
            scan_bar_overlay: false,
            scan_last_outer_pos: None,
            add_open: false,
            add_cat: None,
            active_docked_plugin: None,
            tray_popup_open: false,
            tray_popup_closing: false,
            tray_popup_anim_at: now - Duration::from_secs(5),
            tray_popup_anchor: Pos2::new(100.0, 100.0),
            tray_popup_hwnd: None,
            tray_popup_dark: None,
            tray_popup_had_focus: false,
            kept: String::new(),
            deep_load: None,
            deep_ready: false,
            deep_error: None,
            rendering: None,
        };
        if app.installed {
            // The install from before Velopack (0.11 and older), if it's still there.
            #[cfg(windows)]
            if let Ok(exe) = std::env::current_exe() {
                install::remove_legacy(&exe).iter().for_each(|n| logfile::line(n));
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
        app.saved.setup_done |= !app.saved.devices.input.is_empty();
        if first_start && app.installed && !app.autostart {
            // On unless turned off (Setup's last step and Settings have the switch): Discord
            // listens to the cable from sign-in, and a silent one sounds like a broken mic.
            app.autostart = autostart::set(true);
        }
        app.tab = if app.saved.setup_done { Tab::Effects } else { Tab::Input };
        app.prev_tab = app.tab;
        if !app.saved.setup_done {
            app.tool = Some(Tool::Setup);
        }
        let d = &mut app.saved.devices;
        if d.input.is_empty() {
            d.input = audio::first_mic(&app.inputs).unwrap_or_default();
        }
        if d.output.is_empty() {
            // VB-Cable's playback side is what Discord then picks up as "CABLE Output".
            d.output = app.outputs.iter().find(|n| n.contains(os::cable::SEND)).cloned().unwrap_or_default();
        }
        app.restart();
        // Auto-scan plugin folders once on first start (shows the 44 px bottom scan bar).
        if plugins::SUPPORTED && !app.saved.plugins_scanned && app.saved.plugin_list.is_empty() && os::TEST_FEED.is_none() {
            app.first_scan = true;
            app.start_search();
        }
        app
    }

    fn refresh_devices(&mut self) {
        self.inputs = audio::device_names(true);
        self.outputs = audio::device_names(false);
    }

    fn restart(&mut self) {
        self.engine = None; // stop old streams before opening the devices again
        self.plugins.resend = true; // the new chain starts without them
        self.engine_devices = self.saved.devices.clone();
        self.shared.lock().unwrap().stats = Stats::default();
        self.last_beat = Instant::now();
        self.needs_restart = false;
        if os::TEST_FEED.is_some() && !audio::test_cables_only(&self.saved.devices) {
            // Beside the real MicClean, a test build would take the mic and the cable from it.
            self.status = "Test build: no audio (it plays only into the test cables CABLE-A to CABLE-D).".into();
            return;
        }
        let d = &self.saved.devices;
        let format = |input, name: &str| if name.is_empty() { None } else { audio::device_format(input, name) };
        let mic = format(true, &d.input);
        self.in_channels = mic.map_or(1, |f| f.1);
        let rate = |name: &str| format(false, name).map(|f| f.0);
        self.rates = [mic.map(|f| f.0), rate(&d.output), d.monitor.as_deref().and_then(rate)];
        if self.saved.devices.input.is_empty() {
            self.status = "Pick your mic in Setup.".into();
            return;
        }
        match audio::start(&self.saved.devices, self.shared.clone()) {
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
        if now < self.next_check || self.saved.devices.input.is_empty() {
            return;
        }
        self.next_check = now + Duration::from_secs(3);
        let stalled = self.engine.is_some() && now - self.last_beat > Duration::from_secs(2);
        let waiting_for_device = self.engine.as_ref().is_none_or(|e| !e.missing.is_empty());
        if waiting_for_device {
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
        }
        if came_back {
            logfile::line("A missing device is back, restarting audio");
        }
        if self.engine.is_none() || stalled || came_back || self.needs_restart {
            self.refresh_devices();
            self.restart();
        }
    }

    /// A device change restarts audio, which would cut Smart setup, a recording or a learn
    /// short without a word: it waits for them to finish. Without audio those can't finish
    /// (and their state is stale), so nothing waits then.
    fn busy(&self) -> bool {
        self.engine.is_some() && (self.calib.is_some() || self.record_progress.is_some() || self.meters.learning.is_some())
    }

    /// Loads and unloads plugins as the rack changes, hands the list to the audio thread and
    /// runs their GUI-thread chores. A finished plugin search comes in here too.
    /// Loads DeepFilterNet the first time it's picked, off the GUI thread, and hands it to the
    /// audio. ponytail: it stays loaded until MicClean quits, even after switching back.
    fn deep_tick(&mut self) {
        if let Some(h) = self.deep_load.take_if(|h| h.is_finished()) {
            match h.join().unwrap_or_else(|_| Err("it crashed while loading".into())) {
                Ok(d) => {
                    self.shared.lock().unwrap().deep = Some(d);
                    self.deep_ready = true;
                }
                Err(e) => {
                    logfile::line(&format!("DeepFilterNet didn't load: {e}"));
                    self.deep_error = Some(e);
                }
            }
        }
        let wanted = self.saved.params.denoiser == Denoiser::DeepFilterNet;
        if wanted && !self.deep_ready && self.deep_load.is_none() && self.deep_error.is_none() {
            self.deep_load = Some(std::thread::spawn(dsp::load_deep));
        }
        if let Some(h) = self.rendering.take_if(|h| h.is_finished())
            && let Ok(clip) = h.join()
        {
            self.start_playback(clip);
        }
    }

    fn plugin_tick(&mut self) {
        let wanted: Vec<u32> = self.saved.params.plugins().collect();
        if let Some(list) = self.plugins.sync(&wanted, &mut self.saved.plugins) {
            self.shared.lock().unwrap().new_plugins = Some(list);
        }
        // A plugin whose process crashed or hung stays off (and unloaded) until "Try again".
        for (key, why) in self.plugins.idle() {
            if let Some(e) = self.saved.plugins.iter_mut().find(|e| e.key == key) {
                e.crashed = true;
                self.plugin_crash = Some(format!("{} ({why})", e.info.name));
                self.dismissed.retain(|d| *d != "plugin_crash");
            }
            for s in self.saved.params.rack.iter_mut().flatten().filter(|s| s.fx == Fx::Plugin { key }) {
                s.on = false;
            }
        }
        if let Some(found) = self.search.as_ref().and_then(|s| s.lock().unwrap().found.take()) {
            logfile::line(&format!("Plugin search found {} effects", found.len()));
            self.search_done = Some((Instant::now(), found.len()));
            self.saved.plugin_list = found;
            self.saved.plugins_scanned = true;
            self.search = None;
        }
    }

    /// `fall`: how far the peak holds drop since the last pass (dB).
    fn sync(&mut self, fall: f32) {
        let mut sh = self.shared.lock().unwrap();
        let mut want = self.saved.params.clone();
        want.bypass |= self.bypass_hold;
        if let Some(s) = self.ab_shown {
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
        sh.viz = self.viz;
        sh.mute_sent = self.calib.is_some() || self.mute_output;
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
        // Smart setup's own recording while it runs, otherwise the test page's. Empty ones
        // were stopped.
        if let Some(clip) = sh.recorded.take().filter(|c| !c.is_empty()) {
            let taps = sh.recorded_taps.take();
            match &mut self.calib {
                Some(c) => (c.audio, c.taps) = (Some(clip), taps),
                None => {
                    if clips::keep() {
                        clips::save("test", clip.clone(), taps, self.saved.params.clone(), self.saved.profiles.clone());
                    }
                    self.clip = Some(clip);
                }
            }
        }
        self.record_progress = sh.record_progress;
        let peaks = std::mem::take(&mut sh.channel_peak);
        for (h, p) in self.chan_hold.iter_mut().zip(peaks) {
            *h = (20.0 * p.max(1e-6).log10()).max(*h - fall);
        }
        if let Some(e) = sh.error.take() {
            self.status = format!("Audio error: {e} (reconnecting)");
            self.needs_restart = true;
        }
        if sh.glitches != self.glitches.0 {
            self.glitches = (sh.glitches, sh.glitch_dev.clone());
        }
        self.stats = sh.stats;
        self.meters = sh.meters.clone();
    }

    fn play(&mut self, processed: bool) {
        self.stop_playback();
        let Some(raw) = &self.clip else { return };
        if processed {
            // What friends get with cleaning on, whatever Bypass is set to right now. On its
            // own thread: with DeepFilterNet that takes a couple of seconds.
            let (raw, prof) = (raw.clone(), self.saved.profiles.clone());
            let p = Params { bypass: false, ..self.saved.params.clone() };
            self.rendering = Some(std::thread::spawn(move || dsp::render(&raw, &p, &prof)));
        } else {
            self.start_playback(raw.clone());
        }
    }

    fn start_playback(&mut self, clip: Vec<f32>) {
        let end = Instant::now() + Duration::from_secs_f32(clip.len() as f32 / dsp::SR);
        let monitor = self.saved.devices.monitor.clone();
        match audio::play(monitor.as_deref(), clip) {
            Ok(s) => {
                self.shared.lock().unwrap().mute_monitor = true;
                self.playback = Some((s, end));
            }
            Err(e) => self.status = format!("Playback failed: {e}"),
        }
    }

    fn stop_playback(&mut self) {
        self.playback = None;
        self.rendering = None;
        self.shared.lock().unwrap().mute_monitor = false;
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
                update::State::Installing => logfile::line("Installing the update"),
                update::State::Restarting => logfile::line("Closing so Velopack can install the update"),
                update::State::Failed(e) => logfile::line(&format!("Update failed: {e}")),
                _ => {}
            }
        }
    }

    /// Falling peak holds for the meters.
    fn watch(&mut self, fall: f32) {
        let m = &self.meters;
        let (raw, out) = if self.engine.is_some() { (m.in_db - self.saved.params.input_gain_db, m.out_db) } else { (-120.0, -120.0) };
        self.raw_hold = raw.max(self.raw_hold - fall);
        self.out_hold = out.max(self.out_hold - fall);
        self.last_voice = self.stats.last_voice.map_or(self.last_voice, |t| t.max(self.last_voice));
    }

    /// The most pressing thing to fix, if any: id (for dismissing), title, detail, button.
    fn problem(&self) -> Option<(&'static str, String, String, Option<Fix>)> {
        let (d, s) = (&self.saved.devices, &self.stats);
        let open = |id| !self.dismissed.contains(&id);
        if d.input.is_empty() {
            return Some(("no_input", "Pick your mic".into(), "Setup walks you through it.".into(), Some(Fix::Setup)));
        }
        if d.output.is_empty() {
            let desc = format!("Pick where the cleaned sound goes, like {} for your voice or streaming apps.", os::cable::NAME);
            return Some(("no_output", "Nothing is being sent".into(), desc, Some(Fix::Setup)));
        }
        if self.engine.is_none() {
            // Unplugged or renamed: Restart would only try the same device again.
            let gone = [(&d.input, &self.inputs), (&d.output, &self.outputs)].into_iter().find(|(n, list)| !n.is_empty() && !list.contains(n));
            if let Some((name, _)) = gone {
                let desc = format!("{name} isn't connected. Plug it back in, or pick another one in Setup.");
                return Some(("stopped", "A device is missing".into(), desc, Some(Fix::Setup)));
            }
            return Some(("stopped", "Audio isn't running".into(), self.status.clone(), Some(Fix::Restart)));
        }
        if self.saved.params.bypass {
            let desc = "Your mic is being sent without any cleaning.".into();
            return Some(("bypass", "Bypass is on".into(), desc, Some(Fix::BypassOff)));
        }
        if let Some(name) = &self.plugin_crash
            && open("plugin_crash")
        {
            let desc = "Tacet kept running without it. It stays off until you try it again in the Effects tab.".into();
            return Some(("plugin_crash", format!("Plugin {name} stopped"), desc, None));
        }
        if audio::is_cable(&d.input) && open("mic_cable") {
            let desc = "Tacet would hear its own output and loop it back. Pick your real mic in Setup.".into();
            return Some(("mic_cable", format!("Your mic is set to {}", os::cable::NAME), desc, Some(Fix::Setup)));
        }
        if s.clipping.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) && open("clipping") {
            let desc = format!("It distorts before Tacet gets it, and nothing after can undo that. Turn down the gain knob on your mic or audio interface, or the mic level in {}.", os::SOUND_SETTINGS);
            return Some(("clipping", "Your mic is clipping".into(), desc, Some(Fix::SoundSettings)));
        }
        if let Some((name, why)) = self.engine.as_ref().and_then(|e| e.failed.first())
            && open("failed")
        {
            let desc = format!("{name} is plugged in but wouldn't start: {why}. Close other apps using it, then Restart.");
            return Some(("failed", "A device couldn't start".into(), desc, Some(Fix::Restart)));
        }
        if let Some(name) = self.engine.as_ref().and_then(|e| e.missing.first())
            && open("missing")
        {
            let what = if d.monitor.as_ref() == Some(name) { "Hear myself" } else { "Echo cancellation" };
            let desc = format!("{name} isn't connected, so {what} is paused. It starts again when the device is back.");
            return Some(("missing", format!("{what} is paused"), desc, None));
        }
        // On a Mac "Everything you hear" can't leave Tacet out yet, so it hears Hear myself too.
        let hears_monitor = d.monitor == d.echo_ref || (cfg!(not(windows)) && d.echo_ref.as_deref() == Some(audio::EVERYTHING));
        if d.monitor.is_some() && hears_monitor && open("echo_monitor") {
            let title = "Hear myself is cutting into your voice".into();
            if cfg!(not(windows)) {
                let desc = "Echo cancellation hears your own voice played back, and removes part of it. Turn off Hear myself (Output) while you talk.".into();
                return Some(("echo_monitor", title, desc, None));
            }
            let desc = "Echo cancellation hears your own voice played back on the same device, and removes part of it. \"Everything you hear\" leaves Tacet out.".into();
            return Some(("echo_monitor", title, desc, Some(Fix::EchoEverything)));
        }
        if let Some(why) = self.engine.as_ref().and_then(|e| e.shared_output.as_ref())
            && open("shared_output")
        {
            let desc = format!("Tacet couldn't take {} for itself: {why}. A screen share may send your voice twice.", d.output);
            return Some(("shared_output", "Not hidden from screen share".into(), desc, Some(Fix::SoundSettings)));
        }
        let names = [Some(&d.input), Some(&d.output), d.monitor.as_ref()];
        if let Some((name, r)) = names.iter().zip(self.rates).find_map(|(n, r)| Some((n.as_ref()?, r.filter(|&r| r != dsp::SR as u32)?)))
            && open("rate")
        {
            let desc = format!("{name} runs at {r} Hz, which adds delay. {}", os::SET_48K);
            return Some(("rate", "A device isn't at 48000 Hz".into(), desc, Some(Fix::SoundSettings)));
        }
        if s.voiced >= 300 && s.raw_peak < -42.0 && open("quiet") {
            let desc = "Turn up the gain knob on your mic or audio interface. It's cleaner than adding gain here.".into();
            return Some(("quiet", "Your mic is very quiet".into(), desc, None));
        }
        if s.voiced >= 300 && s.lim_busy > 0.15 && open("limiter") {
            let desc = "The clip guard is squashing them, which sounds like clipping. Turn Loudness down.".into();
            return Some(("limiter", "Your loud words are too loud".into(), desc, Some(Fix::Quieter)));
        }
        None
    }

    fn banner(&mut self, ui: &mut egui::Ui) {
        let Some((id, title, desc, fix)) = self.problem() else { return };
        if self.tab == Tab::Settings && id != "bypass" {
            return;
        }
        let (mut act, mut close) = (false, false);
        ui::setting(ui, icon::WARNING, &title, &desc, |ui| {
            // Missing devices, stopped audio and Bypass can't be put off.
            if !matches!(id, "no_input" | "no_output" | "stopped" | "bypass") {
                close = ui::icon_button(ui, true, icon::CLOSE, "Hide").on_hover_text("Until Tacet restarts").clicked();
            }
            let label = match fix {
                Some(Fix::Setup) => "Open Setup",
                Some(Fix::Restart) => "Restart",
                Some(Fix::BypassOff) => "Turn it off",
                Some(Fix::SoundSettings) => os::SOUND_SETTINGS,
                Some(Fix::Quieter) => "3 dB quieter",
                Some(Fix::EchoEverything) => "Use Everything you hear",
                None => "",
            };
            if fix.is_some() {
                act = ui::accent_button(ui, true, label).clicked();
            }
        });
        if close {
            self.dismissed.push(id);
        }
        match fix.filter(|_| act) {
            Some(Fix::Setup) => self.tool = Some(Tool::Setup),
            Some(Fix::Restart) => self.restart(),
            Some(Fix::BypassOff) => self.saved.params.bypass = false,
            Some(Fix::SoundSettings) => os::sound_settings(),
            Some(Fix::Quieter) => {
                let g = &mut self.saved.params.output_gain_db;
                *g = (*g - 3.0).max(-20.0);
                self.shared.lock().unwrap().stats = Stats::default(); // measure again at the new level
            }
            Some(Fix::EchoEverything) => self.saved.devices.echo_ref = Some(audio::EVERYTHING.into()),
            None => {}
        }
    }

    /// An empty buffer ends a recording at once.
    fn stop_recording(&self) {
        self.shared.lock().unwrap().record = Some(Vec::new());
    }

    /// Samples the meters once per audio frame while Smart setup runs, then applies what it
    /// chose and keeps the old settings for Undo.
    fn smart_step(&mut self) {
        let Some(c) = &mut self.calib else { return };
        let t = c.start.elapsed().as_secs_f32();
        if t >= CALIB_END {
            let c = self.calib.take().expect("checked above");
            if c.audio.is_none() {
                // Not back in time (the audio restarted?): it mustn't turn up as a test clip.
                self.stop_recording();
            }
            match smart::analyse(&self.saved.params, &c.quiet, &c.talk) {
                Ok(mut o) => {
                    logfile::line(&format!("Smart setup {}", o.measured));
                    if let Some(audio) = &c.audio {
                        let before = o.params.output_gain_db;
                        o.params.output_gain_db = smart::output_gain(&o.params, &self.saved.profiles, audio);
                        if o.params.output_gain_db < before {
                            o.notes.push("Loudness turned down so your loudest words stay clear of the clip guard. Working on every word, it squashes them and sounds like clipping.".into());
                        }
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
                }
                Err(e) => self.smart_report = vec![e],
            }
            logfile::line(&format!("Smart setup: {}", self.smart_report.join(" / ")));
            if let Some(audio) = c.audio.filter(|_| clips::keep()) {
                clips::save("smart", audio, c.taps, self.saved.params.clone(), self.saved.profiles.clone());
            }
            return;
        }
        let (m, p) = (&self.meters, &self.saved.params);
        if m.frames == c.frame {
            return;
        }
        // What the first effect of a kind measures (-120: there's none).
        let fx_level = |k| p.rack.iter().position(|s| s.is_some_and(|s| s.fx.kind() == k)).map_or(-120.0, |i| m.fx[i].level_db);
        c.frame = m.frames;
        if t < CALIB_QUIET {
            if t > 0.5 {
                // Past the click of the button.
                c.quiet.push(smart::Quiet { level: m.gate_level_db, peak: m.in_db, bands: m.bands_db });
            }
        } else if m.vad >= 0.5 {
            // Talking, not the pauses between words.
            let (level, peak, agc, deess, comp) = (m.gate_level_db, m.in_db, m.agc_db, fx_level(FxKind::Deess), fx_level(FxKind::Comp));
            c.talk.push(smart::Take { level, peak, agc, deess, comp, pitch: m.pitch_hz, bands: m.bands_db });
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let now = Instant::now();
        let gap = now.duration_since(std::mem::replace(&mut self.last_tick, now));
        let fall = 15.0 * gap.as_secs_f32();
        self.plugin_tick();
        self.deep_tick();
        self.sync(fall);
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
                // Never in the middle of a sentence, nor while Smart setup, a recording, a learn
                // or a playback is going.
                let quiet = now - self.last_voice > Duration::from_secs(10);
                let busy = self.calib.is_some() || self.record_progress.is_some() || self.meters.learning.is_some() || self.playback.is_some();
                if self.installed && quiet && !busy {
                    self.start_update(r.clone());
                }
            } else if !self.saved.update_popup_off {
                self.update_prompt = true;
            }
        }
        if st == update::State::Restarting && !self.quitting {
            // The updater waits for this copy to close; closing normally saves your settings first.
            self.quitting = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if self.saved.devices != self.engine_devices && !self.busy() {
            self.restart();
        }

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
                        ctx.send_viewport_cmd_to(tray_popup_id(), ViewportCommand::Visible(false));
                    }
                }
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, position, .. } => {
                    if self.tray_popup_open && !self.tray_popup_closing {
                        self.tray_popup_closing = true;
                        self.tray_popup_anim_at = Instant::now();
                        ctx.request_repaint_of(tray_popup_id());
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
                        let x = (click_x - TRAY_POPUP_W * 0.5).clamp(wl + 8.0, (wr - TRAY_POPUP_W - 8.0).max(wl + 8.0));
                        let y = if click_y >= wb - 20.0 {
                            (wb - TRAY_POPUP_H - 8.0).max(wt + 8.0)
                        } else {
                            (click_y - TRAY_POPUP_H - 8.0).clamp(wt + 8.0, (wb - TRAY_POPUP_H - 8.0).max(wt + 8.0))
                        };
                        self.tray_popup_anchor = Pos2::new(x, y);
                        self.tray_popup_open = true;
                        self.tray_popup_closing = false;
                        self.tray_popup_anim_at = Instant::now();
                        self.tray_popup_had_focus = false;
                        let start_h = if ui::reduced_motion() { TRAY_POPUP_H } else { 28.0 };
                        let start_pos = Pos2::new(x, y + (TRAY_POPUP_H - start_h));
                        ctx.send_viewport_cmd_to(tray_popup_id(), ViewportCommand::OuterPosition(start_pos));
                        ctx.send_viewport_cmd_to(tray_popup_id(), ViewportCommand::InnerSize(egui::vec2(TRAY_POPUP_W, start_h)));
                        ctx.send_viewport_cmd_to(tray_popup_id(), ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd_to(tray_popup_id(), ViewportCommand::Focus);
                        ctx.request_repaint_of(tray_popup_id());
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
        if ctx.input(|i| i.viewport().close_requested()) && self.tray.is_some() && !self.quitting && !self.saved.close_quits {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.hidden = true;
        }
        if show {
            self.hidden = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }

        // Tray dot: green while the gate lets you through to Discord. At most five changes a
        // second: each one is a call into Explorer.
        let dot_late = self.tray.is_some() && self.meters.gate_open != self.tray_open;
        if let Some(tray) = self.tray.as_ref().filter(|_| dot_late && now >= self.next_dot) {
            (self.tray_open, self.next_dot) = (self.meters.gate_open, now + Duration::from_millis(200));
            let _ = tray.set_icon(self.tray_icons[self.tray_open as usize].clone());
        }
        if self.playback.as_ref().is_some_and(|(_, end)| Instant::now() >= *end) {
            self.stop_playback();
        }
        let unseen = self.hidden || minimized;
        if unseen {
            self.plugins.hide_all_docked_except(None);
            // Now, not with the next pass in a second: until then the audio thread leaves the gate
            // to the window's own passes.
            self.shared.lock().unwrap().viz = false;
            // eframe saves every 30 s, but only when it draws.
            if now >= self.next_save
                && let Some(storage) = frame.storage_mut()
            {
                self.next_save = now + Duration::from_secs(30);
                self.save(storage);
                storage.flush();
            }
        }
        // Something on screen or under way: 30 a second (eframe makes that 10 with no window up).
        // Otherwise a housekeeping pass a second, and the watchdog's on time; the tray, audio
        // errors, plugins, the updater, the gate and a second launch wake() it in between.
        let live = !unseen
            || self.hide_in > 0
            || self.tray_popup_open
            || self.calib.is_some()
            || self.record_progress.is_some()
            || self.meters.learning.is_some()
            || self.playback.is_some()
            || self.rendering.is_some()
            || self.deep_load.is_some()
            || self.search.is_some()
            || self.plugins.settling()
            || self.meters.gate_open != self.tray_open && self.tray.is_some();
        ctx.request_repaint_after(match self.next_check.saturating_duration_since(now) {
            _ if live => Duration::from_millis(33),
            check if !check.is_zero() => check.min(Duration::from_secs(1)),
            _ => Duration::from_secs(1),
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui::handle_window_resize(&ctx);
        // A settings file dropped on the window (a backup, or one a friend sent) loads.
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.load_settings_file(&path);
            self.select_tab(Tab::Settings);
        }

        self.viz = !self.hidden;
        let now = Instant::now();
        let dt = now.saturating_duration_since(self.last_ui_time).as_secs_f32();
        self.last_ui_time = now;
        let m = self.live_meters();
        let target_out = if self.mute_output { -60.0 } else { m.out_db.clamp(-60.0, 0.0) };
        ui::ease_towards(&mut self.meter_out_smooth, target_out, dt, 0.14);

        // Always keep the secondary tray popup viewport registered so logic() can show it
        // instantaneously even while the main window is hidden in the tray.
        self.tray_popup_viewport(&ctx, &m);
        if self.hidden {
            self.plugins.hide_all_docked_except(None);
            return;
        }

        // Whatever was held down last frame is what the audio hears now; buttons re-arm it.
        self.ab_shown = self.ab_hold.take();
        self.handle_shortcuts(&ctx);

        if self.update_prompt {
            self.update_popup(&ctx);
        }
        if self.show_notices {
            self.notices(&ctx);
        }

        self.active_docked_plugin = None;
        let p = ui::pal(ui);
        self.title_bar_panel(ui);
        self.footer_panel(ui, &m);
        self.search_strip(ui);
        let strip_short = if self.tab == Tab::Settings {
            self.settings_header_strip(ui);
            0.0
        } else {
            self.top_strip_panel(ui, &m)
        };

        let slide_x = if ui::reduced_motion() {
            0.0
        } else {
            let dur = 0.18;
            let elapsed = self.tab_changed_at.elapsed().as_secs_f32();
            if elapsed < dur {
                ctx.request_repaint();
                let t = 1.0 - (1.0 - elapsed / dur).powi(3);
                (1.0 - t) * 44.0 * self.tab_slide_dir
            } else {
                0.0
            }
        };

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 20, right: 20, top: 16, bottom: 16 }))
            .show(ui, |ui| {
                let panel_rect = ui.available_rect_before_wrap();
                let target_rect = if slide_x.abs() > 0.5 {
                    panel_rect.translate(egui::vec2(slide_x, 0.0))
                } else {
                    panel_rect
                };
                ui.scope_builder(egui::UiBuilder::new().max_rect(target_rect), |ui| {
                    ui.set_clip_rect(panel_rect.intersect(ui.clip_rect()));
                    let out = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        self.banner(ui);
                        if let Some(tool) = self.tool {
                            self.render_tool_panel(ui, tool, &m);
                        } else {
                            match self.tab {
                                Tab::Input => self.input_tab(ui, &m),
                                Tab::CleanUp => self.cleanup_tab(ui, &m),
                                Tab::Effects => self.effects_tab(ui, &m),
                                Tab::Protect => self.protect_tab(ui, &m),
                                Tab::Output => self.output_tab(ui, &m),
                                Tab::Settings => self.settings(ui),
                            }
                        }
                        ui.add_space(16.0);
                    });
                    if std::mem::take(&mut self.fit_window) {
                        let short = egui::vec2(strip_short, out.content_size.y - out.inner_rect.height()).max(egui::Vec2::ZERO);
                        let (inner, monitor, maxed) = ctx.input(|i| {
                            let v = i.viewport();
                            (v.inner_rect, v.monitor_size, v.maximized.unwrap_or(false))
                        });
                        if let (Some(inner), false) = (inner, maxed)
                            && short != egui::Vec2::ZERO
                        {
                            // Leave room for the taskbar and the window's own shadow.
                            let cap = monitor.map_or(egui::Vec2::INFINITY, |m| m - egui::vec2(40.0, 80.0));
                            let size = (inner.size() + short).min(cap).max(inner.size());
                            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                        }
                    }
                });
            });
        self.plugins.hide_all_docked_except(self.active_docked_plugin);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.plugins.store(&mut self.saved.plugins);
        // Plugins nothing uses any more (not the rack, a preset, Smart setup or an Undo).
        let s = &self.saved;
        let used: Vec<u32> = [Some(&s.params), s.smart.as_ref(), self.reset_undo.as_ref(), self.smart_undo.as_ref()]
            .into_iter()
            .flatten()
            .chain(s.presets.iter().map(|p| &p.params))
            .flat_map(|p| p.plugins())
            .collect();
        self.saved.plugins.retain(|e| used.contains(&e.key));
        eframe::set_value(storage, eframe::APP_KEY, &self.saved);
        // eframe saves every 30 s; the safe copy is only rewritten when something changed.
        if let Ok(text) = ron::to_string(&self.saved)
            && text != self.kept
        {
            match backup::keep(&text) {
                Ok(()) => self.kept = text,
                Err(e) => logfile::line(&format!("Couldn't save the settings' safe copy: {e}")),
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Audio first: nothing may still be processing a plugin when it unloads.
        self.engine = None;
        self.plugins.shutdown();
    }
}

/// The folders a scan searches (labelled by format), pre-filled in Settings -> Plugins.
fn standard_plugin_folders() -> Vec<(std::path::PathBuf, &'static str)> {
    plugins::default_dirs().into_iter().map(|(d, f)| (d, f.name())).collect()
}

/// Section title between card groups, like the Settings app.
fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(text).font(ui::semibold(14.0)));
    ui.add_space(2.0);
}

/// "CABLE Input runs at 44100 Hz", with what that costs and how to fix it.
fn rate_note(ui: &mut egui::Ui, name: &str, rate: u32, desc: &str) {
    ui::setting(ui, icon::WARNING, &format!("{name} runs at {rate} Hz"), desc, |_| {});
}

/// "In  -23 dB  ━━━━━━──": a label, the level and a -60..0 dB meter.
fn level_row(ui: &mut egui::Ui, label: &str, db: f32) {
    let p = ui::pal(ui);
    ui.horizontal(|ui| {
        ui.add_sized([28.0, 18.0], egui::Label::new(RichText::new(label).small().color(p.text2)));
        ui.add_sized([60.0, 18.0], egui::Label::new(RichText::new(format!("{db:.0} dB")).small()));
        ui::level(ui, db);
    });
}

/// How close the current sound is to a learned one. The marker is the match point set by
/// "Match looseness"; past it the bar turns accent and the sound counts as that one.
fn match_bar(ui: &mut egui::Ui, dist: f32, looseness: f32) {
    let p = ui::pal(ui);
    let fill = (0.6 * looseness / dist).clamp(0.0, 1.0); // dist == looseness sits on the marker
    let color = if dist < looseness { p.accent } else { p.text2 };
    ui.add_sized([56.0, 18.0], egui::Label::new(RichText::new(if dist < looseness { "match" } else { "" }).small().color(p.accent)));
    graphs::meter(ui, 160.0, fill, 0.0, 1.0, Some(0.6), color);
}

impl App {
    fn select_tab(&mut self, next: Tab) {
        self.tool = None;
        self.saved.setup_done = true;
        if next != self.tab {
            self.tab_slide_dir = if next.index() > self.tab.index() { 1.0 } else { -1.0 };
            self.prev_tab = self.tab;
            self.tab = next;
            self.tab_changed_at = Instant::now();
        }
    }

    fn toggle_tool(&mut self, t: Tool) {
        if self.tool == Some(t) {
            self.tool = None;
        } else {
            self.tool = Some(t);
            if self.tab == Tab::Settings {
                self.tab = Tab::Effects;
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        ctx.input(|i| {
            if i.key_pressed(egui::Key::F5) {
                self.toggle_tool(Tool::Presets);
            } else if i.key_pressed(egui::Key::F6) {
                self.toggle_tool(Tool::TestMic);
            } else if i.key_pressed(egui::Key::F7) {
                self.toggle_tool(Tool::Learn);
            } else if i.key_pressed(egui::Key::F8) {
                self.toggle_tool(Tool::Scope);
            } else if i.key_pressed(egui::Key::F9) {
                self.toggle_tool(Tool::Setup);
            } else if i.key_pressed(egui::Key::F10) {
                self.select_tab(Tab::Settings);
            } else if i.key_pressed(egui::Key::F12) {
                self.restart();
            } else if i.key_pressed(egui::Key::Escape) && self.tool.is_some() {
                self.tool = None;
            } else if !typing && i.modifiers.is_none() {
                if i.key_pressed(egui::Key::Num1) {
                    self.select_tab(Tab::Input);
                } else if i.key_pressed(egui::Key::Num2) {
                    self.select_tab(Tab::CleanUp);
                } else if i.key_pressed(egui::Key::Num3) {
                    self.select_tab(Tab::Effects);
                } else if i.key_pressed(egui::Key::Num4) {
                    self.select_tab(Tab::Protect);
                } else if i.key_pressed(egui::Key::Num5) {
                    self.select_tab(Tab::Output);
                }
            }
        });
    }

    /// Secondary 320x300 borderless viewport for the system tray popup.
    /// Expands upward from the tray icon on open and retracts back down on close.
    fn tray_popup_viewport(&mut self, ctx: &egui::Context, m: &Meters) {
        let id = tray_popup_id();
        let builder = egui::ViewportBuilder::default()
            .with_title(TRAY_POPUP_TITLE)
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_visible(self.tray_popup_open)
            .with_inner_size([TRAY_POPUP_W, TRAY_POPUP_H])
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
        let mut loud_delta: f32 = 0.0;
        let mut hear_on = self.saved.devices.monitor.is_some();
        let hear_before = hear_on;
        let mut mute_on = self.mute_output;
        let (verdict, ok) = self.verdict(m);
        let running = self.engine.is_some();
        let db = self.meter_out_smooth;
        let loud_db = self.saved.params.output_gain_db;
        let dark = ctx.theme() == egui::Theme::Dark;

        ctx.show_viewport_immediate(id, builder, |ui, _class| {
            // Apply DWM rounded corners + WDA_EXCLUDEFROMCAPTURE to the tray popup window too.
            if self.tray_popup_hwnd.is_none() {
                self.tray_popup_hwnd = ui::find_window_by_title(TRAY_POPUP_TITLE);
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
                let h = (TRAY_POPUP_H - (TRAY_POPUP_H - 28.0) * eased).max(28.0);
                let pos = Pos2::new(self.tray_popup_anchor.x, self.tray_popup_anchor.y + (TRAY_POPUP_H - h));
                if t >= 1.0 {
                    self.tray_popup_open = false;
                    self.tray_popup_closing = false;
                    vctx.send_viewport_cmd_to(id, ViewportCommand::Visible(false));
                    return;
                } else {
                    vctx.send_viewport_cmd_to(id, ViewportCommand::OuterPosition(pos));
                    vctx.send_viewport_cmd_to(id, ViewportCommand::InnerSize(egui::vec2(TRAY_POPUP_W, h)));
                    vctx.request_repaint_of(id);
                }
            } else {
                let t = (elapsed / 0.18).clamp(0.0, 1.0);
                if t < 1.0 {
                    let eased = 1.0 - (1.0 - t).powi(3);
                    let h = 28.0 + (TRAY_POPUP_H - 28.0) * eased;
                    let pos = Pos2::new(self.tray_popup_anchor.x, self.tray_popup_anchor.y + (TRAY_POPUP_H - h));
                    vctx.send_viewport_cmd_to(id, ViewportCommand::OuterPosition(pos));
                    vctx.send_viewport_cmd_to(id, ViewportCommand::InnerSize(egui::vec2(TRAY_POPUP_W, h)));
                    vctx.request_repaint_of(id);
                } else {
                    vctx.send_viewport_cmd_to(id, ViewportCommand::OuterPosition(self.tray_popup_anchor));
                    vctx.send_viewport_cmd_to(id, ViewportCommand::InnerSize(egui::vec2(TRAY_POPUP_W, TRAY_POPUP_H)));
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

            let p = ui::pal(ui);
            let vc = if ok { p.accent } else { p.warn };
            let db_text = if !running || mute_on || db <= -59.0 {
                "−∞ dB".to_string()
            } else {
                format!("{db:.0} dB").replace('-', "−")
            };
            let loud_txt = if loud_db.abs() < 0.05 {
                "0 dB".to_string()
            } else if loud_db > 0.0 {
                format!("+{loud_db:.0} dB")
            } else {
                format!("−{:.0} dB", loud_db.abs())
            };

            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(p.bg)
                        .stroke(Stroke::new(2.0, p.accent))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(16, 14)),
                )
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;

                    // Verdict + dB readout
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(verdict).font(ui::semibold(18.0)).color(p.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(&db_text).font(ui::semibold(14.0)).color(vc));
                        });
                    });

                    // Segmented meter with good zone (-20..-6 dB)
                    let mw = ui.available_width().max(120.0);
                    ui::segmented_meter(ui, mw, 12.0, db, Some((-20.0, -6.0)), vc);
                    ui.add_space(4.0);

                    // Mute output switch
                    ui::row(ui, "Mute output", |ui| {
                        ui::toggle(ui, &mut mute_on);
                    });

                    // Hear myself switch
                    ui::row(ui, "Hear myself", |ui| {
                        ui::toggle(ui, &mut hear_on);
                    });

                    // Loudness - value +
                    ui::row(ui, "Loudness", |ui| {
                        let inc = ui.add_sized([30.0, 28.0], egui::Button::new("+").corner_radius(4));
                        ui::focus_ring(ui, &inc, 4.0);
                        if inc.clicked() {
                            loud_delta += 1.0;
                        }
                        ui.add_sized(
                            [54.0, 24.0],
                            egui::Label::new(RichText::new(&loud_txt).font(ui::semibold(13.0)).color(p.accent)),
                        );
                        let dec = ui.add_sized([30.0, 28.0], egui::Button::new("−").corner_radius(4));
                        ui::focus_ring(ui, &dec, 4.0);
                        if dec.clicked() {
                            loud_delta -= 1.0;
                        }
                    });

                    // Bottom bar: Open Tacet + Quit
                    ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                        ui.horizontal(|ui| {
                            if ui::button(ui, true, "Open Tacet").clicked() {
                                open_main = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let q = egui::Button::new(RichText::new("Quit").color(p.text2))
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(4);
                                let qr = ui.add_sized([0.0, 30.0], q);
                                ui::focus_ring(ui, &qr, 4.0);
                                if qr.clicked() {
                                    quit_app = true;
                                }
                            });
                        });
                    });
                });
        });

        self.mute_output = mute_on;
        if hear_on != hear_before {
            self.saved.devices.monitor = if hear_on { listen_device(&self.outputs) } else { None };
        }
        if loud_delta != 0.0 {
            self.saved.params.output_gain_db = (self.saved.params.output_gain_db + loud_delta).clamp(-20.0, 30.0);
        }
        if start_close {
            self.tray_popup_closing = true;
            self.tray_popup_anim_at = Instant::now();
            ctx.request_repaint_of(id);
        }
        if open_main {
            self.tray_popup_open = false;
            self.tray_popup_closing = false;
            ctx.send_viewport_cmd_to(id, ViewportCommand::Visible(false));
            self.hidden = false;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Visible(true));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Focus);
        }
        if quit_app {
            self.tray_popup_open = false;
            self.tray_popup_closing = false;
            self.quitting = true;
            ctx.send_viewport_cmd_to(id, ViewportCommand::Visible(false));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
        }
    }

    /// Verdict label and whether it is in the good state.
    fn verdict(&self, m: &Meters) -> (&'static str, bool) {
        let running = self.engine.is_some();
        let bypassed = self.saved.params.bypass || self.bypass_hold;
        if self.mute_output || !running {
            ("Muted", false)
        } else if bypassed {
            ("Bypassed", false)
        } else if !m.gate_open && self.saved.params.gate {
            ("Muted", false)
        } else if self.stats.voiced >= 100 && self.stats.out_peak < -26.0 {
            ("Too quiet", false)
        } else if self.stats.voiced >= 100 && self.stats.out_peak > -6.0 {
            ("Too loud", false)
        } else {
            ("Good level", true)
        }
    }

    /// Terminal-style custom title bar: Logo A, 5 stage tabs + Settings, drag area, caption buttons.
    fn title_bar_panel(&mut self, ui: &mut egui::Ui) {
        let p = ui::pal(ui);
        let ctx = ui.ctx().clone();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let show_labels = !self.saved.hide_labels;

        egui::Panel::top("titlebar")
            .exact_size(40.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.bar).inner_margin(egui::Margin::ZERO))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                ui.horizontal(|ui| {
                    // Left: Logo A (20 px)
                    ui.add_space(12.0);
                    ui.allocate_ui_with_layout(egui::vec2(20.0, 40.0), Layout::left_to_right(Align::Center), |ui| {
                        ui::draw_logo(ui, 20.0).on_hover_text(APP_NAME);
                    });
                    ui.add_space(12.0);

                    // Tabs bottom-aligned to the 40 px bar (8 px top padding + 32 px tab)
                    let mut picked = None;
                    for tab in Tab::ALL {
                        let active = self.tab == tab && self.tool.is_none();
                        ui.allocate_ui_with_layout(egui::vec2(0.0, 40.0), Layout::bottom_up(Align::Min), |ui| {
                            if ui::term_tab(ui, tab.prefix(), tab.label(), active, show_labels).clicked() {
                                picked = Some(tab);
                            }
                        });
                        ui.add_space(2.0);
                    }
                    if let Some(t) = picked {
                        self.select_tab(t);
                    }

                    // Right: caption buttons (3 * 46 = 138 px), middle = window drag region
                    let drag_w = (ui.available_width() - 138.0).max(16.0);
                    let (drag_rect, drag_resp) = ui.allocate_exact_size(egui::vec2(drag_w, 40.0), egui::Sense::click_and_drag());
                    if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if drag_resp.double_clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }
                    let _ = drag_rect;

                    if ui::caption_button(ui, 0, maximized).on_hover_text("Minimize").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                    if ui::caption_button(ui, 1, maximized)
                        .on_hover_text(if maximized { "Restore" } else { "Maximize" })
                        .clicked()
                    {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }
                    if ui::caption_button(ui, 2, maximized).on_hover_text("Close").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                });
            });
    }

    /// Persistent top strip across the 5 stage tabs.
    /// Returns how much wider the window would need to be for the strip to fit on one row.
    fn top_strip_panel(&mut self, ui: &mut egui::Ui, m: &Meters) -> f32 {
        let p = ui::pal(ui);
        let (verdict, ok) = self.verdict(m);
        let vbg = if ok { p.accent } else { p.warn };
        let vfg = if ok { p.on_accent } else { p.on_warn };
        let bypassed = self.saved.params.bypass || self.bypass_hold;
        let running = self.engine.is_some();
        let db = self.meter_out_smooth;
        let db_text = if !running || self.mute_output || db <= -59.0 {
            "−∞ dB".to_string()
        } else {
            format!("{db:.0} dB").replace('-', "−")
        };
        let out_name = if self.saved.devices.output.is_empty() {
            "no output".to_string()
        } else {
            self.saved.devices.output.clone()
        };
        let send_text = if !running {
            "audio not running".to_string()
        } else if self.mute_output {
            "output muted".to_string()
        } else if bypassed {
            "sending your raw mic".to_string()
        } else if !m.gate_open && self.saved.params.gate {
            "muted while you're quiet".to_string()
        } else {
            format!("sending → {out_name}")
        };

        let mut open_smart = false;
        let mut loud_delta: f32 = 0.0;
        let mut short: f32 = 0.0;
        let mut hear_on = self.saved.devices.monitor.is_some();
        let hear_before = hear_on;
        let has_smart = self.saved.smart.is_some();
        let smart_running = self.calib.is_some();
        let loud_db = self.saved.params.output_gain_db;
        let loud_txt = if loud_db.abs() < 0.05 {
            "0 dB".to_string()
        } else if loud_db > 0.0 {
            format!("+{loud_db:.0} dB")
        } else {
            format!("−{:.0} dB", loud_db.abs())
        };

        egui::Panel::top("topstrip")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(egui::Margin { left: 20, right: 20, top: 12, bottom: 12 }),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(12.0, 8.0);
                    let avail = ui.available_width();
                    // Width of every item laid end to end, wrapped or not.
                    let mut row = 0.0;
                    // Verdict badge, sized to its widest text so nothing after it moves when it changes.
                    let vfont = ui::semibold(18.0);
                    let vsize = ["Muted", "Bypassed", "Too quiet", "Too loud", "Good level"]
                        .iter()
                        .map(|s| ui.painter().layout_no_wrap(s.to_string(), vfont.clone(), vfg).size())
                        .fold(egui::Vec2::ZERO, |a, b| a.max(b));
                    row += egui::Frame::new()
                        .fill(vbg)
                        .corner_radius(6)
                        .inner_margin(egui::Margin::symmetric(14, 5))
                        .show(ui, |ui| {
                            ui.add_sized(vsize, egui::Label::new(RichText::new(verdict).font(vfont).color(vfg)));
                        })
                        .response
                        .rect
                        .width();

                    // Segmented meter with good zone (-20..-6 dB)
                    let meter_w = 200.0;
                    ui::segmented_meter(ui, meter_w, 14.0, db, Some((-20.0, -6.0)), vbg);
                    row += meter_w;

                    // dB readout
                    row += ui.add_sized(
                        [62.0, 24.0],
                        egui::Label::new(RichText::new(db_text).font(ui::semibold(13.0))),
                    ).rect.width();

                    // Sending -> device, in a fixed slot so the buttons after it stay put.
                    row += ui.allocate_ui_with_layout(egui::vec2(230.0, 24.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(230.0);
                        ui.add(egui::Label::new(RichText::new(send_text).color(p.text2)).truncate());
                    }).response.rect.width();

                    // Smart setup button or "Set for your voice" chip
                    if smart_running {
                        let btn = egui::Button::new(RichText::new("Smart setup…").color(p.on_accent).font(ui::semibold(13.0)))
                            .fill(p.accent)
                            .corner_radius(4);
                        let resp = ui.add(btn);
                        row += resp.rect.width();
                        ui::focus_ring(ui, &resp, 4.0);
                        if resp.clicked() {
                            open_smart = true;
                        }
                    } else if has_smart {
                        let active = self.tool == Some(Tool::Smart);
                        let btn = egui::Button::new(RichText::new("Set for your voice").color(p.accent).font(ui::semibold(12.0)))
                            .fill(if active { p.control_hover } else { p.control })
                            .stroke(Stroke::new(if active { 2.0 } else { 1.0 }, p.accent))
                            .corner_radius(6);
                        let resp = ui.add(btn).on_hover_text("View what Smart setup set, run again, or undo");
                        row += resp.rect.width();
                        ui::focus_ring(ui, &resp, 6.0);
                        if resp.clicked() {
                            open_smart = true;
                        }
                    } else {
                        let resp = ui::button(ui, true, "Smart setup").on_hover_text("Tune Tacet to your room and voice");
                        row += resp.rect.width();
                        if resp.clicked() {
                            open_smart = true;
                        }
                    }

                    // Hold bypass (momentary)
                    let byp_btn = egui::Button::new(
                        RichText::new("Hold bypass").color(if self.bypass_hold { p.on_warn } else { p.text }),
                    )
                    .fill(if self.bypass_hold { p.warn } else { p.control })
                    .corner_radius(4);
                    let byp_resp = ui.add(byp_btn).on_hover_text("Hold to send your raw mic");
                    ui::focus_ring(ui, &byp_resp, 4.0);
                    self.bypass_hold = byp_resp.is_pointer_button_down_on();
                    row += byp_resp.rect.width();

                    // Hear myself switch
                    row += ui.label(RichText::new("Hear myself").color(p.text_mu)).rect.width();
                    row += ui::toggle(ui, &mut hear_on).rect.width();

                    // Loudness - value +
                    row += ui.label(RichText::new("Loudness").color(p.text_mu)).rect.width();
                    let minus = ui.add_sized([30.0, 28.0], egui::Button::new("−").corner_radius(4));
                    if minus.clicked() {
                        loud_delta -= 1.0;
                    }
                    row += minus.rect.width();
                    row += ui.add_sized(
                        [54.0, 24.0],
                        egui::Label::new(RichText::new(loud_txt).font(ui::semibold(13.0)).color(p.accent)),
                    ).rect.width();
                    let plus = ui.add_sized([30.0, 28.0], egui::Button::new("+").corner_radius(4));
                    if plus.clicked() {
                        loud_delta += 1.0;
                    }
                    row += plus.rect.width();
                    // 12 items, 11 gaps.
                    short = row + 11.0 * ui.spacing().item_spacing.x - avail;
                });
                // Bottom divider under top strip
                let r = ui.max_rect();
                ui.painter().hline(r.x_range(), r.bottom() + 12.0, Stroke::new(1.0, p.divider));
            });

        if hear_on != hear_before {
            self.saved.devices.monitor = if hear_on { listen_device(&self.outputs) } else { None };
        }
        if loud_delta != 0.0 {
            self.saved.params.output_gain_db = (self.saved.params.output_gain_db + loud_delta).clamp(-20.0, 30.0);
        }
        if open_smart {
            self.toggle_tool(Tool::Smart);
        }
        short.max(0.0)
    }

    /// Settings tab header strip.
    fn settings_header_strip(&mut self, ui: &mut egui::Ui) {
        let p = ui::pal(ui);
        let toast = self.settings_msg.as_ref().and_then(|(msg, t)| {
            (t.elapsed() < Duration::from_secs(4)).then_some(msg.as_str())
        });
        egui::Panel::top("settings_hdr")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(egui::Margin { left: 20, right: 20, top: 14, bottom: 14 }),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Settings");
                    ui.add_space(12.0);
                    ui.label(RichText::new("Always hidden from screen capture. There is no switch for that.").color(p.text2));
                    if let Some(msg) = toast {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(msg).font(ui::semibold(13.0)).color(p.accent));
                        });
                    }
                });
                let r = ui.max_rect();
                ui.painter().hline(r.x_range(), r.bottom() + 14.0, Stroke::new(1.0, p.divider));
            });
    }

    /// Footer on title-bar color: F5-F12 keycaps + live status.
    fn footer_panel(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let p = ui::pal(ui);
        let running = self.engine.is_some();
        let (cap, out) = (self.latency_us.0 as f32 / 1000.0, self.latency_us.1 as f32 / 1000.0);
        let total_ms = cap + 10.0 + out;
        let current_preset = self
            .saved
            .presets
            .iter()
            .find(|pr| same_preset(&pr.params, &self.saved.params))
            .map(|pr| pr.name.as_str());
        let mic = if self.saved.devices.input.is_empty() { "no mic" } else { &self.saved.devices.input };
        let dst = if self.saved.devices.output.is_empty() { "no output" } else { &self.saved.devices.output };
        let ch = match (self.in_channels, self.saved.devices.input_channel) {
            (2, Some(0)) => " · left",
            (2, Some(1)) => " · right",
            (n, Some(c)) if n > 2 => if c == 0 { " · ch 1" } else { " · ch" },
            _ => "",
        };
        let preset_txt = current_preset.unwrap_or("Custom*");
        let status_tail = if running {
            format!(" · {mic}{ch} → {dst} · {total_ms:.0} ms · DSP {:.1}% · {preset_txt}", m.dsp_load * 100.0)
        } else {
            format!(" · {mic} → {dst} · {preset_txt}")
        };

        let mut restart = false;
        egui::Panel::bottom("footer")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.bar).inner_margin(egui::Margin::symmetric(20, 7)))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(12.0, 4.0);
                    if ui::keycap_button(ui, "F5", "Presets", self.tool == Some(Tool::Presets)).clicked() {
                        self.toggle_tool(Tool::Presets);
                    }
                    if ui::keycap_button(ui, "F6", "Test mic", self.tool == Some(Tool::TestMic)).clicked() {
                        self.toggle_tool(Tool::TestMic);
                    }
                    if ui::keycap_button(ui, "F7", "Learn a sound", self.tool == Some(Tool::Learn)).clicked() {
                        self.toggle_tool(Tool::Learn);
                    }
                    if ui::keycap_button(ui, "F8", "Scope", self.tool == Some(Tool::Scope)).clicked() {
                        self.toggle_tool(Tool::Scope);
                    }
                    if ui::keycap_button(ui, "F9", "Setup", self.tool == Some(Tool::Setup)).clicked() {
                        self.toggle_tool(Tool::Setup);
                    }
                    if ui::keycap_button(ui, "F10", "Settings", self.tab == Tab::Settings && self.tool.is_none()).clicked() {
                        self.select_tab(Tab::Settings);
                    }
                    if ui::keycap_button(ui, "F12", "Restart", false).clicked() {
                        restart = true;
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(status_tail).small().color(p.text2)).truncate());
                        let (st_txt, st_col) = if running { ("On", p.accent) } else { ("Off", p.warn) };
                        ui.label(RichText::new(st_txt).font(ui::semibold(12.0)).color(st_col));
                    });
                });
            });
        if restart {
            self.restart();
        }
    }

    /// Computes normalized activity (0..1) and short readout for a step row.
    fn row_activity(&self, n: Node, m: &Meters) -> (f32, String) {
        let (pr, d) = (&self.saved.params, &self.saved.devices);
        let on = if n == Node::Echo {
            d.echo_ref.is_some()
        } else {
            n.switch(&mut pr.clone()).is_none_or(|b| *b)
        };
        let bypassed = pr.bypass || self.bypass_hold;
        if self.engine.is_none() {
            return (0.0, "—".into());
        }
        if bypassed && !matches!(n, Node::Echo | Node::Limiter) {
            return (0.0, "bypassed".into());
        }
        if !on {
            return (0.0, "off".into());
        }
        match n {
            Node::Echo => match m.echo_erle_db {
                Some(e) => ((e / 30.0).clamp(0.0, 1.0), format!("−{e:.1} dB")),
                None => (0.15, "listening".into()),
            },
            Node::Noise => ((m.denoise_db / 24.0).clamp(0.0, 1.0), format!("−{:.1} dB", m.denoise_db)),
            Node::Gate => (
                if m.gate_open { 1.0 } else { 0.08 },
                if m.gate_open { "Open".into() } else { "Muted".into() },
            ),
            Node::Level => (
                (m.agc_db.abs() / 12.0).clamp(0.0, 1.0),
                format!("{:+.1} dB", m.agc_db).replace('-', "−"),
            ),
            Node::Fx(i) => {
                let fm = m.fx[i];
                match pr.rack[i].map(|s| s.fx) {
                    Some(Fx::Eq { bands }) => {
                        let c = bands.iter().flatten().filter(|b| b.on).count();
                        let act = ((m.out_db + 60.0) / 60.0).clamp(0.0, 1.0);
                        (act, format!("{c} band{}", if c == 1 { "" } else { "s" }))
                    }
                    Some(Fx::Deess { .. } | Fx::Comp(_)) => {
                        let cut = -fm.change_db;
                        ((cut / 12.0).clamp(0.0, 1.0), format!("−{cut:.1} dB"))
                    }
                    Some(Fx::Warmth { amount }) => {
                        let act = ((fm.level_db + 60.0) / 60.0).clamp(0.0, 1.0);
                        (act, format!("{:.0}%", amount * 100.0))
                    }
                    Some(Fx::Air { amount }) => {
                        let act = (fm.change_db / dsp::AIR_MAX_DB).clamp(0.0, 1.0);
                        (act, format!("{:.0}%", amount * 100.0))
                    }
                    Some(Fx::Plugin { key }) => match self.plugins.get(key) {
                        Some(Ok(_)) => (
                            (fm.change_db.abs() / 12.0).clamp(0.18, 1.0),
                            format!("{:+.1} dB", fm.change_db).replace('-', "−"),
                        ),
                        Some(Err(_)) => (0.0, "error".into()),
                        None if self.saved.plugins.iter().any(|e| e.key == key && e.crashed) => (0.0, "kept off".into()),
                        None if !plugins::SUPPORTED => (0.0, "Win only".into()),
                        None => (0.2, "loading".into()),
                    },
                    None => (0.0, String::new()),
                }
            }
            Node::Limiter => (
                (m.lim_db / 12.0).clamp(0.0, 1.0),
                if m.lim_db > 0.1 { format!("−{:.1} dB", m.lim_db) } else { "Idle".into() },
            ),
            Node::Input => (((m.in_db + 60.0) / 60.0).clamp(0.0, 1.0), format!("{:.0} dB", m.in_db).replace('-', "−")),
            Node::Output => (((m.out_db + 60.0) / 60.0).clamp(0.0, 1.0), format!("{:.0} dB", m.out_db).replace('-', "−")),
        }
    }

    /// Triggers the retract -> move -> extend outline animation when switching steps inside a tab.
    fn trigger_step_anim(&mut self, tab: Tab, from: usize, to: usize) {
        if from != to {
            self.sel_anim_tab = tab;
            self.sel_anim_from = from;
            self.sel_anim_to = to;
            self.sel_anim_at = Instant::now();
        }
    }

    /// Returns whether the selection outline transition is currently animating for `tab`.
    fn step_anim_active(&self, tab: Tab) -> bool {
        !ui::reduced_motion()
            && self.sel_anim_tab == tab
            && self.sel_anim_from != self.sel_anim_to
            && self.sel_anim_at.elapsed().as_secs_f32() < 0.30
    }

    /// Draws the selection outline + horizontal bridge connecting the selected row into the detail pane.
    /// Phase A (0..100ms): retract bridge from detail pane back to old row.
    /// Phase B (100..200ms): slide 2 px accent outline vertically from old row to new row.
    /// Phase C (200..300ms): extend bridge from new row right into the detail pane.
    fn draw_selection_bridge(
        &self,
        ui: &egui::Ui,
        tab: Tab,
        row_rects: &[Rect],
        selected: usize,
        pane_rect: Rect,
    ) {
        if row_rects.is_empty() {
            return;
        }
        let p = ui::pal(ui);
        let painter = ui.painter();
        let draw_bridge = |row_r: Rect, frac: f32| {
            let gap = pane_rect.left() - row_r.right();
            if gap > 2.0 && frac > 0.01 {
                let y = row_r.center().y.clamp(pane_rect.top() + 12.0, pane_rect.bottom() - 12.0);
                let x0 = row_r.right() - 1.0;
                let x1 = x0 + (gap + 2.0) * frac.clamp(0.0, 1.0);
                painter.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], Stroke::new(2.0, p.accent));
            }
        };

        if self.step_anim_active(tab) {
            ui.ctx().request_repaint();
            let t = self.sel_anim_at.elapsed().as_secs_f32();
            let from_r = row_rects[self.sel_anim_from.min(row_rects.len() - 1)];
            let to_r = row_rects[self.sel_anim_to.min(row_rects.len() - 1)];
            if t < 0.10 {
                let u = t / 0.10;
                painter.rect_stroke(from_r, 6.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                draw_bridge(from_r, 1.0 - u);
            } else if t < 0.20 {
                let u = (t - 0.10) / 0.10;
                let eased = 1.0 - (1.0 - u).powi(3);
                let r = Rect::from_min_max(
                    from_r.min.lerp(to_r.min, eased),
                    from_r.max.lerp(to_r.max, eased),
                );
                painter.rect_stroke(r, 6.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            } else {
                let u = ((t - 0.20) / 0.10).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - u).powi(3);
                painter.rect_stroke(to_r, 6.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                draw_bridge(to_r, eased);
            }
        } else if let Some(&sel_r) = row_rects.get(selected) {
            draw_bridge(sel_r, 1.0);
        }
    }

    /// 1 Input — dedicated single-entry hardware faceplate (device picker, per-channel meters,
    /// clear Left / Right / Both selector for stereo inputs, and analog Input Gain knob).
    fn input_tab(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let p = ui::pal(ui);
        let mut refresh = false;
        let mut reset = false;
        let mut suggest = false;

        // Top header row for Input stage
        ui.horizontal(|ui| {
            ui.label(RichText::new("Input").font(ui::semibold(20.0)).color(p.accent));
            ui.add_space(8.0);
            ui.label(RichText::new("Your microphone and preamp gain").color(p.text2));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                reset = ui::icon_button(ui, true, icon::REFRESH, "Reset")
                    .on_hover_text("Reset input gain to 0 dB")
                    .clicked();
                let has_smart = self.saved.smart.is_some();
                let s_btn = ui::icon_button(ui, has_smart, icon::SMART, "Suggest");
                let s_btn = if let Some(s) = &self.saved.smart {
                    s_btn.on_hover_ui(|ui| {
                        let mut q = self.saved.params.clone();
                        Node::Input.suggest(&mut q, s);
                        let lines = smart::changes(&self.saved.params, &q);
                        ui.label(if lines.is_empty() {
                            "Already matches Smart setup".to_string()
                        } else {
                            format!("From Smart setup:\n{}", lines.join("\n"))
                        });
                    })
                } else {
                    s_btn.on_disabled_hover_text("Run Smart setup first")
                };
                suggest = has_smart && s_btn.clicked();
            });
        });
        ui.add_space(4.0);

        let avail = ui.available_width();
        let left_w = ((avail - 16.0) * 0.56).clamp(320.0, 620.0);
        let right_w = (avail - 16.0 - left_w).max(260.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;

            // Left column: Microphone device & Channel routing card
            ui.allocate_ui_with_layout(egui::vec2(left_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(left_w);
                ui::card(ui, |ui| {
                    ui::header(ui, icon::MIC, "Microphone", "Pick your mic or audio interface", |ui| {
                        refresh |= ui::button(ui, true, "Refresh").on_hover_text("Plugged something in?").clicked();
                    });
                    ui.add_space(4.0);
                    let before = self.saved.devices.input.clone();
                    egui::ComboBox::from_id_salt("input_mic_pick")
                        .width(ui.available_width())
                        .selected_text(if self.saved.devices.input.is_empty() {
                            "Select a microphone…"
                        } else {
                            self.saved.devices.input.as_str()
                        })
                        .truncate()
                        .show_ui(ui, |ui| {
                            for n in &self.inputs {
                                ui.selectable_value(&mut self.saved.devices.input, n.clone(), n);
                            }
                        });
                    if self.saved.devices.input != before {
                        self.saved.devices.input_channel = None;
                    }

                    if let Some(r) = self.rates[0].filter(|&r| r != dsp::SR as u32) {
                        ui.add_space(8.0);
                        let desc = format!(
                            "Tacet converts it to 48000 Hz. Setting the device to 48000 Hz in {} skips resampling.",
                            os::SOUND_SETTINGS
                        );
                        rate_note(ui, &self.saved.devices.input, r, &desc);
                    }

                    // Live raw input meter before gain
                    ui.add_space(10.0);
                    ui::faceplate_bay(ui, "LIVE INPUT LEVEL (BEFORE GAIN)", |ui| {
                        let raw_db = self.raw_hold.clamp(-60.0, 0.0);
                        ui.horizontal(|ui| {
                            let mw = (ui.available_width() - 68.0).max(120.0);
                            ui::segmented_meter(ui, mw, 12.0, raw_db, Some((-24.0, -9.0)), p.accent);
                            ui.add_sized(
                                [60.0, 18.0],
                                egui::Label::new(
                                    RichText::new(if raw_db <= -59.0 {
                                        "−∞ dB".to_string()
                                    } else {
                                        format!("{raw_db:.0} dB").replace('-', "−")
                                    })
                                    .font(ui::semibold(12.0)),
                                ),
                            );
                        });
                        let level_note = if self.engine.is_none() {
                            "Audio not running."
                        } else if self.stats.voiced < 100 {
                            "Talk normally for a few seconds to check your hardware level."
                        } else if self.stats.raw_peak < -42.0 {
                            "Very quiet — turn up the hardware gain knob on your mic or interface first."
                        } else if self.stats.raw_peak > -8.0 {
                            "Very hot — turn down your mic or interface gain slightly so peaks don't clip."
                        } else {
                            "Healthy hardware input level."
                        };
                        ui.label(RichText::new(level_note).small().color(p.text2));
                    });

                    // Stereo / multi-channel selector with live per-channel activity bars
                    let ch_n = usize::from(self.in_channels).min(audio::MAX_CH);
                    if ch_n > 1 {
                        ui.add_space(10.0);
                        ui::faceplate_bay(ui, "CHANNELS", |ui| {
                            for (c, &db) in self.chan_hold[..ch_n].iter().enumerate() {
                                let label = if ch_n == 2 {
                                    if c == 0 { "Left (In 1)".to_string() } else { "Right (In 2)".to_string() }
                                } else {
                                    format!("Input {}", c + 1)
                                };
                                let active_ch = self.saved.devices.input_channel.is_none_or(|sel| sel as usize == c);
                                let col = if active_ch { p.accent } else { p.text2 };
                                let txt = if db <= -59.0 { "−∞ dB".into() } else { format!("{db:.0} dB").replace('-', "−") };
                                graphs::meter_row(ui, &label, db, -60.0, 0.0, None, col, &txt);
                            }

                            // Auto-detect single active channel on an interface
                            let mut order: Vec<usize> = (0..ch_n).collect();
                            order.sort_by(|&a, &b| self.chan_hold[b].total_cmp(&self.chan_hold[a]));
                            let top = order[0];
                            if self.chan_hold[top] > -50.0
                                && self.chan_hold[top] - self.chan_hold[order[1]] >= 15.0
                                && self.saved.devices.input_channel != Some(top as u16)
                            {
                                let side = if ch_n == 2 {
                                    if top == 0 { "Left".to_string() } else { "Right".to_string() }
                                } else {
                                    format!("Input {}", top + 1)
                                };
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("Voice detected on {side}")).small().color(p.accent));
                                    if ui::accent_button(ui, true, format!("Use {side}")).clicked() {
                                        self.saved.devices.input_channel = Some(top as u16);
                                    }
                                });
                            }

                            ui.add_space(6.0);
                            if ch_n == 2 {
                                ui::seg_choice(
                                    ui,
                                    &mut self.saved.devices.input_channel,
                                    &[(Some(0), "Left"), (Some(1), "Right"), (None, "Both")],
                                );
                            } else {
                                channel_pick(ui, &mut self.saved.devices.input_channel, self.in_channels);
                            }
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(
                                    "Pick the side your mic is plugged into. Mixing an empty channel drops level by 6 dB and adds hiss.",
                                )
                                .small()
                                .color(p.text2),
                            );
                        });
                    }
                });
            });

            // Right column: Analog Preamp / Input Gain faceplate
            ui.allocate_ui_with_layout(egui::vec2(right_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(right_w);
                ui::accent_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Input gain").font(ui::semibold(18.0)).color(p.accent));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let in_txt = if m.in_db <= -59.0 {
                                "−∞ dB".into()
                            } else {
                                format!("{:.0} dB", m.in_db).replace('-', "−")
                            };
                            ui.label(RichText::new(in_txt).font(ui::semibold(14.0)));
                        });
                    });
                    ui.label(RichText::new("Digital trim before echo cancel, noise removal, and effects.").color(p.text_mu));
                    ui.add_space(8.0);

                    ui::faceplate_bay(ui, "POST-GAIN LEVEL", |ui| {
                        let mw = ui.available_width().max(140.0);
                        ui::segmented_meter(ui, mw, 14.0, m.in_db.clamp(-60.0, 0.0), Some((-24.0, -6.0)), p.accent);
                    });
                    ui.add_space(8.0);

                    ui::faceplate_bay(ui, "PREAMP TRIM", |ui| {
                        ui.horizontal(|ui| {
                            ui::Knob::new("Input gain", &mut self.saved.params.input_gain_db, -20.0, 30.0, 0.5, 0.0, "dB")
                                .size(ui::KnobSize::Large)
                                .show(ui);
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.add_space(16.0);
                                ui.label(RichText::new("Drag up/down, use arrow keys, or click a side to nudge.").small().color(p.text2));
                                ui.add_space(4.0);
                                ui.label(RichText::new("Double-click knob to reset to 0 dB.").small().color(p.text2));
                            });
                        });
                    });
                });
            });
        });

        if refresh {
            self.refresh_devices();
        }
        if reset {
            Node::Input.reset(&mut self.saved.params);
        }
        if suggest && let Some(s) = self.saved.smart.clone() {
            Node::Input.suggest(&mut self.saved.params, &s);
        }
    }

    /// 2 Clean up — two-column list (Echo cancel, Noise removal, Mute between words, Even out volume)
    /// + 2 px accent detail pane with retract -> move -> extend outline motion.
    fn cleanup_tab(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let steps = [Node::Echo, Node::Noise, Node::Gate, Node::Level];
        self.sel_cleanup = self.sel_cleanup.min(steps.len() - 1);
        let cur = steps[self.sel_cleanup];
        let anim = self.step_anim_active(Tab::CleanUp);

        let avail = ui.available_width();
        let left_w = (avail * 0.38).clamp(280.0, 420.0);
        let right_w = (avail - left_w - 16.0).max(320.0);

        let mut row_rects = Vec::with_capacity(steps.len());
        let mut pane_rect = Rect::NOTHING;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;

            ui.allocate_ui_with_layout(egui::vec2(left_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(left_w);
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new("Take the room out").small().color(ui::pal(ui).text2));
                ui.add_space(2.0);

                for (idx, &n) in steps.iter().enumerate() {
                    let (act, readout) = self.row_activity(n, m);
                    let mut echo_on = self.saved.devices.echo_ref.is_some();
                    let title = n.name(&self.saved.params, &self.saved.plugins);
                    let on = if n == Node::Echo { Some(&mut echo_on) } else { n.switch(&mut self.saved.params) };
                    let sel = self.sel_cleanup == idx;
                    let r = ui::step_row(
                        ui,
                        ("cleanup_row", idx),
                        on,
                        false,
                        &title,
                        act,
                        &readout,
                        sel && !anim,
                        false,
                        1.0,
                    );
                    row_rects.push(r.rect);
                    if r.clicked && self.sel_cleanup != idx {
                        let prev = self.sel_cleanup;
                        self.sel_cleanup = idx;
                        self.trigger_step_anim(Tab::CleanUp, prev, idx);
                    }
                    if echo_on != self.saved.devices.echo_ref.is_some() {
                        self.saved.devices.echo_ref = echo_on.then(|| audio::EVERYTHING.to_string());
                    }
                }
            });

            ui.allocate_ui_with_layout(egui::vec2(right_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(right_w);
                let resp = ui::accent_card(ui, |ui| {
                    let _ = self.detail_pane(ui, cur, m);
                });
                pane_rect = resp.rect;
            });
        });

        self.draw_selection_bridge(ui, Tab::CleanUp, &row_rects, self.sel_cleanup, pane_rect);
    }

    /// 3 Effects — two-column list (with drag-to-reorder, X remove on plugin rows, + Add effect)
    /// + 2 px accent detail pane with retract -> move -> extend outline motion.
    fn effects_tab(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let rack: Vec<usize> = (0..dsp::RACK).filter(|&i| self.saved.params.rack[i].is_some()).collect();
        if !rack.is_empty() {
            self.sel_effect = self.sel_effect.min(rack.len() - 1);
        }
        let anim = self.step_anim_active(Tab::Effects);

        let avail = ui.available_width();
        let left_w = (avail * 0.38).clamp(280.0, 420.0);
        let right_w = (avail - left_w - 16.0).max(320.0);

        let mut row_rects = Vec::with_capacity(rack.len());
        let mut pane_rect = Rect::NOTHING;
        let mut edit: Option<(usize, isize)> = None;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;

            ui.allocate_ui_with_layout(egui::vec2(left_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(left_w);
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new("Shape your voice").small().color(ui::pal(ui).text2));
                ui.add_space(2.0);

                if let Some(d) = self.drag_fx {
                    self.drag_effects_list(ui, m, d);
                } else {
                    for (pos, &slot_i) in rack.iter().enumerate() {
                        let n = Node::Fx(slot_i);
                        let (act, readout) = self.row_activity(n, m);
                        let title = n.name(&self.saved.params, &self.saved.plugins);
                        let is_plugin = self.saved.params.rack[slot_i]
                            .is_some_and(|s| s.fx.kind() == FxKind::Plugin);
                        let on = n.switch(&mut self.saved.params);
                        let top = ui.cursor().top();
                        let sel = self.sel_effect == pos;
                        let r = ui::step_row(
                            ui,
                            ("fx_row", slot_i),
                            on,
                            false,
                            &title,
                            act,
                            &readout,
                            sel && !anim,
                            is_plugin,
                            1.0,
                        );
                        self.row_pitch = (ui.cursor().top() - top).max(40.0);
                        row_rects.push(r.rect);
                        if r.removed {
                            edit = Some((slot_i, 0));
                        } else if r.clicked && self.sel_effect != pos {
                            let prev = self.sel_effect;
                            self.sel_effect = pos;
                            self.trigger_step_anim(Tab::Effects, prev, pos);
                        } else if r.drag_started {
                            let (press, time) = ui.input(|i| (i.pointer.press_origin(), i.time));
                            self.drag_fx = Some(Drag {
                                from: slot_i,
                                grab: press.map_or(0.0, |pt| pt.y - top),
                                started: time.to_bits(),
                            });
                        }
                    }
                }
                ui.add_space(4.0);
                self.add_effect(ui);
            });

            ui.allocate_ui_with_layout(egui::vec2(right_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(right_w);
                let resp = ui::accent_card(ui, |ui| {
                    if let Some(&slot_i) = rack.get(self.sel_effect) {
                        if let Some(e) = self.detail_pane(ui, Node::Fx(slot_i), m) {
                            edit = Some(e);
                        }
                    } else {
                        ui.label(
                            RichText::new("No effects in the rack. Click + Add effect to add EQ, compressor, warmth, air, de-esser, or a plugin.")
                                .color(ui::pal(ui).text2),
                        );
                    }
                });
                pane_rect = resp.rect;
            });
        });

        if self.drag_fx.is_none() {
            self.draw_selection_bridge(ui, Tab::Effects, &row_rects, self.sel_effect, pane_rect);
        }

        if let Some((slot_i, by)) = edit {
            let pr = &mut self.saved.params;
            if by == 0 {
                pr.remove_fx(slot_i);
                let count = pr.rack.iter().flatten().count();
                if count == 0 {
                    self.sel_effect = 0;
                } else {
                    self.sel_effect = self.sel_effect.min(count - 1);
                }
            } else {
                let new_slot = pr.move_fx(slot_i, by);
                if let Some(pos) = pr.rack.iter().flatten().enumerate().find_map(|(pos, _)| (pos == new_slot).then_some(pos)) {
                    let prev = self.sel_effect;
                    self.sel_effect = pos;
                    self.trigger_step_anim(Tab::Effects, prev, pos);
                }
            }
        }
    }

    /// Drag-to-reorder animation for the Effects left column.
    fn drag_effects_list(&mut self, ui: &mut egui::Ui, m: &Meters, d: Drag) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let (pitch, gap) = (self.row_pitch.max(44.0), ui.spacing().item_spacing.y);
        let n = self.saved.params.rack.iter().flatten().count();
        let (block, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), n as f32 * pitch - gap), egui::Sense::hover());
        let size = egui::vec2(block.width(), pitch - gap);
        let y = ui.ctx().pointer_latest_pos().map_or(block.top(), |pt| pt.y - d.grab);
        let top = y.clamp(block.top() - pitch / 2.0, block.bottom() - size.y + pitch / 2.0);
        let to = ((top - block.top()) / pitch).round().clamp(0.0, n.saturating_sub(1) as f32) as usize;
        for (k, i) in (0..n).filter(|&i| i != d.from).enumerate() {
            let place = if k < to { k } else { k + 1 };
            let id = egui::Id::unique(("fx_slide", self.saved.params.rack[i].map_or(0, |s| s.id), d.started));
            let at = ui.ctx().animate_value_with_time(id, place as f32, ui::anim_time(0.12));
            self.drag_fx_row(ui, m, i, Rect::from_min_size(Pos2::new(block.left(), block.top() + at * pitch), size), false);
        }
        self.drag_fx_row(ui, m, d.from, Rect::from_min_size(Pos2::new(block.left(), top), size), true);
        if ui.input(|i| !i.pointer.any_down()) {
            self.drag_fx = None;
            let pr = &mut self.saved.params;
            let selected_id = pr.rack.get(self.sel_effect).and_then(|s| s.map(|s| s.id));
            pr.move_fx_to(d.from, to);
            if let Some(id) = selected_id
                && let Some(pos) = pr.rack.iter().flatten().position(|s| s.id == id)
            {
                self.sel_effect = pos;
            }
        }
    }

    fn drag_fx_row(&self, ui: &mut egui::Ui, m: &Meters, i: usize, rect: Rect, lifted: bool) {
        let n = Node::Fx(i);
        let (act, readout) = self.row_activity(n, m);
        let title = n.name(&self.saved.params, &self.saved.plugins);
        let mut on = self.saved.params.rack[i].is_some_and(|s| s.on);
        let mut b = egui::UiBuilder::new().max_rect(rect);
        if lifted {
            b = b.layer_id(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("fx_lifted")));
        }
        let mut row = ui.new_child(b);
        if lifted {
            row.multiply_opacity(0.8);
        }
        let _ = ui::step_row(&mut row, ("fx_drag", i), Some(&mut on), true, &title, act, &readout, lifted, false, 1.0);
    }

    /// 4 Protect — dedicated single-entry Clip guard faceplate.
    fn protect_tab(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let p = ui::pal(ui);
        let limiting = m.lim_db > 0.1;
        let ceil = 20.0 * dsp::LIMIT_CEIL.log10();
        let peak_txt = if m.out_db <= -59.0 {
            "−∞ dB".into()
        } else {
            format!("{:.1} dB", m.out_db).replace('-', "−")
        };
        let lim_txt = if limiting {
            format!("−{:.1} dB", m.lim_db)
        } else {
            "Idle".into()
        };

        ui.horizontal(|ui| {
            ui.label(RichText::new("Protect").font(ui::semibold(20.0)).color(p.accent));
            ui.add_space(8.0);
            ui.label(RichText::new("Safety net for whoever is listening").color(p.text2));
        });
        ui.add_space(4.0);

        ui::accent_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Clip guard").font(ui::semibold(20.0)).color(p.accent));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if limiting {
                        ui::pill(ui, &format!("Limiting {lim_txt}"), p.warn, p.on_warn);
                    } else {
                        ui::pill(ui, "Always on · Idle", p.accent, p.on_accent);
                    }
                });
            });
            ui.label(
                RichText::new("Brickwall limiter fixed at −0.26 dBFS. Catches sudden peaks so nothing you send can ever clip.")
                    .color(p.text_mu),
            );
            ui.add_space(10.0);

            ui::faceplate_bay(ui, "LIVE CEILING & REDUCTION", |ui| {
                let col = if limiting { p.warn } else { p.accent };
                graphs::meter_row(ui, "Output peak", m.out_db, -60.0, 0.0, Some(ceil), col, &peak_txt);
                graphs::meter_row(ui, "Gain reduction", m.lim_db, 0.0, 12.0, None, p.warn, &lim_txt);
            });
            ui.add_space(8.0);

            ui::faceplate_bay(ui, "HARDWARE SPEC", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(20.0, 8.0);
                    for (k, v, hi) in [
                        ("CEILING", format!("{ceil:.2} dBFS").replace('-', "−"), false),
                        ("STATUS", if limiting { "Catching peaks".into() } else { "Clear".into() }, limiting),
                        ("MODE", "Always on (even in bypass)".into(), false),
                    ] {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(k).size(11.0).color(p.text2));
                            ui.label(RichText::new(v).font(ui::semibold(13.0)).color(if hi { p.warn } else { p.text }));
                        });
                    }
                });
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("No controls here — it looks after itself. If it works on every word, turn Loudness down in the top strip or Output tab.")
                    .small()
                    .color(p.text2),
            );
        });
    }

    /// 5 Output — dedicated single-entry faceplate (device picker, virtual-cable hint, exclusive
    /// screen-share toggle, monitor picker, analog Loudness knob, and Test tone).
    fn output_tab(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let p = ui::pal(ui);
        let mut refresh = false;
        let mut reset = false;
        let mut suggest = false;
        let mut play_tone = false;
        let mut stop_tone = false;

        ui.horizontal(|ui| {
            ui.label(RichText::new("Output").font(ui::semibold(20.0)).color(p.accent));
            ui.add_space(8.0);
            ui.label(RichText::new("Where your cleaned voice goes").color(p.text2));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                reset = ui::icon_button(ui, true, icon::REFRESH, "Reset")
                    .on_hover_text("Reset loudness to 0 dB")
                    .clicked();
                let has_smart = self.saved.smart.is_some();
                let s_btn = ui::icon_button(ui, has_smart, icon::SMART, "Suggest");
                let s_btn = if let Some(s) = &self.saved.smart {
                    s_btn.on_hover_ui(|ui| {
                        let mut q = self.saved.params.clone();
                        Node::Output.suggest(&mut q, s);
                        let lines = smart::changes(&self.saved.params, &q);
                        ui.label(if lines.is_empty() {
                            "Already matches Smart setup".to_string()
                        } else {
                            format!("From Smart setup:\n{}", lines.join("\n"))
                        });
                    })
                } else {
                    s_btn.on_disabled_hover_text("Run Smart setup first")
                };
                suggest = has_smart && s_btn.clicked();
            });
        });
        ui.add_space(4.0);

        let avail = ui.available_width();
        let left_w = ((avail - 16.0) * 0.56).clamp(320.0, 620.0);
        let right_w = (avail - 16.0 - left_w).max(260.0);
        let system = if cfg!(windows) { "Windows" } else { "macOS" };
        let convert = format!("{system} converts Tacet's 48000 Hz for it, which adds delay. {}", os::SET_48K);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;

            // Left column: Routing, Virtual cable hint, Monitor
            ui.allocate_ui_with_layout(egui::vec2(left_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(left_w);
                ui::card(ui, |ui| {
                    ui::header(ui, icon::SPEAKERS, "Send to", "Virtual cable or output device", |ui| {
                        refresh |= ui::button(ui, true, "Refresh").on_hover_text("Plugged something in?").clicked();
                    });
                    ui.add_space(4.0);
                    egui::ComboBox::from_id_salt("output_send_pick")
                        .width(ui.available_width())
                        .selected_text(if self.saved.devices.output.is_empty() {
                            "Select an output…"
                        } else {
                            self.saved.devices.output.as_str()
                        })
                        .truncate()
                        .show_ui(ui, |ui| {
                            for n in &self.outputs {
                                ui.selectable_value(&mut self.saved.devices.output, n.clone(), n);
                            }
                        });

                    if let Some(r) = self.rates[1].filter(|&r| r != dsp::SR as u32) {
                        ui.add_space(6.0);
                        rate_note(ui, &self.saved.devices.output, r, &convert);
                    }

                    // Virtual-cable hint bay
                    use os::cable;
                    let found_cable = self.outputs.iter().find(|n| n.contains(cable::SEND)).cloned();
                    ui.add_space(10.0);
                    ui::faceplate_bay(ui, "VIRTUAL CABLE HINT", |ui| {
                        match &found_cable {
                            Some(c) if self.saved.devices.output != *c => {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(cable::FOUND).small().color(p.text_mu));
                                    if ui::accent_button(ui, true, format!("Use {}", cable::SEND)).clicked() {
                                        self.saved.devices.output.clone_from(c);
                                    }
                                });
                            }
                            None => {
                                ui.label(RichText::new(cable::MISSING).small().color(p.warn));
                                ui.horizontal(|ui| {
                                    if ui::accent_button(ui, true, cable::GET).clicked() {
                                        cable::get();
                                    }
                                    refresh |= ui::button(ui, true, "Refresh list").clicked();
                                });
                            }
                            _ => {}
                        }
                        if let Some(note) = cable::note() {
                            ui.label(RichText::new(note).small().color(p.text2));
                        }
                        refresh |= cable::just_installed();
                        for line in cable::STEPS {
                            ui.label(RichText::new(*line).small().color(p.text2));
                        }
                    });

                    // Exclusive mode toggle for virtual cables
                    if audio::can_be_exclusive(&self.saved.devices.output) {
                        ui.add_space(8.0);
                        let desc = match self.engine.as_ref().and_then(|e| e.shared_output.as_deref()) {
                            Some(why) if self.saved.devices.exclusive_output => format!("Couldn't claim exclusive mode: {why}"),
                            _ => "Takes the virtual cable exclusively so screen shares don't send your voice twice.".into(),
                        };
                        ui::row(ui, "Hide from screen share", |ui| {
                            ui::toggle(ui, &mut self.saved.devices.exclusive_output);
                        });
                        ui.label(RichText::new(desc).small().color(p.text2));
                    }

                    // Monitor ("Hear myself") picker
                    ui.add_space(10.0);
                    ui::faceplate_bay(ui, "MONITOR (HEAR MYSELF)", |ui| {
                        let shown = self.saved.devices.monitor.as_deref().unwrap_or("Off");
                        egui::ComboBox::from_id_salt("output_mon_pick")
                            .width(ui.available_width())
                            .selected_text(shown)
                            .truncate()
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.saved.devices.monitor, None, "Off");
                                for n in &self.outputs {
                                    ui.selectable_value(&mut self.saved.devices.monitor, Some(n.clone()), n);
                                }
                            });
                        if let (Some(r), Some(mon)) = (self.rates[2].filter(|&r| r != dsp::SR as u32), &self.saved.devices.monitor) {
                            ui.add_space(4.0);
                            rate_note(ui, mon, r, &convert);
                        }
                    });
                });
            });

            // Right column: Output stage faceplate (Loudness knob + live meter + Test tone)
            ui.allocate_ui_with_layout(egui::vec2(right_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(right_w);
                ui::accent_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Output stage").font(ui::semibold(18.0)).color(p.accent));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let out_txt = if m.out_db <= -59.0 {
                                "−∞ dB".into()
                            } else {
                                format!("{:.0} dB", m.out_db).replace('-', "−")
                            };
                            ui.label(RichText::new(out_txt).font(ui::semibold(14.0)));
                        });
                    });
                    ui.label(RichText::new("Final level after every effect and before the clip guard.").color(p.text_mu));
                    ui.add_space(8.0);

                    ui::faceplate_bay(ui, "SENT LEVEL", |ui| {
                        let mw = ui.available_width().max(140.0);
                        ui::segmented_meter(ui, mw, 14.0, self.meter_out_smooth, Some((-20.0, -6.0)), p.accent);
                    });
                    ui.add_space(8.0);

                    ui::faceplate_bay(ui, "LOUDNESS", |ui| {
                        ui.horizontal(|ui| {
                            ui::Knob::new("Loudness", &mut self.saved.params.output_gain_db, -20.0, 30.0, 0.5, 0.0, "dB")
                                .size(ui::KnobSize::Large)
                                .show(ui);
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.add_space(16.0);
                                ui.label(RichText::new("Aim for peaks inside the marked −20 to −6 dB zone.").small().color(p.text2));
                                ui.add_space(4.0);
                                ui.label(RichText::new("Double-click knob to reset to 0 dB.").small().color(p.text2));
                            });
                        });
                    });
                    ui.add_space(8.0);

                    ui::faceplate_bay(ui, "TEST TONE", |ui| {
                        let playing = self.playback.is_some();
                        ui.horizontal(|ui| {
                            if playing {
                                stop_tone = ui::button(ui, true, "Stop tone").clicked();
                                ui.label(RichText::new("Playing 1 kHz reference tone…").small().color(p.accent));
                            } else {
                                play_tone = ui::accent_button(ui, true, "Play test tone").clicked();
                                let dst = self.saved.devices.monitor.as_deref().unwrap_or("default output");
                                ui.add(egui::Label::new(RichText::new(format!("1 kHz · −18 dBFS → {dst}")).small().color(p.text2)).truncate());
                            }
                        });
                    });
                });
            });
        });

        if refresh {
            self.refresh_devices();
        }
        if reset {
            Node::Output.reset(&mut self.saved.params);
        }
        if suggest && let Some(s) = self.saved.smart.clone() {
            Node::Output.suggest(&mut self.saved.params, &s);
        }
        if play_tone {
            self.play_test_tone();
        }
        if stop_tone {
            self.stop_playback();
        }
    }

    /// Detail pane inside Clean up / Effects: header (title, live readout, reorder/remove, A/B,
    /// Suggest grey until smart setup ran, Reset — NO on/off switch!) + unique analog faceplate.
    fn detail_pane(&mut self, ui: &mut egui::Ui, n: Node, m: &Meters) -> Option<(usize, isize)> {
        let p = ui::pal(ui);
        let mut edit = None;
        let mut reset = false;
        let mut suggest = false;
        let is_plugin = matches!(n, Node::Fx(i) if self.saved.params.rack[i].is_some_and(|s| s.fx.kind() == FxKind::Plugin));
        let title = n.name(&self.saved.params, &self.saved.plugins);
        let (_, readout) = self.row_activity(n, m);

        let stage = match n {
            Node::Noise => Some(Stage::Denoise),
            Node::Gate => Some(Stage::Gate),
            Node::Level => Some(Stage::Agc),
            Node::Fx(i) if !is_plugin => Some(Stage::Fx(i)),
            _ => None,
        };

        // Header line
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            ui.label(RichText::new(&title).font(ui::semibold(20.0)).color(p.accent));
            ui.label(RichText::new(&readout).font(ui::semibold(13.0)).color(p.text));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Plugin pane: Pop out button only (no Tacet controls, no Suggest icon).
                if let Node::Fx(i) = n
                    && is_plugin
                    && let Some(dsp::Slot { fx: Fx::Plugin { key }, .. }) = self.saved.params.rack[i]
                {
                    if let Some(Ok(inst)) = self.plugins.get_mut(key)
                        && !inst.is_popped_out()
                        && ui::button(ui, true, "Pop out").clicked()
                    {
                        inst.pop_out(self.hwnd, ui.visuals().dark_mode);
                    }
                } else {
                    // Non-plugin controls: Reset, Suggest (always visible on smart nodes, grey until Smart setup ran), Compare, Earlier/Later/Remove
                    if n != Node::Echo {
                        reset = ui::icon_button(ui, true, icon::REFRESH, "Reset")
                            .on_hover_text("Reset this effect's controls to defaults")
                            .clicked();
                    }
                    if n.smart(&self.saved.params) {
                        let has_smart = self.saved.smart.is_some();
                        let s_btn = ui::icon_button(ui, has_smart, icon::SMART, "Suggest");
                        let s_btn = if let Some(s) = &self.saved.smart {
                            s_btn.on_hover_ui(|ui| {
                                let mut q = self.saved.params.clone();
                                n.suggest(&mut q, s);
                                let lines = smart::changes(&self.saved.params, &q);
                                ui.label(if lines.is_empty() {
                                    "Already matches Smart setup".to_string()
                                } else {
                                    format!("From Smart setup:\n{}", lines.join("\n"))
                                });
                            })
                        } else {
                            s_btn.on_disabled_hover_text("Run Smart setup first")
                        };
                        suggest = has_smart && s_btn.clicked();
                    }
                    if let Some(st) = stage {
                        let can_hear = self.saved.devices.monitor.is_some();
                        let held = self.ab_shown == Some(st);
                        let label = if held { "Off while held" } else { "Hold to compare" };
                        let btn = egui::Button::new(
                            RichText::new(label).color(if held { p.on_warn } else { p.text }),
                        )
                        .fill(if held { p.warn } else { p.control })
                        .corner_radius(4);
                        let resp = ui
                            .add_enabled(can_hear, btn)
                            .on_disabled_hover_text("Turn on Hear myself in the top strip to compare");
                        ui::focus_ring(ui, &resp, 4.0);
                        if resp.is_pointer_button_down_on() {
                            self.ab_hold = Some(st);
                        }
                    }
                    if let Node::Fx(i) = n {
                        let last = self.saved.params.rack.get(i + 1).is_none_or(Option::is_none);
                        if ui::icon_button(ui, true, icon::DELETE, "").on_hover_text("Remove from rack").clicked() {
                            edit = Some((i, 0));
                        }
                        if ui::icon_button(ui, !last, icon::CHEVRON_DOWN, "").on_hover_text("Move later").clicked() {
                            edit = Some((i, 1));
                        }
                        if ui::icon_button(ui, i > 0, icon::CHEVRON_UP, "").on_hover_text("Move earlier").clicked() {
                            edit = Some((i, -1));
                        }
                    }
                }
            });
        });

        ui.add_space(4.0);
        self.effect_faceplate(ui, n, m);

        if reset {
            n.reset(&mut self.saved.params);
        }
        if suggest && let Some(s) = self.saved.smart.clone() {
            n.suggest(&mut self.saved.params, &s);
        }
        edit
    }

    /// Unique analog hardware faceplate for each Clean up and Effects step.
    fn effect_faceplate(&mut self, ui: &mut egui::Ui, node: Node, m: &Meters) {
        let p = ui::pal(ui);
        let snap = self.saved.params.clone();
        let (agc_hist, pitch_hist, eq_ui) = (&self.agc_hist, &self.pitch_hist, &mut self.eq_ui);
        let (d, outputs) = (&mut self.saved.devices, &self.outputs);
        let deep_state = (self.deep_ready, self.deep_error.clone());
        let pr = &mut self.saved.params;
        let (host, entries, owner) = (&mut self.plugins, &mut self.saved.plugins, self.hwnd);
        let mut refresh = false;

        match node {
            Node::Echo => {
                ui.label(
                    RichText::new("Cancels speaker or open-back headphone playback leaking into your mic.")
                        .color(p.text_mu),
                );
                ui.add_space(6.0);
                ui::faceplate_bay(ui, "REFERENCE SOURCE", |ui| {
                    ui.horizontal(|ui| {
                        let choices = echo_choices(outputs);
                        let selected = d.echo_ref.as_deref().map(echo_label).unwrap_or_else(|| "Off".into());
                        egui::ComboBox::from_id_salt("echo_ref_pick")
                            .width((ui.available_width() - 92.0).max(160.0))
                            .selected_text(selected)
                            .truncate()
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut d.echo_ref, None, "Off");
                                for c in &choices {
                                    ui.selectable_value(&mut d.echo_ref, Some(c.clone()), echo_label(c));
                                }
                            });
                        refresh |= ui::button(ui, true, "Refresh").clicked();
                    });
                    ui.label(
                        RichText::new("\"Everything you hear (except Tacet)\" leaves Hear myself out so your own voice isn't cancelled.")
                            .small()
                            .color(p.text2),
                    );
                });
                ui.add_space(8.0);
                if let Some(spk) = &d.echo_ref {
                    let src_label = echo_label(spk);
                    ui::faceplate_bay(ui, "LIVE ECHO TELEMETRY", |ui| {
                        ui.label(RichText::new(format!("Listening to {src_label}")).small().color(p.text2));
                        ui.add_space(4.0);
                        let lvl = if m.echo_ref_db <= -59.0 { "−∞ dB".into() } else { format!("{:.0} dB", m.echo_ref_db).replace('-', "−") };
                        graphs::meter_row(ui, "Playback level", m.echo_ref_db, -60.0, 0.0, None, p.accent, &lvl);
                        let erle = m.echo_erle_db.map_or("learning…".into(), |e| format!("−{e:.0} dB"));
                        graphs::meter_row(ui, "Echo removed", m.echo_erle_db.unwrap_or(0.0), 0.0, 40.0, None, p.good, &erle);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Detected speaker delay:").small().color(p.text2));
                            let delay_txt = m.echo_delay_ms.map_or("—".into(), |ms| format!("{ms} ms"));
                            ui.label(RichText::new(delay_txt).font(ui::semibold(13.0)).color(p.accent));
                        });
                    });
                } else {
                    ui::faceplate_bay(ui, "STATUS", |ui| {
                        ui.label(RichText::new("Off. Turn the row switch on or pick a reference source above if you use speakers or open-back headphones.").color(p.text2));
                    });
                }
            }

            Node::Noise => {
                ui.label(RichText::new("Removes fans, keyboard clicks, and room noise while preserving voice.").color(p.text_mu));
                ui.add_space(6.0);
                graphs::denoise_view(ui, m);
                ui.add_space(10.0);

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let half = ((ui.available_width() - 12.0) * 0.56).max(210.0);
                    let rest = (ui.available_width() - 12.0 - half).max(180.0);

                    ui.allocate_ui_with_layout(egui::vec2(half, 0.0), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_width(half);
                        ui::faceplate_bay(ui, "SUPPRESSION", |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 14.0;
                                ui::Knob::new("Strength", &mut pr.denoise_strength, 0.0, 1.0, 0.05, 1.0, "%")
                                    .size(ui::KnobSize::Large)
                                    .percent()
                                    .show(ui);
                                ui::Knob::new("Sing protect", &mut pr.sing_protect, 0.0, 1.0, 0.05, 0.3, "%")
                                    .size(ui::KnobSize::Medium)
                                    .percent()
                                    .show(ui)
                                    .on_hover_text("Back off noise removal on held sung notes if they sound thin");
                            });
                        });
                    });

                    ui.allocate_ui_with_layout(egui::vec2(rest, 0.0), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_width(rest);
                        ui::faceplate_bay(ui, "MODEL ENGINE", |ui| {
                            ui::seg_choice(
                                ui,
                                &mut pr.denoiser,
                                &[(Denoiser::DeepFilterNet, "DeepFilterNet"), (Denoiser::RNNoise, "RNNoise")],
                            );
                            ui.add_space(6.0);
                            let note = match (pr.denoiser, &deep_state) {
                                (Denoiser::RNNoise, _) => "Light on CPU and gentle on held sung notes.".to_string(),
                                (Denoiser::DeepFilterNet, (true, _)) => "Cleaner voice in loud rooms (~10% of one CPU core).".to_string(),
                                (Denoiser::DeepFilterNet, (_, Some(e))) => format!("DeepFilterNet failed ({e}); running RNNoise."),
                                (Denoiser::DeepFilterNet, _) => "Loading DeepFilterNet… RNNoise runs until ready.".to_string(),
                            };
                            ui.label(RichText::new(note).small().color(p.text2));
                        });
                    });
                });
            }

            Node::Gate => {
                ui.label(RichText::new("Mutes background noise between words while holding open for speech and singing.").color(p.text_mu));
                ui.add_space(6.0);
                if let Some(t) = graphs::gate_graph(ui, &snap, m) {
                    pr.gate_threshold_db = t.clamp(-80.0, -10.0);
                }
                ui.add_space(8.0);

                // Trigger bay + Envelope & Depth bay
                ui::faceplate_bay(ui, "TRIGGER & VOICE DETECTOR", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(14.0, 10.0);
                        ui::Knob::new("Threshold", &mut pr.gate_threshold_db, -80.0, -10.0, 1.0, -45.0, "dB")
                            .size(ui::KnobSize::Large)
                            .show(ui);
                        ui::Knob::new("Hysteresis", &mut pr.gate_hysteresis_db, 0.0, 20.0, 0.5, 6.0, "dB")
                            .size(ui::KnobSize::Small)
                            .show(ui)
                            .on_hover_text("How much quieter the signal must drop before closing");
                        ui::Knob::new("Voice conf", &mut pr.vad_threshold, 0.05, 0.95, 0.05, 0.5, "%")
                            .size(ui::KnobSize::Small)
                            .percent()
                            .show(ui)
                            .on_hover_text("Higher rejects more non-voice sounds");
                    });
                });
                ui.add_space(8.0);

                ui::faceplate_bay(ui, "ENVELOPE & FLOOR", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(14.0, 10.0);
                        ui::Knob::new("Hold", &mut pr.gate_hold_ms, 0.0, 2000.0, 25.0, 400.0, "ms")
                            .size(ui::KnobSize::Medium)
                            .decimals(0)
                            .show(ui);
                        ui::Knob::new("Attack", &mut pr.gate_attack_ms, 0.5, 50.0, 0.5, 3.0, "ms")
                            .size(ui::KnobSize::Small)
                            .show(ui);
                        ui::Knob::new("Release", &mut pr.gate_release_ms, 10.0, 500.0, 10.0, 60.0, "ms")
                            .size(ui::KnobSize::Small)
                            .decimals(0)
                            .show(ui);
                        ui::Knob::new("Floor", &mut pr.gate_floor_db, -90.0, 0.0, 1.0, -60.0, "dB")
                            .size(ui::KnobSize::Medium)
                            .decimals(0)
                            .show(ui)
                            .on_hover_text("Attenuation when closed (−90 dB = silent)");
                    });
                });
                ui.add_space(8.0);

                ui::faceplate_bay(ui, "SINGING DETECTOR (LAST 6 S)", |ui| {
                    graphs::pitch_view(ui, pitch_hist, m, "held notes keep gate open");
                });
            }

            Node::Level => {
                ui.label(RichText::new("Automatic gain control: lifts quiet phrases and calms loud ones smoothly.").color(p.text_mu));
                ui.add_space(6.0);
                graphs::history_graph(
                    ui,
                    agc_hist,
                    -12.0,
                    snap.agc_max_gain_db.max(1.0),
                    Some(0.0),
                    p.accent,
                    "gain applied, last 30 s",
                );
                ui.add_space(10.0);
                ui::faceplate_bay(ui, "LEVELER", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(18.0, 10.0);
                        ui::Knob::new("Target level", &mut pr.agc_target_db, -36.0, -10.0, 0.5, -18.0, "dB")
                            .size(ui::KnobSize::Large)
                            .show(ui);
                        ui::Knob::new("Max boost", &mut pr.agc_max_gain_db, 0.0, 30.0, 1.0, 15.0, "dB")
                            .size(ui::KnobSize::Medium)
                            .decimals(0)
                            .show(ui);
                    });
                });
            }

            Node::Fx(i) => {
                let Some(dsp::Slot { on, fx, .. }) = &mut pr.rack[i] else { return };
                let fm = m.fx[i];
                match fx {
                    Fx::Eq { bands } => {
                        ui.label(RichText::new("5-band parametric EQ over your live output spectrum. Drag dots directly or turn the band knobs.").color(p.text_mu));
                        ui.add_space(4.0);
                        eq_ui.show(ui, bands, &m.spec_out);
                    }
                    Fx::Deess { threshold_db } => {
                        let cut = -fm.change_db;
                        ui.label(RichText::new("Dynamic sibilance control targeting sharp 5 kHz+ S sounds.").color(p.text_mu));
                        ui.add_space(6.0);
                        ui::faceplate_bay(ui, "SIBILANCE METERS", |ui| {
                            let (lvl, thr) = (fm.level_db, *threshold_db);
                            let hot = if lvl > thr { p.warn } else { p.accent };
                            graphs::meter_row(ui, "S band (5 kHz+)", lvl, -60.0, 0.0, Some(thr), hot, &format!("{lvl:.0} dB").replace('-', "−"));
                            graphs::meter_row(ui, "Gain reduction", cut, 0.0, 12.0, None, p.warn, &format!("−{cut:.1} dB"));
                        });
                        ui.add_space(8.0);
                        ui::faceplate_bay(ui, "DETECTOR", |ui| {
                            ui.horizontal(|ui| {
                                ui::Knob::new("Threshold", threshold_db, -50.0, 0.0, 1.0, -24.0, "dB")
                                    .size(ui::KnobSize::Large)
                                    .decimals(0)
                                    .show(ui);
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.add_space(18.0);
                                    ui.label(RichText::new("Lower threshold catches softer S sounds.").small().color(p.text2));
                                    ui.label(RichText::new("Drag up/down or click a side to nudge.").small().color(p.text2));
                                });
                            });
                        });
                    }
                    Fx::Warmth { amount } => {
                        let added = if *on { format!("{:.0} dB", fm.level_db).replace('-', "−") } else { "off".into() };
                        ui.label(RichText::new("Soft tube/tape saturation adding warm even harmonics.").color(p.text_mu));
                        ui.add_space(6.0);
                        ui::faceplate_bay(ui, "HARMONICS", |ui| {
                            graphs::meter_row(ui, "Harmonics added", fm.level_db, -60.0, 0.0, None, p.accent, &added);
                        });
                        ui.add_space(8.0);
                        ui::faceplate_bay(ui, "SATURATION STAGE", |ui| {
                            ui.horizontal(|ui| {
                                ui::Knob::new("Drive", amount, 0.0, 1.0, 0.05, 0.3, "%")
                                    .size(ui::KnobSize::Large)
                                    .percent()
                                    .show(ui);
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.add_space(18.0);
                                    ui.label(RichText::new("Adds subtle fullness without muddying clarity.").small().color(p.text2));
                                });
                            });
                        });
                    }
                    Fx::Air { amount } => {
                        let lift = if *on { format!("+{:.1} dB", fm.change_db) } else { "off".into() };
                        ui.label(RichText::new("Opens up top-end presence while automatically backing off on S sounds.").color(p.text_mu));
                        ui.add_space(6.0);
                        ui::faceplate_bay(ui, "PRESENCE LIFT", |ui| {
                            graphs::meter_row(ui, "Top end lifted", fm.change_db, 0.0, dsp::AIR_MAX_DB, None, p.accent, &lift);
                        });
                        ui.add_space(8.0);
                        ui::faceplate_bay(ui, "SHELF EXCITER", |ui| {
                            ui.horizontal(|ui| {
                                ui::Knob::new("Air", amount, 0.0, 1.0, 0.05, 0.35, "%")
                                    .size(ui::KnobSize::Large)
                                    .percent()
                                    .show(ui);
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.add_space(18.0);
                                    ui.label(RichText::new(format!("Dynamic high shelf up to +{:.0} dB.", dsp::AIR_MAX_DB)).small().color(p.text2));
                                });
                            });
                        });
                    }
                    Fx::Comp(c) => {
                        ui.label(RichText::new("Dynamics processor keeping loud and quiet words balanced.").color(p.text_mu));
                        ui.add_space(6.0);
                        if let Some(t) = graphs::comp_graph(ui, &{ *c }, &fm) {
                            c.threshold_db = t.clamp(-50.0, 0.0);
                        }
                        ui.add_space(8.0);
                        ui::faceplate_bay(ui, "DYNAMICS", |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(16.0, 10.0);
                                ui::Knob::new("Threshold", &mut c.threshold_db, -50.0, 0.0, 1.0, -24.0, "dB")
                                    .size(ui::KnobSize::Large)
                                    .decimals(0)
                                    .show(ui);
                                ui::Knob::new("Ratio", &mut c.ratio, 1.0, 20.0, 0.5, 3.0, ":1")
                                    .size(ui::KnobSize::Medium)
                                    .log()
                                    .show(ui);
                            });
                        });
                        ui.add_space(8.0);
                        ui::faceplate_bay(ui, "ENVELOPE & OUTPUT", |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(14.0, 10.0);
                                ui::Knob::new("Attack", &mut c.attack_ms, 0.5, 50.0, 0.5, 5.0, "ms")
                                    .size(ui::KnobSize::Small)
                                    .show(ui);
                                ui::Knob::new("Release", &mut c.release_ms, 20.0, 1000.0, 10.0, 120.0, "ms")
                                    .size(ui::KnobSize::Small)
                                    .decimals(0)
                                    .show(ui);
                                ui::Knob::new("Makeup", &mut c.makeup_db, 0.0, 24.0, 0.5, 4.0, "dB")
                                    .size(ui::KnobSize::Medium)
                                    .show(ui);
                            });
                        });
                    }
                    Fx::Plugin { key } => {
                        let key = *key;
                        let entry = entries.iter_mut().find(|e| e.key == key);
                        let (pname, desc) = match &entry {
                            Some(e) => (
                                e.info.name.clone(),
                                format!("{} · {} plugin. If it crashes, Tacet keeps it off.", e.info.vendor, e.info.format.name()),
                            ),
                            None => ("Plugin".to_string(), "Plugin settings are missing.".to_string()),
                        };
                        ui.label(RichText::new(desc).color(p.text_mu));
                        ui.add_space(6.0);
                        let (mut retry, mut again) = (false, false);
                        let can_dock = !self.update_prompt
                            && !self.show_notices
                            && self.tool.is_none()
                            && owner.is_some_and(ui::is_foreground_or_plugin);
                        match (entry, host.get_mut(key)) {
                            (Some(e), _) if e.crashed => {
                                ui::faceplate_bay(ui, "PLUGIN STOPPED", |ui| {
                                    ui.label("It crashed or stopped responding while running, so it's kept off. Tacet kept running without it.");
                                    ui.add_space(4.0);
                                    if ui::accent_button(ui, true, "Try again").clicked() {
                                        e.crashed = false;
                                        again = true;
                                    }
                                });
                            }
                            (_, Some(Ok(inst))) => {
                                let popped = inst.is_popped_out();
                                let pane_h = (ui.available_height() - 44.0).clamp(280.0, 520.0);
                                let (surf_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), pane_h),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect(
                                    surf_rect,
                                    6.0,
                                    p.bg,
                                    Stroke::new(1.0, p.card_stroke),
                                    egui::StrokeKind::Inside,
                                );
                                if popped {
                                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(surf_rect));
                                    child.vertical_centered(|ui| {
                                        ui.add_space((pane_h * 0.36).max(36.0));
                                        ui.label(
                                            RichText::new(format!("“{pname}” window is popped out"))
                                                .font(ui::semibold(14.0))
                                                .color(p.text_mu),
                                        );
                                        ui.add_space(10.0);
                                        if ui::accent_button(ui, true, "Bring it back").clicked() {
                                            if let Some((ox, oy)) = owner.and_then(ui::client_origin) {
                                                let ppp = ui.ctx().pixels_per_point();
                                                let sx = ox + (surf_rect.left() * ppp).round() as i32;
                                                let sy = oy + (surf_rect.top() * ppp).round() as i32;
                                                let sw = (surf_rect.width() * ppp).round() as i32;
                                                let sh = (surf_rect.height() * ppp).round() as i32;
                                                inst.dock_editor(owner, sx, sy, sw, sh, ui.visuals().dark_mode);
                                                self.active_docked_plugin = Some(key);
                                            }
                                        }
                                    });
                                } else {
                                    if can_dock
                                        && let Some((ox, oy)) = owner.and_then(ui::client_origin)
                                    {
                                        let ppp = ui.ctx().pixels_per_point();
                                        let sx = ox + (surf_rect.left() * ppp).round() as i32;
                                        let sy = oy + (surf_rect.top() * ppp).round() as i32;
                                        let sw = (surf_rect.width() * ppp).round() as i32;
                                        let sh = (surf_rect.height() * ppp).round() as i32;
                                        inst.dock_editor(owner, sx, sy, sw, sh, ui.visuals().dark_mode);
                                        self.active_docked_plugin = Some(key);
                                    }
                                    ui.painter().text(
                                        surf_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "The plugin's own interface is drawn here",
                                        egui::FontId::proportional(13.0),
                                        p.text2,
                                    );
                                }
                                if let Some(why) = &inst.editor_error {
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(why).color(p.warn));
                                }
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("A plugin has no Tacet knobs and no suggest button. ✕ on its row removes it.")
                                        .small()
                                        .color(p.text2),
                                );
                            }
                            (_, Some(Err(why))) => {
                                ui::faceplate_bay(ui, "LOAD ERROR", |ui| {
                                    ui.label(format!("It didn't load: {why}"));
                                    retry = ui::button(ui, true, "Try again").clicked();
                                });
                            }
                            (None, _) => {
                                ui.label("This plugin isn't in your settings any more. Remove it with ✕, then add it again.");
                            }
                            _ if !plugins::SUPPORTED => {
                                ui.label("Plugins run on Windows only for now, so it stays off here.");
                            }
                            _ => {
                                ui.label("Loading plugin…");
                            }
                        }
                        if retry {
                            host.retry(key);
                        }
                        *on |= again;
                    }
                }
            }
            Node::Input | Node::Limiter | Node::Output => {}
        }

        if refresh {
            self.refresh_devices();
        }
    }

    /// Renders active footer / top-strip tool drawer (F5..F9 and Smart setup chip).
    fn render_tool_panel(&mut self, ui: &mut egui::Ui, tool: Tool, m: &Meters) {
        let p = ui::pal(ui);
        let (key, title) = match tool {
            Tool::Presets => ("F5", "Presets"),
            Tool::TestMic => ("F6", "Test mic"),
            Tool::Learn => ("F7", "Learn a sound"),
            Tool::Scope => ("F8", "Scope"),
            Tool::Setup => ("F9", "Setup"),
            Tool::Smart => ("Smart", if self.saved.smart.is_some() { "Set for your voice" } else { "Smart setup" }),
        };
        ui.horizontal(|ui| {
            ui::pill(ui, key, p.control, p.accent);
            ui.add_space(6.0);
            ui.label(RichText::new(title).font(ui::semibold(20.0)).color(p.accent));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui::button(ui, true, "Close (Esc)").clicked() {
                    self.tool = None;
                }
            });
        });
        ui.add_space(6.0);
        match tool {
            Tool::Presets => self.presets_card(ui),
            Tool::TestMic => self.compare_card(ui),
            Tool::Learn => self.teach(ui),
            Tool::Scope => self.overview(ui, m),
            Tool::Setup => self.setup(ui),
            Tool::Smart => self.smart_card(ui),
        }
    }

    fn live_meters(&self) -> Meters {
        if self.engine.is_some() {
            self.meters.clone()
        } else {
            let quiet = -120.0;
            Meters { in_db: quiet, out_db: quiet, gate_level_db: quiet, reason: "no audio", ..Default::default() }
        }
    }

    /// Record 10 seconds of the raw mic, then play it back as it was and cleaned up.
    fn compare_card(&mut self, ui: &mut egui::Ui) {
        let recording = self.record_progress.is_some() && self.calib.is_none();
        // Not while Smart setup listens: the playback would end up in its measurement.
        let has_clip = self.clip.is_some() && !recording && self.calib.is_none();
        let can_record = self.record_progress.is_none() && self.engine.is_some();
        let (mut record, mut original, mut processed, mut stop) = (false, false, false, false);
        let desc = "Record 10 seconds, then play it as it was and cleaned up, on Hear myself's device or your speakers";
        ui::card(ui, |ui| {
            ui::header(ui, icon::RECORD, "Hear the difference", desc, |ui| {
                let rendering = self.rendering.is_some();
                stop = ui::icon_button(ui, self.playback.is_some() || rendering, icon::STOP, "Stop").clicked();
                let label = if rendering { "Cleaning..." } else { "Cleaned" };
                processed = ui::icon_button(ui, has_clip && !rendering, icon::PLAY, label).clicked();
                original = ui::icon_button(ui, has_clip, icon::PLAY, "Original").clicked();
                record = ui::accent_button(ui, can_record, "Record").clicked();
            });
            if let Some(prog) = self.record_progress.filter(|_| recording) {
                ui.add(egui::ProgressBar::new(prog).desired_height(4.0));
            }
        });
        if record {
            self.shared.lock().unwrap().record = Some(vec![0.0; clips::record_secs(RECORD_SECS) * dsp::SR as usize]);
        }
        if original {
            self.play(false);
        }
        if processed {
            self.play(true);
        }
        if stop {
            self.stop_playback();
        }
    }

    /// Mic, where the sound goes, what you listen on, then Smart setup. Opens on first run;
    /// any step can be changed again later.
    fn setup(&mut self, ui: &mut egui::Ui) {
        let p = ui::pal(ui);
        let running = self.engine.is_some();
        let (holds, raw_hold, n) = (self.chan_hold, self.raw_hold, self.in_channels);
        let (voiced, raw_peak) = (self.stats.voiced, self.stats.raw_peak);
        let out_rate = self.rates[1].filter(|&r| r != dsp::SR as u32);
        let (d, inputs, outputs) = (&mut self.saved.devices, &self.inputs, &self.outputs);
        let mut refresh = false;

        step(ui, 1, "Your mic", running && !d.input.is_empty());
        ui::card(ui, |ui| {
            ui::header(ui, icon::MIC, "Mic", "Pick it, then talk for a few seconds to check it", |ui| {
                let before = d.input.clone();
                pick(ui, "setup_mic", &mut d.input, inputs);
                if d.input != before {
                    d.input_channel = None;
                }
                refresh |= ui.button("Refresh list").clicked();
            });
            let n = usize::from(n).min(audio::MAX_CH);
            if n > 1 {
                // Interfaces show up as one device for all their inputs: the one your voice is
                // on is far louder than the others.
                for (c, &db) in holds[..n].iter().enumerate() {
                    graphs::meter_row(ui, &format!("Input {}", c + 1), db, -60.0, 0.0, None, p.accent, &format!("{db:.0} dB"));
                }
                let mut order: Vec<usize> = (0..n).collect();
                order.sort_by(|&a, &b| holds[b].total_cmp(&holds[a]));
                let top = order[0];
                if holds[top] > -50.0 && holds[top] - holds[order[1]] >= 15.0 && d.input_channel != Some(top as u16) {
                    ui::row(ui, &format!("Your voice is on Input {}", top + 1), |ui| {
                        if ui::accent_button(ui, true, format!("Use Input {}", top + 1)).clicked() {
                            d.input_channel = Some(top as u16);
                        }
                    });
                }
                ui::row(ui, "Use", |ui| {
                    if n == 2 {
                        ui::seg_choice(ui, &mut d.input_channel, &[(Some(0), "Left"), (Some(1), "Right"), (None, "Both")]);
                    } else {
                        channel_pick(ui, &mut d.input_channel, n as u16);
                    }
                });
            }
            ui::row(ui, "Level", |ui| graphs::zone_meter(ui, 260.0, raw_hold, -60.0, 0.0, (-24.0, -9.0), p.accent));
            let level = match () {
                _ if !running => "Not running yet.",
                _ if voiced < 100 => "Talk normally for a few seconds.",
                _ if raw_peak < -42.0 => "Very quiet. Turn up the gain knob on your mic or audio interface: that's cleaner than adding gain here.",
                _ if raw_peak > -8.0 => "Very loud. Turn the gain knob on your mic or interface down a little, or it may clip.",
                _ => "Your level is good.",
            };
            ui.label(RichText::new(level).small().color(p.text2));
            ui.add_space(4.0);
        });

        step(ui, 2, "Where it goes", !d.output.is_empty());
        use os::cable;
        let found = outputs.iter().find(|n| n.contains(cable::SEND)).cloned();
        ui::card(ui, |ui| {
            let desc = if cable::SEND == cable::MIC {
                format!("For voice and streaming apps, {}. They then use it as their mic too", cable::MIC)
            } else {
                format!("For voice and streaming apps, {}'s {}. They then use {} as their mic", cable::NAME, cable::SEND, cable::MIC)
            };
            ui::header(ui, icon::SPEAKERS, "Send to", &desc, |ui| {
                pick(ui, "setup_out", &mut d.output, outputs);
            });
            match &found {
                Some(c) if d.output != *c => ui::row(ui, cable::FOUND, |ui| {
                    if ui::accent_button(ui, true, format!("Use {}", cable::SEND)).clicked() {
                        d.output.clone_from(c);
                    }
                }),
                None => ui::row(ui, cable::MISSING, |ui| {
                    refresh |= ui.button("Refresh list").clicked();
                    if ui.button(cable::GET).clicked() {
                        cable::get();
                    }
                }),
                _ => {}
            }
            if let Some(note) = cable::note() {
                ui.label(RichText::new(note).small().color(p.text2));
            }
            refresh |= cable::just_installed();
            if let Some(r) = out_rate {
                ui::row(ui, &format!("Runs at {r} Hz, set it to 48000"), |ui| {
                    if ui.button(os::SOUND_SETTINGS).clicked() {
                        os::sound_settings();
                    }
                });
            }
            // Open: without step 1 there, voice apps don't receive Tacet's output.
            egui::CollapsingHeader::new("Then in your voice app").default_open(true).show(ui, |ui| {
                for line in cable::STEPS {
                    ui.label(RichText::new(*line).color(p.text2));
                }
            });
        });

        step(ui, 3, "What you listen on", true);
        let choices = echo_choices(outputs);
        ui::card(ui, |ui| {
            let desc = "Speakers and open-back headphones leak into your mic, so others hear themselves. Tacet can cancel that";
            ui::header(ui, icon::HEADPHONE, "Headphones or speakers", desc, |_| {});
            let mut open = d.echo_ref.is_some();
            let before = open;
            ui.horizontal(|ui| {
                ui.radio_value(&mut open, false, "Closed-back headphones");
                ui.radio_value(&mut open, true, "Speakers or open-back headphones");
            });
            if open != before {
                d.echo_ref = open.then(|| audio::EVERYTHING.to_string());
            }
            if open {
                ui::row(ui, "Cancel", |ui| {
                    let selected = d.echo_ref.as_deref().map(echo_label).unwrap_or_else(|| "Off".into());
                    egui::ComboBox::from_id_salt("setup_echo")
                        .selected_text(selected)
                        .truncate()
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut d.echo_ref, None, "Off");
                            for c in &choices {
                                ui.selectable_value(&mut d.echo_ref, Some(c.clone()), echo_label(c));
                            }
                        });
                });
            }
            ui.add_space(4.0);
        });
        if refresh {
            self.refresh_devices();
        }

        step(ui, 4, "Tune it to your voice", self.saved.smart.is_some());
        self.smart_card(ui);
        step(ui, 5, "Keep it running", self.autostart);
        self.autostart_row(ui);
        ui.add_space(14.0);
        if ui::accent_button(ui, true, "Done").clicked() {
            self.saved.setup_done = true;
            self.tool = None;
            self.select_tab(Tab::Effects);
        }
    }

    /// 44 px bottom scan bar: shows progress, found count, and current folder.
    /// Extends the window height by 44 px normally; overlays only when maximized or when extending
    /// would push the window off-screen, and stops overlaying once the window is moved.
    fn search_strip(&mut self, ui: &mut egui::Ui) {
        const BAR_H: f32 = 44.0;
        let ctx = ui.ctx().clone();
        let p = ui::pal(ui);

        let active_info = if let Some(s) = &self.search {
            let lock = s.lock().unwrap();
            let (done, of) = lock.progress;
            let frac = if of == 0 { 0.15 } else { (done as f32 / of as f32).clamp(0.0, 1.0) };
            let prefix = if self.first_scan {
                "First start · looking for your plugins"
            } else {
                "Scanning for plugins"
            };
            let title = format!("{prefix} · {}", lock.found_count);
            let folder = if lock.current_dir.is_empty() {
                "Searching plugin folders…".to_string()
            } else {
                lock.current_dir.clone()
            };
            Some((frac, title, folder))
        } else if let Some((t, n)) = self.search_done
            && t.elapsed() < Duration::from_secs(4)
        {
            let folder_count = self.active_plugin_folder_count();
            Some((
                1.0,
                format!("Found {n} plugin{} ✓", if n == 1 { "" } else { "s" }),
                format!("{folder_count} folders searched"),
            ))
        } else {
            None
        };

        let Some((frac, title, folder)) = active_info else {
            if self.scan_bar_extended {
                let cur = ctx.content_rect().size();
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(cur.x, (cur.y - BAR_H).max(520.0))));
                self.scan_bar_extended = false;
            }
            self.scan_bar_overlay = false;
            self.scan_last_outer_pos = None;
            return;
        };

        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let ppp = ctx.pixels_per_point();
        let outer = self.hwnd.and_then(ui::window_outer_rect);
        let work = self.hwnd.and_then(ui::monitor_work_area);
        let cur_pos = outer.map(|(l, t, _, _)| (l, t));
        let would_fit = !maximized
            && match (outer, work) {
                (Some((_, _, _, bot)), Some((_, _, _, wbot))) => bot + (BAR_H * ppp).round() as i32 <= wbot,
                _ => true,
            };

        if !self.scan_bar_extended && !self.scan_bar_overlay {
            if would_fit {
                let cur = ctx.content_rect().size();
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(cur.x, cur.y + BAR_H)));
                self.scan_bar_extended = true;
                self.scan_bar_overlay = false;
            } else {
                self.scan_bar_overlay = true;
                self.scan_last_outer_pos = cur_pos;
            }
        } else if self.scan_bar_overlay {
            let moved = cur_pos.is_some() && self.scan_last_outer_pos.is_some() && cur_pos != self.scan_last_outer_pos;
            if moved && would_fit {
                let cur = ctx.content_rect().size();
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(cur.x, cur.y + BAR_H)));
                self.scan_bar_overlay = false;
                self.scan_bar_extended = true;
                self.scan_last_outer_pos = None;
            }
        }

        let draw_bar = |ui: &mut egui::Ui| {
            ui.set_height(BAR_H);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(RichText::new(&title).font(ui::semibold(13.0)).color(p.text));
                let bar_w = (ui.available_width() * 0.42).clamp(80.0, 320.0);
                let (brect, _) = ui.allocate_exact_size(egui::vec2(bar_w, 6.0), egui::Sense::hover());
                ui.painter().rect_filled(brect, 3.0, p.control);
                let fill = Rect::from_min_size(brect.min, egui::vec2(brect.width() * frac, brect.height()));
                ui.painter().rect_filled(fill, 3.0, p.accent);
                ui.add(egui::Label::new(RichText::new(&folder).small().color(p.text2)).truncate());
            });
        };

        let frame = egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.divider))
            .inner_margin(egui::Margin::symmetric(20, 0));

        if self.scan_bar_overlay {
            let content = ctx.content_rect();
            egui::Area::new(egui::Id::unique("plugin_scan_overlay"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::new(content.left(), content.bottom() - BAR_H))
                .show(&ctx, |ui| {
                    ui.set_width(content.width());
                    frame.show(ui, draw_bar);
                });
        } else {
            egui::Panel::bottom("plugin_scan_bar")
                .exact_size(BAR_H)
                .resizable(false)
                .show_separator_line(false)
                .frame(frame)
                .show(ui, draw_bar);
        }
    }

    fn active_plugin_folder_count(&self) -> usize {
        let std_cnt = standard_plugin_folders()
            .into_iter()
            .filter(|(d, _)| !self.saved.hidden_plugin_dirs.contains(d))
            .count();
        std_cnt + self.saved.plugin_dirs.len()
    }

    fn start_search(&mut self) {
        if self.search.is_none() {
            self.search = Some(plugins::search_with_skip(
                self.saved.plugin_dirs.clone(),
                self.saved.hidden_plugin_dirs.clone(),
            ));
        }
    }

    fn settings_toast(&mut self, msg: impl Into<String>) {
        self.settings_msg = Some((msg.into(), Instant::now()));
    }

    /// Expandable "+ Add effect" accordion under the Effects list: Built-in effects, then one dropdown
    /// per plugin format (VST3, VST2, CLAP). Maximum 8 steps in the Effects rack.
    fn add_effect(&mut self, ui: &mut egui::Ui) {
        const MAX_UI_EFFECTS: usize = 8;
        let p = ui::pal(ui);
        let pr = &self.saved.params;
        let count = pr.rack.iter().flatten().count();
        let full = count >= MAX_UI_EFFECTS || pr.rack.iter().all(Option::is_some);
        let missing: Vec<FxKind> = FxKind::ALL.into_iter().filter(|&k| pr.first(k).is_none()).collect();
        let (mut added, mut plugin, mut rescan) = (None, None, false);

        let border_col = if self.add_open { p.accent } else { p.text2 };
        egui::Frame::new()
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, border_col))
            .corner_radius(6)
            .inner_margin(egui::Margin::ZERO)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;

                // Header toggle button
                let lbl = if self.add_open { "− Add an effect" } else { "+ Add effect" };
                let (hrect, hresp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), egui::Sense::click());
                if hresp.hovered() {
                    ui.painter().rect_filled(hrect, 5.0, p.control_hover);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                ui.painter().text(
                    Pos2::new(hrect.left() + 12.0, hrect.center().y),
                    egui::Align2::LEFT_CENTER,
                    lbl,
                    ui::semibold(13.0),
                    p.accent,
                );
                ui::focus_ring(ui, &hresp, 5.0);
                if hresp.clicked() {
                    self.add_open = !self.add_open;
                }

                if self.add_open {
                    let cat_row = |ui: &mut egui::Ui, open: bool, label: &str| -> bool {
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
                        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.divider));
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 0.0, p.control_hover);
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let prefix = if open { "▾ " } else { "▸ " };
                        ui.painter().text(
                            Pos2::new(r.left() + 12.0, r.center().y),
                            egui::Align2::LEFT_CENTER,
                            format!("{prefix}{label}"),
                            ui::semibold(13.0),
                            p.text,
                        );
                        ui::focus_ring(ui, &resp, 2.0);
                        resp.clicked()
                    };

                    let item_row = |ui: &mut egui::Ui, enabled: bool, label: &str| -> bool {
                        let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), sense);
                        if enabled && resp.hovered() {
                            ui.painter().rect_filled(r, 0.0, p.control_hover);
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let col = if enabled { p.text_mu } else { p.text2 };
                        let mut job = egui::text::LayoutJob::single_section(
                            label.to_string(),
                            egui::TextFormat::simple(egui::FontId::proportional(13.0), col),
                        );
                        job.wrap = egui::text::TextWrapping {
                            max_width: (r.width() - 42.0).max(40.0),
                            max_rows: 1,
                            break_anywhere: true,
                            overflow_character: Some('…'),
                        };
                        let galley = ui.painter().layout_job(job);
                        ui.painter().galley(Pos2::new(r.left() + 28.0, r.center().y - galley.size().y / 2.0), galley, col);
                        ui::focus_ring(ui, &resp, 2.0);
                        enabled && resp.clicked()
                    };

                    // Category 0: Built-in effects (when any are missing from rack)
                    if !missing.is_empty() {
                        let op = self.add_cat == Some(0);
                        if cat_row(ui, op, &format!("Built-in · {}", missing.len())) {
                            self.add_cat = if op { None } else { Some(0) };
                        }
                        if op {
                            for k in &missing {
                                if item_row(ui, !full, k.title()) {
                                    added = Some(k.new());
                                }
                            }
                        }
                    }

                    // Categories 1..: one per plugin format.
                    if plugins::SUPPORTED {
                        for (n, format) in plugins::Format::ALL.into_iter().enumerate() {
                            let cat = n as u8 + 1;
                            let items: Vec<(usize, &plugins::Info)> = self
                                .saved
                                .plugin_list
                                .iter()
                                .enumerate()
                                .filter(|(_, x)| x.format == format)
                                .collect();
                            let op = self.add_cat == Some(cat);
                            if cat_row(ui, op, &format!("{} · {}", format.name(), items.len())) {
                                self.add_cat = if op { None } else { Some(cat) };
                            }
                            if !op {
                                continue;
                            }
                            if items.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.add_space(28.0);
                                    ui.label(RichText::new("None found yet.").small().color(p.text2));
                                    if self.search.is_none() && ui::button(ui, true, "Scan now").clicked() {
                                        rescan = true;
                                    }
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    ui.add_space(24.0);
                                    let hint = format!("Filter {}…", format.name());
                                    ui.add(egui::TextEdit::singleline(&mut self.plugin_filter).hint_text(hint).desired_width((ui.available_width() - 36.0).max(80.0)));
                                });
                                let q = self.plugin_filter.to_lowercase();
                                egui::ScrollArea::vertical().id_salt(("add_plugin_scroll", cat)).max_height(180.0).show(ui, |ui| {
                                    for (idx, info) in &items {
                                        if !q.is_empty() && !format!("{} {}", info.name, info.vendor).to_lowercase().contains(&q) {
                                            continue;
                                        }
                                        if item_row(ui, !full, &format!("{}  ·  {}", info.name, info.vendor)) {
                                            plugin = Some(*idx);
                                        }
                                    }
                                });
                            }
                        }
                    }

                    // Footer note inside expanded box
                    let (nr, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
                    ui.painter().hline(nr.x_range(), nr.top(), Stroke::new(1.0, p.divider));
                    let note = if full {
                        "Rack is full: 8 steps"
                    } else {
                        "Found in your plugin folders · Settings ▸ Plugins"
                    };
                    ui.painter().text(
                        Pos2::new(nr.left() + 12.0, nr.center().y),
                        egui::Align2::LEFT_CENTER,
                        note,
                        egui::FontId::proportional(11.5),
                        if full { p.warn } else { p.text2 },
                    );
                }
            });

        if rescan {
            self.first_scan = false;
            self.start_search();
        }
        if let Some(i) = plugin {
            let s = &self.saved;
            let used = s
                .plugins
                .iter()
                .map(|e| e.key)
                .chain(s.presets.iter().flat_map(|p| p.params.plugins()))
                .chain(s.params.plugins());
            let key = used.max().unwrap_or(0) + 1;
            let info = self.saved.plugin_list[i].clone();
            self.saved.plugins.push(plugins::Entry { key, info, state: String::new(), crashed: false });
            added = Some(Fx::Plugin { key });
        }
        let pr = &mut self.saved.params;
        if let Some(fx) = added
            && pr.add_fx(fx)
        {
            self.sel_effect = pr.rack.iter().flatten().count().saturating_sub(1);
            self.add_open = false;
        }
    }

    /// Settings -> Plugins card (right column): found count, Scan again, + Add folder, pre-filled
    /// default Windows VST3/VST/CLAP folders + user folders, with X remove per folder.
    fn plugin_settings_card(&mut self, ui: &mut egui::Ui) {
        let p = ui::pal(ui);
        let list = &self.saved.plugin_list;
        let vst3_n = list.iter().filter(|i| i.format == plugins::Format::Vst3).count();
        let vst2_n = list.iter().filter(|i| i.format == plugins::Format::Vst2).count();
        let clap_n = list.iter().filter(|i| i.format == plugins::Format::Clap).count();
        let folder_count = self.active_plugin_folder_count();
        let scanning = self.search.is_some();

        let (mut scan, mut add, mut remove_std, mut remove_custom) = (false, false, None, None);

        ui::card(ui, |ui| {
            ui.label(RichText::new("Plugins").font(ui::semibold(13.0)).color(p.accent));
            ui.add_space(2.0);

            let summary = if !plugins::SUPPORTED {
                "Plugin hosting is available on Windows only.".to_string()
            } else if scanning {
                "Scanning plugin folders… see the bar at the bottom of the window.".to_string()
            } else {
                format!(
                    "Found {} plugin{} ({vst3_n} VST3, {vst2_n} VST2, {clap_n} CLAP) in {folder_count} folder{}",
                    list.len(),
                    if list.len() == 1 { "" } else { "s" },
                    if folder_count == 1 { "" } else { "s" },
                )
            };
            ui.label(RichText::new(summary).font(ui::semibold(13.0)));
            ui.add_space(4.0);

            if plugins::SUPPORTED {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui::button(ui, !scanning, "Scan again").clicked() {
                        scan = true;
                    }
                    if ui::button(ui, true, "+ Add folder").clicked() {
                        add = true;
                    }
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Folders Tacet searches. The usual Windows locations are already filled in.")
                        .small()
                        .color(p.text2),
                );
                ui.add_space(4.0);

                // Standard Windows VST3 / VST / CLAP folders (minus user-removed ones)
                for (path, kind) in standard_plugin_folders() {
                    if self.saved.hidden_plugin_dirs.contains(&path) {
                        continue;
                    }
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.divider));
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let rm = egui::Button::new(RichText::new("✕").color(p.text2))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(4);
                            let resp = ui.add_sized([28.0, 26.0], rm).on_hover_text("Remove folder");
                            ui::focus_ring(ui, &resp, 4.0);
                            if resp.clicked() {
                                remove_std = Some(path.clone());
                            }
                            let exists_note = if path.is_dir() { kind.to_string() } else { format!("{kind} · missing") };
                            ui.label(RichText::new(exists_note).small().color(p.text2));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(path.display().to_string()).small()).truncate());
                            });
                        });
                    });
                }

                // User-added custom folders
                for (i, d) in self.saved.plugin_dirs.iter().enumerate() {
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.divider));
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let rm = egui::Button::new(RichText::new("✕").color(p.text2))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(4);
                            let resp = ui.add_sized([28.0, 26.0], rm).on_hover_text("Remove folder");
                            ui::focus_ring(ui, &resp, 4.0);
                            if resp.clicked() {
                                remove_custom = Some(i);
                            }
                            ui.label(RichText::new("Custom").small().color(p.text2));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(d.display().to_string()).small()).truncate());
                            });
                        });
                    });
                }

                ui.add_space(6.0);
                ui.label(
                    RichText::new("Scan again shows the bar at the bottom of the window. The first scan runs automatically when Tacet first opens.")
                        .small()
                        .color(p.text2),
                );
            }
        });

        if let Some(path) = remove_std {
            if !self.saved.hidden_plugin_dirs.contains(&path) {
                self.saved.hidden_plugin_dirs.push(path);
            }
            self.settings_toast("Removed folder");
        }
        if let Some(i) = remove_custom {
            self.saved.plugin_dirs.remove(i);
            self.settings_toast("Removed folder");
        }
        if add && let Some(d) = plugins::pick_folder(self.hwnd) {
            self.saved.hidden_plugin_dirs.retain(|p| p != &d);
            if !self.saved.plugin_dirs.contains(&d) && !plugins::default_dirs().iter().any(|(p, _)| p == &d) {
                self.saved.plugin_dirs.push(d);
            }
            self.settings_toast("Added folder · scanning");
            scan = true;
        }
        if scan {
            self.first_scan = false;
            self.start_search();
            self.settings_toast("Scanning plugins…");
        }
    }
    /// Save and recall whole settings. Picking one keeps Bypass as it is.
    fn presets_card(&mut self, ui: &mut egui::Ui) {
        let current = self.saved.presets.iter().position(|pr| same_preset(&pr.params, &self.saved.params));
        let desc = match current {
            Some(i) => format!("Using \"{}\". Presets change the style; Smart setup's levels and EQ stay", self.saved.presets[i].name),
            None => "Changed since you picked one. Type a name and Save to keep this style".into(),
        };
        let (mut pick, mut save, mut delete) = (None, false, None);
        let (presets, name) = (&self.saved.presets, &mut self.preset_name);
        ui::setting(ui, icon::SETTINGS, "Preset", &desc, |ui| {
            save = ui
                .add_enabled(!name.trim().is_empty(), egui::Button::new("Save"))
                .on_hover_text("Saves the current style under this name (replaces one with the same name)")
                .clicked();
            ui.add(egui::TextEdit::singleline(name).hint_text("New preset").desired_width(90.0));
            let shown = current.map_or("Choose", |i| presets[i].name.as_str());
            egui::ComboBox::from_id_salt("preset").width(110.0).selected_text(shown).truncate().show_ui(ui, |ui| {
                for (i, pr) in presets.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let bin = egui::Button::new(RichText::new(icon::DELETE).font(ui::icon_font(12.0))).frame(false);
                        if ui.add(bin).on_hover_text("Delete this preset").clicked() {
                            delete = Some(i);
                        }
                        if ui.add(egui::Button::selectable(current == Some(i), &pr.name)).clicked() {
                            pick = Some(i);
                        }
                    });
                }
            });
        });
        if let Some(i) = pick {
            self.saved.params = with_preset(&self.saved.params, &self.saved.presets[i].params);
        }
        if save {
            let name = self.preset_name.trim().to_string();
            let params = Params { bypass: false, ..self.saved.params.clone() };
            match self.saved.presets.iter_mut().find(|p| p.name == name) {
                Some(p) => p.params = params,
                None => self.saved.presets.push(Preset { name, params }),
            }
            self.preset_name.clear();
        }
        if let Some(i) = delete {
            self.saved.presets.remove(i);
        }
    }

    /// Room noise, then you reading a passage; every effect is set from that. While it runs
    /// the passage and a progress bar show here; afterwards the full list of values it chose,
    /// with Run again and Undo.
    fn smart_card(&mut self, ui: &mut egui::Ui) {
        let p = ui::pal(ui);
        let can_start = self.engine.is_some() && !self.saved.params.bypass && self.record_progress.is_none();
        let has_smart = self.saved.smart.is_some();
        let has_undo = self.smart_undo.is_some();
        let (mut start, mut cancel, mut undo, mut dismiss) = (false, false, false, false);

        ui::accent_card(ui, |ui| {
            let title = if has_smart { "Set for your voice" } else { "Smart setup" };
            let desc = "Listens to your room for 3 seconds and to you reading for 15, then sets each effect for your voice. Others hear silence while it listens.";
            ui::header(ui, icon::SMART, title, desc, |ui| {
                if self.calib.is_some() {
                    cancel = ui::button(ui, true, "Cancel").clicked();
                } else {
                    if has_undo {
                        undo = ui::button(ui, true, "Undo")
                            .on_hover_text("Put every setting back to how it was before Smart setup")
                            .clicked();
                    }
                    let lbl = if has_smart { "Run again" } else { "Start" };
                    start = ui::accent_button(ui, can_start, lbl)
                        .on_disabled_hover_text("Needs audio running, Bypass off, and no test recording running")
                        .clicked();
                }
            });

            if let Some(c) = &self.calib {
                let t = c.start.elapsed().as_secs_f32();
                ui.add_space(8.0);
                ui::faceplate_bay(ui, if t < CALIB_QUIET { "STEP 1 OF 2 · ROOM NOISE" } else { "STEP 2 OF 2 · READ ALOUD" }, |ui| {
                    if t < CALIB_QUIET {
                        ui.label(RichText::new("Stay quiet for a moment…").font(ui::semibold(16.0)).color(p.accent));
                    } else {
                        ui.label(RichText::new("Read this out loud, like you would in a call:").small().color(p.text2));
                        ui.add_space(4.0);
                        ui.label(RichText::new(PASSAGE).size(15.0));
                    }
                    ui.add_space(6.0);
                    ui.add(egui::ProgressBar::new((t / CALIB_END).min(1.0)).desired_height(6.0));
                });
            } else {
                if let Some(chosen) = &self.saved.smart {
                    ui.add_space(8.0);
                    ui::faceplate_bay(ui, "VALUES CHOSEN FOR YOUR VOICE", |ui| {
                        let eq_count = chosen.bands().map_or(0, |b| b.iter().flatten().filter(|x| x.on).count());
                        let mut rows: Vec<(&str, String)> = vec![
                            ("Input gain", format!("{:+.1} dB", chosen.input_gain_db).replace('-', "−")),
                            ("Noise removal strength", format!("{:.0}%", chosen.denoise_strength * 100.0)),
                            ("Gate threshold", format!("{:.0} dB", chosen.gate_threshold_db).replace('-', "−")),
                            ("EQ", format!("{eq_count} band{}", if eq_count == 1 { "" } else { "s" })),
                        ];
                        if let Some(dsp::Slot { fx: Fx::Deess { threshold_db: t }, .. }) = chosen.first(FxKind::Deess) {
                            rows.push(("De-esser threshold", format!("{t:.0} dB").replace('-', "−")));
                        }
                        if let Some(c) = chosen.comp() {
                            rows.push((
                                "Compressor",
                                format!("{:.0} dB · {:.1}:1 · {:+.1} dB makeup", c.threshold_db, c.ratio, c.makeup_db).replace('-', "−"),
                            ));
                        }
                        rows.push(("Output loudness", format!("{:+.1} dB", chosen.output_gain_db).replace('-', "−")));
                        for (k, v) in rows {
                            ui::row(ui, k, |ui| {
                                ui.label(RichText::new(v).font(ui::semibold(13.0)).color(p.accent));
                            });
                        }
                    });
                }
                if !self.smart_report.is_empty() {
                    ui.add_space(6.0);
                    for line in &self.smart_report {
                        ui.label(RichText::new(line).small().color(p.text2));
                    }
                    ui.add_space(4.0);
                    dismiss = ui::button(ui, true, "Dismiss notes")
                        .on_hover_text("Clears these notes; Smart setup's settings stay")
                        .clicked();
                }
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

    /// Nothing selected in the chain: levels, spectrum and Bypass.
    fn overview(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let p = ui::pal(ui);
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Levels").font(ui::semibold(14.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let reason = match m.noise_match.and_then(|i| self.saved.profiles.noises.get(i)) {
                        Some(n) if m.reason == "learned noise" => format!("noise: {}", n.name),
                        _ => m.reason.to_string(),
                    };
                    if m.gate_open {
                        ui::pill(ui, &format!("Open · {reason}"), p.good, p.on_accent);
                    } else {
                        ui::pill(ui, &format!("Muted · {reason}"), p.control_stroke, p.text2);
                    }
                    let pitch = m.pitch_hz.map_or("-".into(), |f| format!("{f:.0} Hz"));
                    let detail = RichText::new(format!("voice {:.0}%  ·  pitch {pitch}", m.vad * 100.0)).small().color(p.text2);
                    ui.add(egui::Label::new(detail).truncate());
                });
            });
            level_row(ui, "In", m.in_db);
            level_row(ui, "Out", m.out_db);
        });
        spectrum_card(ui, m, &self.saved.params);
        let desc = if self.saved.devices.monitor.is_some() {
            "Send your mic without cleaning, to compare. Echo cancellation and the clip guard stay on"
        } else {
            "Send your mic without cleaning, to compare. Turn on Hear myself to hear the difference yourself"
        };
        ui::setting(ui, icon::POWER, "Bypass", desc, |ui| {
            ui::toggle(ui, &mut self.saved.params.bypass);
        });
    }

    fn teach(&mut self, ui: &mut egui::Ui) {
        let p = ui::pal(ui);
        let learning = self.meters.learning;
        // Sounds are learned after noise removal, which Bypass skips.
        let busy = learning.is_some() || self.engine.is_none() || self.saved.params.bypass;
        let why = "Needs audio running and Bypass off";

        section(ui, "Sounds to remove");
        let mut learn_noise = false;
        let mut forget = None;
        ui::card(ui, |ui| {
            ui::header(ui, icon::LEARN, "Learn a noise", "Name it, then make the sound for 5 seconds. Quiet moments are left out", |ui| {
                learn_noise = ui::accent_button(ui, !busy, "Learn (5 s)").on_disabled_hover_text(why).clicked();
                ui.add(egui::TextEdit::singleline(&mut self.noise_name).hint_text("e.g. keyboard").desired_width(140.0));
            });
            if let Some((Kind::Noise, prog)) = learning {
                ui.add(egui::ProgressBar::new(prog).desired_height(4.0));
            }
            let looseness = self.saved.params.learn_match;
            for (i, n) in self.saved.profiles.noises.iter_mut().enumerate() {
                ui::row(ui, &n.name, |ui| {
                    let del = egui::Button::new(RichText::new(icon::DELETE).font(ui::icon_font(14.0))).frame(false);
                    if ui.add(del).on_hover_text("Forget").clicked() {
                        forget = Some(i);
                    }
                    ui::toggle(ui, &mut n.enabled).on_hover_text("Off lets this sound through for now");
                    if n.profile.outdated() {
                        let tip = "Learned by an older version that took in the room too, so it matched almost anything. Learning it again under the same name replaces it";
                        ui.label(RichText::new("Learn it again").small().color(p.text2)).on_hover_text(tip);
                    } else if let Some(&d) = self.meters.match_dist.get(i) {
                        match_bar(ui, d, looseness);
                    }
                });
            }
        });
        if learn_noise {
            let n = self.noise_name.trim();
            self.pending_noise_name =
                if n.is_empty() { format!("Noise {}", self.saved.profiles.noises.len() + 1) } else { n.to_string() };
            self.noise_name.clear();
            self.learn(Kind::Noise, 5.0);
        }
        if let Some(i) = forget {
            self.saved.profiles.noises.remove(i);
        }

        section(ui, "Your voice");
        let learned = self.saved.profiles.keep.is_some();
        let outdated = self.saved.profiles.keep.as_ref().is_some_and(|k| k.outdated());
        let desc = match (learned, outdated) {
            (_, true) => "Learned by an older version that took in the room too, so it matched almost anything. Learn it again",
            (true, _) => "Learned. Sounds like this are never muted",
            _ => "Talk and sing for 10 seconds so it never cuts you. Pauses are left out",
        };
        let (mut learn_voice, mut forget_voice) = (false, false);
        ui::card(ui, |ui| {
            ui::header(ui, icon::MUSIC, "Learn your voice", desc, |ui| {
                learn_voice = ui::accent_button(ui, !busy, "Learn (10 s)").on_disabled_hover_text(why).clicked();
                forget_voice = learned && ui.button("Forget").clicked();
            });
            if let Some((Kind::Keep, prog)) = learning {
                ui.add(egui::ProgressBar::new(prog).desired_height(4.0));
            }
            if learned && !outdated {
                let looseness = self.saved.params.learn_match;
                ui::row(ui, "Sounds like you right now", |ui| match_bar(ui, self.meters.keep_dist, looseness));
            }
        });
        if learn_voice {
            self.learn(Kind::Keep, 10.0);
        }
        if forget_voice {
            self.saved.profiles.keep = None;
        }
        ui::faceplate_bay(ui, "MATCH SENSITIVITY", |ui| {
            ui.horizontal(|ui| {
                ui::Knob::new("Looseness", &mut self.saved.params.learn_match, 1.0, 8.0, 0.2, 3.0, "")
                    .size(ui::KnobSize::Medium)
                    .show(ui);
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.add_space(14.0);
                    ui.label(RichText::new("Higher means more sounds count as the learned ones.").small().color(p.text2));
                });
            });
        });
        if !self.learn_msg.is_empty() {
            ui.label(RichText::new(&self.learn_msg).color(p.text2));
        }
    }

    /// Settings backups card (left column of Settings): Back up now, last 10 kept, Restore per entry.
    fn backups_card(&mut self, ui: &mut egui::Ui) {
        let p = ui::pal(ui);
        let (mut now, mut open) = (false, false);
        let mut restore = None;
        ui::card(ui, |ui| {
            ui.label(RichText::new("Settings backups").font(ui::semibold(13.0)).color(p.accent));
            ui.horizontal(|ui| {
                now = ui::button(ui, true, "Back up now").clicked();
                open = ui::button(ui, true, "Open folder").clicked();
                ui.label(RichText::new("The last 10 are kept.").small().color(p.text2));
            });
            for b in backup::list().iter().take(10) {
                let r = ui.available_rect_before_wrap();
                ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.divider));
                ui::row(ui, &backup::label(b), |ui| {
                    if ui::button(ui, true, "Restore")
                        .on_hover_text("Your current settings are backed up first")
                        .clicked()
                    {
                        restore = Some(b.clone());
                    }
                });
            }
            if !self.backup_msg.is_empty() {
                ui.label(RichText::new(&self.backup_msg).small().color(p.text2));
            }
        });
        if now {
            self.backup_msg = match self.back_up() {
                Ok(()) => {
                    self.settings_toast("Backed up");
                    "Backed up.".into()
                }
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
            self.settings_toast("Restored backup");
        }
    }

    fn back_up(&self) -> Result<(), String> {
        backup::save(&ron::to_string(&self.saved).map_err(|e| e.to_string())?)
    }

    /// Loads a backup or a settings file someone sent, keeping this PC's devices. The current
    /// settings are backed up first, so a wrong file is one Restore away from undone.
    fn load_settings_file(&mut self, path: &std::path::Path) {
        let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let Some(settings) = std::fs::read_to_string(path).ok().and_then(|t| backup::settings_in(&t)) else {
            self.backup_msg = format!("{name} isn't a Tacet settings file.");
            return;
        };
        let mut loaded = match parse_saved(Some(&settings)) {
            Ok(s) => s,
            Err(e) => {
                self.backup_msg = format!("Didn't load {name}: this version of Tacet can't read it ({e}).");
                return;
            }
        };
        if let Err(e) = self.back_up() {
            self.backup_msg = format!("Didn't load {name}: couldn't back up your current settings first ({e}).");
            return;
        }
        loaded.devices = self.saved.devices.clone();
        loaded.setup_done = true;
        self.saved = loaded;
        (self.smart_report, self.smart_undo, self.reset_undo) = (Vec::new(), None, None);
        self.backup_msg = format!("Loaded {name}. Your settings from before are the newest backup.");
        logfile::line(&format!("Loaded settings from {}", path.display()));
    }

    /// Shown in Setup.
    fn autostart_row(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let desc = format!("Opens hidden in the {} when you sign in, so voice apps never listen to a silent cable", os::TRAY);
        ui::setting(ui, icon::POWER, os::AUTOSTART, &desc, |ui| {
            changed = ui::toggle(ui, &mut self.autostart).changed();
        });
        if changed && !autostart::set(self.autostart) {
            self.autostart = autostart::enabled();
            self.status = if cfg!(windows) || self.installed {
                "Couldn't change the startup entry.".into()
            } else {
                "Move Tacet into Applications first, then turn this on.".into()
            };
        }
    }

    /// Settings tab: two-column Terminal pane layout (General, Updates, Backups, About on left;
    /// Plugins on right).
    fn settings(&mut self, ui: &mut egui::Ui) {
        let p = ui::pal(ui);
        let avail = ui.available_width();
        let left_w = ((avail - 16.0) * 0.48).clamp(320.0, 560.0);
        let right_w = (avail - 16.0 - left_w).max(320.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;

            // Left column: General, Updates, Settings backups, About
            ui.allocate_ui_with_layout(egui::vec2(left_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(left_w);
                ui.spacing_mut().item_spacing.y = 14.0;

                // General card
                let mut autostart_changed = false;
                ui::card(ui, |ui| {
                    ui.label(RichText::new("General").font(ui::semibold(13.0)).color(p.accent));
                    ui::row(ui, os::AUTOSTART, |ui| {
                        autostart_changed = ui::toggle(ui, &mut self.autostart).changed();
                    });
                    ui::row(ui, "Show labels", |ui| {
                        let mut show_labels = !self.saved.hide_labels;
                        if ui::toggle(ui, &mut show_labels).changed() {
                            self.saved.hide_labels = !show_labels;
                        }
                    });
                    ui::row(ui, "When I close the window", |ui| {
                        ui::seg_choice(
                            ui,
                            &mut self.saved.close_quits,
                            &[(false, "Stay in tray"), (true, "Quit")],
                        );
                    });
                });
                if autostart_changed && !autostart::set(self.autostart) {
                    self.autostart = autostart::enabled();
                    self.settings_toast("Couldn't change startup setting");
                }

                // Updates card
                self.updates_card(ui);

                // Settings backups card
                self.backups_card(ui);

                // About card
                let (mut open_log, mut open_lic, mut reset_click, mut undo_reset) = (false, false, false, false);
                ui::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("About").font(ui::semibold(13.0)).color(p.accent));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(format!("Tacet v{}", update::VERSION)).small().color(p.text2));
                        });
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        open_log = ui::button(ui, true, "Open log file").clicked();
                        open_lic = ui::button(ui, true, "Licenses").clicked();
                        let rst_label = if self.reset_armed {
                            "Click again to reset everything"
                        } else {
                            "Reset all settings"
                        };
                        let rst_btn = egui::Button::new(RichText::new(rst_label).color(p.warn))
                            .fill(p.control)
                            .stroke(Stroke::new(1.0, p.warn))
                            .corner_radius(4);
                        let rst_resp = ui.add_sized([0.0, 32.0], rst_btn);
                        ui::focus_ring(ui, &rst_resp, 4.0);
                        reset_click = rst_resp.clicked();
                        if self.reset_undo.is_some() && !self.reset_armed {
                            undo_reset = ui::button(ui, true, "Undo").clicked();
                        }
                    });
                });
                if open_log {
                    os::reveal(&logfile::path());
                    self.settings_toast("Opened log folder");
                }
                if open_lic {
                    self.show_notices = true;
                }
                if reset_click {
                    if self.reset_armed {
                        self.reset_armed = false;
                        self.reset_undo = Some(std::mem::take(&mut self.saved.params));
                        self.saved.hidden_plugin_dirs.clear();
                        self.settings_toast("Reset all settings to defaults");
                    } else {
                        self.reset_armed = true;
                    }
                }
                if undo_reset && let Some(old) = self.reset_undo.take() {
                    self.saved.params = old;
                    self.settings_toast("Restored previous settings");
                }
            });

            // Right column: Plugins card
            ui.allocate_ui_with_layout(egui::vec2(right_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(right_w);
                self.plugin_settings_card(ui);
            });
        });
    }

    /// Updates card (left column of Settings): automatic updates, popup toggle, Check now + progress bar.
    fn updates_card(&mut self, ui: &mut egui::Ui) {
        use update::State;
        let p = ui::pal(ui);
        let st = self.updater.state();
        let installed = self.installed;
        let (mut install_rel, mut check) = (None, false);

        ui::card(ui, |ui| {
            ui.label(RichText::new("Updates").font(ui::semibold(13.0)).color(p.accent));
            if update::ONE_CLICK {
                ui::row(ui, "Install updates automatically", |ui| {
                    ui::toggle(ui, &mut self.saved.auto_update);
                });
            }
            let (mut check_on, mut popup_on) = (!self.saved.update_check_off, !self.saved.update_popup_off);
            ui::row(ui, "Show a popup when one is ready", |ui| {
                ui::toggle(ui, &mut popup_on);
            });
            ui::row(ui, "Check for updates automatically", |ui| {
                ui::toggle(ui, &mut check_on);
            });
            (self.saved.update_check_off, self.saved.update_popup_off) = (!check_on, !popup_on);

            ui.add_space(4.0);
            let (status_txt, prog) = match &st {
                _ if !installed => ("Not installed (dev/portable build)".to_string(), 0.0),
                State::Idle => ("Not checked yet".to_string(), 0.0),
                State::Checking => ("Checking…".to_string(), 0.45),
                State::UpToDate => (format!("You are up to date (v{}) ✓", update::VERSION), 1.0),
                State::Available(r) => (format!("Version {} is available", r.version), 1.0),
                State::Installing => ("Downloading and installing…".to_string(), 0.75),
                State::Restarting => ("Restarting into the new version…".to_string(), 0.95),
                State::Failed(e) => (format!("Update failed: {e}"), 0.0),
            };

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                match &st {
                    State::Available(r) if installed => {
                        let verb = if update::ONE_CLICK { "Update to" } else { "Download" };
                        if ui::accent_button(ui, true, &format!("{verb} {}", r.version)).clicked() {
                            install_rel = Some(r.clone());
                        }
                    }
                    State::Checking | State::Installing | State::Restarting => {
                        ui.add_enabled(false, egui::Button::new("Checking…"));
                    }
                    _ => {
                        check = ui::button(ui, installed, "Check now").clicked();
                    }
                }
                ui.label(RichText::new(&status_txt).small().color(p.text_mu));
                let bar_w = ui.available_width().clamp(40.0, 140.0);
                let (brect, _) = ui.allocate_exact_size(egui::vec2(bar_w, 4.0), egui::Sense::hover());
                ui.painter().rect_filled(brect, 2.0, p.control);
                if prog > 0.0 {
                    let fill = Rect::from_min_size(brect.min, egui::vec2(brect.width() * prog, brect.height()));
                    ui.painter().rect_filled(fill, 2.0, p.accent);
                }
            });
        });

        if let Some(r) = install_rel {
            self.start_update(r);
        }
        if check {
            self.updater.check();
            self.settings_toast("Checking for updates…");
        }
    }

    /// The licenses of every library in the exe, a visible screenful at a time.
    fn notices(&mut self, ctx: &egui::Context) {
        static LINES: OnceLock<Vec<&str>> = OnceLock::new();
        let lines = LINES.get_or_init(|| NOTICES.lines().collect());
        let mut close = false;
        let resp = egui::Modal::new(egui::Id::unique("notices")).show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 80.0).clamp(300.0, 760.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Open-source licenses").font(ui::semibold(18.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui::icon_button(ui, true, icon::CLOSE, "Close").clicked();
                });
            });
            ui.add_space(6.0);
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

impl App {
    /// "Update available" dialog on launch. Both switches apply whichever button is pressed.
    fn update_popup(&mut self, ctx: &egui::Context) {
        let update::State::Available(r) = self.updater.state() else {
            self.update_prompt = false;
            return;
        };
        let p = ui::pal_ctx(ctx);
        let (mut now, mut later) = (false, false);
        let (mut auto, mut quiet) = (self.saved.auto_update, self.saved.update_popup_off);
        let resp = egui::Modal::new(egui::Id::unique("update_prompt")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.label(RichText::new(format!("Tacet {} is available", r.version)).font(ui::semibold(18.0)));
            ui.add_space(4.0);
            ui.label(RichText::new(format!("You have {}. {}", update::VERSION, update::HOW)).color(p.text2));
            ui.add_space(10.0);
            if update::ONE_CLICK {
                ui.horizontal(|ui| {
                    ui::toggle(ui, &mut auto);
                    ui.label("Update automatically from now on");
                });
            }
            ui.horizontal(|ui| {
                ui::toggle(ui, &mut quiet);
                ui.label("Don't show this popup again");
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                now = ui::accent_button(ui, true, if update::ONE_CLICK { "Update now" } else { "Download" }).clicked();
                later = ui.button("Later").clicked();
            });
        });
        later |= resp.should_close();
        self.saved.auto_update = auto;
        self.saved.update_popup_off = quiet;
        if now || later {
            self.update_prompt = false;
            self.update_dismissed = Some(r.version.clone());
        }
        if now {
            self.start_update(r);
        }
    }

    fn start_update(&self, r: update::Release) {
        self.updater.install(r, self.hidden);
    }
}

/// Output spectrum (bars), input spectrum (line) and the EQ curve (yellow, its own +-18 dB scale).
fn spectrum_card(ui: &mut egui::Ui, m: &Meters, p: &Params) {
    let pal = ui::pal(ui);
    ui::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Spectrum").font(ui::semibold(14.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new("bars: out  ·  line: in  ·  yellow: EQ").small().color(pal.text2)).truncate());
            });
        });
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 140.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
        let x_of = |f: f32| rect.left() + rect.width() * ((f / SPEC_LO).ln() / SPEC_SPAN.ln()).clamp(0.0, 1.0);
        let y_db = |db: f32| rect.bottom() - rect.height() * ((db + 90.0) / 90.0).clamp(0.0, 1.0);
        let y_eq = |db: f32| rect.center().y - rect.height() * 0.5 * (db / 18.0).clamp(-1.0, 1.0);
        for (f, label) in [(100.0, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
            let x = x_of(f);
            painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0, pal.divider));
            painter.text(
                Pos2::new(x + 3.0, rect.bottom() - 2.0),
                egui::Align2::LEFT_BOTTOM,
                label,
                egui::FontId::proportional(10.0),
                pal.text2,
            );
        }
        let w = rect.width() / SPEC_BINS as f32;
        for (i, &db) in m.spec_out.0.iter().enumerate() {
            let x0 = rect.left() + i as f32 * w;
            let bar = Rect::from_min_max(Pos2::new(x0 + 0.5, y_db(db)), Pos2::new(x0 + w - 0.5, rect.bottom()));
            painter.rect_filled(bar, 1.0, pal.accent.gamma_multiply(0.8));
        }
        let input: Vec<Pos2> =
            m.spec_in.0.iter().enumerate().map(|(i, &db)| Pos2::new(rect.left() + (i as f32 + 0.5) * w, y_db(db))).collect();
        painter.add(egui::Shape::line(input, Stroke::new(1.0, pal.text2)));

        let freqs: Vec<f32> = (0..=150).map(|i| SPEC_LO * SPEC_SPAN.powf(i as f32 / 150.0)).collect();
        // Every Tone that's on, added up.
        let mut gains = vec![0.0; freqs.len()];
        let mut any = false;
        for s in p.rack.iter().flatten().filter(|s| s.on) {
            if let Fx::Eq { bands } = &s.fx {
                any = true;
                gains.iter_mut().zip(dsp::eq_curve(bands, &freqs)).for_each(|(g, b)| *g += b);
            }
        }
        let col = if any { pal.warn } else { pal.warn.gamma_multiply(0.3) };
        let curve = freqs.iter().zip(&gains).map(|(&f, &g)| Pos2::new(x_of(f), y_eq(g))).collect();
        painter.add(egui::Shape::line(curve, Stroke::new(2.0, col)));
    });
}

fn pick(ui: &mut egui::Ui, id: &str, v: &mut String, list: &[String]) {
    egui::ComboBox::from_id_salt(id).selected_text(v.as_str()).truncate().show_ui(ui, |ui| {
        for n in list {
            ui.selectable_value(v, n.clone(), n);
        }
    });
}

/// Which input of a multi-channel device to use, or all of them mixed.
fn channel_pick(ui: &mut egui::Ui, v: &mut Option<u16>, channels: u16) {
    let shown = v.map_or("All, mixed".into(), |c| format!("Input {}", c + 1));
    egui::ComboBox::from_id_salt("mic_ch").selected_text(shown).show_ui(ui, |ui| {
        ui.selectable_value(v, None, "All, mixed");
        for c in 0..channels {
            ui.selectable_value(v, Some(c), format!("Input {}", c + 1));
        }
    });
}

/// "2  Where it goes  ✓": a Setup step's heading, above its card.
fn step(ui: &mut egui::Ui, n: u32, title: &str, done: bool) {
    let p = ui::pal(ui);
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(n.to_string()).font(ui::semibold(14.0)).color(p.accent));
        ui.label(RichText::new(title).font(ui::semibold(14.0)));
        if done {
            ui.label(RichText::new(icon::CHECK).font(ui::icon_font(12.0)).color(p.good));
        }
    });
    ui.add_space(2.0);
}

const ICON: u32 = appicon::SIZE;

fn icon_rgba(open: bool) -> Vec<u8> {
    appicon::rgba(open, ICON)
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

    #[test]
    fn a_preset_changes_the_style_but_keeps_what_smart_setup_measured() {
        // Presets made on a first start, before Smart setup ran.
        let presets = starter_presets(&Params::default());
        let mut tuned = Params { input_gain_db: 18.0, gate_threshold_db: -38.0, output_gain_db: -4.0, ..Params::default() };
        tuned.comp_mut().unwrap().makeup_db = 2.0;
        tuned.bands_mut().unwrap()[1] = Some(Band { kind: BandKind::Bell, freq: 300.0, gain_db: -3.0, q: 1.0, on: true });
        let singing = with_preset(&tuned, &presets[1].params);
        assert_eq!((singing.input_gain_db, singing.gate_threshold_db, singing.output_gain_db), (18.0, -38.0, -4.0));
        assert_eq!((singing.bands(), singing.comp().unwrap().makeup_db), (tuned.bands(), 2.0));
        assert_eq!((singing.gate_hold_ms, singing.comp().unwrap().ratio), (900.0, 2.0), "the Singing style itself");
        assert!(same_preset(&presets[1].params, &singing) && !same_preset(&presets[2].params, &singing));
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
        assert!(same_preset(&s.presets[0].params, &s.params), "Talking should match the loaded settings");
        assert!(s.presets.iter().all(|p| p.params.bands() == s.params.bands()));

        // After one save the file has bands only, and editing them sticks.
        let mut edited = s;
        edited.params.bands_mut().unwrap()[4] = Some(Band { kind: BandKind::Notch, freq: 60.0, gain_db: 0.0, q: 8.0, on: true });
        eframe::set_value(&mut store, eframe::APP_KEY, &edited);
        assert!(!store.0.contains("low_cut_hz"));
        assert_eq!(load(&store).params.bands(), edited.params.bands());
    }

    #[test]
    fn a_0_8_save_keeps_every_setting() {
        // A real 0.8.0 save (presets cut to one). Any field that changes type must still read
        // this, or the whole file fails and every setting goes back to defaults.
        let old = r#"(devices:(input:"Loop-back 1/2 (Audient iD24)",input_channel:None,output:"CABLE Input (VB-Audio Virtual Cable)",monitor:None,echo_ref:Some("Analogue 1/2 (Audient iD24)"),exclusive_output:true),params:(bypass:false,input_gain_db:16.0,denoise:true,denoise_strength:1.0,sing_protect:0.75,gate:false,gate_threshold_db:-66.0,vad_threshold:0.5,gate_hold_ms:400.0,gate_floor_db:-60.0,gate_attack_ms:3.0,gate_release_ms:60.0,gate_hysteresis_db:6.0,learn_match:3.9,agc:true,agc_target_db:-22.0,agc_max_gain_db:15.0,eq:true,bands:(Some((kind:LowCut,freq:170.0,gain_db:0.0,q:0.71,on:true)),None,None,Some((kind:Bell,freq:3200.0,gain_db:1.0,q:1.0,on:true)),None),deess:true,deess_threshold_db:-39.0,comp:true,comp_threshold_db:-30.0,comp_ratio:3.0,comp_attack_ms:5.0,comp_release_ms:120.0,comp_makeup_db:4.0,output_gain_db:4.0),profiles:(noises:[],keep:None),update_check_off:false,update_popup_off:false,auto_update:true,presets:[(name:"Talking",params:(bypass:false,input_gain_db:16.0,denoise:true,denoise_strength:1.0,sing_protect:0.3,gate:true,gate_threshold_db:-67.0,vad_threshold:0.5,gate_hold_ms:400.0,gate_floor_db:-12.0,gate_attack_ms:2.0,gate_release_ms:60.0,gate_hysteresis_db:6.0,learn_match:3.0,agc:true,agc_target_db:-14.0,agc_max_gain_db:15.0,eq:true,bands:(Some((kind:LowCut,freq:165.0,gain_db:0.0,q:0.71,on:true)),None,Some((kind:Bell,freq:300.0,gain_db:2.8,q:1.0,on:true)),Some((kind:HighShelf,freq:4271.0,gain_db:3.0,q:0.71,on:true)),None),deess:true,deess_threshold_db:-24.0,comp:true,comp_threshold_db:-21.0,comp_ratio:3.0,comp_attack_ms:5.0,comp_release_ms:120.0,comp_makeup_db:0.0,output_gain_db:6.0))],presets_seeded:true,nav_compact:false,smart:Some((bypass:false,input_gain_db:16.0,denoise:true,denoise_strength:0.85,sing_protect:0.3,gate:true,gate_threshold_db:-66.0,vad_threshold:0.5,gate_hold_ms:400.0,gate_floor_db:-60.0,gate_attack_ms:3.0,gate_release_ms:60.0,gate_hysteresis_db:6.0,learn_match:3.9,agc:false,agc_target_db:-18.7,agc_max_gain_db:15.0,eq:true,bands:(Some((kind:LowCut,freq:170.0,gain_db:0.0,q:0.707,on:true)),None,None,None,Some((kind:HighShelf,freq:8000.0,gain_db:-2.0,q:0.707,on:true))),deess:true,deess_threshold_db:-39.0,comp:true,comp_threshold_db:-30.0,comp_ratio:3.0,comp_attack_ms:5.0,comp_release_ms:120.0,comp_makeup_db:4.0,output_gain_db:4.0)),setup_done:true)"#;
        let s = parse_saved(Some(old)).unwrap();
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
        // Saved again, it has a rack and loads as it is.
        let again = ron::to_string(&s).unwrap();
        assert!(!again.contains("deess_threshold_db"));
        assert!(parse_saved(Some(&again)).unwrap().params == s.params);
        // One that can't be read starts from the defaults, starter presets included.
        let bad = load(&Mem("(setup_done:Some(true))".into()));
        assert_eq!((bad.devices.input.as_str(), bad.presets.len()), ("", 3));
    }
}
