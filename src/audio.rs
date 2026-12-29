//! Device I/O. The mic callback only hands its samples over: all processing (echo
//! cancellation, the chain, plugins) runs on its own thread, so a slow frame never holds up
//! the capture and the output rings' cushion rides it out. The mic, the speaker loopback (echo
//! reference) and the output devices talk to that thread through lock-free rings. Most streams
//! are cpal's; on Windows the wasapi crate opens the two it can't: the exclusive output (on its
//! own thread) and every app but this one as the echo source (read by the processing thread).
//! On a Mac cpal records what the default output plays with a Core Audio process tap (macOS
//! 14.2 and later).

use crate::dsp::{Chain, FRAME, Learner, Meters, Params, Profiles, SR, db2lin};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use ringbuf::{HeapCons, HeapRb};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use serde::{Deserialize, Serialize};
use sonora::config::{EchoCanceller, MaxProcessingRate, Pipeline, TransparentModeType};
use sonora::{AudioProcessing, Config, StreamConfig};
use sonora_aec3::config::EchoCanceller3Config;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Input channels with their own level meter.
pub const MAX_CH: usize = 8;
/// A raw mic peak this close to full scale (-0.3 dBFS) is clipping before Tacet.
const CLIP_LEVEL: f32 = 0.966;

/// GUI <-> processing thread mailbox. The thread only ever try_locks it, and never allocates or
/// frees through it: whatever it lets go of goes back here for the GUI to drop.
#[derive(Default)]
pub struct Shared {
    pub params: Params,
    pub params_ver: u64,
    /// The learned sounds the GUI last handed over.
    pub profiles: Profiles,
    /// A new copy of them for the callback to swap in; it hands its old one back in `old_profiles`.
    pub new_profiles: Option<Profiles>,
    pub old_profiles: Option<Profiles>,
    /// The loaded plugins, the same way: a new list in, the old one back. The GUI keeps its
    /// own handle on each, so none is ever freed on the audio thread.
    pub new_plugins: Option<crate::plugins::Procs>,
    pub old_plugins: Option<crate::plugins::Procs>,
    /// Learn run from the GUI, and the same run back with all its frames.
    pub learn: Option<Learner>,
    pub learned: Option<Learner>,
    /// Zeroed buffer from the GUI to record the mic into (before the chain), returned when full.
    pub record: Option<Vec<f32>>,
    pub recorded: Option<Vec<f32>>,
    /// With MICCLEAN_KEEP_CLIPS (clips.rs): the mic before echo cancellation and the echo
    /// reference over that recording, when echo cancellation ran at 48 kHz.
    pub recorded_taps: Option<(Vec<f32>, Vec<f32>)>,
    /// A recording a new `record` cut short (an empty one stops it), for the GUI to drop.
    pub discarded: Option<Vec<f32>>,
    pub record_progress: Option<f32>,
    /// Set by the GUI: the recording has enough and comes back as long as it is by now.
    pub record_done: bool,
    /// A recording's sound while it runs (mono, SR), for Smart setup to follow you reading. When
    /// nobody empties it, it only fills up.
    pub tap: Option<HeapCons<f32>>,
    /// Where the cleaned blocks go for Hear myself, while it wants them (hear.rs). In a lock of its
    /// own, so an engine restart leaves it as it is.
    pub ear: Arc<Mutex<Option<crate::hear::Feed>>>,
    /// Silences what's sent (not Hear myself) while Smart setup listens to the room and to you
    /// reading, which friends shouldn't have to hear.
    pub mute_sent: bool,
    /// The window is on screen, so the display-only spectra are worth computing.
    pub viz: bool,
    /// One part of the chain to play by itself, and the effect whose panel is open.
    pub listen: crate::dsp::Listen,
    pub watch: u32,
    /// The sound around that effect, for its spectrum.
    pub scope: Arc<crate::dsp::Scope>,
    pub latency: Arc<Latency>,
    pub meters: Meters,
    /// Peak (linear) of each input channel since the GUI last looked, before one is picked,
    /// so Setup can show which input your voice is on.
    pub channel_peak: [f32; MAX_CH],
    pub stats: Stats,
    /// Unparked when the gate opens or shuts while the window is hidden, for the tray's dot.
    pub gate_moved: Option<std::thread::Thread>,
    /// Dropped or late capture buffers (cpal Xrun). The stream keeps running, so these are
    /// only counted, with the device that reported the last one.
    pub glitches: u32,
    pub glitch_dev: String,
    pub error: Option<String>,
}

/// Your levels while you talk (averaged over about a second, for the Home verdicts and banners)
/// and when you last did. Kept here, not in the GUI, which sleeps while its window is hidden.
#[derive(Clone, Copy, Default)]
pub struct Stats {
    /// How many talking looks so far (one every 30 ms).
    pub voiced: u32,
    /// Typical peak before Tacet's input gain, and at the output (dBFS).
    pub raw_peak: f32,
    pub out_peak: f32,
    /// Share of talking looks the limiter worked on.
    pub lim_busy: f32,
    /// Last time you were talking, so an automatic update waits for a pause.
    pub last_voice: Option<Instant>,
    /// The mic's last two clips before Tacet, and the last time there were three in 10 s.
    clips: [Option<Instant>; 2],
    pub clipping: Option<Instant>,
}

impl Stats {
    /// `mic_peak`: the mic's highest sample since the last look, before anything touched it.
    pub fn look(&mut self, m: &Meters, p: &Params, mic_peak: f32, now: Instant) {
        if mic_peak >= CLIP_LEVEL {
            let [older, last] = self.clips;
            if older.is_some_and(|t| now - t < Duration::from_secs(10)) {
                self.clipping = Some(now);
            }
            self.clips = [last, Some(now)];
        }
        // By the voice detector, not the gate: a mic too quiet to open the gate is exactly the
        // one the "very quiet" banner is for.
        if m.vad < 0.5 {
            return;
        }
        if !p.gate || m.gate_level_db > p.gate_threshold_db {
            self.last_voice = Some(now);
        }
        if !p.bypass {
            // A plain average over the first second, then a moving one over about a second.
            let k = 1.0 / (self.voiced.min(99) + 1) as f32;
            self.voiced += 1;
            self.raw_peak += (m.in_db - p.input_gain_db - self.raw_peak) * k;
            self.out_peak += (m.out_db - self.out_peak) * k;
            self.lim_busy += ((m.lim_db > 0.5) as u8 as f32 - self.lim_busy) * k;
        }
    }
}

/// Device-side delays in microseconds, written by the callbacks (atomics: no locking there).
#[derive(Default)]
pub struct Latency {
    /// Mic: from capture to our callback.
    pub capture_us: AtomicU32,
    /// Discord feed: our output ring plus the device's buffer until playback.
    pub output_us: AtomicU32,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Devices {
    pub input: String,
    /// The one input channel to use (0 = input 1), for interfaces Windows shows as a single
    /// stereo device like "Analogue 1 + 2". None = all channels mixed together.
    pub input_channel: Option<u16>,
    pub output: String,
    pub monitor: Option<String>,
    /// What you listen on (speakers, or open-back headphones), cancelled out of the mic:
    /// a device, or EVERYTHING. None = no echo cancellation.
    pub echo_ref: Option<String>,
    /// Take the output for Tacet alone (exclusive mode) when it's a virtual cable, so a
    /// screen share doesn't send your voice a second time.
    #[serde(default = "yes")]
    pub exclusive_output: bool,
}

fn yes() -> bool {
    true
}

impl Default for Devices {
    fn default() -> Self {
        Self { input: String::new(), input_channel: None, output: String::new(), monitor: None, echo_ref: None, exclusive_output: true }
    }
}

impl Devices {
    /// What the engine runs on: all but Hear myself's device, which hear.rs looks after.
    pub fn engine(&self) -> Self {
        Self { monitor: None, ..self.clone() }
    }
}

/// The echo source that hears every app except Tacet itself (Windows' per-app loopback,
/// Windows 10 2004 and later), so your own voice from Hear myself never lands in it.
/// The old name stays: people's settings hold this text. echo_label shows it with the new one.
#[cfg(windows)]
pub const EVERYTHING: &str = "Everything you hear (except MicClean)";
/// On a Mac: what the default output plays, Tacet's Hear myself included.
// ponytail: cpal's tap records every app; leaving Tacet out needs an own tap (next Mac round).
#[cfg(not(windows))]
pub const EVERYTHING: &str = "Everything you hear";

/// Only virtual cables are taken in exclusive mode: on speakers it would silence every other app.
/// Windows only (WASAPI exclusive mode).
// ponytail: VB-Cable's names (CABLE Input, CABLE-A Input, Hi-Fi CABLE Input); add others when asked.
pub fn can_be_exclusive(name: &str) -> bool {
    cfg!(windows) && name.contains("CABLE")
}

/// The system's default playback device: usually what you listen on.
pub fn default_output_name() -> Option<String> {
    let d = cpal::default_host().default_output_device()?;
    d.description().ok().map(|d| d.name().to_string())
}

/// The virtual cable (VB-Cable, BlackHole on a Mac): as a mic, Tacet would hear itself.
pub fn is_cable(name: &str) -> bool {
    crate::os::cable::is(name)
}

/// A test build (os::TEST_FEED) opens audio only when everything it plays into is one of the
/// VB-Audio test cables CABLE-A to CABLE-D: never your own cable (CABLE Input, which Discord
/// hears) or your headphones. What it records (the mic, the echo reference) is shared.
pub fn test_cables_only(d: &Devices) -> bool {
    let test = |n: &str| ["CABLE-A ", "CABLE-B ", "CABLE-C ", "CABLE-D "].iter().any(|c| n.starts_with(c));
    test(&d.output) && d.monitor.as_deref().is_none_or(test)
}

/// The mic to start with: the system's default one, unless that's a cable or Stereo Mix (what the
/// PC plays), then the first real one.
pub fn first_mic(inputs: &[String]) -> Option<String> {
    let real = |n: &String| !is_cable(n) && !n.contains("Stereo Mix");
    let default = cpal::default_host().default_input_device().and_then(|d| d.description().ok()).map(|d| d.name().to_string());
    default.filter(real).or_else(|| inputs.iter().find(|n| real(n)).cloned())
}

pub fn device_names(input: bool) -> Vec<String> {
    let host = cpal::default_host();
    let devs = if input { host.input_devices() } else { host.output_devices() };
    devs.map(|d| d.filter_map(|d| d.description().ok().map(|d| d.name().to_string())).collect())
        .unwrap_or_default()
}

/// The rate and channel count the system runs a device at (Windows' shared-mode mix format).
pub fn device_format(input: bool, name: &str) -> Option<(u32, u16)> {
    let d = find(input, name).ok()?;
    let cfg = if input { d.default_input_config() } else { d.default_output_config() };
    cfg.ok().map(|c| (c.sample_rate(), c.channels()))
}

pub(crate) fn find(input: bool, name: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    let mut devs = if input { host.input_devices() } else { host.output_devices() }.map_err(es)?;
    devs.find(|d| d.description().is_ok_and(|x| x.name() == name))
        .ok_or_else(|| format!("device not found: {name}"))
}

fn es(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Stream error callback. Xruns and refused realtime priority leave the stream running, so
/// they must not trigger a reconnect; anything else asks the GUI to reopen the devices.
fn on_error(shared: Arc<Mutex<Shared>>, dev: String) -> impl FnMut(cpal::Error) + Send + 'static {
    move |e: cpal::Error| {
        // cpal calls this on the capture thread for every glitch: those never wait for the GUI
        // (one missed count is fine). Real errors are rare enough to wait.
        let s = if matches!(e.kind(), cpal::ErrorKind::Xrun) { shared.try_lock().ok() } else { shared.lock().ok() };
        let Some(mut s) = s else { return };
        match e.kind() {
            cpal::ErrorKind::Xrun => {
                s.glitches += 1;
                s.glitch_dev.clone_from(&dev);
            }
            cpal::ErrorKind::RealtimeDenied => {}
            _ => {
                s.error = Some(e.to_string());
                drop(s); // the GUI's lock and this one are never held together
                crate::wake();
            }
        }
    }
}

/// What the glitch count names when the processing thread fell 100 ms behind.
const PROCESSING: &str = "Tacet (processing fell behind)";

/// Keeps the streams alive; dropping it stops everything (the streams first, then the threads).
pub struct Engine {
    _streams: Vec<cpal::Stream>,
    _workers: Vec<Worker>,
    pub info: String,
    /// Why the output couldn't be taken in exclusive mode (and so plays through Windows'
    /// mixer, where a screen share can pick it up), when it was meant to be.
    pub shared_output: Option<String>,
    /// Optional devices (the echo reference) that weren't plugged in at start. The GUI restarts
    /// audio when one comes back.
    pub missing: Vec<String>,
    /// Optional devices that are plugged in but wouldn't open (held in exclusive mode by
    /// another app, an odd rate), and why. Not retried on their own: they'd fail the same way
    /// every time and take the Discord feed down with them.
    pub failed: Vec<(String, String)>,
}

/// Sorts an optional device that didn't open into unplugged or failed.
fn skipped(name: &str, err: String, missing: &mut Vec<String>, failed: &mut Vec<(String, String)>) {
    if find(false, name).is_err() {
        missing.push(name.to_string());
    } else {
        failed.push((name.to_string(), err));
    }
}

pub fn start(dev: &Devices, shared: Arc<Mutex<Shared>>) -> Result<Engine, String> {
    let mic_dev = find(true, &dev.input)?;
    let mic_cfg = mic_dev.default_input_config().map_err(es)?;
    let rate = mic_cfg.sample_rate();
    if rate % 100 != 0 {
        return Err(format!("{} runs at {rate} Hz; set it to 48000 Hz in {}", dev.input, crate::os::SOUND_SETTINGS));
    }
    let mut streams = Vec::new();
    let mut info = format!("mic {} Hz {} ch", rate, mic_cfg.channels());
    if let Some(c) = dev.input_channel {
        info += &format!(" (input {})", c + 1);
    }

    let (mut missing, mut failed) = (Vec::new(), Vec::new());
    #[cfg_attr(not(windows), allow(unused_mut))] // only Windows' exclusive output sets it
    let (mut workers, mut shared_output) = (Vec::new(), None);
    let mut out = None;
    let latency = shared.lock().map_err(es)?.latency.clone();
    // No output yet (Setup, before VB-Cable is in): the mic still runs, for the meters.
    if dev.output.is_empty() {
        info += ", nothing sent yet";
    } else {
        #[cfg(windows)]
        let exclusive = if dev.exclusive_output && can_be_exclusive(&dev.output) {
            open_output_exclusive(&dev.output, shared.clone(), latency.clone()).map_err(|e| shared_output = Some(e)).ok()
        } else {
            None
        };
        #[cfg(not(windows))]
        let exclusive: Option<(Worker, ringbuf::HeapProd<f32>)> = None;
        let prod = match exclusive {
            Some((worker, prod)) => {
                workers.push(worker);
                info += ", output exclusive";
                prod
            }
            None => {
                let (stream, prod) = open_output(&dev.output, shared.clone(), latency.clone())?;
                streams.push(stream);
                prod
            }
        };
        out = Some(prod);
    }

    let mut echo = None;
    #[cfg(windows)]
    let mut loopback = None;
    if let Some(name) = &dev.echo_ref {
        #[cfg(windows)]
        let mut everything = || {
            Loopback::open(std::process::id(), false).map(|l| {
                let (prod, cons) = HeapRb::<f32>::new(SR as usize).split();
                loopback = Some((l, prod));
                (cons, SR as u32)
            })
        };
        // An input stream on the default output: cpal taps it (Core Audio process tap).
        #[cfg(not(windows))]
        let mut everything = || {
            let out = default_output_name().ok_or_else(|| "there's no output device".to_string())?;
            open_echo_ref(&out, shared.clone()).map(|(s, cons, rate)| {
                streams.push(s);
                (cons, rate)
            })
        };
        let opened = if name == EVERYTHING {
            everything()
        } else {
            open_echo_ref(name, shared.clone()).map(|(s, cons, rate)| {
                streams.push(s);
                (cons, rate)
            })
        };
        match opened {
            Ok((cons, ref_rate)) => {
                info += &format!(", echo ref {ref_rate} Hz");
                echo = Some((cons, ref_rate));
            }
            Err(e) if name == EVERYTHING => failed.push((crate::echo_label(name), e)),
            Err(e) => skipped(name, e, &mut missing, &mut failed),
        }
    }
    if !missing.is_empty() {
        info += &format!(" (not plugged in: {})", missing.join(", "));
    }
    for (name, why) in &failed {
        info += &format!(" (couldn't open {name}: {why})");
    }

    let mut apm = new_apm(rate, echo.as_ref().map(|e| e.1));
    let in_cfg = StreamConfig::new(rate, 1);
    let out_cfg = StreamConfig::new(SR as u32, 1);
    let mut chain = Chain::default();
    let mut profiles = Profiles::default();
    {
        let mut sh = shared.lock().map_err(es)?;
        // Auto level carries on where the last engine left off instead of starting at 0 dB.
        // ponytail: with Auto level off the meter reads 0, so it starts there; it climbs back
        // within a few seconds once turned on.
        chain.set_agc(sh.meters.agc_db);
        if sh.meters.frames > 0 {
            chain.set_noise_level(sh.meters.denoise_level_db);
        }
        chain.scope = Some(sh.scope.clone());
        sh.new_profiles = Some(sh.profiles.clone());
    }
    let frame_in = rate as usize / 100;
    // Half a second of mic: the processing thread is never meant to be that far behind.
    let (mut mic_in, mut mic) = HeapRb::<f32>::new(rate as usize / 2).split();
    let peaks: Arc<[AtomicU32; MAX_CH]> = Arc::new(Default::default());
    let mut acc = vec![0.0f32; frame_in];
    let mut frame = [0.0f32; FRAME];
    let (mut params, mut params_ver) = (Params::default(), u64::MAX);
    let ref_n = echo.as_ref().map_or(0, |e| e.1 as usize / 100);
    let (mut ref_in, mut ref_out) = (vec![0.0f32; ref_n], vec![0.0f32; ref_n]);
    let (mut starved, mut behind) = (0, 0u32);
    let (mut rec, mut rec_pos) = (None::<Vec<f32>>, 0);
    let (mut tap, tapped) = HeapRb::<f32>::new(SR as usize).split();
    // ponytail: dev-only (keep-clips), allocated on this thread when a recording starts.
    let taps_ok = crate::clips::keep() && rate == SR as u32 && echo.as_ref().is_some_and(|e| e.1 == SR as u32);
    let mut taps = None::<(Vec<f32>, Vec<f32>)>;
    let channel = dev.input_channel.map(usize::from);
    let (mut looks, mut mic_peak, mut gate_open) = (0, 0.0f32, false);
    let (gate_moved, ear, mut mute_sent) = {
        let mut sh = shared.lock().map_err(es)?;
        sh.tap = Some(tapped);
        (sh.gate_moved.clone(), sh.ear.clone(), sh.mute_sent)
    };
    let sh = shared.clone();
    let mic_peaks = peaks.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();

    let processing = std::thread::Builder::new()
        .name("micclean processing".into())
        .spawn(move || {
            pro_audio_priority();
            while !st.load(Relaxed) {
                if mic.occupied_len() < frame_in {
                    // The mic callback wakes it; the timeout is only for stopping.
                    std::thread::park_timeout(Duration::from_millis(50));
                    continue;
                }
                // 100 ms behind (a long stall): drop it rather than play it late from now on.
                let backlog = mic.occupied_len();
                if backlog > frame_in * 10 {
                    mic.skip(backlog - backlog % frame_in - frame_in);
                    behind += 1;
                }
                mic.pop_slice(&mut acc);
                let t0 = Instant::now();
                if let Ok(mut sh) = sh.try_lock() {
                    if sh.params_ver != params_ver {
                        params = sh.params.clone();
                        params_ver = sh.params_ver;
                    }
                    if let Some(mut p) = sh.new_profiles.take() {
                        std::mem::swap(&mut profiles, &mut p);
                        sh.old_profiles = Some(p);
                    }
                    if let Some(mut p) = sh.new_plugins.take() {
                        std::mem::swap(&mut chain.plugins, &mut p);
                        sh.old_plugins = Some(p);
                    }
                    if let Some(l) = sh.learn.take() {
                        chain.start_learning(l);
                    }
                    if let Some(l) = chain.take_learned() {
                        sh.learned = Some(l);
                    }
                    if let Some(buf) = sh.record.take() {
                        taps = (taps_ok && !buf.is_empty()).then(|| (Vec::with_capacity(buf.len()), Vec::with_capacity(buf.len() * 5 / 4)));
                        sh.discarded = rec.replace(buf);
                        rec_pos = 0;
                    }
                    if std::mem::take(&mut sh.record_done) && let Some(r) = &mut rec {
                        r.truncate(rec_pos); // keeps its memory: nothing is freed here
                    }
                    // The GUI empties these when it reads them.
                    for (c, (a, p)) in sh.channel_peak.iter_mut().zip(mic_peaks.iter()).enumerate() {
                        let p = f32::from_bits(p.swap(0, Relaxed));
                        *a = a.max(p);
                        // The channel in use, or all of them, mixed.
                        if channel.is_none_or(|ch| ch == c) {
                            mic_peak = mic_peak.max(p);
                        }
                    }
                    looks += 1;
                    if looks >= 3 {
                        sh.stats.look(&chain.meters, &params, mic_peak, t0);
                        (looks, mic_peak) = (0, 0.0);
                    }
                    if behind > 0 {
                        sh.glitches += std::mem::take(&mut behind);
                        sh.glitch_dev = PROCESSING.into();
                    }
                    sh.record_progress = rec.as_ref().map(|r| rec_pos as f32 / r.len() as f32);
                    if rec.as_ref().is_some_and(|r| rec_pos == r.len()) {
                        sh.recorded = rec.take();
                        sh.recorded_taps = taps.take();
                    }
                    mute_sent = sh.mute_sent;
                    (chain.viz, chain.listen, chain.watch) = (sh.viz, sh.listen, sh.watch);
                    sh.meters = chain.meters.clone();
                }

                #[cfg(windows)]
                if let Some((l, prod)) = &mut loopback
                    && let Err(e) = l.pull(prod)
                {
                    loopback = None;
                    if let Ok(mut s) = sh.lock() {
                        s.error = Some(e); // the GUI reconnects, like after a stream error
                    }
                    crate::wake();
                }
                if let Some((cons, ref_rate)) = &mut echo {
                    let rc = StreamConfig::new(*ref_rate, 1);
                    let backlog = cons.occupied_len();
                    if backlog > ref_n * 20 {
                        cons.skip(backlog - ref_n * 4); // fell 200 ms behind: catch up
                    }
                    let mut fed = false;
                    let mut peak = 1e-6f32;
                    while cons.occupied_len() >= ref_n {
                        cons.pop_slice(&mut ref_in);
                        if let Some((_, r)) = &mut taps {
                            r.extend_from_slice(&ref_in);
                        }
                        peak = ref_in.iter().fold(peak, |m, s| m.max(s.abs()));
                        let _ = apm.process_render_f32_with_config(&[&ref_in], &rc, &rc, &mut [&mut ref_out]);
                        fed = true;
                    }
                    chain.meters.echo_ref_db = 20.0 * peak.log10();
                    // WASAPI loopback goes quiet when nothing plays. After 30 ms of nothing, feed
                    // silence so AEC3 keeps its timeline; shorter gaps are just callback jitter.
                    starved = if fed { 0 } else { starved + 1 };
                    if starved > 3 {
                        ref_in.fill(0.0);
                        if let Some((_, r)) = &mut taps {
                            r.extend_from_slice(&ref_in);
                        }
                        let _ = apm.process_render_f32_with_config(&[&ref_in], &rc, &rc, &mut [&mut ref_out]);
                    }
                }

                let pre = if echo.is_some() { db2lin(params.input_gain_db) } else { 1.0 };
                if let Some((m, _)) = taps.as_mut().filter(|_| rec.is_some()) {
                    m.extend_from_slice(&acc);
                }
                capture(&mut apm, &mut acc, pre, &in_cfg, &out_cfg, &mut frame);
                if echo.is_some() {
                    let st = apm.statistics(); // a borrowed struct, nothing computed here
                    chain.meters.echo_erle_db = st.echo_return_loss_enhancement.map(|v| v as f32);
                    chain.meters.echo_delay_ms = st.delay_ms;
                }
                if let Some(r) = &mut rec {
                    let k = (r.len() - rec_pos).min(FRAME);
                    r[rec_pos..rec_pos + k].copy_from_slice(&frame[..k]);
                    rec_pos += k;
                    tap.push_slice(&frame); // never waits: what doesn't fit is left out
                }
                chain.process(&params, &profiles, &mut frame);
                if let Some(o) = &mut out {
                    o.push_slice(if mute_sent { &[0.0; FRAME] } else { &frame });
                }
                // Hear myself after what's sent. The GUI only holds this lock to swap the feed.
                if let Ok(mut e) = ear.try_lock()
                    && let Some(e) = &mut *e
                {
                    e.push(&frame);
                }
                if chain.meters.gate_open != gate_open {
                    gate_open = chain.meters.gate_open;
                    if let Some(t) = gate_moved.as_ref().filter(|_| !chain.viz) {
                        t.unpark();
                    }
                }
                let load = t0.elapsed().as_secs_f32() / 0.01;
                chain.meters.dsp_load += (load - chain.meters.dsp_load) * 0.02;
            }
        })
        .map_err(es)?;
    let wake = processing.thread().clone();
    workers.push(Worker { stop, thread: Some(processing) });

    // The mic callback: hand the samples over and wake the processing thread. Nothing here
    // waits, locks or allocates.
    streams.push(open_input(&mic_dev, &mic_cfg, dev.input_channel, shared, move |mono, p, lag| {
        latency.capture_us.store(lag.as_micros() as u32, Relaxed);
        for (a, p) in peaks.iter().zip(p) {
            a.fetch_max(p.to_bits(), Relaxed); // non-negative floats order like their bits
        }
        mic_in.push_slice(mono);
        wake.unpark();
    })?);

    Ok(Engine { _streams: streams, _workers: workers, info, shared_output, missing, failed })
}

/// The audio processing module: echo cancellation against a reference at `echo_rate`, if any,
/// and resampling the mic to 48 kHz when it runs at e.g. 44.1 kHz.
fn new_apm(rate: u32, echo_rate: Option<u32>) -> AudioProcessing {
    apm_with(rate, echo_rate, aec3_tuning())
}

/// AEC3's tuning (sonora is patched to take one). Measured with aec_tuning_sweep (a TTS voice
/// and a sung take at -46 dBFS, a friend's voice or music in the reference): voice frames cut
/// with headphones went from 5-15% to 1-4%, and talking over speaker echo from 23-31% to
/// 17-23%, for about 5 dB less echo removed through speakers (22-36 dB left; on the steady
/// synthetic music in speaker_echo_is_still_removed, 43 -> 22 dB). ponytail: the faster rise
/// in normal_tuning costs most of that; near-end only keeps speakers at the default but
/// halves the gain for headphones. Two changes:
fn aec3_tuning() -> EchoCanceller3Config {
    let mut c = EchoCanceller3Config::default();
    // Until AEC3 knows how loud the speakers come back (or that they don't: headphones), it
    // assumed as loud as they play, so anything louder than your voice in the reference cut
    // you for the first seconds. 20 dB down is still a strong echo.
    c.ep_strength.default_gain = 0.1;
    // How fast the suppressor lets you back in after it held a pause down: 2x per 4 ms block
    // kept the first ~70 ms of each word cut. 6x is back in ~25 ms.
    c.suppressor.normal_tuning.max_inc_factor = 6.0;
    c.suppressor.nearend_tuning.max_inc_factor = 6.0;
    c
}

fn apm_with(rate: u32, echo_rate: Option<u32>, tuning: EchoCanceller3Config) -> AudioProcessing {
    // HMM is WebRTC's own default. Sonora's Legacy one rarely notices headphones (nothing to
    // cancel), so it kept cutting into the voice whenever music played.
    let echo = EchoCanceller { transparent_mode: TransparentModeType::Hmm, ..EchoCanceller::default() };
    AudioProcessing::builder()
        .aec3_config(tuning)
        .config(Config {
            pipeline: Pipeline { maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz, ..Default::default() },
            echo_canceller: echo_rate.map(|_| echo),
            ..Default::default()
        })
        .capture_config(StreamConfig::new(rate, 1))
        .render_config(StreamConfig::new(echo_rate.unwrap_or(rate), 1))
        .build()
}

/// The APM's capture step, with the mic `pre` (input gain) louder. AEC3 judges echo by absolute
/// level: a quiet mic's voice (-46 dBFS on a real one) reads as echo next to music in the
/// reference, and gets cut. The gain comes back off before the chain applies its own.
fn capture(apm: &mut AudioProcessing, mic: &mut [f32], pre: f32, in_cfg: &StreamConfig, out_cfg: &StreamConfig, out: &mut [f32]) {
    mic.iter_mut().for_each(|s| *s *= pre);
    let _ = apm.process_capture_f32_with_config(&[&*mic], in_cfg, out_cfg, &mut [&mut *out]);
    out.iter_mut().for_each(|s| *s /= pre);
}

fn open_echo_ref(
    name: &str,
    shared: Arc<Mutex<Shared>>,
) -> Result<(cpal::Stream, ringbuf::HeapCons<f32>, u32), String> {
    let spk = find(false, name)?;
    let cfg = spk.default_output_config().map_err(es)?;
    let ref_rate = cfg.sample_rate();
    if ref_rate % 100 != 0 {
        return Err(format!("{name} runs at {ref_rate} Hz; set it to 48000 Hz in {}", crate::os::SOUND_SETTINGS));
    }
    let (mut prod, cons) = HeapRb::<f32>::new(ref_rate as usize).split();
    // Input stream on an output device = loopback of what it plays (WASAPI, or a Core Audio tap).
    let stream = open_input(&spk, &cfg, None, shared, move |mono, _, _| {
        prod.push_slice(mono);
    })?;
    Ok((stream, cons, ref_rate))
}

/// Plays a 48 kHz mono clip once on the named output (or the default one).
pub fn play(name: Option<&str>, clip: Vec<f32>) -> Result<cpal::Stream, String> {
    let dev = match name {
        Some(n) => find(false, n)?,
        None => cpal::default_host().default_output_device().ok_or("no output device")?,
    };
    let ch = dev.default_output_config().map_err(es)?.channels() as usize;
    let mut pos = 0;
    let stream = dev
        .build_output_stream(
            cpal::StreamConfig { channels: ch as u16, sample_rate: SR as u32, buffer_size: cpal::BufferSize::Default },
            move |d: &mut [f32], _: &cpal::OutputCallbackInfo| {
                for fr in d.chunks_mut(ch) {
                    fr.fill(clip.get(pos).copied().unwrap_or(0.0));
                    pos += 1;
                }
            },
            |_| {},
            None,
        )
        .map_err(es)?;
    stream.play().map_err(es)?;
    Ok(stream)
}

/// Interleaved `ch`-channel samples to mono f32 (one `channel`, or all of them mixed); returns
/// each channel's peak.
pub(crate) fn mix_down<T: SizedSample>(d: &[T], ch: usize, channel: Option<usize>, mono: &mut Vec<f32>) -> [f32; MAX_CH]
where
    f32: FromSample<T>,
{
    #[inline(always)]
    fn any<T: SizedSample>(d: &[T], ch: usize, channel: Option<usize>, mono: &mut Vec<f32>) -> [f32; MAX_CH]
    where
        f32: FromSample<T>,
    {
        let mut peaks = [0.0f32; MAX_CH];
        mono.clear();
        mono.extend(d.chunks_exact(ch).map(|fr| {
            peaks.iter_mut().zip(fr).for_each(|(p, s)| *p = p.max(s.to_sample::<f32>().abs()));
            match channel {
                Some(c) => fr[c].to_sample::<f32>(),
                None => fr.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / ch as f32,
            }
        }));
        peaks
    }
    // The same loop, compiled for mono and stereo.
    match ch {
        1 => any(d, 1, None, mono),
        2 => any(d, 2, channel, mono),
        _ => any(d, ch, channel, mono),
    }
}

/// Opens a capture stream in the device's native format and hands the callback mono f32 (one
/// `channel`, or all of them mixed), each channel's peak, and how long ago the device
/// captured it.
fn open_input(
    dev: &cpal::Device,
    cfg: &cpal::SupportedStreamConfig,
    channel: Option<u16>,
    shared: Arc<Mutex<Shared>>,
    f: impl FnMut(&[f32], &[f32; MAX_CH], Duration) + Send + 'static,
) -> Result<cpal::Stream, String> {
    fn build<T>(
        dev: &cpal::Device,
        sc: cpal::StreamConfig,
        channel: Option<u16>,
        mut f: impl FnMut(&[f32], &[f32; MAX_CH], Duration) + Send + 'static,
        err: impl FnMut(cpal::Error) + Send + 'static,
    ) -> Result<cpal::Stream, cpal::Error>
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        let ch = sc.channels as usize;
        // A channel the device no longer has (set to fewer in Windows) mixes them all.
        let channel = channel.map(usize::from).filter(|&c| c < ch);
        let mut mono = Vec::new();
        dev.build_input_stream(
            sc,
            move |d: &[T], info: &cpal::InputCallbackInfo| {
                let peaks = mix_down(d, ch, channel, &mut mono);
                let ts = info.timestamp();
                #[cfg(windows)]
                let lag = Duration::from_secs_f64((clock() - ts.capture.as_nanos() as f64 / 1e9).max(0.0));
                #[cfg(not(windows))]
                let lag = ts.callback.duration_since(ts.capture);
                f(&mono, &peaks, lag);
            },
            err,
            None,
        )
    }
    let err = on_error(shared, dev.description().map(|d| d.name().to_string()).unwrap_or_default());
    let sc = cfg.config();
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(dev, sc, channel, f, err),
        cpal::SampleFormat::I16 => build::<i16>(dev, sc, channel, f, err),
        cpal::SampleFormat::I32 => build::<i32>(dev, sc, channel, f, err),
        other => return Err(format!("unsupported sample format {other}")),
    }
    .map_err(es)?;
    stream.play().map_err(es)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the GUI used to count on its own ticks, now that it sleeps while hidden.
    #[test]
    fn talking_levels_and_clipping_are_kept_without_the_gui() {
        let p = Params { input_gain_db: 6.0, ..Params::default() };
        let quiet = Meters { vad: 0.1, in_db: -90.0, out_db: -90.0, gate_level_db: -90.0, ..Default::default() };
        let talk = Meters { vad: 0.9, in_db: -14.0, out_db: -10.0, gate_level_db: -20.0, lim_db: 1.0, ..Default::default() };
        let (mut s, t0) = (Stats::default(), Instant::now());
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        s.look(&quiet, &p, 0.1, at(0));
        assert_eq!((s.voiced, s.last_voice), (0, None));
        for i in 1..=300 {
            s.look(&talk, &p, 0.1, at(i * 30));
        }
        assert_eq!((s.voiced, s.last_voice, s.clipping), (300, Some(at(9000)), None));
        assert!((s.raw_peak + 20.0).abs() < 0.01 && (s.out_peak + 10.0).abs() < 0.01 && (s.lim_busy - 1.0).abs() < 0.01);
        s.look(&talk, &Params { bypass: true, ..p.clone() }, 0.1, at(9030));
        assert_eq!((s.voiced, s.last_voice), (300, Some(at(9030))), "bypassed: talking, but not a level to judge");
        let soft = Meters { gate_level_db: -90.0, ..talk };
        s.look(&soft, &p, 0.1, at(9060));
        assert_eq!(s.last_voice, Some(at(9030)), "the gate takes it for noise");
        s.look(&soft, &Params { gate: false, ..p.clone() }, 0.1, at(9090));
        assert_eq!(s.last_voice, Some(at(9090)), "no gate, so all of it goes out");
        // Two clips, and a third too long after the first, aren't a warning; three close ones are.
        for ms in [10_000, 12_000, 20_500] {
            s.look(&quiet, &p, 1.0, at(ms));
        }
        assert_eq!(s.clipping, None);
        s.look(&quiet, &p, 1.0, at(21_000));
        assert_eq!(s.clipping, Some(at(21_000)));
    }

    #[test]
    fn a_test_build_plays_only_into_the_test_cables() {
        let d = |out: &str, monitor: Option<&str>| Devices { output: out.into(), monitor: monitor.map(Into::into), ..Default::default() };
        assert!(test_cables_only(&d("CABLE-B Input (VB-Audio Cable B)", None)));
        assert!(test_cables_only(&d("CABLE-D Input (VB-Audio Cable D)", Some("CABLE-C Input (VB-Audio Cable C)"))));
        assert!(!test_cables_only(&d("CABLE Input (VB-Audio Virtual Cable)", None)), "the user's own cable");
        assert!(!test_cables_only(&d("CABLE In 16ch (VB-Audio Virtual Cable)", None)));
        assert!(!test_cables_only(&d("CABLE-B Input (VB-Audio Cable B)", Some("Analogue 1/2 (Audient iD24)"))), "headphones");
        assert!(!test_cables_only(&d("", None)));
    }

    #[test]
    fn apm_resamples_44k1_mic_to_48k() {
        let (i, o) = (StreamConfig::new(44_100, 1), StreamConfig::new(48_000, 1));
        let mut apm = AudioProcessing::builder().capture_config(i).build();
        let mut out = [0.0f32; FRAME];
        for k in 0..30 {
            let x: Vec<f32> = (0..441)
                .map(|n| (std::f32::consts::TAU * 440.0 * (k * 441 + n) as f32 / 44_100.0).sin() * 0.5)
                .collect();
            apm.process_capture_f32_with_config(&[&x], &i, &o, &mut [&mut out]).unwrap();
        }
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.05, "peak {peak}");
    }

    #[test]
    fn music_in_the_echo_reference_leaves_a_quiet_voice_alone() {
        // Headphones: music in the reference, none of it in the mic (a quiet one: voice about
        // -46 dBFS, so +20 dB input gain), the way people listen to music while they talk.
        let n = 15 * SR as usize;
        let mut seed = 7u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f32 / u32::MAX as f32 - 0.5
        };
        let tau = std::f32::consts::TAU;
        // Speech-like: a gliding 110-150 Hz buzz in 4 Hz syllables, words of 1.2 s, 0.4 s apart.
        let voice: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / SR;
                let f0 = 130.0 + 20.0 * (tau * 0.3 * t).sin();
                let buzz: f32 = (1..30).map(|k| (tau * f0 * k as f32 * t).sin() / k as f32).sum();
                let syllable = (tau * 2.0 * t).sin().powi(2) * f32::from(t % 1.6 < 1.2);
                buzz * syllable * 0.01
            })
            .collect();
        // Music: a chord every half second, plucked, with a hi-hat on the off-beats.
        let chords = [[220.0, 277.2, 329.6], [196.0, 246.9, 293.7], [174.6, 220.0, 261.6], [196.0, 246.9, 311.1]];
        let music: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / SR;
                let (beat, since) = ((t * 2.0) as usize, t % 0.5);
                let notes: f32 = chords[beat % 4].iter().flat_map(|f| (1..6).map(move |k| (tau * f * k as f32 * t).sin() / k as f32)).sum();
                let hat = if since > 0.25 { rnd() * (-(since - 0.25) * 40.0).exp() } else { 0.0 };
                notes * (-since * 4.0).exp() * 0.08 + hat * 0.3
            })
            .collect();
        let run = |reference: &[f32]| {
            let cfg = StreamConfig::new(SR as u32, 1);
            let mut apm = new_apm(SR as u32, Some(SR as u32));
            let mut out = vec![0.0f32; n];
            let mut scratch = [0.0f32; FRAME];
            for k in 0..n / FRAME {
                let r = k * FRAME..(k + 1) * FRAME;
                apm.process_render_f32_with_config(&[&reference[r.clone()]], &cfg, &cfg, &mut [&mut scratch]).unwrap();
                let mut mic = voice[r.clone()].to_vec();
                capture(&mut apm, &mut mic, db2lin(20.0), &cfg, &cfg, &mut out[r]);
            }
            out
        };
        // How much of the voice the canceller sends with nothing in the reference survives the
        // music, per spoken frame (the first 2 s are it settling).
        let (alone, with_music) = (run(&vec![0.0; n]), run(&music));
        let spoken: Vec<f32> = (200..n / FRAME)
            .filter_map(|k| {
                let (a, m) = (&alone[k * FRAME..(k + 1) * FRAME], &with_music[k * FRAME..(k + 1) * FRAME]);
                let aa: f32 = a.iter().map(|s| s * s).sum();
                (aa > FRAME as f32 * 1e-6).then(|| a.iter().zip(m).map(|(x, y)| x * y).sum::<f32>() / aa)
            })
            .collect();
        let cut = spoken.iter().filter(|&&g| g < 0.316).count() as f32 / spoken.len() as f32;
        assert!(spoken.len() > 500, "{} spoken frames", spoken.len());
        // 0.9.0 (Legacy, raw mic level): 39%. 0.9.1: 6%. Tuned AEC3: 1%.
        assert!(cut < 0.04, "{:.0}% of spoken frames cut by over 10 dB", cut * 100.0);
    }

    #[test]
    fn speaker_echo_is_still_removed() {
        // The tuning lets more through to keep voices whole; music from speakers must still go.
        // 43 dB with AEC3's default tuning, 22 dB tuned: still well under a voice.
        let n = 12 * SR as usize;
        let tau = std::f32::consts::TAU;
        let music: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / SR;
                let since = t % 0.5;
                let notes: f32 = [196.0, 246.9, 293.7].iter().flat_map(|f| (1..6).map(move |k| (tau * f * k as f32 * t).sin() / k as f32)).sum();
                let hat = ((i as u32).wrapping_mul(2654435761) as f32 / u32::MAX as f32 - 0.5) * (-since * 40.0).exp();
                notes * (-since * 4.0).exp() * 0.08 + hat * 0.3
            })
            .collect();
        let far = at_db(&music, -20.0);
        let echo = at_db(&room(&far), -50.0);
        let out = through(&aec3_tuning(), &far, &echo);
        let late = 5 * SR as usize..n;
        let removed = level_db(&echo[late.clone()]) - level_db(&out[late]);
        assert!(removed > 15.0, "only {removed:.0} dB of speaker echo removed");
    }

    #[test]
    fn the_echo_canceller_rests_while_nothing_plays() {
        // Speakers: music for 8 s, nothing for 4 (you talk), music again. The far end comes in the
        // bursts a loopback delivers: nothing, then two frames at once.
        let sec = SR as usize;
        let pink = read_wav("tests/fixtures/pink.wav");
        let take = |from: usize| pink.iter().cycle().skip(from).take(14 * sec).copied().collect::<Vec<f32>>();
        let gap = 8 * sec..12 * sec;
        let only = |x: Vec<f32>, silent: bool| -> Vec<f32> { x.into_iter().enumerate().map(|(i, s)| if gap.contains(&i) == silent { 0.0 } else { s }).collect() };
        let music = only(at_db(&take(0), -20.0), true);
        let voice = only(at_db(&take(3 * sec), -46.0), false);
        let echo = at_db(&room(&music), -50.0);
        let mic: Vec<f32> = voice.iter().zip(&echo).map(|(a, b)| a + b).collect();
        let run = |far: &[f32]| {
            let cfg = StreamConfig::new(SR as u32, 1);
            let mut apm = new_apm(SR as u32, Some(SR as u32));
            let (mut out, mut scratch, mut us) = (vec![0.0f32; far.len()], [0.0f32; FRAME], Vec::new());
            for k in 0..far.len() / FRAME {
                let at = |k: usize| k * FRAME..(k + 1) * FRAME;
                let t = Instant::now();
                for f in if k % 2 == 1 { k - 1..k + 1 } else { 0..0 } {
                    apm.process_render_f32_with_config(&[&far[at(f)]], &cfg, &cfg, &mut [&mut scratch]).unwrap();
                }
                capture(&mut apm, &mut mic[at(k)].to_vec(), db2lin(20.0), &cfg, &cfg, &mut out[at(k)]);
                us.push(t.elapsed().as_secs_f32() * 1e6);
            }
            (out, us)
        };
        let (out, us) = run(&music);
        // From half a second into the gap (rest starts at 1 s) to its end: the voice as it is
        // with nothing played at all, so no click, no other delay.
        let (alone, _) = run(&vec![0.0; music.len()]);
        let talk = gap.start + sec / 2..gap.end;
        let off = alone[talk.clone()].iter().zip(&out[talk]).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(off < 1e-6, "the voice changes by {off} while nothing plays");
        // The echo is held down as well as before, from the first moment the voice is out of the way.
        let left = |r: std::ops::Range<usize>| level_db(&out[r]) - level_db(&echo);
        let (before, after) = (left(5 * sec..8 * sec), left(gap.end + sec / 10..gap.end + sec));
        assert!(before < -15.0 && after < before + 3.0, "echo left: {before:.1} dB, after the gap {after:.1} dB");
        let median = |r: std::ops::Range<usize>| {
            let mut v: Vec<f32> = us[r].chunks(2).map(|two| two.iter().sum()).collect();
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        };
        let (busy, rest) = (median(300..800), median(920..1200));
        assert!(rest < busy / 2.0, "{rest} us at rest, {busy} us with music");
        println!("off {off:e}, echo left {before:.1} / {after:.1} dB, {busy:.1} us busy, {rest:.1} us at rest per two frames");
    }

    /// Mono 48 kHz WAV samples (16-bit or float).
    fn read_wav(path: &str) -> Vec<f32> {
        let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut i = 12;
        while i + 8 <= b.len() {
            let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
            if &b[i..i + 4] == b"data" {
                let d = &b[i + 8..(i + 8 + len).min(b.len())];
                // 16-bit PCM, or 32-bit float (as the capture probe writes).
                return if u16::from_le_bytes([b[34], b[35]]) == 32 {
                    d.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
                } else {
                    d.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect()
                };
            }
            i += 8 + len + (len & 1);
        }
        panic!("no samples in {path}");
    }

    fn level_db(x: &[f32]) -> f32 {
        10.0 * (x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32).max(1e-20).log10()
    }

    fn at_db(x: &[f32], db: f32) -> Vec<f32> {
        let g = db2lin(db - level_db(x));
        x.iter().map(|s| s * g).collect()
    }

    /// Speakers in a small room: what the reference plays comes back to the mic 40 ms later
    /// (output buffers plus the air), then 40 reflections dying away over 300 ms, through a
    /// speaker that saturates a little.
    fn room(x: &[f32]) -> Vec<f32> {
        let mut seed = 99u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f32 / u32::MAX as f32
        };
        let first = 1920 + 192;
        let taps: Vec<(usize, f32)> = std::iter::once((first, 1.0))
            .chain((0..40).map(|_| {
                let d = 240 + (rnd() * 14_000.0) as usize;
                (first + d, (rnd() - 0.5) * 1.2 * (-(d as f32) / SR * 23.0).exp())
            }))
            .collect();
        let y: Vec<f32> = x.iter().map(|s| (s * 3.0).tanh() / 3.0).collect();
        (0..x.len()).map(|n| taps.iter().filter(|(d, _)| *d <= n).map(|(d, g)| y[n - d] * g).sum()).collect()
    }

    /// The mic (`mic`, before input gain, +20 dB like a quiet one) through the echo canceller
    /// against `far`, frame by frame as in the app.
    fn through(tuning: &EchoCanceller3Config, far: &[f32], mic: &[f32]) -> Vec<f32> {
        let cfg = StreamConfig::new(SR as u32, 1);
        let mut apm = apm_with(SR as u32, Some(SR as u32), tuning.clone());
        let mut out = vec![0.0f32; mic.len()];
        let mut scratch = [0.0f32; FRAME];
        for k in 0..mic.len() / FRAME {
            let r = k * FRAME..(k + 1) * FRAME;
            apm.process_render_f32_with_config(&[&far[r.clone()]], &cfg, &cfg, &mut [&mut scratch]).unwrap();
            let mut m = mic[r.clone()].to_vec();
            capture(&mut apm, &mut m, db2lin(20.0), &cfg, &cfg, &mut out[r]);
        }
        out
    }

    /// Share of spoken frames (after the first 2 s) that `with` cuts by over 10 dB against
    /// `alone` (the same voice with nothing playing).
    fn cut_share(alone: &[f32], with: &[f32]) -> f32 {
        let spoken: Vec<f32> = (200..alone.len() / FRAME)
            .filter_map(|k| {
                let (a, m) = (&alone[k * FRAME..(k + 1) * FRAME], &with[k * FRAME..(k + 1) * FRAME]);
                let aa: f32 = a.iter().map(|s| s * s).sum();
                (aa > FRAME as f32 * 1e-6).then(|| a.iter().zip(m).map(|(x, y)| x * y).sum::<f32>() / aa)
            })
            .collect();
        spoken.iter().filter(|&&g| g < 0.316).count() as f32 / spoken.len().max(1) as f32
    }

    /// What the APM costs per 10 ms frame, back to back and paced like the live mic, and a hash of
    /// what it put out, to tell whether a change to it changed a single bit. MC_NEAR=<voice wav,
    /// mono 48 kHz> `cargo test --release -- --ignored apm_cost --nocapture`.
    #[test]
    #[ignore]
    fn apm_cost() {
        let near = read_wav(&std::env::var("MC_NEAR").expect("MC_NEAR"));
        let voice: Vec<f32> = at_db(&near, -46.0).into_iter().cycle().take(40 * SR as usize).collect();
        let pink = at_db(&read_wav("tests/fixtures/pink.wav"), -20.0);
        let music: Vec<f32> = pink.into_iter().cycle().take(voice.len()).collect();
        let echo = at_db(&room(&music), -50.0);
        let both: Vec<f32> = voice.iter().zip(&echo).map(|(a, b)| a + b).collect();
        // Plays for 10 s, stops for 20, plays again.
        let gap = |x: &[f32], quiet: f32| -> Vec<f32> { x.iter().enumerate().map(|(i, s)| if (10..30).contains(&(i / SR as usize)) { s * quiet } else { *s }).collect() };
        let still = vec![0.0; voice.len()];
        let mut off = both.clone();
        off[10 * SR as usize..30 * SR as usize].copy_from_slice(&voice[10 * SR as usize..30 * SR as usize]);
        let cases: [(&str, Option<&[f32]>, &[f32]); 5] = [
            ("no reference", None, &voice),
            ("silent reference", Some(&still), &voice),
            ("music, headphones", Some(&music), &voice),
            ("music, speakers", Some(&music), &both),
            ("music, 20 s gap", Some(&gap(&music, 0.0)), &off),
        ];
        let cfg = StreamConfig::new(SR as u32, 1);
        for (name, far, mic) in cases {
            for paced in [false, true] {
                let mut apm = new_apm(SR as u32, far.map(|_| SR as u32));
                let (mut hash, mut scratch, mut out) = (0xcbf29ce484222325u64, [0.0f32; FRAME], [0.0f32; FRAME]);
                let mut us: Vec<(usize, f64)> = Vec::new();
                for k in 0..mic.len() / FRAME {
                    let r = k * FRAME..(k + 1) * FRAME;
                    let mut m = mic[r.clone()].to_vec();
                    // Paced: 3 s of it, from the middle of the gap.
                    if paced && !(2000..2300).contains(&k) {
                        continue;
                    }
                    let t0 = Instant::now();
                    if let Some(far) = far {
                        apm.process_render_f32_with_config(&[&far[r]], &cfg, &cfg, &mut [&mut scratch]).unwrap();
                    }
                    capture(&mut apm, &mut m, if far.is_some() { db2lin(20.0) } else { 1.0 }, &cfg, &cfg, &mut out);
                    us.push((k, t0.elapsed().as_secs_f64() * 1e6));
                    for s in out {
                        hash = (hash ^ s.to_bits() as u64).wrapping_mul(0x100000001b3);
                    }
                    if paced {
                        std::thread::sleep(Duration::from_millis(9));
                    }
                }
                let stat = |r: std::ops::Range<usize>| {
                    let mut v: Vec<f64> = us.iter().filter(|(k, _)| r.contains(k)).map(|u| u.1).collect();
                    v.sort_by(f64::total_cmp);
                    if v.is_empty() { "-".into() } else { format!("{:.1} / {:.1}", v[v.len() / 2], v[v.len() / 10]) }
                };
                let what = if paced { "paced" } else { "tight" };
                println!("{name:<18} {what}  us per frame, median / p10: all {:<15} 13-30 s {:<15} hash {hash:016x}", stat(0..usize::MAX), stat(1300..3000));
            }
        }
    }

    /// A real capture through the echo canceller as the app runs it: MC_CAPTURE=<folder with
    /// mic1.wav and ref.wav, as recorded> MC_GAIN=<input gain dB>. Prints voice frames cut per
    /// second against the same mic with nothing in the reference.
    #[test]
    #[ignore]
    fn aec_on_a_capture() {
        let dir = std::env::var("MC_CAPTURE").expect("MC_CAPTURE");
        let gain: f32 = std::env::var("MC_GAIN").ok().and_then(|g| g.parse().ok()).unwrap_or(20.0);
        let (mic, far) = (read_wav(&format!("{dir}/mic1.wav")), read_wav(&format!("{dir}/ref.wav")));
        let n = mic.len().min(far.len()) / FRAME * FRAME;
        let run = |tuning: &EchoCanceller3Config, far: &[f32]| {
            let cfg = StreamConfig::new(SR as u32, 1);
            let mut apm = apm_with(SR as u32, Some(SR as u32), tuning.clone());
            let mut out = vec![0.0f32; n];
            let mut scratch = [0.0f32; FRAME];
            for k in 0..n / FRAME {
                let r = k * FRAME..(k + 1) * FRAME;
                apm.process_render_f32_with_config(&[&far[r.clone()]], &cfg, &cfg, &mut [&mut scratch]).unwrap();
                let mut m = mic[r.clone()].to_vec();
                capture(&mut apm, &mut m, db2lin(gain), &cfg, &cfg, &mut out[r]);
            }
            out
        };
        for (name, tuning) in [("AEC3 default", EchoCanceller3Config::default()), ("Tacet", aec3_tuning())] {
            let alone = run(&tuning, &vec![0.0; n]);
            let with = run(&tuning, &far[..n]);
            let per_s: Vec<String> = (0..n / FRAME / 100)
                .map(|s| {
                    let (mut spoken, mut cut) = (0, 0);
                    for k in s * 100..(s + 1) * 100 {
                        let (a, m) = (&alone[k * FRAME..(k + 1) * FRAME], &with[k * FRAME..(k + 1) * FRAME]);
                        let aa: f32 = a.iter().map(|x| x * x).sum();
                        if aa > FRAME as f32 * 3.2e-6 {
                            spoken += 1;
                            cut += usize::from(a.iter().zip(m).map(|(x, y)| x * y).sum::<f32>() / aa < 0.316);
                        }
                    }
                    format!("{cut}/{spoken}")
                })
                .collect();
            println!("{name}: voice frames cut / spoken, per second: {per_s:?}");
        }
    }

    /// Tuning sweep on real recordings: MC_NEAR=<your voice wav> MC_FAR=<a friend's voice wav>
    /// (16-bit mono 48 kHz) `cargo test --release -- --ignored aec_tuning_sweep --nocapture`.
    /// For each tuning: voice cut with headphones (far end in the reference only), echo removed
    /// with speakers (first 3 s, then from 5 s), and both at once.
    #[test]
    #[ignore]
    fn aec_tuning_sweep() {
        let n = 15 * SR as usize;
        let take = |v: Vec<f32>| v.into_iter().chain(std::iter::repeat(0.0)).take(n).collect::<Vec<f32>>();
        let near = at_db(&take(read_wav(&std::env::var("MC_NEAR").expect("MC_NEAR"))), -46.0);
        let tau = std::f32::consts::TAU;
        let chords = [[220.0, 277.2, 329.6], [196.0, 246.9, 293.7], [174.6, 220.0, 261.6], [196.0, 246.9, 311.1]];
        let music: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / SR;
                let (beat, since) = ((t * 2.0) as usize, t % 0.5);
                let notes: f32 = chords[beat % 4].iter().flat_map(|f| (1..6).map(move |k| (tau * f * k as f32 * t).sin() / k as f32)).sum();
                let hat = if since > 0.25 { ((i as u32).wrapping_mul(2654435761) as f32 / u32::MAX as f32 - 0.5) * (-(since - 0.25) * 40.0).exp() } else { 0.0 };
                notes * (-since * 4.0).exp() * 0.08 + hat * 0.3
            })
            .collect();
        let fars = [("friend", at_db(&take(read_wav(&std::env::var("MC_FAR").expect("MC_FAR"))), -20.0)), ("music", at_db(&music, -20.0))];
        // Add tunings to try here.
        let tunings = [("AEC3 default", EchoCanceller3Config::default()), ("Tacet", aec3_tuning())];
        println!("{:<18} {:>14} {:>22} {:>22} {:>22}", "tuning", "headphones cut", "speakers ERLE 0-3s/5s+", "double talk cut", "double talk ERLE gaps");
        for (name, tuning) in &tunings {
            let alone = through(tuning, &vec![0.0; n], &near);
            let mut row = Vec::new();
            for (_, far) in &fars {
                let echo = at_db(&room(far), -50.0);
                let headphones = through(tuning, far, &near);
                let speakers = through(tuning, far, &echo);
                let both: Vec<f32> = near.iter().zip(&echo).map(|(a, b)| a + b).collect();
                let double = through(tuning, far, &both);
                let erle = |out: &[f32], r: std::ops::Range<usize>| level_db(&echo[r.clone()]) - level_db(&out[r]);
                // Echo left where you're quiet: frames with no voice in `alone`.
                let gaps: Vec<usize> = (200..n / FRAME).filter(|&k| level_db(&alone[k * FRAME..(k + 1) * FRAME]) < -70.0).collect();
                let pick = |x: &[f32]| gaps.iter().flat_map(|&k| x[k * FRAME..(k + 1) * FRAME].to_vec()).collect::<Vec<f32>>();
                row.push((
                    cut_share(&alone, &headphones) * 100.0,
                    (erle(&speakers, 0..3 * SR as usize), erle(&speakers, 5 * SR as usize..n)),
                    cut_share(&alone, &double) * 100.0,
                    level_db(&pick(&echo)) - level_db(&pick(&double)),
                ));
            }
            let f = |i: usize| -> [String; 4] {
                let r = &row[i];
                [format!("{:.0}%", r.0), format!("{:.0}/{:.0}", r.1.0, r.1.1), format!("{:.0}%", r.2), format!("{:.0}", r.3)]
            };
            let (a, b) = (f(0), f(1));
            println!("{name:<18} {:>14} {:>22} {:>22} {:>22}", format!("{} {}", a[0], b[0]), format!("{} {}", a[1], b[1]), format!("{} {}", a[2], b[2]), format!("{} {}", a[3], b[3]));
        }
        println!("(each cell: friend's voice, then music, in the reference)");
    }

    #[test]
    fn drift_reader_rides_out_clock_drift() {
        for ppm in [-400.0, 400.0] {
            let (mut prod, mut cons) = HeapRb::<f32>::new(SR as usize).split();
            let mut r = DriftReader { period: 480, ..Default::default() };
            let (mut out, mut prev) = ([0.0f32; 480], 0.0f32);
            let (mut owed, mut n, mut jump) = (0.0f64, 0u64, 0.0f32);
            // 10 minutes: the mic pushes 10 ms bursts on its clock, the output pulls 10 ms on its own.
            for tick in 0..60_000 {
                owed += 480.0 * (1.0 + ppm * 1e-6);
                let burst: Vec<f32> = (0..owed as u64)
                    .map(|k| (std::f32::consts::TAU * ((n + k) % 48) as f32 / 48.0).sin() * 0.5) // 1 kHz
                    .collect();
                n += burst.len() as u64;
                owed -= burst.len() as f64;
                prod.push_slice(&burst);
                r.read(&mut cons, &mut out);
                if tick > 10 {
                    assert!(r.primed, "{ppm} ppm: ran dry at tick {tick}");
                    for &s in &out {
                        jump = jump.max((s - prev).abs());
                        prev = s;
                    }
                }
                prev = out[479];
            }
            // A 1 kHz sine at 0.5 moves at most 0.065 per sample; a skip or gap jumps far more.
            assert!(jump < 0.07, "{ppm} ppm: jump {jump}");
            let off = r.fill - 1440.0;
            assert!(off.abs() < 600.0, "{ppm} ppm: fill {off:+.0} off target");
            println!("{ppm:+} ppm: fill {off:+.0} samples off target");
        }
    }

    /// VB-Cable's measured pattern: a 1056-sample first callback (the whole buffer), then 480s
    /// with an occasional late wake that asks for 960 at once. The cushion stays at 30 ms.
    #[test]
    fn whole_buffer_first_callback_does_not_grow_the_cushion() {
        let (mut prod, mut cons) = HeapRb::<f32>::new(SR as usize).split();
        let mut r = DriftReader { period: 480, ..Default::default() };
        let mut out = [0.0f32; 1056];
        r.read(&mut cons, &mut out);
        for tick in 1..3000 {
            prod.push_slice(&[0.25; 480]);
            match tick % 37 {
                0 => continue, // a late wake...
                1 => r.read(&mut cons, &mut out[..960]), // ...catches up with two periods
                _ => r.read(&mut cons, &mut out[..480]),
            }
            if tick > 10 {
                assert!(r.primed, "ran dry at tick {tick}");
            }
        }
        assert!((r.fill - 1440.0).abs() < 150.0, "fill {:.0}, want 1440", r.fill);
    }

    #[test]
    #[cfg(windows)]
    fn encode_writes_every_sample_width() {
        let mut out = [0u8; 2 * 2 * 2];
        encode(&[1.0, -0.5], 2, 2, false, &mut out);
        assert_eq!(&out[..4], &[0xFF, 0x7F, 0xFF, 0x7F], "16-bit full scale, both channels");
        assert_eq!(i16::from_le_bytes([out[4], out[5]]), -16384);
        let mut out = [0u8; 3];
        encode(&[0.5], 1, 3, false, &mut out);
        assert_eq!(i32::from_le_bytes([0, out[0], out[1], out[2]]) >> 8, 0x3F_FFFF, "24-bit half scale");
        let mut out = [0u8; 4];
        encode(&[0.25], 1, 4, true, &mut out);
        assert_eq!(f32::from_le_bytes(out), 0.25);
    }

    /// What Tacet's own code in the I/O threads costs per 10 ms, tight and once every 10 ms:
    /// `cargo test --release io_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn io_cost() {
        let x: Vec<f32> = (0..FRAME * 2).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
        for paced in [false, true] {
            let (mut prod, mut cons) = HeapRb::<f32>::new(SR as usize).split();
            prod.push_slice(&[0.1; 3 * FRAME]);
            let mut r = DriftReader { period: FRAME, ..Default::default() };
            let (mut mono, mut bytes) = (vec![0.0f32; FRAME], vec![0u8; FRAME * 8]);
            let (mut mixed, mut us) = (Vec::new(), [const { Vec::new() }; 4]);
            for _ in 0..if paced { 400 } else { 20_000 } {
                if paced {
                    std::thread::sleep(Duration::from_millis(9));
                }
                let t = [Instant::now(), { mix_down(&x, 2, None, &mut mixed); Instant::now() }, { prod.push_slice(&mixed); Instant::now() }, { r.read(&mut cons, &mut mono); Instant::now() }, { encode(&mono, 2, 4, true, &mut bytes); Instant::now() }];
                std::hint::black_box(&bytes);
                t.windows(2).zip(&mut us).for_each(|(t, us)| us.push((t[1] - t[0]).as_secs_f32() * 1e6));
            }
            for (name, us) in ["mix down", "push", "drift reader", "encode"].iter().zip(&mut us) {
                us.sort_by(f32::total_cmp);
                println!("{name:<14}{} median {:.2} us, p10 {:.2}", if paced { "paced" } else { "tight" }, us[us.len() / 2], us[us.len() / 10]);
            }
        }
    }

    /// Needs real devices: `MC_EXCL=<output name> cargo test -- --ignored wasapi_streams --nocapture`.
    /// Opens the echo source (every app but this one) and, if named, an output in exclusive mode
    /// playing silence, for 2 s.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn wasapi_streams() {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut echo = Loopback::open(std::process::id(), false).expect("echo source");
        let (mut prod, cons) = HeapRb::<f32>::new(SR as usize * 3).split();
        let excl = std::env::var("MC_EXCL").ok().map(|name| {
            let lat = Arc::new(Latency::default());
            let r = open_output_exclusive(&name, shared.clone(), lat.clone());
            println!("exclusive on {name}: {}", r.as_ref().map_or_else(|e| e.clone(), |_| "open".into()));
            (r.map(|(w, mut prod)| {
                prod.push_slice(&vec![0.0; SR as usize * 2]);
                w
            }), lat)
        });
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(10));
            echo.pull(&mut prod).expect("echo source");
        }
        println!("echo source: {} samples in 2 s", cons.occupied_len());
        if let Some((Ok(_), lat)) = &excl {
            println!("exclusive delay {:.1} ms", lat.output_us.load(Relaxed) as f32 / 1000.0);
        }
        assert!(shared.lock().unwrap().error.is_none(), "{:?}", shared.lock().unwrap().error);
    }

    /// Needs real devices: `cargo test -- --ignored`. Runs default mic -> default output (or
    /// MC_OUT, with every app as the echo source) with echo cancellation against that output
    /// for 3 s and checks the processing thread kept up with the mic.
    #[test]
    #[ignore]
    fn engine_runs_on_default_devices() {
        let host = cpal::default_host();
        let name = |d: Option<cpal::Device>| d.and_then(|d| d.description().ok()).map(|d| d.name().to_string());
        let input = name(host.default_input_device()).expect("no input device");
        let (output, echo) = match std::env::var("MC_OUT") {
            Ok(o) => (o, EVERYTHING.to_string()),
            Err(_) => (name(host.default_output_device()).expect("no output device"), name(host.default_output_device()).unwrap()),
        };
        println!("in: {input}\nout: {output}\necho: {echo}");
        let dev = Devices { input, output, echo_ref: Some(echo), ..Devices::default() };
        let shared = Arc::new(Mutex::new(Shared::default()));
        let engine = start(&dev, shared.clone()).expect("start");
        println!("{}", engine.info);
        std::thread::sleep(std::time::Duration::from_secs(3));
        let sh = shared.lock().unwrap();
        assert!(sh.error.is_none(), "{:?}", sh.error);
        assert!(!sh.meters.reason.is_empty(), "no frames processed");
        // 3 s is 300 frames; the first few go to opening the streams.
        assert!(sh.meters.frames > 270, "{} frames processed in 3 s", sh.meters.frames);
        println!("{} frames, in {:.0} dB, gate {}, DSP {:.1}%, glitches {} ({})", sh.meters.frames, sh.meters.in_db, sh.meters.reason, sh.meters.dsp_load * 100.0, sh.glitches, sh.glitch_dev);
    }

    /// Keep-clips (clips.rs) on the test cables: CABLE-A's recording end as the mic, CABLE-B as
    /// the output, every app as the echo reference. A 2 s recording comes back with the mic
    /// before echo cancellation and the reference beside it. Plays only silence:
    /// `MICCLEAN_KEEP_CLIPS=1 cargo test -- --ignored keep_clips_taps --nocapture`.
    #[test]
    #[ignore]
    fn keep_clips_taps_on_the_test_cables() {
        assert!(crate::clips::keep(), "set MICCLEAN_KEEP_CLIPS=1");
        let dev = Devices {
            input: "CABLE-A Output (VB-Audio Virtual Cable A)".into(),
            output: "CABLE-B Input (VB-Audio Virtual Cable B)".into(),
            echo_ref: Some(EVERYTHING.into()),
            ..Devices::default()
        };
        assert!(test_cables_only(&dev));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let _engine = start(&dev, shared.clone()).expect("start");
        shared.lock().unwrap().record = Some(vec![0.0; 2 * SR as usize]);
        std::thread::sleep(std::time::Duration::from_secs(3));
        let mut sh = shared.lock().unwrap();
        let raw = sh.recorded.take().expect("no recording");
        let (mic, refs) = sh.recorded_taps.take().expect("no taps (is everything at 48 kHz?)");
        println!("raw {}, mic {}, ref {}", raw.len(), mic.len(), refs.len());
        assert_eq!(raw.len(), 2 * SR as usize);
        assert!(mic.len() >= raw.len() && mic.len() <= raw.len() + FRAME, "mic tap {}", mic.len());
        assert!(refs.len() > raw.len() * 9 / 10, "ref tap {}", refs.len());
    }

    /// A tone into CABLE-C is the mic, and only silence goes to CABLE-D: what follows you reading
    /// gets sample for sample what is recorded, and `record_done` ends the recording there.
    #[test]
    #[ignore]
    fn the_tap_is_the_recording_on_the_test_cables() {
        let cable = |c: char, end: &str| format!("CABLE-{c} {end} (VB-Audio Cable {c})");
        let dev = Devices { input: cable('C', "Output"), output: cable('D', "Input"), ..Devices::default() };
        assert!(test_cables_only(&dev));
        let shared = Arc::new(Mutex::new(Shared { mute_sent: true, ..Shared::default() }));
        let (_tone, mut out) = open_output(&cable('C', "Input"), shared.clone(), Arc::default()).expect("tone");
        let mut tone = (0..).map(|n| 0.05 * (n as f32 * 0.05).sin());
        let _engine = start(&dev, shared.clone()).expect("start");
        shared.lock().unwrap().record = Some(vec![0.0; 30 * SR as usize]);
        let (mut heard, mut asked) = (Vec::new(), None);
        let raw = loop {
            out.push_iter(tone.by_ref().take(SR as usize / 30));
            std::thread::sleep(Duration::from_millis(33));
            let mut sh = shared.lock().unwrap();
            heard.extend(sh.tap.as_mut().unwrap().pop_iter());
            if let Some(raw) = sh.recorded.take() {
                break raw;
            }
            if heard.len() > SR as usize && asked.is_none() {
                (sh.record_done, asked) = (true, Some(std::time::Instant::now()));
            }
            assert!(asked.is_none_or(|at| at.elapsed() < Duration::from_secs(1)), "the recording doesn't end");
        };
        let peak = raw.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        println!("{} recorded, {} tapped, peak {peak:.3}, back after {:?}", raw.len(), heard.len(), asked.unwrap().elapsed());
        assert!(raw == heard && peak > 0.01, "not the same sound");
    }
}

/// Opens a 48 kHz f32 output (WASAPI converts to the device format) fed by a mono ring.
/// `latency`: where to report its delay.
fn open_output(
    name: &str,
    shared: Arc<Mutex<Shared>>,
    latency: Arc<Latency>,
) -> Result<(cpal::Stream, ringbuf::HeapProd<f32>), String> {
    let dev = find(false, name)?;
    let cfg = dev.default_output_config().map_err(es)?;
    let ch = cfg.channels();
    // cpal reports the shared-mode engine period here, in device frames.
    let period = match cfg.buffer_size() {
        cpal::SupportedBufferSize::Range { min, .. } if *min > 0 => *min as usize * SR as usize / cfg.sample_rate() as usize,
        _ => SR as usize / 100, // Windows' engine runs 10 ms periods
    };
    let (prod, mut cons) = HeapRb::<f32>::new(SR as usize).split();
    let mut mono = Vec::new();
    let mut reader = DriftReader { period, ..Default::default() };
    let stream = dev
        .build_output_stream(
            cpal::StreamConfig { channels: ch, sample_rate: SR as u32, buffer_size: cpal::BufferSize::Default },
            move |d: &mut [f32], info: &cpal::OutputCallbackInfo| {
                mono.resize(d.len() / ch as usize, 0.0);
                reader.read(&mut cons, &mut mono);
                let ts = info.timestamp();
                let ring = Duration::from_secs_f64(reader.fill / SR as f64);
                latency.output_us.store((ts.playback.duration_since(ts.callback) + ring).as_micros() as u32, Relaxed);
                for (fr, s) in d.chunks_mut(ch as usize).zip(&mono) {
                    fr.fill(*s);
                }
            },
            on_error(shared, name.to_string()),
            None,
        )
        .map_err(es)?;
    stream.play().map_err(es)?;
    Ok((stream, prod))
}

/// Plays the mic ring out on the output device's clock. The two clocks never tick at exactly
/// the same rate (tens of ppm apart), so a plain buffer slowly fills up or runs dry and clicks.
/// Instead the read speed is nudged, by at most 0.5%, to hold the ring at its target fill.
#[derive(Default)]
struct DriftReader {
    /// 4-point Hermite taps; the read point sits between taps[1] and taps[2].
    taps: [f32; 4],
    t: f64,
    /// Ring fill smoothed over ~1 s, in samples.
    fill: f64,
    /// The device's steady callback size, in samples. Not the largest callback seen: the first
    /// one is the whole buffer (1056 on VB-Cable) and late wakes ask for two periods at once,
    /// but the mic keeps filling the ring through both, so neither needs a bigger cushion.
    period: usize,
    primed: bool,
}

impl DriftReader {
    fn read(&mut self, ring: &mut ringbuf::HeapCons<f32>, out: &mut [f32]) {
        // Enough to ride out one whole callback on top of the mic's 10 ms bursts.
        let target = 720 + self.period * 3 / 2;
        let have = ring.occupied_len();
        if have > target + SR as usize / 10 {
            // 100 ms over can't be drift; the output stalled. Jump back instead of racing.
            ring.skip(have - target);
            self.fill = target as f64;
        }
        if !self.primed {
            // Starting, or ran dry: wait for the cushion so jitter doesn't click every period.
            self.primed = have >= target;
            self.fill = target as f64;
            if !self.primed {
                out.fill(0.0);
                return;
            }
        }
        self.fill += (ring.occupied_len() as f64 - self.fill) * out.len() as f64 / SR as f64;
        // ponytail: proportional only. Settles in ~20 s and sits (ppm) samples off target,
        // e.g. 8 ms at 400 ppm. Add an integral term if latency ever matters that much.
        let step = 1.0 + ((self.fill - target as f64) * 1e-6).clamp(-0.005, 0.005);
        // The ring's samples as slices, given back in one go: popping them one by one cost more
        // than the arithmetic.
        let (first, second) = ring.as_slices();
        let (mut new, mut used) = (first.iter().chain(second), 0);
        let ([mut a, mut b, mut c, mut d], mut at) = (self.taps, self.t);
        'fill: for i in 0..out.len() {
            let t = at as f32;
            let c1 = 0.5 * (c - a);
            let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
            let c3 = 0.5 * (d - a) + 1.5 * (b - c);
            out[i] = ((c3 * t + c2) * t + c1) * t + b;
            at += step;
            while at >= 1.0 {
                at -= 1.0;
                let Some(&x) = new.next() else {
                    self.primed = false;
                    out[i + 1..].fill(0.0);
                    break 'fill;
                };
                used += 1;
                (a, b, c, d) = (b, c, d, x);
            }
        }
        (self.taps, self.t) = ([a, b, c, d], at);
        ring.skip(used);
    }
}

/// A thread of Tacet's own (processing, or a WASAPI stream cpal can't open). Dropping it
/// stops the thread.
pub struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

#[cfg(windows)]
type Ready = std::sync::mpsc::SyncSender<Result<(), String>>;

/// Runs `body` on its own thread; it sends Ok on `ready` once its stream runs, then loops until
/// `stop`. An error before that is returned from here (so `start` can fall back); one after it
/// asks the GUI to reconnect, like a cpal stream error.
#[cfg(windows)]
fn spawn_worker(
    name: &str,
    shared: Arc<Mutex<Shared>>,
    body: impl FnOnce(&AtomicBool, &Ready) -> Result<(), String> + Send + 'static,
) -> Result<Worker, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let st = stop.clone();
    let thread = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = wasapi::initialize_mta();
            if let Err(e) = body(&st, &tx)
                && tx.try_send(Err(e.clone())).is_err()
                && let Ok(mut s) = shared.lock()
            {
                s.error = Some(e);
                drop(s);
                crate::wake();
            }
        })
        .map_err(es)?;
    let worker = Worker { stop, thread: Some(thread) };
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(())) => Ok(worker),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("it didn't start".into()),
    }
}

/// Now, in seconds, on the clock that Windows stamps sound with. The time that comes with a stream's
/// position may be when that last moved, a block ago.
#[cfg(windows)]
pub(crate) fn clock() -> f64 {
    use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut now, mut hz) = (0, 1);
    // SAFETY: both only write the number they're given. They can't fail since Windows XP.
    unsafe {
        QueryPerformanceCounter(&mut now);
        QueryPerformanceFrequency(&mut hz);
    }
    now as f64 / hz as f64
}

/// wasapi errors, with the ones people can fix in words.
#[cfg(windows)]
pub(crate) fn wasapi_err(e: wasapi::WasapiError) -> String {
    let code = match &e {
        wasapi::WasapiError::Windows(w) => w.code().0 as u32,
        _ => 0,
    };
    match code {
        0x8889_000A => "another app is using it".into(), // AUDCLNT_E_DEVICE_IN_USE
        0x8889_000E => "exclusive control is turned off for it in Sound settings".into(), // AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED
        0x8889_0008 => "it doesn't take Tacet's format in exclusive mode".into(), // AUDCLNT_E_UNSUPPORTED_FORMAT
        _ => e.to_string(),
    }
}

/// What cpal does for its own audio threads: MMCSS "Pro Audio", so other work can't starve it.
#[cfg(windows)]
pub(crate) fn pro_audio_priority() {
    let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
    let mut index = 0u32;
    // SAFETY: a NUL-terminated name that outlives the call; Windows drops the registration
    // when the thread ends.
    unsafe { windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index) };
}

/// The Mac's highest everyday priority (Core Audio's own threads are real-time already).
// ponytail: QoS, not a real-time time-constraint thread; switch if the processing thread glitches
// under load on a Mac.
#[cfg(not(windows))]
pub(crate) fn pro_audio_priority() {
    // SAFETY: only sets this thread's QoS class.
    unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
}

/// Mono f32 out as `ch` interleaved channels of `width`-byte samples: float, or integers
/// left-justified, so 24 valid bits in a 32-bit slot come out right too.
#[cfg(windows)]
pub(crate) fn encode(mono: &[f32], ch: usize, width: usize, float: bool, out: &mut [u8]) {
    #[inline(always)]
    fn any(mono: &[f32], ch: usize, width: usize, float: bool, out: &mut [u8]) {
        for (s, frame) in mono.iter().zip(out.chunks_exact_mut(ch * width)) {
            let le = if float { s.to_le_bytes() } else { ((s.clamp(-1.0, 1.0) as f64 * i32::MAX as f64) as i32).to_le_bytes() };
            for slot in frame.chunks_exact_mut(width) {
                slot.copy_from_slice(&le[4 - width..]);
            }
        }
    }
    // The same loop, compiled for the formats cables take.
    match (ch, width, float) {
        (2, 4, true) => any(mono, 2, 4, true, out),
        (2, 4, false) => any(mono, 2, 4, false, out),
        (2, 3, false) => any(mono, 2, 3, false, out),
        (2, 2, false) => any(mono, 2, 2, false, out),
        _ => any(mono, ch, width, float, out),
    }
}

/// The Discord feed in exclusive mode. Windows' mixer never sees it, so a screen share, which
/// records that mixer minus Discord itself, can't send your voice a second time; it also skips
/// the mixer's buffer. There's no Windows rate conversion in exclusive mode, so the device
/// has to run at 48 kHz.
#[cfg(windows)]
fn open_output_exclusive(
    name: &str,
    shared: Arc<Mutex<Shared>>,
    latency: Arc<Latency>,
) -> Result<(Worker, ringbuf::HeapProd<f32>), String> {
    use wasapi::{Direction, SampleType, StreamMode, WaveFormat};
    let (prod, mut cons) = HeapRb::<f32>::new(SR as usize).split();
    let name = name.to_string();
    let worker = spawn_worker("micclean exclusive output", shared, move |stop, ready| {
        let dev = wasapi::DeviceEnumerator::new()
            .and_then(|e| e.get_device_collection(&Direction::Render))
            .and_then(|c| c.get_device_with_name(&name))
            .map_err(wasapi_err)?;
        let mut client = dev.get_iaudioclient().map_err(wasapi_err)?;
        let mix = client.get_mixformat().map_err(wasapi_err)?;
        if mix.get_samplespersec() != SR as u32 {
            return Err(format!("it runs at {} Hz; set it to 48000 Hz in Sound settings", mix.get_samplespersec()));
        }
        let kinds = [(32, 32, SampleType::Float), (32, 32, SampleType::Int), (32, 24, SampleType::Int), (24, 24, SampleType::Int), (16, 16, SampleType::Int)];
        let fmt = kinds
            .iter()
            .find_map(|(store, valid, kind)| {
                let want = WaveFormat::new(*store, *valid, kind, SR as usize, mix.get_nchannels() as usize, None);
                client.is_supported_exclusive_with_quirks(&want).ok()
            })
            .ok_or_else(|| "it doesn't take a 48000 Hz format in exclusive mode".to_string())?;
        let (period, _) = client.get_device_period().map_err(wasapi_err)?;
        if let Err(e) = client.initialize_client(&fmt, &Direction::Render, &StreamMode::EventsExclusive { period_hns: period }) {
            // AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED: Windows names the size it wants; start over with it.
            if !matches!(&e, wasapi::WasapiError::Windows(w) if w.code().0 as u32 == 0x8889_0019) {
                return Err(wasapi_err(e));
            }
            let period = wasapi::calculate_period_100ns(client.get_buffer_size().map_err(wasapi_err)? as i64, SR as i64);
            client = dev.get_iaudioclient().map_err(wasapi_err)?;
            client.initialize_client(&fmt, &Direction::Render, &StreamMode::EventsExclusive { period_hns: period }).map_err(wasapi_err)?;
        }
        let event = client.set_get_eventhandle().map_err(wasapi_err)?;
        let render = client.get_audiorenderclient().map_err(wasapi_err)?;
        // Exclusive and event driven: each wake fills the whole buffer.
        let frames = client.get_buffer_size().map_err(wasapi_err)? as usize;
        let (ch, width) = (fmt.get_nchannels() as usize, fmt.get_bitspersample() as usize / 8);
        let float = matches!(fmt.get_subformat(), Ok(SampleType::Float));
        let mut mono = vec![0.0f32; frames];
        let mut bytes = vec![0u8; frames * ch * width];
        let mut reader = DriftReader { period: frames, ..Default::default() };
        render.write_to_device(frames, &bytes, None).map_err(wasapi_err)?; // silence until the ring fills
        client.start_stream().map_err(wasapi_err)?;
        let _ = ready.send(Ok(()));
        pro_audio_priority();
        let mut waits = 0;
        while !stop.load(Relaxed) {
            if event.wait_for_event(100).is_err() {
                waits += 1;
                if waits > 20 {
                    return Err(format!("{name} stopped asking for sound"));
                }
                continue;
            }
            waits = 0;
            reader.read(&mut cons, &mut mono);
            encode(&mono, ch, width, float, &mut bytes);
            render.write_to_device(frames, &bytes, None).map_err(wasapi_err)?;
            latency.output_us.store(((frames as f64 + reader.fill) / SR as f64 * 1e6) as u32, Relaxed);
        }
        let _ = client.stop_stream();
        Ok(())
    })?;
    Ok((worker, prod))
}

/// The echo source for EVERYTHING: what every app plays except this one (Windows' per-app
/// loopback with this process excluded), as 48 kHz mono. The processing thread reads it each
/// time the mic wakes it, so it needs no thread or wake-ups of its own.
#[cfg(windows)]
struct Loopback {
    client: wasapi::AudioClient,
    capture: wasapi::AudioCaptureClient,
    bytes: Vec<u8>,
}

// SAFETY: WASAPI's clients work from any thread (cpal hands its own to its stream threads the
// same way), and only the thread that owns this one uses them.
#[cfg(windows)]
unsafe impl Send for Loopback {}

#[cfg(windows)]
impl Loopback {
    /// Opened on a thread of its own, so Windows taking its time can't hold up the window.
    fn open(pid: u32, that_app: bool) -> Result<Self, String> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            // Keeps COM up for good, also when this thread is gone: WASAPI's own code would be
            // unloaded under the client with the last thread that used it.
            // SAFETY: takes nothing; never given back.
            let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
            let _ = tx.send(Self::start(pid, that_app).map_err(wasapi_err));
        });
        rx.recv_timeout(Duration::from_secs(3)).unwrap_or_else(|_| Err("it didn't start".into()))
    }

    /// `that_app`: only what `pid` plays (tests), instead of everything else.
    fn start(pid: u32, that_app: bool) -> Result<Self, wasapi::WasapiError> {
        use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};
        let mut client = AudioClient::new_application_loopback_client(pid, that_app)?;
        let fmt = WaveFormat::new(32, 32, &SampleType::Float, SR as usize, 1, None);
        // Windows keeps a second of it, however late the processing thread is.
        let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 10_000_000 };
        client.initialize_client(&fmt, &Direction::Capture, &mode)?;
        let capture = client.get_audiocaptureclient()?;
        client.start_stream()?;
        Ok(Self { client, capture, bytes: vec![0; SR as usize * 4] })
    }

    /// Moves what was played since the last call into `ring`. Nothing, while nothing plays.
    fn pull(&mut self, ring: &mut ringbuf::HeapProd<f32>) -> Result<(), String> {
        while let Some(n) = self.capture.get_next_packet_size().map_err(wasapi_err)?.filter(|&n| n > 0) {
            let n = (n as usize * 4).min(self.bytes.len());
            let (got, info) = self.capture.read_from_device(&mut self.bytes[..n]).map_err(wasapi_err)?;
            let bytes = &mut self.bytes[..got as usize * 4];
            if info.flags.silent {
                bytes.fill(0);
            }
            ring.push_iter(bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)));
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = self.client.stop_stream();
    }
}
