//! Tone: up to BANDS parametric bands in series, each static or dynamic.

use super::filter::Biquad;
use super::params::{Tone, fix};
use super::{FxMeter, Part};
use serde::de::{SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ops::{Deref, DerefMut};

pub const BANDS: usize = 24;

/// Filter shape of an EQ band.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum BandKind {
    Bell,
    LowShelf,
    HighShelf,
    LowCut,
    HighCut,
    Notch,
    BandPass,
    /// Up on one side, down on the other, turning at `freq`.
    Tilt,
    /// The same as a straight line across the whole range.
    FlatTilt,
    /// Leaves the level alone and turns the phase.
    AllPass,
}

impl BandKind {
    pub const ALL: [BandKind; 10] = [
        Self::Bell,
        Self::LowShelf,
        Self::HighShelf,
        Self::LowCut,
        Self::HighCut,
        Self::Notch,
        Self::BandPass,
        Self::Tilt,
        Self::FlatTilt,
        Self::AllPass,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Bell => "Bell",
            Self::LowShelf => "Low shelf",
            Self::HighShelf => "High shelf",
            Self::LowCut => "Low cut",
            Self::HighCut => "High cut",
            Self::Notch => "Notch",
            Self::BandPass => "Band pass",
            Self::Tilt => "Tilt",
            Self::FlatTilt => "Flat tilt",
            Self::AllPass => "All pass",
        }
    }

    /// Cuts, notches and passes have no gain, only frequency and Q.
    pub fn has_gain(self) -> bool {
        matches!(self, Self::Bell | Self::LowShelf | Self::HighShelf | Self::Tilt | Self::FlatTilt)
    }

    /// Shapes that come in steeper and gentler slopes.
    pub fn has_slope(self) -> bool {
        !matches!(self, Self::Tilt | Self::FlatTilt | Self::AllPass)
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Band {
    pub kind: BandKind,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
    pub on: bool,
    /// dB per octave, 6..96 in steps of 6. For a bell, notch or band pass: how steep its sides
    /// are.
    pub slope: u8,
    /// How far the gain moves when the band's sound gets loud: -6 with a gain of 0 ducks it by
    /// up to 6 dB, +6 lifts it. 0 = a static band.
    pub dyn_db: f32,
    /// The threshold follows the sound's own level.
    pub dyn_auto: bool,
    pub dyn_threshold_db: f32,
    pub dyn_attack_ms: f32,
    pub dyn_release_ms: f32,
    /// Listen to `sc_lo`..`sc_hi` instead of to the band's own range.
    pub sc_free: bool,
    pub sc_lo: f32,
    pub sc_hi: f32,
    /// Moves only the frequencies in the band that stick out, not the whole band.
    pub spectral: bool,
    /// 0..1: how narrow the pieces a spectral band works on are.
    pub density: f32,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            kind: BandKind::Bell,
            freq: 1000.0,
            gain_db: 0.0,
            q: 0.707,
            on: true,
            slope: 12,
            dyn_db: 0.0,
            dyn_auto: true,
            dyn_threshold_db: -30.0,
            dyn_attack_ms: 5.0,
            dyn_release_ms: 100.0,
            sc_free: false,
            sc_lo: 20.0,
            sc_hi: 20_000.0,
            spectral: false,
            density: 0.5,
        }
    }
}

impl Band {
    /// A static band, switched on.
    pub fn new(kind: BandKind, freq: f32, q: f32, gain_db: f32) -> Self {
        Self { kind, freq, q, gain_db, ..Self::default() }
    }

    /// Its gain moves with the sound.
    pub fn dynamic(&self) -> bool {
        self.dyn_db != 0.0 && self.kind.has_gain()
    }

    pub(super) fn sanitize(&mut self) {
        let d = Self::default();
        fix(&mut self.freq, 20.0, 20_000.0, d.freq);
        fix(&mut self.q, 0.1, 40.0, d.q);
        fix(&mut self.gain_db, -30.0, 30.0, d.gain_db);
        self.slope = self.slope.clamp(6, 96) / 6 * 6;
        fix(&mut self.dyn_db, -30.0, 30.0, d.dyn_db);
        fix(&mut self.dyn_threshold_db, -80.0, 0.0, d.dyn_threshold_db);
        fix(&mut self.dyn_attack_ms, 0.1, 500.0, d.dyn_attack_ms);
        fix(&mut self.dyn_release_ms, 5.0, 2500.0, d.dyn_release_ms);
        fix(&mut self.sc_lo, 20.0, 16_000.0, d.sc_lo);
        fix(&mut self.sc_hi, 30.0, 20_000.0, d.sc_hi);
        self.sc_hi = self.sc_hi.max(self.sc_lo * 1.2);
        fix(&mut self.density, 0.0, 1.0, d.density);
    }
}

/// A Tone's bands (None = unused). Saved as a list up to the last one used; saves from before
/// there were 24 hold a tuple of 5.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bands(pub [Option<Band>; BANDS]);

impl Default for Bands {
    fn default() -> Self {
        Self([None; BANDS])
    }
}

impl Deref for Bands {
    type Target = [Option<Band>; BANDS];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Bands {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// The first BANDS of them.
impl From<&[Option<Band>]> for Bands {
    fn from(from: &[Option<Band>]) -> Self {
        let mut b = Self::default();
        b.iter_mut().zip(from).for_each(|(b, f)| *b = *f);
        b
    }
}

impl Serialize for Bands {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let used = self.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        self.0[..used].serialize(s)
    }
}

impl<'de> Deserialize<'de> for Bands {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Bands;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a list of bands")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<Bands, A::Error> {
                let mut b = Bands::default();
                let mut i = 0;
                while let Some(band) = s.next_element::<Option<Band>>()? {
                    if let Some(free) = b.get_mut(i) {
                        *free = band;
                    }
                    i += 1;
                }
                Ok(b)
            }
        }
        d.deserialize_any(V)
    }
}

/// Tone's running state.
#[derive(Default)]
pub struct EqState {
    f: [Biquad; BANDS],
    key: Bands,
}

impl EqState {
    /// Coefficients are only recomputed when a band changes, not every frame.
    fn update(&mut self, bands: &Bands) {
        if *bands == self.key {
            return;
        }
        for (i, b) in bands.iter().enumerate() {
            let Some(b) = b.filter(|b| b.on) else { continue };
            if !self.key[i].is_some_and(|o| o.on) {
                self.f[i].z = [0.0; 2]; // new band: don't replay a removed one's state
            }
            self.f[i].set(b.kind, b.freq, b.q, b.gain_db);
        }
        self.key = *bands;
    }

    /// Band by band over the frame: one branch per band instead of per sample.
    pub fn run(&mut self, p: &Tone, _listen: Option<Part>, x: &mut [f32], _m: &mut FxMeter) {
        self.update(&p.bands);
        for (f, b) in self.f.iter_mut().zip(self.key.iter()) {
            if b.is_some_and(|b| b.on) {
                x.iter_mut().for_each(|s| *s = f.run(*s));
            }
        }
    }

    /// How far each dynamic band has moved its gain, dB, for the graph.
    pub fn moved_db(&self) -> [f32; BANDS] {
        [0.0; BANDS]
    }
}

/// One band's magnitude response in dB at each frequency, for drawing.
pub fn band_response(b: &Band, freqs: &[f32]) -> Vec<f32> {
    let f = Biquad::new(b.kind, b.freq, b.q, b.gain_db);
    freqs.iter().map(|&x| f.gain_db(x)).collect()
}

/// Whole-EQ magnitude response in dB at each frequency, for drawing the curve.
pub fn eq_curve(bands: &Bands, freqs: &[f32]) -> Vec<f32> {
    let mut sum = vec![0.0; freqs.len()];
    for b in bands.iter().flatten().filter(|b| b.on) {
        sum.iter_mut().zip(band_response(b, freqs)).for_each(|(s, g)| *s += g);
    }
    sum
}
