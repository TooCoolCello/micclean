//! RNNoise (Valin, Mozilla and Xiph, BSD-3), the 2018 model, in the least work it takes: 48 kHz mono,
//! 480 samples in, 480 out, 480 samples of delay. Follows nnnoiseless 0.5 step by step, on whole
//! vectors, and is open before the last step: the caller gets both spectra and can change the one
//! the sound is made from.
//!
//! The weights, assets/rnnoise.bin, are nnnoiseless's own file.

use crate::dfn::simd::*;
use crate::dfn::{Al, Set, nearest, sigmoid, tanh, total};
use fft::Fft;
use pitch::Pitch;
use realfft::num_complex::Complex32;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

mod fft;
mod pitch;
#[cfg(test)]
mod tests;

const HOP: usize = 480;
const BINS: usize = HOP + 1;
/// How far the pitch search looks back.
const HISTORY: usize = 1728;
const BANDS: usize = 22;
/// The bands' centers, in 4 bins (200 Hz). Each bin counts for the two bands it's between.
const CENTER: [usize; BANDS] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 34, 40, 48, 60, 78, 100];
/// Bins from here on (20 kHz) are in no band and come out silent.
const HEARD: usize = 4 * CENTER[BANDS - 1];
const FEATURES: usize = 42;
/// Its high-pass: y = x + m0, m0 = m1 - 2x - HIGH[0] y, m1 = x - HIGH[1] y, with the rounding of the
/// original's f32.
const HIGH: [f64; 2] = [-1.99599f32 as f64, 0.996f32 as f64];
/// RNNoise counts in 16-bit steps.
const FULL: f32 = 32768.0;
/// From its spectra to those `shape` gets, which are half as high.
const OPEN: f32 = 0.5 / FULL;

/// A number per band, zeros up to whole vectors.
type Bands = [f32; 32];
/// Real and imaginary parts of the bins, and room up to whole vectors.
type Spec = [[f32; 496]; 2];

/// Hands out the parts of the weights file in order.
struct File(&'static [u8]);

impl File {
    fn next(&mut self, n: usize) -> &'static [u8] {
        let (now, later) = self.0.split_at(n);
        self.0 = later;
        now
    }
    /// Each layer starts with its inputs, its outputs and its curve (0 tanh, 1 sigmoid, 2 ReLU).
    fn layer(&mut self, shape: [usize; 3]) {
        assert_eq!(self.next(3), shape.map(|v| v as u8));
    }
    fn bias(&mut self, rows: usize) -> Vec<f32> {
        let mut bias: Vec<f32> = self.next(rows).iter().map(|b| *b as i8 as f32 / 256.0).collect();
        bias.resize(rows.next_multiple_of(32), 0.0);
        bias
    }
}

/// Weights as `Simd::bytes` takes them, the rows filled up to whole 32s with zeros: 64 rows with all
/// the inputs, the next 64, and at the end maybe 32.
struct Mat {
    /// Two inputs' for 32 rows each.
    w: Vec<Al<[u8; 64]>>,
    /// Of 32 rows.
    blocks: usize,
}

impl Mat {
    /// Column by column in the file, which has `stride` rows of which this takes `rows`.
    fn new(file: &[u8], stride: usize, rows: std::ops::Range<usize>) -> Self {
        let (mut w, blocks) = (vec![], rows.len().div_ceil(32));
        for two in (0..blocks).step_by(2) {
            for pair in file.chunks_exact(2 * stride) {
                for b in two..(two + 2).min(blocks) {
                    let mut bytes = Al([128; 64]);
                    for (r, row) in rows.clone().skip(32 * b).take(32).enumerate() {
                        bytes.0[byte(r)] ^= pair[row];
                        bytes.0[byte(r) + 2] ^= pair[stride + row];
                    }
                    w.push(bytes);
                }
            }
        }
        Mat { w, blocks }
    }

    /// y += x * w. The inputs go through 16 bits, as steps of the largest one.
    #[inline(always)]
    fn add<S: Simd>(&self, x: &[f32], y: &mut [f32]) {
        let top = x.iter().fold(0, |m, v| m.max(v.to_bits() as i32 & i32::MAX));
        let step = f32::from_bits(top as u32).max(1e-20) / 32767.0;
        let mut q = [[0i16; 2]; 57];
        for (q, x) in q.as_flattened_mut().iter_mut().zip(x) {
            *q = nearest(x / step) as i16;
        }
        let q = &q[..x.len() / 2];
        // 114 inputs of 32767 times 255 at most: an i32 holds twice that
        let start = -128 * q.as_flattened().iter().map(|q| *q as i32).sum::<i32>();
        let step = S::splat(step / 256.0);
        for (w, y) in self.w.chunks(2 * q.len()).zip(y[..32 * self.blocks].chunks_mut(64)) {
            let mut sums = Al([[0; 32]; 2]);
            if y.len() == 64 {
                S::bytes(w.as_chunks::<2>().0, q, start, &mut sums.0);
            } else {
                S::bytes(w.as_chunks::<1>().0, q, start, sums.0.first_chunk_mut::<1>().unwrap());
            }
            for i in (0..y.len()).step_by(S::N) {
                S::store(S::fma(S::load_i32(&sums.0.as_flattened()[i..]), step, S::load(&y[i..])), &mut y[i..]);
            }
        }
    }
}

/// A plain layer, its curve left to the caller.
struct Dense(Mat, Vec<f32>);

impl Dense {
    fn new(file: &mut File, inputs: usize, n: usize, curve: usize) -> Self {
        file.layer([inputs, n, curve]);
        Dense(Mat::new(file.next(inputs * n), n, 0..n), file.bias(n))
    }
    #[inline(always)]
    fn run<S: Simd>(&self, x: &[f32], y: &mut Bands) {
        let y = &mut y[..self.1.len()];
        y.copy_from_slice(&self.1);
        self.0.add::<S>(x, y);
    }
}

struct Gru {
    n: usize,
    /// From the input to the update gate, the reset gate and the new state, `n` rows each.
    x: Mat,
    /// From the old state to the two gates.
    old: Mat,
    /// From what the reset gate leaves of it to the new state.
    kept: Mat,
    bias: Vec<f32>,
}

impl Gru {
    fn new(file: &mut File, inputs: usize, n: usize) -> Self {
        file.layer([inputs, n, 2]);
        let (x, h) = (file.next(3 * n * inputs), file.next(3 * n * n));
        Gru { n, x: Mat::new(x, 3 * n, 0..3 * n), old: Mat::new(h, 3 * n, 0..2 * n), kept: Mat::new(h, 3 * n, 2 * n..3 * n), bias: file.bias(3 * n) }
    }
    /// `h` is the state, with room up to whole 16s.
    #[inline(always)]
    fn run<S: Simd>(&self, x: &[f32], h: &mut [f32]) {
        let n = self.n;
        let (mut y, mut kept) = (Al([0.0; 288]), Al([0.0; 96]));
        let y = &mut y.0[..self.bias.len()];
        y.copy_from_slice(&self.bias);
        self.x.add::<S>(x, y);
        self.old.add::<S>(&h[..n], y);
        for i in (0..n).step_by(S::N) {
            S::store(S::mul(sigmoid::<S>(S::load(&y[n + i..])), S::load(&h[i..])), &mut kept.0[i..]);
        }
        self.kept.add::<S>(&kept.0[..n], &mut y[2 * n..]);
        let (one, tiny) = (S::splat(1.0), S::splat(1e-20));
        for i in (0..n).step_by(S::N) {
            let update = sigmoid::<S>(S::load(&y[i..]));
            let new = S::max(S::load(&y[2 * n + i..]), S::splat(0.0));
            let v = S::fma(update, S::load(&h[i..]), S::mul(S::sub(one, update), new));
            // what fades away ends at 0, not in denormals, which are slow
            S::store(S::sub(S::add(v, tiny), tiny), &mut h[i..]);
        }
    }
}

/// What never changes.
struct Tables {
    /// The Vorbis window.
    window: Al<[f32; 2 * HOP]>,
    /// How much of a bin counts for the upper of its two bands.
    upper: Al<[f32; HEARD]>,
    /// e^(-2 pi i k / 960), what turns a 480-point transform into one of 960 real numbers.
    turn: Al<Spec>,
    /// Cosine transform over the bands: what each band adds to every output.
    dct: Al<[Bands; BANDS]>,
    /// What each of 8 samples, then each of the high-pass's 2 numbers, adds to its next 8 outputs
    /// and to those 2 numbers.
    high: [([f64; 8], [f64; 2]); 10],
    dense: Dense,
    vad: Gru,
    noise: Gru,
    denoise: Gru,
    gains: Dense,
    voice: Dense,
}

impl Tables {
    fn new() -> Self {
        let file = &mut File(include_bytes!("../assets/rnnoise.bin"));
        let angle = |k: usize| TAU * k as f64 / (2 * HOP) as f64;
        let mut upper = Al([0.0; HEARD]);
        for c in CENTER.windows(2) {
            let bins = 4 * c[0]..4 * c[1];
            for k in bins.clone() {
                upper.0[k] = (k - bins.start) as f32 / bins.len() as f32;
            }
        }
        let high = std::array::from_fn(|i| {
            let mut m = [(i == 8) as u8 as f64, (i == 9) as u8 as f64];
            let y = std::array::from_fn(|k| {
                let x = (i == k) as u8 as f64;
                let y = x + m[0];
                m = [m[1] - 2.0 * x - HIGH[0] * y, x - HIGH[1] * y];
                y
            });
            (y, m)
        });
        let tables = Tables {
            window: Al(std::array::from_fn(|i| (FRAC_PI_2 * (FRAC_PI_2 * (i as f64 + 0.5) / HOP as f64).sin().powi(2)).sin() as f32)),
            upper,
            turn: Al([std::array::from_fn(|k| angle(k).cos() as f32), std::array::from_fn(|k| -angle(k).sin() as f32)]),
            dct: Al(std::array::from_fn(|j| {
                std::array::from_fn(|i| match i {
                    0 => (1.0 / BANDS as f64).sqrt() as f32,
                    1..BANDS => (((j as f64 + 0.5) * i as f64 * PI / BANDS as f64).cos() * (2.0 / BANDS as f64).sqrt()) as f32,
                    _ => 0.0,
                })
            })),
            high,
            dense: Dense::new(file, FEATURES, 24, 0),
            vad: Gru::new(file, 24, 24),
            noise: Gru::new(file, 24 + 24 + FEATURES, 48),
            denoise: Gru::new(file, 24 + 48 + FEATURES, 96),
            gains: Dense::new(file, 96, BANDS, 1),
            voice: Dense::new(file, 24, 1, 1),
        };
        assert!(file.0.is_empty());
        tables
    }
}

/// Everything it remembers, and room to work in.
#[repr(C, align(64))]
struct State {
    /// The last frame's input and this one's.
    input: [f32; 2 * HOP],
    /// The same high-passed, further back, and in 16-bit steps.
    past: [f32; HISTORY],
    /// This frame's spectrum, and the one of the sound a pitch period earlier.
    now: Spec,
    earlier: Spec,
    /// Their energies per band, and how they correlate.
    energy: [Bands; 2],
    alike: Bands,
    features: [f32; 48],
    /// What the first layer makes of them.
    dense: Bands,
    /// The last 8 frames' cepstra, the newest at `newest`, and how far apart any two are.
    cepstra: [Bands; 8],
    apart: [[f32; 8]; 8],
    /// The GRUs' states.
    vad: [f32; 32],
    noise: [f32; 48],
    denoise: [f32; 96],
    gain: Bands,
    /// The spectra `shape` gets.
    raw: [Complex32; BINS],
    made: [Complex32; BINS],
    /// The half of the last output frame still to come.
    tail: [f32; HOP],
    full: Fft<64>,
    half: Fft<32>,
    /// Real and imaginary parts, before and after the transform.
    time: [[f32; 2 * HOP]; 2],
    freq: [[f32; 2 * HOP + 16]; 2],
    pitch: Pitch,
    high: [f64; 2],
    newest: usize,
    /// Only `voice` ran since the last sound.
    idle: bool,
}

impl State {
    fn new() -> Self {
        State {
            input: [0.0; 2 * HOP],
            past: [0.0; HISTORY],
            now: [[0.0; 496]; 2],
            earlier: [[0.0; 496]; 2],
            energy: [[0.0; 32]; 2],
            alike: [0.0; 32],
            features: [0.0; 48],
            dense: [0.0; 32],
            cepstra: [[0.0; 32]; 8],
            // from itself: further than any
            apart: std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1e15 } else { 0.0 })),
            newest: 7,
            vad: [0.0; 32],
            noise: [0.0; 48],
            denoise: [0.0; 96],
            gain: [0.0; 32],
            raw: [Complex32::ZERO; BINS],
            made: [Complex32::ZERO; BINS],
            tail: [0.0; HOP],
            high: [0.0; 2],
            pitch: Pitch::new(),
            idle: false,
            full: Fft::new(),
            half: Fft::new(),
            time: [[0.0; 2 * HOP]; 2],
            freq: [[0.0; 2 * HOP + 16]; 2],
        }
    }
}

pub struct Rnn {
    /// How much louder than it is the network hears the sound; what comes out keeps its level. Can
    /// change any time.
    pub level: f32,
    set: Set,
    t: Box<Tables>,
    st: Box<State>,
}

impl Rnn {
    /// Takes the best instruction set this CPU has. Not for the audio thread.
    pub fn new() -> Self {
        Self::with(Set::all()[0])
    }

    fn with(set: Set) -> Self {
        Rnn { level: 1.0, set, t: Box::new(Tables::new()), st: Box::new(State::new()) }
    }

    /// Forgets everything it heard.
    pub fn reset(&mut self) {
        *self.st = State::new();
    }

    /// One frame. `shape` gets the spectrum of the input as it came in, the one RNNoise makes of it,
    /// which it may change, and the voice probability; then the sound is made. Both are on the scale of
    /// `Dfn::process`'s, a bin every 50 Hz. RNNoise's has a high-pass in it (3 dB down at 40 Hz)
    /// and nothing over 20 kHz.
    pub fn process(&mut self, x: &[f32; HOP], shape: impl FnOnce(&[Complex32; BINS], &mut [Complex32; BINS], f32), out: &mut [f32; HOP]) -> f32 {
        self.take(x);
        let st = &mut *self.st;
        let first = std::mem::take(&mut st.idle);
        if first {
            (st.noise, st.denoise, st.gain) = ([0.0; 48], [0.0; 96], [0.0; 32]);
        }
        let voice = run(self.set, &self.t, st, Job::Clean(self.level));
        shape(&st.raw, &mut st.made, voice);
        if first {
            // something else made the last sound: what this one fades in over is the input, as much
            // turned down as this one
            let loud = |s: &[Complex32; BINS]| s.iter().map(|c| c.norm_sqr()).sum::<f32>();
            let by = (loud(&st.made) / (loud(&st.raw) + 1e-20)).sqrt().min(1.0);
            for i in 0..HOP {
                st.tail[i] = st.input[i] * self.t.window.0[HOP + i].powi(2) * by;
            }
        }
        run(self.set, &self.t, st, Job::Sound(out));
        voice
    }

    /// Only the voice probability, the one `process` would give, for when something else makes the
    /// sound. The two can take turns: they share what it's made from. The rest of the network starts
    /// afresh in the first `process` after this.
    pub fn voice(&mut self, x: &[f32; HOP]) -> f32 {
        self.take(x);
        self.st.idle = true;
        run(self.set, &self.t, &mut self.st, Job::Listen(self.level))
    }

    fn take(&mut self, x: &[f32; HOP]) {
        self.st.input.copy_within(HOP.., 0);
        for (y, x) in self.st.input[HOP..].iter_mut().zip(x) {
            // a broken driver's NaN would stay in the high-pass for good, and denormals are slow
            *y = if x.is_finite() && x.abs() > 1e-15 { x.clamp(-16.0, 16.0) } else { 0.0 };
        }
    }
}

enum Job<'a> {
    /// At this `Rnn::level`.
    Listen(f32),
    Clean(f32),
    Sound(&'a mut [f32; HOP]),
}

fn run(set: Set, t: &Tables, st: &mut State, job: Job) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx512f,avx512bw,avx512dq,avx512vl,avx512vnni,avx2,fma")]
        fn avx512(t: &Tables, st: &mut State, job: Job) -> f32 {
            work::<Avx512>(t, st, job)
        }
        #[target_feature(enable = "avx2,fma")]
        fn avx2(t: &Tables, st: &mut State, job: Job) -> f32 {
            work::<Avx2>(t, st, job)
        }
        match set {
            // SAFETY: Set::all only lists what the CPU has
            Set::Avx512 => return unsafe { avx512(t, st, job) },
            // SAFETY: same
            Set::Avx2 => return unsafe { avx2(t, st, job) },
            Set::Plain => (),
        }
    }
    #[cfg(target_arch = "aarch64")]
    if set == Set::Neon {
        return work::<Neon>(t, st, job);
    }
    let _ = set;
    work::<Plain>(t, st, job)
}

/// Everything below is inlined into `run`'s functions: that's what compiles it for their
/// instruction sets.
#[inline(always)]
fn work<S: Simd>(t: &Tables, st: &mut State, job: Job) -> f32 {
    let (level, made) = match job {
        Job::Listen(level) => (level, false),
        Job::Clean(level) => (level, true),
        Job::Sound(out) => {
            sound::<S>(t, st, out);
            return 0.0;
        }
    };
    let heard = listen::<S>(t, st, level * level);
    let voice = if heard { probability::<S>(t, st) } else { 0.0 };
    if made {
        if heard {
            clean::<S>(t, st);
        } else {
            as_it_is(st);
        }
        untouched::<S>(t, st);
    }
    voice
}

/// The input's features, its energy taken `louder` times, and the spectra they come from. False when
/// there's as good as nothing to hear.
#[inline(always)]
fn listen<S: Simd>(t: &Tables, st: &mut State, louder: f32) -> bool {
    high_pass(t, st);
    let lag = st.pitch.find::<S>(&st.past, &mut st.half, &mut st.time, &mut st.freq);

    // the newest 960 samples and those `lag` earlier as one complex signal
    let (now, earlier) = (&st.past[HISTORY - 2 * HOP..], &st.past[HISTORY - 2 * HOP - lag..][..2 * HOP]);
    let [re, im] = &mut st.time;
    // by RNNoise's scale, and half: taking the two apart doubles them
    let scale = S::splat(0.5 / HOP as f32);
    for i in (0..2 * HOP).step_by(S::N) {
        let w = S::mul(S::load(&t.window.0[i..]), scale);
        S::store(S::mul(S::load(&now[i..]), w), &mut re[i..]);
        S::store(S::mul(S::load(&earlier[i..]), w), &mut im[i..]);
    }
    let [zr, zi] = &mut st.freq;
    st.full.run::<S>((re, im), (zr, zi));
    for k in (0..HEARD).step_by(S::N) {
        let ((ar, br), (ai, bi)) = (ends::<S>(zr, k, 2 * HOP), ends::<S>(zi, k, 2 * HOP));
        S::store(S::add(ar, br), &mut st.now[0][k..]);
        S::store(S::sub(ai, bi), &mut st.now[1][k..]);
        S::store(S::add(ai, bi), &mut st.earlier[0][k..]);
        S::store(S::sub(br, ar), &mut st.earlier[1][k..]);
    }

    st.energy = [bands::<S>(t, &st.now, &st.now), bands::<S>(t, &st.earlier, &st.earlier)];
    let alike = bands::<S>(t, &st.now, &st.earlier);
    let e = &st.energy;
    let mut loud = e[0];
    for b in 0..32 {
        st.alike[b] = alike[b] / (0.001 + e[0][b] * e[1][b]).sqrt();
        loud[b] = loud[b] * louder + 0.01;
    }
    if e[0].iter().sum::<f32>() * louder < 0.04 {
        return false;
    }

    let mut loud = log10(loud);
    let (mut top, mut follow) = (-2.0f32, -2.0f32);
    for l in &mut loud[..BANDS] {
        *l = l.max(top - 7.0).max(follow - 1.5);
        top = top.max(*l);
        follow = (follow - 1.5).max(*l);
    }
    let mut c = dct::<S>(t, &loud);
    c[0] -= 12.0;
    c[1] -= 4.0;
    let i = (st.newest + 1) % 8;
    (st.newest, st.cepstra[i]) = (i, c);
    for (j, d) in st.cepstra.iter().enumerate() {
        if j != i {
            let mut sum = S::splat(0.0);
            for k in (0..32).step_by(S::N) {
                let d = S::sub(S::load(&c[k..]), S::load(&d[k..]));
                sum = S::fma(d, d, sum);
            }
            let sum = total::<S>(sum);
            (st.apart[i][j], st.apart[j][i]) = (sum, sum);
        }
    }
    let mut closest = [1e15f32; 8];
    for apart in &st.apart {
        for j in 0..8 {
            closest[j] = if apart[j] < closest[j] { apart[j] } else { closest[j] };
        }
    }

    let (c1, c2) = (&st.cepstra[(i + 7) % 8], &st.cepstra[(i + 6) % 8]);
    let alike = dct::<S>(t, &st.alike);
    let f = &mut st.features;
    f[..BANDS].copy_from_slice(&c[..BANDS]);
    for k in 0..6 {
        f[k] = c[k] + c1[k] + c2[k];
        f[22 + k] = c[k] - c2[k];
        f[28 + k] = c[k] - 2.0 * c1[k] + c2[k];
        f[34 + k] = alike[k];
    }
    f[34] -= 1.3;
    f[35] -= 0.9;
    f[40] = 0.01 * (lag as f32 - 300.0);
    f[41] = closest.iter().sum::<f32>() / 8.0 - 2.1;
    true
}

/// From `k` up, and from `n - k` down.
#[inline(always)]
fn ends<S: Simd>(z: &[f32], k: usize, n: usize) -> (S::V, S::V) {
    (S::load(&z[k..]), S::rev(S::load(&z[n + 1 - S::N - k..])))
}

/// Moves the past on by a frame.
#[inline(always)]
fn high_pass(t: &Tables, st: &mut State) {
    st.past.copy_within(HOP.., 0);
    let mut m = st.high;
    let new = st.past[HISTORY - HOP..].as_chunks_mut::<8>().0;
    for (x, out) in st.input[HOP..].as_chunks::<8>().0.iter().zip(new) {
        let (mut y, mut next) = ([0.0; 8], [0.0; 2]);
        let x = x.map(|x| x as f64 * FULL as f64);
        for ((ys, ms), x) in t.high.iter().zip(x.iter().chain(&m)) {
            for (y, by) in y.iter_mut().zip(ys) {
                *y += by * x;
            }
            for (m, by) in next.iter_mut().zip(ms) {
                *m += by * x;
            }
        }
        *out = y.map(|y| y as f32);
        m = next;
    }
    st.high = m.map(|m| if m.abs() > 1e-10 { m } else { 0.0 });
}

/// a * b per band.
#[inline(always)]
fn bands<S: Simd>(t: &Tables, a: &Spec, b: &Spec) -> Bands {
    let mut parts = [[0.0; HEARD]; 2];
    for k in (0..HEARD).step_by(S::N) {
        let v = S::fma(S::load(&a[0][k..]), S::load(&b[0][k..]), S::mul(S::load(&a[1][k..]), S::load(&b[1][k..])));
        S::store(v, &mut parts[0][k..]);
        S::store(S::mul(v, S::load(&t.upper.0[k..])), &mut parts[1][k..]);
    }
    let mut y = [0.0; 32];
    for (b, c) in CENTER.windows(2).enumerate() {
        let mut s = [[0.0; 4]; 2];
        for (s, p) in s.iter_mut().zip(&parts) {
            for v in &p.as_chunks::<4>().0[c[0]..c[1]] {
                for i in 0..4 {
                    s[i] += v[i];
                }
            }
        }
        let [all, upper] = [s[0][0] + s[0][1] + (s[0][2] + s[0][3]), s[1][0] + s[1][1] + (s[1][2] + s[1][3])];
        y[b] += all - upper;
        y[b + 1] = upper;
    }
    y[0] *= 2.0;
    y[BANDS - 1] *= 2.0;
    y
}

/// The way back: a gain per bin, in a line from one band's to the next one's.
#[inline(always)]
fn bins(t: &Tables, g: &Bands) -> Al<[f32; HEARD]> {
    let mut y = Al([0.0; HEARD]);
    let (y4, u4) = (y.0.as_chunks_mut::<4>().0, t.upper.0.as_chunks::<4>().0);
    for (b, c) in CENTER.windows(2).enumerate() {
        let (from, by) = (g[b], g[b + 1] - g[b]);
        for (y, u) in y4[c[0]..c[1]].iter_mut().zip(&u4[c[0]..c[1]]) {
            *y = u.map(|u| from + by * u);
        }
    }
    y
}

#[inline(always)]
fn dct<S: Simd>(t: &Tables, x: &Bands) -> Bands {
    let mut sum = [S::splat(0.0); 8];
    for (x, by) in x.iter().zip(&t.dct.0) {
        let x = S::splat(*x);
        for k in 0..32 / S::N {
            sum[k] = S::fma(x, S::load(&by[k * S::N..]), sum[k]);
        }
    }
    let mut y = [0.0; 32];
    for k in 0..32 / S::N {
        S::store(sum[k], &mut y[k * S::N..]);
    }
    y
}

/// Of normal numbers over 0, within 1e-6. The mantissa between sqrt(1/2) and sqrt(2) goes through
/// Cephes's logf.
#[inline(always)]
fn log10(mut x: Bands) -> Bands {
    for x in &mut x {
        let i = x.to_bits() as i32 - 0x3F35_04F3;
        let (e, m) = ((i >> 23) as f32, f32::from_bits(((i & 0x7F_FFFF) + 0x3F35_04F3) as u32) - 1.0);
        let mut p = 7.037_683_6e-2;
        for c in [-1.151_461e-1, 1.167_699_9e-1, -1.242_014_1e-1, 1.424_932_3e-1, -1.666_805_7e-1, 2.000_071_5e-1, -2.499_999_4e-1, 3.333_333e-1] {
            p = p * m + c;
        }
        *x = (m + (p * m - 0.5) * m * m) * std::f32::consts::LOG10_E + e * std::f32::consts::LOG10_2;
    }
    x
}

/// The part of the network that tells voice from the rest.
#[inline(always)]
fn probability<S: Simd>(t: &Tables, st: &mut State) -> f32 {
    let mut y = Al([0.0; 32]);
    t.dense.run::<S>(&st.features[..FEATURES], &mut y.0);
    for i in (0..32).step_by(S::N) {
        S::store(tanh::<S>(S::load(&y.0[i..])), &mut st.dense[i..]);
    }
    t.vad.run::<S>(&st.dense[..24], &mut st.vad);
    t.voice.run::<S>(&st.vad[..24], &mut y.0);
    S::store(sigmoid::<S>(S::load(&y.0)), &mut y.0);
    y.0[0]
}

/// The rest of it, and what its gains make of the spectrum.
#[inline(always)]
fn clean<S: Simd>(t: &Tables, st: &mut State) {
    let mut x = Al([0.0; 114]);
    x.0[..24].copy_from_slice(&st.dense[..24]);
    x.0[24..48].copy_from_slice(&st.vad[..24]);
    x.0[48..90].copy_from_slice(&st.features[..FEATURES]);
    t.noise.run::<S>(&x.0[..90], &mut st.noise);
    x.0[..24].copy_from_slice(&st.vad[..24]);
    x.0[24..72].copy_from_slice(&st.noise);
    x.0[72..].copy_from_slice(&st.features[..FEATURES]);
    t.denoise.run::<S>(&x.0, &mut st.denoise);
    let mut g = Al([0.0; 32]);
    t.gains.run::<S>(&st.denoise, &mut g.0);
    for i in (0..32).step_by(S::N) {
        S::store(sigmoid::<S>(S::load(&g.0[i..])), &mut g.0[i..]);
    }
    let g = &g.0;

    // a comb: where a band repeats worse than its gain asks for, some of the pitch period before is mixed in
    let [e, before] = &st.energy;
    let mut comb = [0.0; 32];
    for b in 0..32 {
        let (g2, a2) = (g[b] * g[b], st.alike[b] * st.alike[b]);
        let r = a2 * (1.0 - g2) / (0.001 + g2 * (1.0 - a2));
        let r = if (st.alike[b] > g[b]) | (r > 1.0) { 1.0 } else { r };
        comb[b] = (r * e[b] / (1e-8 + before[b])).sqrt();
    }
    let comb = bins(t, &comb);
    for (now, earlier) in st.now.iter_mut().zip(&st.earlier) {
        for k in (0..HEARD).step_by(S::N) {
            S::store(S::fma(S::load(&earlier[k..]), S::load(&comb.0[k..]), S::load(&now[k..])), &mut now[k..]);
        }
    }
    // each band back to the energy it had, then the network's gains, which take their time to fall
    let after = bands::<S>(t, &st.now, &st.now);
    let mut same = [0.0; 32];
    for b in 0..32 {
        same[b] = (e[b] / (1e-8 + after[b])).sqrt() * OPEN;
        st.gain[b] = if g[b] > 0.6 * st.gain[b] { g[b] } else { 0.6 * st.gain[b] };
    }
    let (same, gain) = (bins(t, &same), bins(t, &st.gain));
    for k in 0..HEARD {
        let by = same.0[k] * gain.0[k];
        st.made[k] = Complex32::new(st.now[0][k] * by, st.now[1][k] * by);
    }
    st.made[HEARD..].fill(Complex32::ZERO);
}

/// Silence goes through as it is, all of it.
#[inline(always)]
fn as_it_is(st: &mut State) {
    let [zr, zi] = &st.freq;
    for (k, made) in st.made.iter_mut().enumerate() {
        let j = 2 * HOP - k;
        *made = Complex32::new(zr[k] + zr[j], zi[k] - zi[j]) * OPEN;
    }
}

/// The spectrum of the input itself.
#[inline(always)]
fn untouched<S: Simd>(t: &Tables, st: &mut State) {
    // every other sample as the imaginary parts makes it a transform of half the length
    let [re, im] = &mut st.time;
    let pairs = st.input.as_chunks::<2>().0.iter().zip(t.window.0.as_chunks::<2>().0);
    for ((re, im), (x, w)) in re.iter_mut().zip(im.iter_mut()).zip(pairs) {
        (*re, *im) = (x[0] * w[0], x[1] * w[1]);
    }
    let [zr, zi] = &mut st.freq;
    st.half.run::<S>((re, im), (zr, zi));
    // and this gets it back out
    let [cos, sin] = &t.turn.0;
    let scale = S::splat(0.25 / HOP as f32);
    for k in (0..HOP).step_by(S::N) {
        let ((ar, br), (ai, bi)) = (ends::<S>(zr, k, HOP), ends::<S>(zi, k, HOP));
        let (c, s) = (S::load(&cos[k..]), S::load(&sin[k..]));
        let (dr, di) = (S::sub(ar, br), S::add(ai, bi));
        let r = S::fma(s, dr, S::fma(c, di, S::add(ar, br)));
        let i = S::sub(S::fma(s, di, S::sub(ai, bi)), S::mul(c, dr));
        put::<S>([S::mul(r, scale), S::mul(i, scale)], &mut st.raw[k..]);
    }
    st.raw[HOP] = Complex32::new((zr[0] - zi[0]) * 0.5 / HOP as f32, 0.0);
}

#[inline(always)]
fn put<S: Simd>(v: [S::V; 2], y: &mut [Complex32]) {
    let mut a = [[0.0; 16]; 2];
    S::store(v[0], &mut a[0]);
    S::store(v[1], &mut a[1]);
    for (i, y) in y[..S::N].iter_mut().enumerate() {
        *y = Complex32::new(a[0][i], a[1][i]);
    }
}

/// The sound of `made`.
#[inline(always)]
fn sound<S: Simd>(t: &Tables, st: &mut State, out: &mut [f32; HOP]) {
    (st.made[0].im, st.made[HOP].im) = (0.0, 0.0);
    let [zr, zi] = &mut st.freq;
    for (k, y) in st.made.iter().enumerate() {
        (zr[k], zi[k]) = (y.re, y.im);
    }
    let [re, im] = &mut st.time;
    let [cos, sin] = &t.turn.0;
    for k in (0..HOP).step_by(S::N) {
        let ((ar, br), (ai, bi)) = (ends::<S>(zr, k, HOP), ends::<S>(zi, k, HOP));
        let (c, s) = (S::load(&cos[k..]), S::load(&sin[k..]));
        let (dr, di) = (S::sub(ar, br), S::add(ai, bi));
        S::store(S::sub(S::fma(s, dr, S::add(ar, br)), S::mul(c, di)), &mut re[k..]);
        S::store(S::fma(c, dr, S::fma(s, di, S::sub(ai, bi))), &mut im[k..]);
    }
    // re and im the other way round: backwards
    st.half.run::<S>((im, re), (zi, zr));
    let mut y = Al([0.0; 2 * HOP]);
    for ((y, w), (re, im)) in y.0.as_chunks_mut::<2>().0.iter_mut().zip(t.window.0.as_chunks::<2>().0).zip(zr.iter().zip(zi.iter())) {
        *y = [re * w[0], im * w[1]];
    }
    for i in 0..HOP {
        out[i] = st.tail[i] + y.0[i];
        st.tail[i] = y.0[HOP + i];
    }
}
