//! What the chain hears: spectra, pitch, and the sounds it has learned.

use super::{FRAME, MATCH_BARS, Meters, NB, SPEC_BINS, SPEC_LO, SPEC_SPAN, SR, Spec, band_edge};
use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Kind {
    Noise,
    Keep,
}

/// Diagonal-Gaussian model of one learned sound's spectral shape (log band energies minus
/// their mean, so the same sound louder or quieter still matches), plus how quiet it gets.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub mean: [f32; NB],
    pub var: [f32; NB],
    /// Frames quieter than this (band level in dB, before input gain, so turning the gain up
    /// or down doesn't move it) aren't this sound: the room around it. None for profiles from
    /// before 0.6.2, which learned the room too and so matched everything.
    #[serde(default)]
    pub floor_raw_db: Option<f32>,
    /// 0.6.2 to 0.8: the same floor after input gain. Read once, turned into `floor_raw_db`.
    #[serde(default, skip_serializing)]
    pub floor_db: Option<f32>,
}

/// A frame's spectral shape and level. Bands over 40 dB under its loudest one count as empty
/// and sit at that floor: how empty they are is just noise. The level is the bands' mean and
/// the shape is each band minus it.
fn shape(f: &[f32; NB]) -> ([f32; NB], f32) {
    let top = f.iter().fold(f32::MIN, |a, &b| a.max(b));
    let g: [f32; NB] = std::array::from_fn(|i| f[i].max(top - 40.0));
    let level = g.iter().sum::<f32>() / NB as f32;
    (std::array::from_fn(|i| g[i] - level), level)
}

impl Profile {
    /// Mean squared z-score of the frame's shape: ~1 for a typical frame of this sound, large
    /// for others, INFINITY when it's quieter than the sound ever was. `gain_db` is the input
    /// gain the frame went through.
    fn dist(&self, f: &[f32; NB], gain_db: f32) -> f32 {
        let (s, level) = shape(f);
        match self.floor_raw_db {
            Some(floor) if level - gain_db >= floor => (0..NB).map(|i| (s[i] - self.mean[i]).powi(2) / self.var[i]).sum::<f32>() / NB as f32,
            _ => f32::INFINITY,
        }
    }

    /// Learned before 0.6.2: it never matches, and the app asks for it to be learned again.
    pub fn outdated(&self) -> bool {
        self.floor_raw_db.is_none()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct NoiseProfile {
    pub name: String,
    pub enabled: bool,
    pub profile: Profile,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    pub noises: Vec<NoiseProfile>,
    pub keep: Option<Profile>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Match {
    Noise(usize),
    Keep,
}

impl Profiles {
    /// Floors saved by 0.6.2 to 0.8 were after input gain; they become floors before it,
    /// taking `gain_db` (the gain in the same save) as the gain they were learned at.
    pub fn migrate_floors(&mut self, gain_db: f32) {
        for p in self.noises.iter_mut().map(|n| &mut n.profile).chain(self.keep.as_mut()) {
            if let Some(floor) = p.floor_db.take()
                && p.floor_raw_db.is_none()
            {
                p.floor_raw_db = Some(floor - gain_db);
            }
        }
    }

    // ponytail: nearest-centroid classifier; swap for a small trained net if it misfires a lot.
    /// Also writes each sound's distance into `m` for the match bars (INFINITY = off or none).
    pub fn classify(&self, f: &[f32; NB], gain_db: f32, max_dist: f32, m: &mut Meters) -> Option<Match> {
        m.match_dist = [f32::INFINITY; MATCH_BARS];
        let mut noise = None::<(usize, f32)>;
        for (i, n) in self.noises.iter().enumerate().filter(|(_, n)| n.enabled) {
            let d = n.profile.dist(f, gain_db);
            if let Some(slot) = m.match_dist.get_mut(i) {
                *slot = d;
            }
            if d < max_dist && noise.is_none_or(|(_, best)| d < best) {
                noise = Some((i, d));
            }
        }
        m.keep_dist = self.keep.as_ref().map_or(f32::INFINITY, |p| p.dist(f, gain_db));
        let keep = Some(m.keep_dist).filter(|&d| d < max_dist);
        match (noise, keep) {
            (Some((i, dn)), Some(dk)) => Some(if dk <= dn { Match::Keep } else { Match::Noise(i) }),
            (Some((i, _)), None) => Some(Match::Noise(i)),
            (None, Some(_)) => Some(Match::Keep),
            (None, None) => None,
        }
    }
}

/// YIN pitch detector on a 40 ms history decimated to 16 kHz, plus a note tracker.
pub struct Pitch {
    hist: Vec<f32>,
    last_f0: Option<f32>,
    streak: u32,
    miss: u32,
    latched: bool,
}

impl Default for Pitch {
    fn default() -> Self {
        Self { hist: vec![0.0; 640], last_f0: None, streak: 0, miss: 0, latched: false }
    }
}

impl Pitch {
    pub fn push(&mut self, x: &[f32]) -> Option<f32> {
        // ponytail: 3-sample boxcar decimation; its aliasing doesn't matter for picking a period.
        self.hist.drain(..FRAME / 3);
        self.hist.extend(x.chunks_exact(3).map(|c| (c[0] + c[1] + c[2]) / 3.0));
        yin(&self.hist, 16_000.0)
    }

    /// A held note counts as singing once it has lasted 30 ms and RNNoise called it voice at
    /// least once since it started. That latch is what keeps fan hum and whine from passing:
    /// they are pitched too, but never start out as voice.
    pub fn track(&mut self, f0: Option<f32>, voice: bool) -> bool {
        match f0 {
            Some(f) => {
                // Octave jumps are YIN errors, not a new note.
                let same_note = self.last_f0.is_some_and(|l| {
                    let r = f / l;
                    [0.5, 1.0, 2.0].iter().any(|m| (r / m - 1.0).abs() < 0.12)
                });
                if !same_note {
                    self.streak = 0;
                    self.latched = false;
                }
                self.last_f0 = Some(f);
                self.miss = 0;
                self.streak += 1;
            }
            None => {
                self.miss += 1;
                if self.miss > 5 {
                    self.last_f0 = None;
                    self.streak = 0;
                    self.latched = false;
                }
            }
        }
        if voice && self.last_f0.is_some() {
            self.latched = true;
        }
        self.singing()
    }

    pub fn singing(&self) -> bool {
        self.miss == 0 && self.streak >= 3 && self.latched
    }
}

/// Returns the fundamental in Hz (70..1000) or None if the window isn't periodic.
pub fn yin(x: &[f32], sr: f32) -> Option<f32> {
    const W: usize = 320;
    const TMIN: usize = 16;
    const TMAX: usize = 228;
    const THRESH: f32 = 0.15;
    let x = &x[x.len() - (W + TMAX)..];
    let mut cmnd = [1.0f32; TMAX + 1];
    let mut sum = 0.0;
    for tau in 1..=TMAX {
        let d: f32 = (0..W).map(|j| (x[j] - x[j + tau]).powi(2)).sum();
        sum += d;
        if sum > 0.0 {
            cmnd[tau] = d * tau as f32 / sum;
        }
    }
    let mut tau = (TMIN..=TMAX).find(|&t| cmnd[t] < THRESH)?;
    while tau < TMAX && cmnd[tau + 1] < cmnd[tau] {
        tau += 1;
    }
    Some(sr / tau as f32)
}

const NFFT: usize = 2048;

/// Rolling 2048-point (43 ms) Hann FFT. Bin powers are scaled so a full-scale sine reads 0 dB.
pub struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    hist: Vec<f32>,
    win: Vec<f32>,
    buf: Vec<f32>,
    spec: Vec<Complex<f32>>,
    power: Vec<f32>,
}

impl Analyzer {
    pub fn new() -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(NFFT);
        let win = (0..NFFT)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / NFFT as f32).cos())
            .collect();
        let spec = fft.make_output_vec();
        Self { power: vec![0.0; spec.len()], spec, buf: fft.make_input_vec(), fft, hist: vec![0.0; NFFT], win }
    }

    pub fn push(&mut self, x: &[f32]) {
        self.hist.drain(..x.len());
        self.hist.extend_from_slice(x);
        for i in 0..NFFT {
            self.buf[i] = self.hist[i] * self.win[i];
        }
        self.fft.process(&mut self.buf, &mut self.spec).expect("fft sizes are fixed");
        let norm = (NFFT as f32 / 4.0).powi(2);
        for (p, c) in self.power.iter_mut().zip(&self.spec) {
            *p = c.norm_sqr() / norm;
        }
    }

    /// Mean (or peak) bin power between two frequencies, in dB.
    fn band_db(&self, lo: f32, hi: f32, peak: bool) -> f32 {
        let df = SR / NFFT as f32;
        let a = ((lo / df) as usize).min(self.power.len() - 1);
        let b = ((hi / df).ceil() as usize).clamp(a + 1, self.power.len());
        let bins = &self.power[a..b];
        let v = if peak {
            bins.iter().fold(0.0f32, |m, &p| m.max(p))
        } else {
            bins.iter().sum::<f32>() / bins.len() as f32
        };
        10.0 * (v + 1e-12).log10()
    }

    /// Classifier features: mean log power in 16 log-spaced bands, 100 Hz..12 kHz.
    pub fn features(&self) -> [f32; NB] {
        std::array::from_fn(|i| self.band_db(band_edge(i), band_edge(i + 1), false))
    }

    /// Updates a peak-hold display spectrum that falls at 60 dB/s.
    pub fn display(&self, spec: &mut Spec) {
        for (i, v) in spec.0.iter_mut().enumerate() {
            let lo = SPEC_LO * SPEC_SPAN.powf(i as f32 / SPEC_BINS as f32);
            let hi = SPEC_LO * SPEC_SPAN.powf((i + 1) as f32 / SPEC_BINS as f32);
            *v = self.band_db(lo, hi, true).max(*v - 0.6);
        }
    }
}

pub struct Learner {
    pub kind: Kind,
    total: u32,
    pub left: u32,
    /// Every frame's band levels, kept so the quiet room around the sound can be left out at
    /// the end. Allocated here, on the GUI thread.
    frames: Vec<[f32; NB]>,
    /// Input gain while learning, so the profile's floor is stored before it.
    gain_db: f32,
}

impl Learner {
    pub fn new(kind: Kind, seconds: f32, gain_db: f32) -> Self {
        let n = (seconds * 100.0) as u32;
        Self { kind, total: n, left: n, frames: Vec::with_capacity(n as usize), gain_db }
    }

    pub fn add(&mut self, f: &[f32; NB]) {
        self.left = self.left.saturating_sub(1);
        self.frames.push(*f);
    }

    pub fn progress(&self) -> f32 {
        1.0 - self.left as f32 / self.total as f32
    }

    /// The learned profile, or why there's none, in words for the app to show.
    pub fn finish(&self) -> Result<Profile, &'static str> {
        const QUIET: &str = "That clip was too quiet, nothing saved.";
        const SHORT: &str = "That sound was too short to learn. Keep it going, or make it a few times over.";
        let pct = |mut v: Vec<f32>, q: f32| {
            v.sort_by(f32::total_cmp);
            v[((v.len() - 1) as f32 * q) as usize]
        };
        let frames: Vec<([f32; NB], f32)> = self.frames.iter().map(shape).collect();
        if frames.is_empty() {
            return Err(QUIET);
        }
        // The sound is the louder half between the room (quietest 10%) and its loud parts. A
        // steady sound like a fan has no quiet part, so all of it counts. Its loud parts are
        // the loudest 1%, so a single bark or clap of 0.2 s still stands out from the room.
        let levels = || frames.iter().map(|f| f.1).collect::<Vec<f32>>();
        let (lo, hi, top) = (pct(levels(), 0.1), pct(levels(), 0.99), pct(levels(), 1.0));
        if hi - lo < 10.0 && top - lo >= 10.0 {
            // Under 1% of the clip: learning it would learn the room.
            return Err(SHORT);
        }
        let cut = if hi - lo < 10.0 { f32::NEG_INFINITY } else { (lo + hi) / 2.0 };
        // Below -110 dB is digital silence, which teaches nothing.
        let kept: Vec<&([f32; NB], f32)> = frames.iter().filter(|f| f.1 >= cut && f.1 > -110.0).collect();
        if kept.len() < 20 {
            return Err(if cut.is_finite() { SHORT } else { QUIET });
        }
        let n = kept.len() as f32;
        let mean: [f32; NB] = std::array::from_fn(|i| kept.iter().map(|f| f.0[i]).sum::<f32>() / n);
        // 4 dB^2 floor so a perfectly steady hum doesn't make the match razor thin.
        let var = std::array::from_fn(|i| (kept.iter().map(|f| (f.0[i] - mean[i]).powi(2)).sum::<f32>() / n).max(4.0));
        // 6 dB under its quietest tenth, so it still matches as it fades, but never down in the
        // room it was left out of.
        let floor = (pct(kept.iter().map(|f| f.1).collect(), 0.1) - 6.0).max(cut);
        Ok(Profile { mean, var, floor_raw_db: Some(floor - self.gain_db), floor_db: None })
    }
}
