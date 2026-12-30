//! What the chain hears: spectra, pitch, and the sounds it has learned.

use super::filter::Biquad;
use super::math::log2;
use super::{BandKind, FRAME, MATCH_BARS, Meters, NB, SPEC_BINS, SPEC_LO, SPEC_SPAN, SR, Spec, band_edge};
use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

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
    hist: [f32; YIN_N],
    /// The last frame's costs per period (0 = repeats exactly, 1 = not at all), up to its first
    /// dip and at least to `upto`, and that dip.
    pub(super) costs: Costs,
    pub(super) dip: Option<usize>,
    pub(super) upto: usize,
    /// Listens between 300 Hz and 3 kHz only, where a voice stands out of a room's noise.
    pub(super) narrow: bool,
    band: [Biquad; 2],
    last_f0: Option<f32>,
    streak: u32,
    miss: u32,
    latched: bool,
}

impl Default for Pitch {
    fn default() -> Self {
        // the filters run on 16 kHz sound, so for them everything is three times as high
        let band = [Biquad::new(BandKind::LowCut, 3.0 * 300.0, 0.71, 0.0), Biquad::new(BandKind::HighCut, 3.0 * 3000.0, 0.71, 0.0)];
        Self { hist: [0.0; YIN_N], costs: [1.0; YIN_TMAX + 1], dip: None, upto: 0, narrow: false, band, last_f0: None, streak: 0, miss: 0, latched: false }
    }
}

impl Pitch {
    pub fn push(&mut self, x: &[f32]) -> Option<f32> {
        // ponytail: 3-sample boxcar decimation; its aliasing doesn't matter for picking a period.
        self.hist.copy_within(FRAME / 3.., 0);
        let new = &mut self.hist[YIN_N - FRAME / 3..];
        new.iter_mut().zip(x.as_chunks::<3>().0).for_each(|(h, c)| *h = (c[0] + c[1] + c[2]) / 3.0);
        if self.narrow {
            let [lo, hi] = &mut self.band;
            new.iter_mut().for_each(|h| *h = hi.run(lo.run(*h)));
        }
        self.dip = yin(&self.hist, self.upto, &mut self.costs);
        self.dip.map(|t| 16_000.0 / t as f32)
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

const YIN_W: usize = 320;
pub(super) const YIN_TMIN: usize = 16;
pub(super) const YIN_TMAX: usize = 228;
const YIN_N: usize = YIN_W + YIN_TMAX;
type Costs = [f32; YIN_TMAX + 1];

/// The period in samples (16..=228) or None if the window isn't periodic. `costs` gets what each
/// period costs, as far as it had to look and at least to `upto`.
fn yin(x: &[f32; YIN_N], upto: usize, costs: &mut Costs) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: this CPU has AVX2, checked just above.
        return unsafe { yin_avx2(x, upto, costs) };
    }
    yin_any(x, upto, costs)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn yin_avx2(x: &[f32; YIN_N], upto: usize, costs: &mut Costs) -> Option<usize> {
    yin_any(x, upto, costs)
}

#[inline(always)]
fn yin_any(x: &[f32; YIN_N], upto: usize, costs: &mut Costs) -> Option<usize> {
    const THRESH: f32 = 0.15;
    // Period by period, only as far as the first dip under the threshold and down to its bottom.
    let (mut sum, mut last, mut dip, mut found) = (0.0, 1.0, false, None);
    for tau in 1..=YIN_TMAX {
        // Sixteen sums side by side, so the compiler can use the widest registers there are.
        let mut acc = [0.0f32; 16];
        for (a, b) in x[..YIN_W].as_chunks::<16>().0.iter().zip(x[tau..tau + YIN_W].as_chunks::<16>().0) {
            for i in 0..16 {
                acc[i] += (a[i] - b[i]) * (a[i] - b[i]);
            }
        }
        let d = acc.iter().sum::<f32>();
        sum += d;
        let cmnd = if sum > 0.0 { d * tau as f32 / sum } else { 1.0 };
        costs[tau] = cmnd;
        if dip && cmnd >= last && found.is_none() {
            found = Some(tau - 1);
        }
        if found.is_some() && tau >= upto {
            return found;
        }
        dip |= tau >= YIN_TMIN && cmnd < THRESH;
        last = cmnd;
    }
    found.or(dip.then_some(YIN_TMAX))
}

const NFFT: usize = 2048;

/// Rolling Hann FFT, 2048 points (43 ms) in the chain. Bin powers are scaled so a full-scale
/// sine reads 0 dB.
pub struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    hist: Vec<f32>,
    win: Vec<f32>,
    buf: Vec<f32>,
    spec: Vec<Complex<f32>>,
    power: Vec<f32>,
    /// The bins of the NB feature bands and of the SPEC_BINS display bins.
    bands: Vec<Range<usize>>,
    bars: Vec<Range<usize>>,
}

impl Analyzer {
    pub fn new() -> Self {
        Self::sized(NFFT)
    }

    /// Over the last `n` samples: more of them tell closer frequencies apart, but follow the
    /// sound more slowly.
    pub fn sized(n: usize) -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(n);
        let win = (0..n)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())
            .collect();
        let spec = fft.make_output_vec();
        let bins = |lo: f32, hi: f32| {
            let df = SR / n as f32;
            let a = ((lo / df) as usize).min(n / 2);
            a..((hi / df).ceil() as usize).clamp(a + 1, n / 2 + 1)
        };
        let bar = |i: usize| SPEC_LO * SPEC_SPAN.powf(i as f32 / SPEC_BINS as f32);
        Self {
            power: vec![0.0; spec.len()],
            spec,
            buf: fft.make_input_vec(),
            fft,
            hist: vec![0.0; n],
            win,
            bands: (0..NB).map(|i| bins(band_edge(i), band_edge(i + 1))).collect(),
            bars: (0..SPEC_BINS).map(|i| bins(bar(i), bar(i + 1))).collect(),
        }
    }

    /// Keeps the sound for the next `run`, which may be frames away.
    pub fn push(&mut self, x: &[f32]) {
        self.hist.copy_within(x.len().., 0);
        let old = self.hist.len() - x.len();
        self.hist[old..].copy_from_slice(x);
    }

    /// Takes the last samples from a scope instead.
    pub fn load(&mut self, scope: &Scope, side: Side) {
        scope.read(side, &mut self.hist);
    }

    /// The spectrum of the samples it has, for `features`, `display` and `level`.
    pub fn run(&mut self) {
        for ((b, h), w) in self.buf.iter_mut().zip(&self.hist).zip(&self.win) {
            *b = h * w;
        }
        self.fft.process(&mut self.buf, &mut self.spec).expect("fft sizes are fixed");
        let norm = 16.0 / (self.hist.len() * self.hist.len()) as f32;
        for (p, c) in self.power.iter_mut().zip(&self.spec) {
            *p = c.norm_sqr() * norm;
        }
    }

    /// The loudest level from `lo` to `hi` Hz, in dB. A smooth curve runs between the bins, so a
    /// picture that zooms in closer than they are apart shows no steps.
    pub fn level(&self, lo: f32, hi: f32) -> f32 {
        let last = self.power.len() - 1;
        let db = |i: isize| 3.0103 * log2(self.power[i.unsigned_abs().min(last)] + 1e-12);
        let between = |x: f32| {
            let (i, t) = (x as isize, x.fract());
            let [a, b, c, d] = [db(i - 1), db(i), db(i + 1), db(i + 2)];
            b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
        };
        let bin = |f: f32| (f * self.hist.len() as f32 / SR).clamp(0.0, last as f32);
        let (a, b) = (bin(lo), bin(hi));
        (a.ceil() as isize..=b as isize).fold(between(a).max(between(b)), |m, i| m.max(db(i)))
    }

    /// All the sound from `lo` to `hi` Hz together, in dB.
    pub fn total(&self, lo: f32, hi: f32) -> f32 {
        let edge = |f: f32| (f * self.hist.len() as f32 / SR + 0.5).clamp(0.0, self.power.len() as f32);
        let (a, b) = (edge(lo), edge(hi));
        let inside = |(i, p): (usize, &f32)| p * (b.min(i as f32 + 1.0) - a.max(i as f32)).max(0.0);
        let from = a as usize;
        10.0 * (self.power.iter().enumerate().take(b.ceil() as usize).skip(from).map(inside).sum::<f32>() + 1e-12).log10()
    }

    /// How many samples it looks at.
    pub fn size(&self) -> usize {
        self.hist.len()
    }

    /// Classifier features: mean log power in 16 log-spaced bands, 100 Hz..12 kHz.
    pub fn features(&self) -> [f32; NB] {
        std::array::from_fn(|i| {
            let bins = &self.power[self.bands[i].clone()];
            10.0 * (bins.iter().sum::<f32>() / bins.len() as f32 + 1e-12).log10()
        })
    }

    /// Updates a peak-hold display spectrum that falls at 60 dB/s.
    pub fn display(&self, spec: &mut Spec) {
        for (v, bins) in spec.0.iter_mut().zip(&self.bars) {
            let peak = self.power[bins.clone()].iter().fold(0.0f32, |m, &p| m.max(p));
            *v = (3.0103 * log2(peak + 1e-12)).max(*v - 0.6);
        }
    }
}

/// Before or after the effect.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    In,
    Out,
}

/// The last third of a second going into and coming out of the effect whose panel is open. The
/// audio thread only writes the samples down; the window works out the spectrum it draws from
/// them, as fine as it likes. No lock: a reader takes the newest samples, far from where the
/// next ones land.
pub struct Scope {
    /// Samples written so far, on both sides.
    pos: AtomicUsize,
    ring: [Box<[AtomicU32]>; 2],
}

/// Twice the longest spectrum, so the writer has 170 ms to go before it reaches a reader.
const RING: usize = 16_384;

impl Default for Scope {
    fn default() -> Self {
        Self { pos: AtomicUsize::new(0), ring: std::array::from_fn(|_| (0..RING).map(|_| AtomicU32::new(0)).collect()) }
    }
}

impl Scope {
    pub fn push(&self, before: &[f32], after: &[f32]) {
        let pos = self.pos.load(Ordering::Relaxed);
        for (ring, x) in self.ring.iter().zip([before, after]) {
            for (i, s) in x.iter().enumerate() {
                ring[(pos + i) % RING].store(s.to_bits(), Ordering::Relaxed);
            }
        }
        self.pos.store(pos + before.len(), Ordering::Release);
    }

    /// How many samples have gone by.
    pub fn heard(&self) -> usize {
        self.pos.load(Ordering::Acquire)
    }

    /// The newest samples, oldest first; at most 8192.
    pub fn read(&self, side: Side, out: &mut [f32]) {
        let from = self.pos.load(Ordering::Acquire) + RING - out.len();
        for (i, o) in out.iter_mut().enumerate() {
            *o = f32::from_bits(self.ring[side as usize][(from + i) % RING].load(Ordering::Relaxed));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// As the paper has it, every period worked out: what `yin` has to agree with.
    fn plain(x: &[f32; YIN_N]) -> Option<usize> {
        let (mut cmnd, mut sum) = ([1.0f32; YIN_TMAX + 1], 0.0);
        for tau in 1..=YIN_TMAX {
            let d: f32 = (0..YIN_W).map(|j| (x[j] - x[j + tau]).powi(2)).sum();
            sum += d;
            if sum > 0.0 {
                cmnd[tau] = d * tau as f32 / sum;
            }
        }
        let mut tau = (16..=YIN_TMAX).find(|&t| cmnd[t] < 0.15)?;
        while tau < YIN_TMAX && cmnd[tau + 1] < cmnd[tau] {
            tau += 1;
        }
        Some(tau)
    }

    #[test]
    fn fast_yin_agrees_with_the_plain_one() {
        let (mut seed, mut voiced) = (1u32, 0);
        for n in 0..3000 {
            let mut rnd = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1u32 << 24) as f32
            };
            let (f, noise, h2) = (60.0 * 20f32.powf(rnd()), rnd() * 0.4, rnd());
            let x: [f32; YIN_N] = std::array::from_fn(|i| {
                let t = std::f32::consts::TAU * f * i as f32 / 16_000.0;
                t.sin() + h2 * (2.0 * t).sin() + noise * (rnd() - 0.5)
            });
            let want = plain(&x);
            voiced += want.is_some() as u32;
            assert_eq!(yin(&x, n % 300, &mut [0.0; YIN_TMAX + 1]), want, "case {n}: {f} Hz");
        }
        assert!((1000..3000).contains(&voiced), "{voiced} voiced: the cases don't cover both");
        assert_eq!(yin(&[0.0; YIN_N], 0, &mut [0.0; YIN_TMAX + 1]), None);
    }

    #[test]
    fn a_scope_tells_low_notes_apart_and_reads_true_levels() {
        let scope = Scope::default();
        let tone = |f: f32, db: f32, n: usize| (std::f32::consts::TAU * f * n as f32 / SR).sin() * 10f32.powf(db / 20.0);
        for k in 0..60 {
            let before: [f32; FRAME] = std::array::from_fn(|i| tone(60.0, -20.0, k * FRAME + i) + tone(90.0, -20.0, k * FRAME + i));
            scope.push(&before, &before.map(|s| s * 0.5));
        }
        let mut an = Analyzer::sized(8192);
        let mut at = |side, f: f32| {
            an.load(&scope, side);
            an.run();
            an.level(f, f)
        };
        let (a, gap, b) = (at(Side::In, 60.0), at(Side::In, 75.0), at(Side::In, 90.0));
        assert!((a + 20.0).abs() < 1.5 && (b + 20.0).abs() < 1.5, "60 Hz {a:.1} dB, 90 Hz {b:.1} dB");
        assert!(gap < a - 10.0, "75 Hz {gap:.1} dB");
        assert!((at(Side::Out, 60.0) - a + 6.02).abs() < 0.05);
        assert!(at(Side::In, 5000.0) < -90.0);
    }
}
