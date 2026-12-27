//! Every setting of the voice chain, as saved. A field missing from a save takes its
//! `Default`, and those defaults are how the effect sounded before the field existed: an old
//! save keeps its sound. Changing a field's TYPE makes RON reject the whole save, so add fields.

use super::eq::{Band, BandKind, Bands};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Params {
    pub bypass: bool,
    pub input_gain_db: f32,
    pub denoise: bool,
    /// 0..1, how much of the denoised signal replaces the raw one.
    pub denoise_strength: f32,
    pub denoiser: Denoiser,
    /// 0..1, how firmly held notes are kept when the engine takes them for noise. 0 = not at all.
    /// (Up to 0.13 there was `sing_protect`, which let all of the room back in on held notes. What it
    /// was set to says nothing about this one, so it isn't read.)
    pub denoise_guard: f32,
    /// How long a sung note goes on before it counts as held.
    pub denoise_note_ms: f32,
    /// The most it takes away, so that some of the room stays. 60 = no limit.
    pub denoise_limit_db: f32,
    /// 0..1, how much of noise removal rumble, lows, mids, presence and hiss get
    /// (`noise::NOISE_BANDS`).
    pub denoise_bands: [f32; 5],
    /// 0..1, lets what it takes away fade instead of flutter: less watery, but noise after a word
    /// goes more slowly.
    pub denoise_smooth: f32,
    /// 0..1, how much more is taken away while nobody talks or sings. At 1 twice as many dB.
    pub denoise_strict: f32,
    /// Finds out by itself how loud the engine should hear the voice; off, `denoise_level_db` more
    /// than it is. Only for the engine's judgement: the level that comes out is the same.
    pub denoise_auto_level: bool,
    pub denoise_level_db: f32,

    pub gate: bool,
    pub gate_mode: GateMode,
    pub gate_threshold_db: f32,
    pub vad_threshold: f32,
    pub gate_hold_ms: f32,
    pub gate_floor_db: f32,
    pub gate_attack_ms: f32,
    pub gate_release_ms: f32,
    /// Once open, the level has to drop this far below the threshold to count as quiet.
    pub gate_hysteresis_db: f32,
    /// How steeply it turns down what's under the threshold: 100 is a gate (straight to the
    /// floor), 2 an expander (1 dB under the threshold comes out 2 dB under).
    pub gate_ratio: f32,
    /// Width of the soft corner under the threshold (what's over it is never touched).
    pub gate_knee_db: f32,
    /// How long before a word it starts to open.
    pub gate_lookahead_ms: f32,
    /// What the level is judged on: only the sound between these. 20 and 20000 = all of it.
    pub gate_sc_lo_hz: f32,
    pub gate_sc_hi_hz: f32,
    /// Max normalised distance for a frame to count as a learned sound. Higher = matches more.
    pub learn_match: f32,

    pub agc: bool,
    pub agc_target_db: f32,
    pub agc_max_gain_db: f32,
    pub agc_max_cut_db: f32,
    /// The fastest it moves, dB per second.
    pub agc_speed_db_s: f32,
    /// Within this of the target it leaves the level alone.
    pub agc_tolerance_db: f32,
    /// Judge loudness as the ear does (K-weighting, as LUFS meters use), not plain RMS.
    pub agc_loudness: bool,
    /// The effects between the clean-up steps and the clip guard, in order. Packed to the
    /// front (None = free). A fixed array, so cloning Params on the audio thread never allocates.
    pub rack: [Option<Slot>; RACK],
    pub output_gain_db: f32,
    pub limiter: Limiter,
}

/// Which noise removal runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Denoiser {
    /// RNNoise: light on the CPU.
    #[default]
    RNNoise,
    /// DeepFilterNet 3, its low-latency model: a cleaner voice in loud rooms for about 3% of
    /// one CPU core. Same 10 ms delay as RNNoise.
    DeepFilterNet,
}

/// What opens the gate.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum GateMode {
    /// Your voice: speech, singing and learned sounds over the threshold.
    #[default]
    Voice,
    /// Anything over the threshold, like a hardware gate.
    Level,
}

/// The clip guard at the end of the chain.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Limiter {
    pub ceiling_db: f32,
    pub release_ms: f32,
    /// How far ahead it sees a peak coming, so it can turn down smoothly instead of at once.
    /// Adds that much delay.
    pub lookahead_ms: f32,
    /// Also catch peaks between samples, that only appear once the sound is played. Needs a
    /// third of a millisecond of delay at least.
    pub true_peak: bool,
    /// The release follows the sound: quick after a click, slow under steady loudness.
    pub auto_release: bool,
    /// 0..1: rounds off the last few dB under the ceiling instead of a hard corner.
    pub soft: f32,
}

/// The ceiling before it was a setting: 0.97 as a sample, about -0.26 dBFS.
pub const LIMIT_CEIL_DB: f32 = -0.264_565_3;

impl Default for Limiter {
    fn default() -> Self {
        Self { ceiling_db: LIMIT_CEIL_DB, release_ms: 50.0, lookahead_ms: 0.0, true_peak: false, auto_release: false, soft: 0.0 }
    }
}

/// Most effects the rack holds.
pub const RACK: usize = 12;

/// One effect in the rack.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Slot {
    /// Stays with the effect when it moves, and so does its running state (filters, envelopes).
    pub id: u32,
    pub on: bool,
    pub fx: Fx,
}

/// Saved under new names where the old form was a struct variant (see `FxSave`).
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(from = "FxSave")]
pub enum Fx {
    /// Tone: a parametric, dynamic EQ.
    #[serde(rename = "Tone")]
    Eq(Tone),
    /// Soften S sounds.
    #[serde(rename = "SoftenS")]
    Deess(Deess),
    /// Soft saturation, the harmonics of tube gear and tape.
    #[serde(rename = "Saturate")]
    Warmth(Warmth),
    /// A brighter, more open top end that backs off on S sounds.
    #[serde(rename = "OpenTop")]
    Air(Air),
    /// Tame loud parts.
    Comp(Comp),
    /// A VST3, CLAP or VST2 plugin: `key` is its entry in the saved plugins (which one, its
    /// settings).
    Plugin { key: u32 },
}

/// Every form an effect was ever saved in.
#[derive(Deserialize)]
enum FxSave {
    // 0.11 to 0.13, one or two settings each.
    Eq { bands: Bands },
    Deess { threshold_db: f32 },
    Warmth { amount: f32 },
    Air { amount: f32 },
    // Since.
    Tone(Tone),
    SoftenS(Deess),
    Saturate(Warmth),
    OpenTop(Air),
    Comp(Comp),
    Plugin { key: u32 },
}

impl From<FxSave> for Fx {
    fn from(s: FxSave) -> Self {
        match s {
            FxSave::Eq { bands } => Fx::Eq(Tone { bands, ..Tone::default() }),
            FxSave::Deess { threshold_db } => Fx::Deess(Deess { threshold_db, ..Deess::default() }),
            FxSave::Warmth { amount } => Fx::Warmth(Warmth { amount, ..Warmth::default() }),
            FxSave::Air { amount } => Fx::Air(Air { amount, ..Air::default() }),
            FxSave::Tone(t) => Fx::Eq(t),
            FxSave::SoftenS(d) => Fx::Deess(d),
            FxSave::Saturate(w) => Fx::Warmth(w),
            FxSave::OpenTop(a) => Fx::Air(a),
            FxSave::Comp(c) => Fx::Comp(c),
            FxSave::Plugin { key } => Fx::Plugin { key },
        }
    }
}

/// The harmonics an effect adds by itself, as analogue gear does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Character {
    #[default]
    Clean,
    /// A transformer's: a touch, mostly in the lows.
    Subtle,
    /// Tubes: plainly warmer.
    Warm,
}

/// Tone's settings.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Tone {
    pub bands: Bands,
    /// Every band's gain times this (0..2): the whole curve, stronger or gentler.
    pub scale: f32,
    pub output_db: f32,
    /// Make up for the loudness the bands add or take, so on and off compare fairly.
    pub auto_gain: bool,
    pub character: Character,
}

impl Default for Tone {
    fn default() -> Self {
        Self { bands: Bands::default(), scale: 1.0, output_db: 0.0, auto_gain: false, character: Character::Clean }
    }
}

/// Which part of the sound the de-esser turns down.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum DeessMode {
    /// Everything from just under `lo_hz` up.
    #[default]
    Shelf,
    /// Only `lo_hz`..`hi_hz`.
    Band,
    /// The whole sound.
    Wide,
}

/// Soften S sounds' settings.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Deess {
    pub threshold_db: f32,
    /// The most it takes off.
    pub range_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    /// Where S sounds are listened for.
    pub lo_hz: f32,
    pub hi_hz: f32,
    pub mode: DeessMode,
    /// Judge S sounds against the voice around them (`relative_db`) instead of at a fixed
    /// level, so quiet and loud talking are treated alike.
    pub relative: bool,
    pub relative_db: f32,
    /// Adds this much delay, so it's down before the S starts.
    pub lookahead_ms: f32,
}

impl Default for Deess {
    fn default() -> Self {
        Self {
            threshold_db: -24.0,
            range_db: 12.0,
            ratio: 4.0,
            attack_ms: 1.0,
            release_ms: 60.0,
            lo_hz: 5000.0,
            hi_hz: 20_000.0,
            mode: DeessMode::Shelf,
            relative: false,
            relative_db: -6.0,
            lookahead_ms: 0.0,
        }
    }
}

/// The curve Warmth drives the voice through.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Drive {
    /// Lopsided and soft: even harmonics, the fullest.
    #[default]
    Tube,
    /// Even-handed and soft, squashing highs first.
    Tape,
    /// A transformer: lows saturate first.
    Iron,
    /// The gentlest corner.
    Soft,
    /// A hard corner: gritty.
    Hard,
}

/// Warmth's settings.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Warmth {
    /// 0..1, how hard it drives.
    pub amount: f32,
    pub drive: Drive,
    /// 0..1: how lopsided the curve is, so how much of what it adds is even harmonics.
    pub even: f32,
    /// Only the voice between these is driven.
    pub lo_hz: f32,
    pub hi_hz: f32,
    /// Tilts the added harmonics: minus darker, plus brighter.
    pub tone_db: f32,
    /// Louder or quieter harmonics than the curve makes.
    pub level_db: f32,
    /// Drive quiet and loud words alike.
    pub follow: bool,
    /// Runs the curve at a higher rate, so nothing folds back down as grit.
    pub smooth: bool,
    /// Gives back the level the curve squashes out of the voice. Off in saves from before it, which
    /// get up to 2.5 dB quieter with `amount`.
    pub keep_level: bool,
}

impl Default for Warmth {
    fn default() -> Self {
        Self {
            amount: 0.3,
            drive: Drive::Tube,
            even: 0.3,
            lo_hz: 20.0,
            hi_hz: 6000.0,
            tone_db: 0.0,
            level_db: 0.0,
            follow: false,
            smooth: false,
            keep_level: false,
        }
    }
}

/// Air's settings.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Air {
    /// 0..1.
    pub amount: f32,
    /// Where the lift starts.
    pub freq_hz: f32,
    /// 0..2, how much of the made-up top end (harmonics of the presence range) joins the lift.
    pub shimmer: f32,
    /// 0..1, how far it backs off on S sounds.
    pub duck: f32,
}

impl Default for Air {
    fn default() -> Self {
        Self { amount: 0.5, freq_hz: 9000.0, shimmer: 1.0, duck: 1.0 }
    }
}

/// How the compressor's level detector and envelope behave.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum CompStyle {
    /// Does what the knobs say, nothing else.
    #[default]
    Clean,
    /// Feedback, so it eases off by itself the harder it works: vintage and forgiving.
    Classic,
    /// A light and a photocell: slow, program-dependent, for even vocals.
    Opto,
    /// Picks its own knee, ratio and timing for a voice: only the threshold matters.
    Vocal,
    /// The least audible: catches fast peaks and slow swells separately.
    Mastering,
    /// Holds a mix together, soft in, quick out.
    Bus,
    /// Lets the start of each word through for snap.
    Punch,
    /// Deliberately heard breathing.
    Pumping,
}

/// Tame loud parts' settings.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Comp {
    pub style: CompStyle,
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    /// The most it turns down.
    pub range_db: f32,
    /// Lifts what's under the threshold by up to this much (0 = off).
    pub lift_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub hold_ms: f32,
    /// Adds this much delay, so it's down before a peak.
    pub lookahead_ms: f32,
    /// The release follows the sound: quick after a peak, slow under steady loudness.
    pub auto_release: bool,
    pub makeup_db: f32,
    /// Make up for what it takes off by itself, on top of `makeup_db`.
    pub auto_gain: bool,
    /// 0..1, how much of the compressed sound replaces the original.
    pub mix: f32,
    /// 0..1: judge the level by peaks (0), by average loudness (1), or between.
    pub rms: f32,
    /// What the level is judged on: only the sound between these. 20 and 20000 = all of it.
    pub sc_lo_hz: f32,
    pub sc_hi_hz: f32,
    /// A bell on what it judges: plus makes it react more to that range.
    pub sc_bell_hz: f32,
    pub sc_bell_db: f32,
    pub sc_bell_q: f32,
    pub character: Character,
}

impl Default for Comp {
    fn default() -> Self {
        Self {
            style: CompStyle::Clean,
            threshold_db: -24.0,
            ratio: 3.0,
            knee_db: 6.0,
            range_db: 60.0,
            lift_db: 0.0,
            attack_ms: 5.0,
            release_ms: 120.0,
            hold_ms: 0.0,
            lookahead_ms: 0.0,
            auto_release: false,
            makeup_db: 4.0,
            auto_gain: false,
            mix: 1.0,
            rms: 0.0,
            sc_lo_hz: 20.0,
            sc_hi_hz: 20_000.0,
            sc_bell_hz: 1000.0,
            sc_bell_db: 0.0,
            sc_bell_q: 1.0,
            character: Character::Clean,
        }
    }
}

/// What an effect is, without its settings.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FxKind {
    Eq,
    Air,
    Deess,
    Warmth,
    Comp,
    Plugin,
}

impl FxKind {
    /// In the order "Add effect" lists them.
    pub const ALL: [FxKind; 5] = [FxKind::Eq, FxKind::Air, FxKind::Deess, FxKind::Warmth, FxKind::Comp];

    pub fn title(self) -> &'static str {
        match self {
            FxKind::Eq => "Tone",
            FxKind::Air => "Air",
            FxKind::Deess => "Soften S sounds",
            FxKind::Warmth => "Warmth",
            FxKind::Comp => "Tame loud parts",
            FxKind::Plugin => "Plugin",
        }
    }

    /// A new one. Where that's better, not with the `Default`s, which are what older saves sound like.
    pub fn new(self) -> Fx {
        match self {
            FxKind::Eq => {
                let mut bands = Bands::default();
                bands[0] = Some(Band::new(BandKind::LowCut, 80.0, 0.707, 0.0));
                Fx::Eq(Tone { bands, ..Tone::default() })
            }
            FxKind::Air => Fx::Air(Air::default()),
            FxKind::Deess => Fx::Deess(Deess { relative: true, ..Deess::default() }),
            FxKind::Warmth => Fx::Warmth(Warmth { keep_level: true, ..Warmth::default() }),
            FxKind::Comp => Fx::Comp(Comp::default()),
            // Not added this way: "Add effect" makes the plugin's entry first.
            FxKind::Plugin => Fx::Plugin { key: 0 },
        }
    }
}

impl Fx {
    pub fn kind(&self) -> FxKind {
        match self {
            Fx::Eq(_) => FxKind::Eq,
            Fx::Deess(_) => FxKind::Deess,
            Fx::Warmth(_) => FxKind::Warmth,
            Fx::Air(_) => FxKind::Air,
            Fx::Comp(_) => FxKind::Comp,
            Fx::Plugin { .. } => FxKind::Plugin,
        }
    }

    /// Every value inside what its control allows, and NaN back to the default.
    pub(super) fn sanitize(&mut self) {
        match self {
            Fx::Eq(t) => {
                let d = Tone::default();
                t.bands.iter_mut().flatten().for_each(Band::sanitize);
                fix(&mut t.scale, 0.0, 2.0, d.scale);
                fix(&mut t.output_db, -24.0, 24.0, d.output_db);
            }
            Fx::Deess(s) => {
                let d = Deess::default();
                fix(&mut s.threshold_db, -60.0, 0.0, d.threshold_db);
                fix(&mut s.range_db, 0.0, 24.0, d.range_db);
                fix(&mut s.ratio, 1.0, 20.0, d.ratio);
                fix(&mut s.attack_ms, 0.05, 50.0, d.attack_ms);
                fix(&mut s.release_ms, 5.0, 500.0, d.release_ms);
                fix(&mut s.lo_hz, 1000.0, 16_000.0, d.lo_hz);
                fix(&mut s.hi_hz, 2000.0, 20_000.0, d.hi_hz);
                s.hi_hz = s.hi_hz.max(s.lo_hz * 1.2);
                fix(&mut s.relative_db, -30.0, 10.0, d.relative_db);
                fix(&mut s.lookahead_ms, 0.0, LOOKAHEAD_MAX_MS, d.lookahead_ms);
            }
            Fx::Warmth(w) => {
                let d = Warmth::default();
                fix(&mut w.amount, 0.0, 1.0, d.amount);
                fix(&mut w.even, 0.0, 1.0, d.even);
                fix(&mut w.lo_hz, 20.0, 2000.0, d.lo_hz);
                fix(&mut w.hi_hz, 1000.0, 20_000.0, d.hi_hz);
                w.hi_hz = w.hi_hz.max(w.lo_hz * 1.2);
                fix(&mut w.tone_db, -12.0, 12.0, d.tone_db);
                fix(&mut w.level_db, -24.0, 12.0, d.level_db);
            }
            Fx::Air(a) => {
                let d = Air::default();
                fix(&mut a.amount, 0.0, 1.0, d.amount);
                fix(&mut a.freq_hz, 3000.0, 16_000.0, d.freq_hz);
                fix(&mut a.shimmer, 0.0, 2.0, d.shimmer);
                fix(&mut a.duck, 0.0, 1.0, d.duck);
            }
            Fx::Comp(c) => {
                let d = Comp::default();
                fix(&mut c.threshold_db, -60.0, 0.0, d.threshold_db);
                fix(&mut c.ratio, 1.0, 100.0, d.ratio);
                fix(&mut c.knee_db, 0.0, 40.0, d.knee_db);
                fix(&mut c.range_db, 0.0, 60.0, d.range_db);
                fix(&mut c.lift_db, 0.0, 24.0, d.lift_db);
                fix(&mut c.attack_ms, 0.05, 250.0, d.attack_ms);
                fix(&mut c.release_ms, 5.0, 2500.0, d.release_ms);
                fix(&mut c.hold_ms, 0.0, 500.0, d.hold_ms);
                fix(&mut c.lookahead_ms, 0.0, LOOKAHEAD_MAX_MS, d.lookahead_ms);
                fix(&mut c.makeup_db, -12.0, 24.0, d.makeup_db);
                fix(&mut c.mix, 0.0, 1.0, d.mix);
                fix(&mut c.rms, 0.0, 1.0, d.rms);
                fix(&mut c.sc_lo_hz, 20.0, 2000.0, d.sc_lo_hz);
                fix(&mut c.sc_hi_hz, 1000.0, 20_000.0, d.sc_hi_hz);
                c.sc_hi_hz = c.sc_hi_hz.max(c.sc_lo_hz * 1.2);
                fix(&mut c.sc_bell_hz, 20.0, 20_000.0, d.sc_bell_hz);
                fix(&mut c.sc_bell_db, -24.0, 24.0, d.sc_bell_db);
                fix(&mut c.sc_bell_q, 0.1, 18.0, d.sc_bell_q);
            }
            Fx::Plugin { .. } => {}
        }
    }

    /// The delay its lookahead (or Warmth's `smooth`) adds.
    pub fn latency_ms(&self) -> f32 {
        match self {
            Fx::Deess(d) => d.lookahead_ms,
            Fx::Comp(c) => c.lookahead_ms,
            Fx::Warmth(w) if w.smooth => super::sat::SMOOTH_DELAY_MS,
            _ => 0.0,
        }
    }
}

/// The furthest any effect looks ahead.
pub const LOOKAHEAD_MAX_MS: f32 = 10.0;

/// `v` inside lo..=hi, or `def` when it's NaN or infinite.
pub(super) fn fix(v: &mut f32, lo: f32, hi: f32, def: f32) {
    *v = if v.is_finite() { v.clamp(lo, hi) } else { def };
}

/// The rack new settings start with: Air and Warmth are there to find, off.
fn default_rack() -> [Option<Slot>; RACK] {
    let fx = [(FxKind::Eq, true), (FxKind::Air, false), (FxKind::Deess, true), (FxKind::Warmth, false), (FxKind::Comp, true)];
    let mut rack = [None; RACK];
    for (i, (kind, on)) in fx.into_iter().enumerate() {
        rack[i] = Some(Slot { id: i as u32 + 1, on, fx: kind.new() });
    }
    rack
}


impl Default for Params {
    fn default() -> Self {
        Self {
            bypass: false,
            input_gain_db: 0.0,
            denoise: true,
            denoise_strength: 1.0,
            denoiser: Denoiser::RNNoise,
            denoise_guard: 1.0,
            denoise_note_ms: 120.0,
            denoise_limit_db: 60.0,
            denoise_bands: [1.0; 5],
            denoise_smooth: 0.0,
            denoise_strict: 0.0,
            denoise_auto_level: true,
            denoise_level_db: 16.0,
            gate: true,
            gate_mode: GateMode::Voice,
            gate_threshold_db: -50.0,
            vad_threshold: 0.5,
            gate_hold_ms: 400.0,
            gate_floor_db: -60.0,
            gate_attack_ms: 3.0,
            gate_release_ms: 60.0,
            gate_hysteresis_db: 6.0,
            gate_ratio: 100.0,
            gate_knee_db: 0.0,
            gate_lookahead_ms: 0.0,
            gate_sc_lo_hz: 20.0,
            gate_sc_hi_hz: 20_000.0,
            learn_match: 3.0,
            agc: true,
            agc_target_db: -22.0,
            agc_max_gain_db: 15.0,
            agc_max_cut_db: 12.0,
            agc_speed_db_s: 5.0,
            agc_tolerance_db: 0.0,
            agc_loudness: false,            rack: default_rack(),
            output_gain_db: 0.0,
            limiter: Limiter::default(),
        }
    }
}

impl Params {
    /// Every value inside what its slider allows, and NaN back to the default: a hand-edited or
    /// damaged settings file can't crash the audio thread (a clamp with min > max panics) or
    /// blow it up.
    pub fn sanitize(&mut self) {
        let d = Params::default();
        fix(&mut self.input_gain_db, -20.0, 30.0, d.input_gain_db);
        fix(&mut self.denoise_strength, 0.0, 1.0, d.denoise_strength);
        fix(&mut self.denoise_guard, 0.0, 1.0, d.denoise_guard);
        fix(&mut self.denoise_note_ms, 30.0, 500.0, d.denoise_note_ms);
        fix(&mut self.denoise_limit_db, 6.0, 60.0, d.denoise_limit_db);
        self.denoise_bands.iter_mut().for_each(|b| fix(b, 0.0, 1.0, 1.0));
        fix(&mut self.denoise_smooth, 0.0, 1.0, d.denoise_smooth);
        fix(&mut self.denoise_strict, 0.0, 1.0, d.denoise_strict);
        fix(&mut self.denoise_level_db, -10.0, 40.0, d.denoise_level_db);
        fix(&mut self.gate_threshold_db, -80.0, -10.0, d.gate_threshold_db);
        fix(&mut self.vad_threshold, 0.0, 1.0, d.vad_threshold);
        fix(&mut self.gate_hold_ms, 0.0, 2000.0, d.gate_hold_ms);
        fix(&mut self.gate_floor_db, -90.0, 0.0, d.gate_floor_db);
        fix(&mut self.gate_attack_ms, 0.05, 50.0, d.gate_attack_ms);
        fix(&mut self.gate_release_ms, 5.0, 2000.0, d.gate_release_ms);
        fix(&mut self.gate_hysteresis_db, 0.0, 20.0, d.gate_hysteresis_db);
        fix(&mut self.gate_ratio, 1.0, 100.0, d.gate_ratio);
        fix(&mut self.gate_knee_db, 0.0, 30.0, d.gate_knee_db);
        fix(&mut self.gate_lookahead_ms, 0.0, 10.0, d.gate_lookahead_ms);
        fix(&mut self.gate_sc_lo_hz, 20.0, 2000.0, d.gate_sc_lo_hz);
        fix(&mut self.gate_sc_hi_hz, 1000.0, 20_000.0, d.gate_sc_hi_hz);
        self.gate_sc_hi_hz = self.gate_sc_hi_hz.max(self.gate_sc_lo_hz * 1.2);
        fix(&mut self.learn_match, 1.0, 8.0, d.learn_match);
        fix(&mut self.agc_target_db, -36.0, -10.0, d.agc_target_db);
        fix(&mut self.agc_max_gain_db, 0.0, 30.0, d.agc_max_gain_db);
        fix(&mut self.agc_max_cut_db, 0.0, 30.0, d.agc_max_cut_db);
        fix(&mut self.agc_speed_db_s, 0.5, 100.0, d.agc_speed_db_s);        fix(&mut self.agc_tolerance_db, 0.0, 6.0, d.agc_tolerance_db);
        fix(&mut self.output_gain_db, -20.0, 30.0, d.output_gain_db);
        let (l, d) = (&mut self.limiter, d.limiter);
        fix(&mut l.ceiling_db, -12.0, 0.0, d.ceiling_db);
        fix(&mut l.release_ms, 1.0, 1000.0, d.release_ms);
        fix(&mut l.lookahead_ms, 0.0, 5.0, d.lookahead_ms);
        fix(&mut l.soft, 0.0, 1.0, d.soft);
        self.rack.iter_mut().flatten().for_each(|s| s.fx.sanitize());
        // Packed to the front, with ids that tell effects apart.
        let mut packed = [None; RACK];
        for (i, s) in self.rack.iter().flatten().enumerate() {
            packed[i] = Some(*s);
        }
        self.rack = packed;
        for i in 0..RACK {
            let Some(id) = self.rack[i].map(|s| s.id) else { break };
            if id == 0 || self.rack[..i].iter().flatten().any(|s| s.id == id) {
                self.rack[i].as_mut().expect("checked").id = self.next_id();
            }
        }
    }

    /// The delay the settings add on top of noise removal's 10 ms.
    pub fn latency_ms(&self) -> f32 {
        let rack = self.rack.iter().flatten().filter(|s| s.on).map(|s| s.fx.latency_ms()).sum::<f32>();
        // Whole samples, as the gate and the clip guard count them.
        let gate = if self.gate { (self.gate_lookahead_ms * 48.0).round() / 48.0 } else { 0.0 };
        if self.bypass { 0.0 } else { gate + rack + self.limiter.delay() as f32 / 48.0 }
    }

    /// An id no effect in the rack has.
    pub fn next_id(&self) -> u32 {
        self.rack.iter().flatten().map(|s| s.id).max().unwrap_or(0) + 1
    }

    /// The first effect of a kind: the one Smart setup and presets work on.
    pub fn first(&self, k: FxKind) -> Option<&Slot> {
        self.rack.iter().flatten().find(|s| s.fx.kind() == k)
    }

    pub fn first_mut(&mut self, k: FxKind) -> Option<&mut Slot> {
        self.rack.iter_mut().flatten().find(|s| s.fx.kind() == k)
    }

    /// The first Tone's settings.
    pub fn tone_mut(&mut self) -> Option<&mut Tone> {
        match &mut self.first_mut(FxKind::Eq)?.fx {
            Fx::Eq(t) => Some(t),
            _ => None,
        }
    }

    /// The first Tone's bands.
    pub fn bands(&self) -> Option<&Bands> {
        match &self.first(FxKind::Eq)?.fx {
            Fx::Eq(t) => Some(&t.bands),
            _ => None,
        }
    }

    pub fn bands_mut(&mut self) -> Option<&mut Bands> {
        self.tone_mut().map(|t| &mut t.bands)
    }

    /// The first Tame loud parts' settings.
    pub fn comp(&self) -> Option<&Comp> {
        match &self.first(FxKind::Comp)?.fx {
            Fx::Comp(c) => Some(c),
            _ => None,
        }
    }

    pub fn comp_mut(&mut self) -> Option<&mut Comp> {
        match &mut self.first_mut(FxKind::Comp)?.fx {
            Fx::Comp(c) => Some(c),
            _ => None,
        }
    }

    pub fn deess_mut(&mut self) -> Option<&mut Deess> {
        match &mut self.first_mut(FxKind::Deess)?.fx {
            Fx::Deess(d) => Some(d),
            _ => None,
        }
    }

    /// Moves effect `i` by `by` places, if there's an effect there to swap with.
    pub fn move_fx(&mut self, i: usize, by: isize) -> usize {
        let j = i as isize + by;
        if j < 0 || j as usize >= RACK || self.rack[j as usize].is_none() || self.rack[i].is_none() {
            return i;
        }
        self.rack.swap(i, j as usize);
        j as usize
    }

    /// Moves effect `from` to place `to` (counted with it taken out), as a drag drops it; the
    /// ones between shift over.
    pub fn move_fx_to(&mut self, from: usize, to: usize) {
        let Some(last) = self.rack.iter().rposition(Option::is_some) else { return };
        let to = to.min(last);
        if from > last {
            return;
        }
        if from < to {
            self.rack[from..=to].rotate_left(1);
        } else {
            self.rack[to..=from].rotate_right(1);
        }
    }

    /// Takes effect `i` out; the ones after it move up.
    pub fn remove_fx(&mut self, i: usize) {
        self.rack[i..].rotate_left(1);
        self.rack[RACK - 1] = None;
    }

    /// The plugins in the rack, by key.
    pub fn plugins(&self) -> impl Iterator<Item = u32> + '_ {
        self.rack.iter().flatten().filter_map(|s| match s.fx {
            Fx::Plugin { key } => Some(key),
            _ => None,
        })
    }

    /// Adds an effect at the end of the rack. False when it's full.
    pub fn add_fx(&mut self, fx: Fx) -> bool {
        let id = self.next_id();
        match self.rack.iter_mut().find(|s| s.is_none()) {
            Some(free) => {
                *free = Some(Slot { id, on: true, fx });
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
impl Params {
    /// Only the rack effects of these kinds on.
    pub fn only_fx(mut self, kinds: &[FxKind]) -> Self {
        for s in self.rack.iter_mut().flatten() {
            s.on = kinds.contains(&s.fx.kind());
        }
        self
    }

    /// With these as the first Tone's bands.
    pub fn with_bands(mut self, bands: &[Option<Band>]) -> Self {
        *self.bands_mut().expect("a Tone in the rack") = Bands::from(bands);
        self
    }

    pub fn deess_threshold(&self) -> f32 {
        match self.first(FxKind::Deess) {
            Some(Slot { fx: Fx::Deess(d), .. }) => d.threshold_db,
            _ => panic!("no Soften S sounds in the rack"),
        }
    }
}
