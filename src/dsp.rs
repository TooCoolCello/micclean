//! Voice chain on 10 ms mono frames at 48 kHz (RNNoise's native frame size, and DeepFilterNet's
//! hop): denoise -> voice gate -> auto level -> the rack of effects -> clip guard.
//! Echo cancellation runs before this, in audio.rs, because it needs the speaker signal.

mod analysis;
mod color;
mod comp;
mod deess;
mod eq;
mod filter;
mod gate;
mod level;
mod math;
mod params;
mod sat;
#[cfg(test)]
pub(crate) mod tests;

pub use analysis::{Analyzer, Kind, Learner, NoiseProfile, Profile, Profiles, Scope, Side};
pub use comp::{comp_curve_db, comp_hears_db, comp_knee_db, comp_out_db};
pub use deess::{deess_cut_db, deess_response_db};
pub use eq::{BANDS, BRICKWALL, Band, BandKind, Bands, auto_gain_db, band_response, eq_curve, heard_response, match_bands};
pub use gate::{NOT_VOICE_DB, gate_curve_db};
pub use level::limit_curve_db;
pub use math::db2lin;
pub use params::*;
pub use sat::{AIR_MAX_DB, air_response_db, warmth_curve, warmth_harmonics};

use crate::dfn::Dfn;
use analysis::{Match, Pitch};
use math::peak_db;
use nnnoiseless::DenoiseState;
use std::sync::{Arc, Mutex};

pub const SR: f32 = 48_000.0;
pub const FRAME: usize = DenoiseState::FRAME_SIZE; // 480 samples = 10 ms
pub const NB: usize = 16; // band count for the learned profiles and Smart setup

/// Lower edge of analysis band `i` (log-spaced, 100 Hz..12 kHz; `i = NB` is the top edge).
pub fn band_edge(i: usize) -> f32 {
    100.0 * 120f32.powf(i as f32 / NB as f32)
}
pub const SPEC_BINS: usize = 64;
/// Spectrum display covers SPEC_LO..SPEC_LO*SPEC_SPAN Hz on a log axis.
pub const SPEC_LO: f32 = 40.0;
pub const SPEC_SPAN: f32 = 500.0;

/// DeepFilterNet with its model loaded. The GUI loads it and keeps a handle until it exits,
/// so the audio thread never frees it, and never waits on the lock: the GUI never takes it.
pub type Deep = Arc<Mutex<Dfn>>;

/// Loads DeepFilterNet: a few milliseconds, more when the exe has to come from the disk.
pub fn load_deep() -> Result<Deep, String> {
    Ok(Arc::new(Mutex::new(Dfn::new())))
}

/// Peak-hold spectrum in dBFS, SPEC_BINS log-spaced bins.
#[derive(Clone, Copy)]
pub struct Spec(pub [f32; SPEC_BINS]);

impl Default for Spec {
    fn default() -> Self {
        Self([-120.0; SPEC_BINS])
    }
}

#[derive(Clone, Default)]
pub struct Meters {
    /// Processed frame count; the GUI watches it to spot a dead stream.
    pub frames: u64,
    pub in_db: f32,
    pub out_db: f32,
    /// Each rack effect's, by position.
    pub fx: [FxMeter; RACK],
    /// RMS level the gate judged, and the gain it applied, for its graph.
    pub gate_level_db: f32,
    pub gate_gain_db: f32,
    pub agc_db: f32,
    /// The level (or loudness) auto level judged your voice at, before its gain. None over
    /// pauses. While it's off this is the plain level.
    pub agc_voice_db: Option<f32>,
    pub vad: f32,
    pub pitch_hz: Option<f32>,
    pub gate_open: bool,
    pub reason: &'static str,
    /// Index into Profiles::noises of the learned noise being muted.
    pub noise_match: Option<usize>,
    pub learning: Option<(Kind, f32)>,
    pub spec_in: Spec,
    pub spec_out: Spec,
    /// After noise removal, before the gate. Only updated while `Chain::viz` is set.
    pub spec_clean: Spec,
    /// How much noise removal took out of the last frame, smoothed.
    pub denoise_db: f32,

    /// Limiter gain reduction over the last frame.
    pub lim_db: f32,

    /// Distance from each learned sound (first MATCH_BARS) and from the learned voice.
    pub match_dist: [f32; MATCH_BARS],
    pub keep_dist: f32,
    /// Echo canceller: speaker level it hears, echo it removes (ERLE) and the delay it found.
    /// Written by audio.rs, which owns the canceller.
    pub echo_ref_db: f32,
    pub echo_erle_db: Option<f32>,
    pub echo_delay_ms: Option<i32>,
    /// Time spent on one 10 ms frame (echo cancellation and the whole chain) as a share of
    /// those 10 ms, smoothed over about half a second. Written by audio.rs.
    pub dsp_load: f32,
    /// The input's mean power in the NB analysis bands (after input gain), for Smart setup.
    /// Only updated while `Chain::viz` is set.
    pub bands_db: [f32; NB],
    /// How far each band of the EQ in `Chain::watch` has moved its gain.
    pub eq_moved_db: [f32; BANDS],
    /// How loud the sound is that moves it, and what it starts to move at, where it moves as a whole.
    pub eq_level_db: [Option<(f32, f32)>; BANDS],
}

/// A rack effect's meters. `change_db`: what it does to the level (Soften S sounds and Tame
/// loud parts: minus their cut). `level_db`: what it measures (the de-esser's S level, the
/// compressor's input peak, the harmonics Warmth adds against the voice).
#[derive(Clone, Copy, Default)]
pub struct FxMeter {
    pub change_db: f32,
    pub level_db: f32,
    /// The gain it set by itself (Tone's and Tame loud parts' automatic make-up).
    pub gain_db: f32,
    /// The threshold it's using now, where it sets that itself. 0 = the one in its settings.
    pub thresh_db: f32,
    /// How high the sound Warmth drives peaks on its curve: `warmth_curve`'s x.
    pub peak: f32,
}

/// Learned sounds that get a live match bar. More can be learned; they just have no bar.
pub const MATCH_BARS: usize = 16;

/// Hear one part of the chain by itself, while a control asks for it. Never saved.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Listen {
    #[default]
    Off,
    /// What noise removal takes out.
    Denoise,
    /// Part of the gate. Everything after it is skipped.
    Gate(Part),
    /// Part of the effect with this Slot::id. The effects after it are skipped.
    Fx(u32, Part),
}

/// Which part of an effect to hear.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    /// Only what one EQ band works on.
    Band(u8),
    /// What the effect judges the level by.
    Detector,
    /// What it takes away or adds.
    Removed,
}

pub struct Chain {
    rnn: Box<DenoiseState<'static>>,
    dry: [f32; FRAME], // raw frame delayed by RNNoise's one-frame latency
    mix: f32,
    /// DeepFilterNet once the GUI has it loaded (render loads its own), how much of its output is
    /// in the denoised sound (it fades in and out over a frame) and how many frames it has run in
    /// a row.
    pub deep: Option<Deep>,
    deep_mix: f32,
    deep_run: u32,
    pitch: Pitch,
    an_in: Analyzer,
    an_out: Analyzer,
    an_clean: Analyzer,
    /// The window is on screen or Smart setup is listening: compute the spectra they show and
    /// `Meters::bands_db`. Off, the only FFT left is for telling learned sounds apart, if any.
    pub viz: bool,
    learner: Option<Learner>,
    /// Last frame's learned-sound match.
    class: Option<Match>,
    /// A learn run that has all its frames, for the GUI to finish.
    learned: Option<Learner>,
    gate: gate::GateState,
    agc: level::Leveler,
    /// The rack effects' running state, kept in rack order (see `arrange`). On the heap: it's too big
    /// for the stack a Chain is made on.
    fx: Box<[FxState]>,
    /// Which effect each one belongs to: Slot::id (0 = none) and kind. Not in there, so an empty rack
    /// doesn't fetch a cache line from every one.
    keys: [(u32, Option<FxKind>); RACK],
    /// Frames in a row each effect has run, up to `HEARD`.
    runs: [u8; RACK],
    /// The loaded plugins' audio halves, handed over by the GUI. Empty when rendering a clip:
    /// plugins pass the sound through there.
    pub plugins: crate::plugins::Procs,
    lim: level::LimitState,
    /// What to hear, and what's playing: the change fades out over a frame and in over the next.
    pub listen: Listen,
    playing: Listen,
    fresh: bool,
    /// Slot::id of the effect whose panel is open: what goes in and out goes to `scope`, and an
    /// EQ's band movements to the meters.
    pub watch: u32,
    pub scope: Option<Arc<Scope>>,
    pub meters: Meters,
}

impl Default for Chain {
    fn default() -> Self {
        Self {
            rnn: DenoiseState::new(),
            dry: [0.0; FRAME],
            mix: 1.0,
            deep: None,
            deep_mix: 0.0,
            deep_run: 0,
            pitch: Pitch::default(),
            an_in: Analyzer::new(),
            an_out: Analyzer::new(),
            an_clean: Analyzer::new(),
            viz: false,
            learner: None,
            class: None,
            learned: None,
            gate: Default::default(),
            agc: Default::default(),
            fx: (0..RACK).map(|_| FxState::default()).collect(),
            keys: [(0, None); RACK],
            runs: [0; RACK],
            plugins: Vec::new(),
            lim: Default::default(),
            listen: Listen::Off,
            playing: Listen::Off,
            fresh: false,
            watch: 0,
            scope: None,
            meters: Meters::default(),
        }
    }
}

/// An effect that comes on is heard once it has run this many frames. Until then its filters and its
/// lookahead still hold the sound from when it was last on.
const HEARD: u8 = 4;

/// Runs a recorded clip through the chain, for the record-and-compare player. It goes through
/// twice and the second pass is kept: live, auto level and noise removal have long settled,
/// and a cold chain would fade the first seconds in.
pub fn render(raw: &[f32], p: &Params, prof: &Profiles) -> Vec<f32> {
    let mut chain = Chain::default();
    if p.denoiser == Denoiser::DeepFilterNet {
        chain.deep = load_deep().ok();
    }
    let mut out = Vec::with_capacity(raw.len());
    for pass in 0..2 {
        out.clear();
        for c in raw.chunks(FRAME) {
            let mut f = [0.0; FRAME];
            f[..c.len()].copy_from_slice(c);
            chain.process(p, prof, &mut f);
            if pass == 1 {
                out.extend_from_slice(&f[..c.len()]);
            }
        }
    }
    out
}

impl Chain {
    /// Starts a learn run, made (and allocated) by the GUI.
    pub fn start_learning(&mut self, l: Learner) {
        self.learner = Some(l);
    }

    /// A learn run with all its frames; `Learner::finish` turns it into a profile, off the
    /// audio thread.
    pub fn take_learned(&mut self) -> Option<Learner> {
        self.learned.take()
    }

    /// Auto level's gain, so a new chain (audio restarted) picks up where the last one was.
    pub fn set_agc(&mut self, db: f32) {
        self.agc.set(db);
    }

    fn learn_step(&mut self, f: &[f32; NB]) {
        if let Some(l) = &mut self.learner {
            l.add(f);
            self.meters.learning = Some((l.kind, l.progress()));
            if l.left == 0 {
                self.learned = self.learner.take();
                self.meters.learning = None;
            }
        }
    }

    /// DeepFilterNet, when it's picked and loaded, in place of RNNoise's output in `wet`. Both
    /// are one frame late, so they line up. Its first frames after a pause still carry what it
    /// heard before it, so they're left out.
    fn deep_step(&mut self, p: &Params, x: &[f32], wet: &mut [f32; FRAME]) {
        let want = p.denoiser == Denoiser::DeepFilterNet && p.denoise && !p.bypass;
        let lock = self.deep.as_ref().filter(|_| want || self.deep_mix > 0.0).and_then(|d| d.try_lock().ok());
        let Some(mut d) = lock else {
            (self.deep_mix, self.deep_run) = (0.0, 0);
            return;
        };
        let mut out = [0.0; FRAME];
        d.process(x.first_chunk().expect("a whole frame"), &[1.0; FRAME + 1], &mut out);
        self.deep_run = self.deep_run.saturating_add(1);
        let target = if want && self.deep_run > 10 { 1.0 } else { 0.0 };
        for (i, (w, o)) in wet.iter_mut().zip(out.iter()).enumerate() {
            let m = self.deep_mix + (target - self.deep_mix) * i as f32 / FRAME as f32;
            *w = *w * (1.0 - m) + o * m;
        }
        self.deep_mix = target;
    }

    pub fn process(&mut self, p: &Params, prof: &Profiles, x: &mut [f32]) {
        self.frame(p, prof, x);
        let (out, into) = (self.playing != self.listen, self.fresh);
        (self.playing, self.fresh) = (self.listen, out);
        if out || into {
            for (i, s) in x.iter_mut().enumerate() {
                let t = (i + 1) as f32 / FRAME as f32;
                *s *= if out { 1.0 - t } else { 1.0 } * if into { t } else { 1.0 };
            }
        }
    }

    fn frame(&mut self, p: &Params, prof: &Profiles, x: &mut [f32]) {
        assert_eq!(x.len(), FRAME);
        self.meters.frames += 1;
        let g = db2lin(p.input_gain_db);
        x.iter_mut().for_each(|s| *s *= g);
        self.meters.in_db = peak_db(x);

        self.an_in.push(x);
        if self.viz {
            self.an_in.run();
            self.an_in.display(&mut self.meters.spec_in);
            self.meters.bands_db = self.an_in.features();
        }
        let f0 = self.pitch.push(x);
        self.meters.pitch_hz = f0;

        // RNNoise always runs: its voice detector drives the gate with noise removal off too,
        // and its one-frame delay never comes and goes, so switching noise removal or Bypass
        // can't replay a stale frame or skip one. Off just mixes in none of its output.
        let mut inp = [0.0; FRAME];
        let mut wet = [0.0; FRAME];
        for (i, s) in x.iter().enumerate() {
            inp[i] = s * 32768.0; // RNNoise wants i16-scaled floats
        }
        let vad = self.rnn.process_frame(&mut wet, &inp);
        wet.iter_mut().for_each(|s| *s /= 32768.0);
        self.deep_step(p, x, &mut wet);
        // Pitch decides before the denoised frame comes out, so this is a free 10 ms lookahead.
        // Learned sounds are matched after noise removal, so it goes by last frame's match.
        let singing = self.pitch.track(f0, vad >= p.vad_threshold);
        let protect = if singing || self.class == Some(Match::Keep) { p.sing_protect } else { 0.0 };
        let target = if p.denoise && !p.bypass { p.denoise_strength * (1.0 - protect) } else { 0.0 };
        // Energy in vs out over the same (delayed) frame: what noise removal took away.
        let (mut e_in, mut e_out) = (1e-12f32, 1e-12f32);
        for (i, s) in x.iter_mut().enumerate() {
            let m = self.mix + (target - self.mix) * i as f32 / FRAME as f32;
            let dry = std::mem::replace(&mut self.dry[i], *s);
            *s = dry * (1.0 - m) + wet[i] * m;
            wet[i] = dry - *s; // what it took out, for `Listen::Denoise`
            e_in += dry * dry;
            e_out += *s * *s;
        }
        self.mix = target;
        let cut = (10.0 * (e_in / e_out).log10()).max(0.0);
        self.meters.denoise_db += (cut - self.meters.denoise_db) * 0.1;
        self.meters.vad = vad;

        // Learned sounds are learned and told apart after noise removal: the room it takes out
        // is neither part of a sound nor mistaken for one.
        self.an_clean.push(x);
        let known = prof.keep.is_some() || prof.noises.iter().any(|n| n.enabled);
        let mut clean = [f32::NEG_INFINITY; NB];
        if self.viz || known || self.learner.is_some() {
            self.an_clean.run();
            clean = self.an_clean.features();
            if self.viz && p.denoise {
                self.an_clean.display(&mut self.meters.spec_clean);
            }
        }
        self.learn_step(&clean);

        if p.bypass {
            // Your mic at your input gain, nothing cleaned, but still through the clip guard:
            // a quiet mic turned up 30 dB mustn't clip hard into Discord.
            (self.class, self.meters.noise_match) = (None, None);
            self.gate.bypass(x);
            self.agc.bypass(x);
            (self.meters.gate_open, self.meters.gate_gain_db, self.meters.reason) = (true, 0.0, "bypassed");
            self.rack(p, x, false);
            self.limit(x, p);
            return;
        }

        let class = prof.classify(&clean, p.input_gain_db, p.learn_match, &mut self.meters);
        self.class = class;
        self.meters.noise_match = match class {
            Some(Match::Noise(i)) => Some(i),
            _ => None,
        };

        if self.playing == Listen::Denoise {
            x.copy_from_slice(&wet);
            self.rack(p, x, false);
            self.limit(x, p);
            return;
        }

        self.gate.listen = match self.playing {
            Listen::Gate(part) => Some(part),
            _ => None,
        };
        let voice = self.gate.run(p, class, vad, self.pitch.singing(), x, &mut self.meters);
        if self.gate.listen.is_some() {
            self.agc.bypass(x);
            self.rack(p, x, false);
            self.limit(x, p);
            return;
        }
        // Off keeps its gain for later: holding "hear it off" mustn't make it climb again from 0.
        self.agc.run(p, voice, x);
        self.meters.agc_db = if p.agc { self.agc.gain_db } else { 0.0 };
        // Off, it still says how loud you are, to set it by.
        self.meters.agc_voice_db = if p.agc { self.agc.voice_db } else { voice };

        self.rack(p, x, true);
        self.limit(x, p);
    }

    /// The rack, in order. An effect that comes on or goes off fades over a frame; without `on` they
    /// all go off.
    /// ponytail: one that's deleted or moved is gone or elsewhere from one frame to the next, as in 0.13.
    fn rack(&mut self, p: &Params, x: &mut [f32], mut on: bool) {
        self.arrange(&p.rack);
        for (i, (slot, st)) in p.rack.iter().zip(&mut self.fx).enumerate() {
            let m = &mut self.meters.fx[i];
            *m = FxMeter::default();
            let Some(slot) = slot else { continue };
            let was = self.runs[i];
            let now = if on && slot.on { (was + 1).min(HEARD) } else { 0 };
            self.runs[i] = now;
            let watched = self.watch == slot.id;
            if now == 0 && was < HEARD {
                if watched {
                    (self.meters.eq_moved_db, self.meters.eq_level_db) = Default::default();
                }
                continue;
            }
            let listen = match self.playing {
                Listen::Fx(id, part) if id == slot.id => Some(part),
                _ => None,
            };
            let scope = self.scope.as_ref().filter(|_| self.viz && watched);
            let fading = was < HEARD || now < HEARD;
            let before = (scope.is_some() || fading).then(|| <[f32; FRAME]>::try_from(&*x).unwrap());
            match &slot.fx {
                Fx::Eq(t) => {
                    st.eq.run(t, listen, x, m);
                    if watched {
                        (self.meters.eq_moved_db, self.meters.eq_level_db) = (st.eq.moved_db(), st.eq.level_db());
                    }
                }
                Fx::Deess(d) => st.deess.run(d, listen, x, m),
                Fx::Warmth(w) => st.warmth.run(w, listen, x, m),
                Fx::Air(a) => st.air.run(a, listen, x, m),
                Fx::Comp(c) => st.comp.run(c, listen, x, m),
                Fx::Plugin { key } => {
                    // Skipped (dry) while the GUI holds it: loading settings, shutting it down.
                    if let Some(mut p) = self.plugins.iter().find(|(k, _)| k == key).and_then(|(_, p)| p.try_lock().ok()) {
                        let e_in = x.iter().map(|s| s * s).sum::<f32>();
                        p.process(x);
                        let e_out = x.iter().map(|s| s * s).sum::<f32>();
                        m.change_db = if e_in > 1e-9 { 10.0 * (e_out.max(1e-12) / e_in).log10() } else { 0.0 };
                    }
                }
            }
            if let Some(dry) = before.filter(|_| fading) {
                let [from, to] = [was, now].map(|n| (n == HEARD) as u8 as f32);
                for (i, (s, dry)) in x.iter_mut().zip(dry).enumerate() {
                    let t = (i + 1) as f32 / FRAME as f32;
                    *s = dry + (*s - dry) * (from + (to - from) * t * t * (3.0 - 2.0 * t));
                }
            }
            if let (Some(s), Some(b)) = (scope, before) {
                s.push(&b, x);
            }
            on &= listen.is_none();
        }
    }

    /// Lines the effects' running state up with the rack: one that moved takes its state along,
    /// a new one starts fresh. Swaps only, so the audio thread never allocates.
    fn arrange(&mut self, rack: &[Option<Slot>; RACK]) {
        for (i, s) in rack.iter().enumerate() {
            // The kind too: a preset's rack can use an id for another kind of effect.
            let key = (s.as_ref().map_or(0, |s| s.id), s.as_ref().map(|s| s.fx.kind()));
            if self.keys[i] == key {
                continue;
            }
            match (i + 1..RACK).find(|&j| self.keys[j] == key && key.0 != 0) {
                Some(j) => {
                    self.fx.swap(i, j);
                    self.keys.swap(i, j);
                    self.runs.swap(i, j);
                }
                // The first frame's are heard at once: nothing came before them.
                None => (self.fx[i], self.keys[i], self.runs[i]) = (FxState::default(), key, if self.meters.frames == 1 { HEARD } else { 0 }),
            }
        }
    }

    /// Output gain (none in bypass) and the clip guard.
    fn limit(&mut self, x: &mut [f32], p: &Params) {
        // Bypass adds no delay either.
        let l = if p.bypass { Limiter { lookahead_ms: 0.0, true_peak: false, ..p.limiter } } else { p.limiter };
        self.meters.lim_db = self.lim.run(&l, if p.bypass { 0.0 } else { p.output_gain_db }, x);
        self.meters.out_db = 20.0 * level::peak(x).max(1e-6).log10();
        if self.viz {
            self.an_out.push(x);
            self.an_out.run();
            self.an_out.display(&mut self.meters.spec_out);
        }
    }
}

/// One rack effect's running state. Every kind's is there, so an effect changing kind in a slot
/// needs nothing allocated.
#[derive(Default)]
struct FxState {
    eq: eq::EqState,
    deess: deess::DeessState,
    warmth: sat::WarmthState,
    air: sat::AirState,
    comp: comp::CompState,
}
