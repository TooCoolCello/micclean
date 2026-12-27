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
mod noise;
mod params;
mod sat;
#[cfg(test)]
pub(crate) mod tests;

pub use analysis::{Analyzer, Kind, Learner, NoiseProfile, Profile, Profiles, Scope, Side};
pub use comp::comp_curve_db;
pub use eq::{BANDS, Band, BandKind, Bands, band_response, eq_curve};
pub use math::db2lin;
pub use noise::NOISE_BANDS;
pub use params::*;
pub use sat::AIR_MAX_DB;

use analysis::Match;
use math::peak_db;
use std::sync::Arc;

pub const SR: f32 = 48_000.0;
pub const FRAME: usize = 480; // samples, 10 ms
pub const NB: usize = 16; // band count for the learned profiles and Smart setup

/// Lower edge of analysis band `i` (log-spaced, 100 Hz..12 kHz; `i = NB` is the top edge).
pub fn band_edge(i: usize) -> f32 {
    100.0 * 120f32.powf(i as f32 / NB as f32)
}
pub const SPEC_BINS: usize = 64;
/// Spectrum display covers SPEC_LO..SPEC_LO*SPEC_SPAN Hz on a log axis.
pub const SPEC_LO: f32 = 40.0;
pub const SPEC_SPAN: f32 = 500.0;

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
    /// How much louder than it is the engine hears the voice.
    pub denoise_level_db: f32,
    /// Noise removal is keeping a held note. This and the two below only update while `Chain::viz` is
    /// set and noise removal is on.
    pub holding: bool,
    /// How many dB it takes out of each display bin (0 = none), smoothed.
    pub cut: Spec,
    /// The room's noise as it has learned it.
    pub room: Spec,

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
    noise: noise::Noise,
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
    /// The rack effects' running state, kept in rack order (see `arrange`).
    fx: [FxState; RACK],
    /// The loaded plugins' audio halves, handed over by the GUI. Empty when rendering a clip:
    /// plugins pass the sound through there.
    pub plugins: crate::plugins::Procs,
    lim: level::LimitState,
    pub listen: Listen,
    /// Slot::id of the effect whose panel is open: what goes in and out goes to `scope`, and an
    /// EQ's band movements to the meters.
    pub watch: u32,
    pub scope: Option<Arc<Scope>>,
    pub meters: Meters,
}

impl Default for Chain {
    fn default() -> Self {
        Self {
            noise: Default::default(),
            an_in: Analyzer::new(),
            an_out: Analyzer::new(),
            an_clean: Analyzer::new(),
            viz: false,
            learner: None,
            class: None,
            learned: None,
            gate: Default::default(),
            agc: Default::default(),
            fx: std::array::from_fn(|_| FxState::default()),
            plugins: Vec::new(),
            lim: Default::default(),
            listen: Listen::Off,
            watch: 0,
            scope: None,
            meters: Meters::default(),
        }
    }
}

/// Runs a recorded clip through the chain, for the record-and-compare player. It goes through
/// twice and the second pass is kept: live, auto level and noise removal have long settled,
/// and a cold chain would fade the first seconds in.
pub fn render(raw: &[f32], p: &Params, prof: &Profiles) -> Vec<f32> {
    let mut chain = Chain::default();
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

    /// The same for how loud noise removal hears the voice.
    pub fn set_noise_level(&mut self, db: f32) {
        self.noise.set_level(db);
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

    pub fn process(&mut self, p: &Params, prof: &Profiles, x: &mut [f32]) {
        assert_eq!(x.len(), FRAME);
        self.meters.frames += 1;
        let g = db2lin(p.input_gain_db);
        x.iter_mut().for_each(|s| *s = if s.is_finite() { *s * g } else { 0.0 });
        self.meters.in_db = peak_db(x);

        self.an_in.push(x);
        if self.viz {
            self.an_in.run();
            self.an_in.display(&mut self.meters.spec_in);
            self.meters.bands_db = self.an_in.features();
        }
        let mut taken = [0.0; FRAME];
        let vad = self.noise.run(p, self.class, self.viz, x, &mut taken, &mut self.meters);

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
            self.gate.bypass();
            (self.meters.gate_open, self.meters.reason) = (true, "bypassed");
            self.meters.fx = Default::default();
            self.limit(x, p);
            return;
        }

        let class = prof.classify(&clean, p.input_gain_db, p.learn_match, &mut self.meters);
        self.class = class;
        self.meters.noise_match = match class {
            Some(Match::Noise(i)) => Some(i),
            _ => None,
        };

        if self.listen == Listen::Denoise {
            x.copy_from_slice(&taken);
            self.limit(x, p);
            return;
        }

        let voice = self.gate.run(p, class, vad, self.noise.singing(), x, &mut self.meters);
        if p.agc {
            self.agc.run(p, voice, self.meters.gate_level_db, x);
        }
        // Off keeps its gain for later: holding "hear it off" mustn't make it climb again from 0.
        // ponytail: switching back on jumps straight to that gain; ramp it if anyone hears a step.
        self.meters.agc_db = if p.agc { self.agc.gain_db } else { 0.0 };

        // The rack, in order. Its effects' state follows them when they move.
        self.arrange(&p.rack);
        for (i, (slot, st)) in p.rack.iter().zip(&mut self.fx).enumerate() {
            let m = &mut self.meters.fx[i];
            *m = FxMeter::default();
            let Some(slot) = slot.as_ref().filter(|s| s.on) else { continue };
            let listen = match self.listen {
                Listen::Fx(id, part) if id == slot.id => Some(part),
                _ => None,
            };
            let scope = self.scope.as_ref().filter(|_| self.viz && self.watch == slot.id);
            let before = scope.map(|_| <[f32; FRAME]>::try_from(&*x).unwrap());
            match &slot.fx {
                Fx::Eq(t) => {
                    st.eq.run(t, listen, x, m);
                    if self.watch == slot.id {
                        self.meters.eq_moved_db = st.eq.moved_db();
                    }
                }
                Fx::Deess(d) => st.deess.run(d, listen, x, m),
                Fx::Warmth(w) => st.warmth.run(w, listen, x, m),
                Fx::Air(a) => st.air.run(a, listen, x, m),
                Fx::Comp(c) => st.comp.run(c, listen, x, m),
                Fx::Plugin { key } => {
                    // Skipped (dry) while the GUI holds it: loading settings, shutting it down.
                    let Some((_, p)) = self.plugins.iter().find(|(k, _)| k == key) else { continue };
                    let Ok(mut p) = p.try_lock() else { continue };
                    let e_in = x.iter().map(|s| s * s).sum::<f32>();
                    p.process(x);
                    let e_out = x.iter().map(|s| s * s).sum::<f32>();
                    m.change_db = if e_in > 1e-9 { 10.0 * (e_out.max(1e-12) / e_in).log10() } else { 0.0 };
                }
            }
            if let (Some(s), Some(b)) = (scope, before) {
                s.push(&b, x);
            }
            if listen.is_some() {
                break;
            }
        }
        self.limit(x, p);
    }

    /// Lines the effects' running state up with the rack: one that moved takes its state along,
    /// a new one starts fresh. Swaps only, so the audio thread never allocates.
    fn arrange(&mut self, rack: &[Option<Slot>; RACK]) {
        for (i, s) in rack.iter().enumerate() {
            // The kind too: a preset's rack can use an id for another kind of effect.
            let key = (s.as_ref().map_or(0, |s| s.id), s.as_ref().map(|s| s.fx.kind()));
            if self.fx[i].key == key {
                continue;
            }
            match (i + 1..RACK).find(|&j| self.fx[j].key == key && key.0 != 0) {
                Some(j) => self.fx.swap(i, j),
                None => self.fx[i] = FxState { key, ..FxState::default() },
            }
        }
    }

    /// Output gain (none in bypass) and the clip guard.
    fn limit(&mut self, x: &mut [f32], p: &Params) {
        self.meters.lim_db = self.lim.run(&p.limiter, if p.bypass { 0.0 } else { p.output_gain_db }, x);
        self.meters.out_db = peak_db(x);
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
    /// The effect it belongs to: Slot::id (0 = none) and kind.
    key: (u32, Option<FxKind>),
    eq: eq::EqState,
    deess: deess::DeessState,
    warmth: sat::WarmthState,
    air: sat::AirState,
    comp: comp::CompState,
}
