//! DeepFilterNet 3's low-latency model (Schröter et al., MIT or Apache-2.0) in the least work it
//! takes: 48 kHz mono, 480 samples in, 480 out, 480 samples of delay. Follows libDF 0.5.6 step by
//! step; the parts that differ:
//! - The six GRUs hold 97% of the weights. Each keeps its matrix products running as whole
//!   numbers and only adds the columns of inputs that moved since they were last added.
//! - `df_convp` is left out: its ReLU opened by 0.08 at most in anything tried, and adding it
//!   back changed no difference to libDF by 0.1 dB.
//! - Quiet frames (under -70 dBFS) come out silent as in libDF, but libDF stops its overlaps on
//!   them too: it cuts the frame before off and glues the one after to old sound, a click that its
//!   running means remember for seconds. Ours keep running. On sound that dips under -70 dBFS that
//!   is most of the difference between the two.
//!
//! The weights are in assets/dfn3.bin, written by tools/dfn3.

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use simd::*;
use std::sync::Arc;

pub mod simd;
#[cfg(test)]
pub mod tests;

const HOP: usize = 480;
const BINS: usize = HOP + 1;
/// ERB bands of the gain mask.
pub const BANDS: usize = 32;
/// The bins the second stage filters over time (0 to 4.8 kHz).
const DF: usize = 96;
/// How far the running means move per frame (libDF's norm_tau of 1 s, rounded the way it does).
const MEAN: f32 = 0.99;
/// Frames whose mean square is under this come out silent: -70 dBFS, or -120 with `skip` off.
const QUIET: [f32; 2] = [1e-7, 1e-12];

/// What one frame told us.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    /// The model's guess at speech over noise, -15 to 35 dB. Finds speech better than RNNoise's
    /// voice detector does, but misses singing: a held note can read under -10.
    pub lsnr_db: f32,
    /// What each band was turned down by (1 = untouched). Below 4.8 kHz the time filter takes over
    /// while `lsnr_db` is under 20.
    pub gain: [f32; BANDS],
}

/// The 64 channels at one frequency.
type Row = [f32; 64];
static ZERO: Row = [0.0; 64];

/// Starts on a cache line.
#[repr(C, align(64))]
pub struct Al<T: ?Sized>(pub T);
static FILE: &Al<[u8]> = &Al(*include_bytes!("../assets/dfn3.bin"));

/// Hands out the file's tables in order.
struct Tables(usize);

impl Tables {
    fn next<T>(&mut self) -> &'static T {
        let at = self.0;
        self.0 = (at + size_of::<T>()).next_multiple_of(64);
        assert!(self.0 <= FILE.0.len() && align_of::<T>() <= 64);
        // SAFETY: in bounds and aligned (the file starts on 64 bytes, and so does each table), and
        // only used for arrays of f32, i16 and i8, which any bytes are. Every target is little endian.
        unsafe { &*FILE.0.as_ptr().add(at).cast() }
    }
}

/// A matrix from `2 * H` numbers to `O`, whole numbers times a scale per output. The packer keeps
/// each output's weights under 262144 together, so that inputs of up to 8191 can't overflow an i32.
#[repr(C, align(64))]
struct Mat<const H: usize, const O: usize> {
    scale: [f32; O],
    w: [[[i16; 2]; O]; H],
}

/// Depthwise over `T` taps, then 64 to 64 channels.
struct Conv<const T: usize> {
    taps: &'static [Row; T],
    mix: &'static Mat<32, 64>,
    bias: &'static Row,
}

/// Per-channel scale and offset of a skip connection.
struct Link(&'static Row, &'static Row);

struct Gru {
    /// What the running sums start from, their bias. Rows: 512 each of the input's part of the new
    /// state, update gate, reset gate, the old state's part of the new state.
    start: &'static [i32; 2048],
    scale: &'static [f32; 2048],
    /// Whole-number steps per unit of input, for the input and the old state.
    steps: &'static [[f32; 512]; 2],
    /// Inputs that moved by no more than this many steps wait: for the upper bits of the weights,
    /// then for the lower ones, which change less and can wait longer.
    wait: &'static [[[i16; 512]; 2]; 2],
    /// Columns for the input (first three row groups) and the old state (last three).
    upper: &'static [Cols<ROWS>; 2],
    lower: &'static [Cols<{ ROWS / 2 }>; 2],
}

struct Net {
    e0: (&'static Mat<5, 64>, &'static Row),
    e1: Conv<6>,
    e2: Conv<6>,
    e3: Conv<6>,
    c0: (&'static Mat<9, 64>, &'static Row),
    c1: Conv<6>,
    c1_emb: &'static [Mat<96, 32>; 16],
    enc_in: &'static [Mat<16, 32>; 16],
    enc: Gru,
    enc_out: &'static [Mat<16, 32>; 16],
    lsnr: (&'static [f32; 512], &'static f32),
    erb_in: &'static [Mat<16, 32>; 16],
    erb: [Gru; 2],
    erb_out: &'static [Mat<16, 32>; 16],
    s3: Link,
    d3: Conv<6>,
    s2: Link,
    d2: Conv<3>,
    s1: Link,
    d1: Conv<3>,
    s0: Link,
    mask: (&'static [Row; 6], &'static f32),
    df_in: &'static [Mat<32, 64>; 8],
    df: [Gru; 3],
    df_skip: &'static [Mat<16, 32>; 16],
    df_out: &'static [Mat<16, 64>; 16],
}

impl Net {
    fn new() -> Self {
        fn conv<const T: usize>(t: &mut Tables) -> Conv<T> {
            Conv { taps: t.next(), mix: t.next(), bias: t.next() }
        }
        fn gru(t: &mut Tables) -> Gru {
            Gru { start: t.next(), scale: t.next(), steps: t.next(), wait: t.next(), upper: t.next(), lower: t.next() }
        }
        let t = &mut Tables(0);
        let net = Net {
            e0: (t.next(), t.next()),
            e1: conv(t),
            e2: conv(t),
            e3: conv(t),
            c0: (t.next(), t.next()),
            c1: conv(t),
            c1_emb: t.next(),
            enc_in: t.next(),
            enc: gru(t),
            enc_out: t.next(),
            lsnr: (t.next(), t.next()),
            erb_in: t.next(),
            erb: [gru(t), gru(t)],
            erb_out: t.next(),
            s3: Link(t.next(), t.next()),
            d3: conv(t),
            s2: Link(t.next(), t.next()),
            d2: conv(t),
            s1: Link(t.next(), t.next()),
            d1: conv(t),
            s0: Link(t.next(), t.next()),
            mask: (t.next(), t.next()),
            df_in: t.next(),
            df: [gru(t), gru(t), gru(t)],
            df_skip: t.next(),
            df_out: t.next(),
        };
        assert_eq!(t.0, FILE.0.len());
        net
    }
}

#[repr(C, align(64))]
struct GruState {
    h: [f32; 512],
    /// The running matrix products, and the inputs they were made from, in steps (see `Gru::wait`).
    sums: [i32; 2048],
    at: [[[i16; 512]; 2]; 2],
}

/// This frame and the one before, for the convolutions that look back.
struct Two<const F: usize>(Al<[[Row; F]; 2]>, usize);

impl<const F: usize> Two<F> {
    fn new() -> Self {
        Two(Al([[ZERO; F]; 2]), 0)
    }
    /// (last frame's rows, this frame's to fill)
    #[inline(always)]
    fn step(&mut self) -> (&[Row; F], &mut [Row; F]) {
        self.1 ^= 1;
        let [a, b] = &mut self.0.0;
        if self.1 == 0 { (b, a) } else { (a, b) }
    }
}

/// Everything the network remembers. Conv inputs are zero padded at both ends of the frequency
/// axis, the oldest frame first.
struct State {
    /// Running mean per band in dB, and per bin (magnitude).
    mean_erb: [f32; BANDS],
    mean_bin: [f32; DF],
    erb: [[f32; BANDS + 2]; 3],
    /// Real and imaginary parts.
    bins: [[[f32; DF + 2]; 2]; 3],
    e0: Two<32>,
    e1: Two<16>,
    e2: Two<8>,
    c0: Two<96>,
    d3: Two<8>,
    d0: Two<32>,
    enc: GruState,
    erb_gru: [GruState; 2],
    df_gru: [GruState; 3],
    /// Out: the mask, and the time filter's weights per bin, (re, im) for each of 5 frames.
    mask: [f32; BANDS],
    taps: [[f32; 10]; DF],
}

impl State {
    fn new(net: &Net) -> Self {
        let gru = |g: &Gru| GruState { h: [0.0; 512], sums: *g.start, at: [[[0; 512]; 2]; 2] };
        let line = |a: f32, b: f32, i: usize, n: usize| a + (b - a) * i as f32 / (n - 1) as f32;
        State {
            mean_erb: std::array::from_fn(|i| line(-60.0, -90.0, i, BANDS)),
            mean_bin: std::array::from_fn(|i| line(0.001, 0.0001, i, DF)),
            erb: [[0.0; BANDS + 2]; 3],
            bins: [[[0.0; DF + 2]; 2]; 3],
            e0: Two::new(),
            e1: Two::new(),
            e2: Two::new(),
            c0: Two::new(),
            d3: Two::new(),
            d0: Two::new(),
            enc: gru(&net.enc),
            erb_gru: net.erb.each_ref().map(gru),
            df_gru: net.df.each_ref().map(gru),
            mask: [0.0; BANDS],
            taps: [[0.0; 10]; DF],
        }
    }
}

/// The instruction sets the nets are built for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Set {
    #[cfg(target_arch = "x86_64")]
    Avx512,
    #[cfg(target_arch = "x86_64")]
    Avx2,
    #[cfg(target_arch = "aarch64")]
    Neon,
    Plain,
}

impl Set {
    /// What this CPU can run, best first.
    pub fn all() -> Vec<Set> {
        #[cfg(target_arch = "x86_64")]
        {
            let mut all = vec![Set::Plain];
            if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                all.insert(0, Set::Avx2);
                if is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512bw") && is_x86_feature_detected!("avx512dq") && is_x86_feature_detected!("avx512vl") && is_x86_feature_detected!("avx512vnni") {
                    all.insert(0, Set::Avx512);
                }
            }
            all
        }
        #[cfg(target_arch = "aarch64")]
        return vec![Set::Neon, Set::Plain];
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        return vec![Set::Plain];
    }
}

pub struct Dfn {
    /// Leaves work out where `lsnr_db` says it won't matter, as libDF does: both decoders (and all
    /// sound) under -10 dB, both decoders over 30, the time filter over 20, and everything under
    /// -70 dBFS. Off, only digital silence is skipped: it costs more, but a held note, which the
    /// model takes for noise after a second or two, is turned down less abruptly. Can change any time.
    pub skip: bool,
    /// How much louder than it is the model hears the sound. It works best on a voice at about
    /// -10 dBFS; what comes out keeps the level of what went in. Can change any time.
    pub level: f32,
    /// The running means stand still. They take a note that goes on for a room's hum after a second
    /// and then the model takes it away. Can change any time.
    pub hold: bool,
    /// The model isn't run and its version is silence, for a room that sounds as it did. It still
    /// knows that room when it goes on. Can change any time.
    pub rest: bool,
    /// `level` one frame ago, which the running means are at. 0 = no frame yet.
    heard: f32,
    net: Net,
    st: Box<State>,
    set: Set,
    fft: Arc<dyn RealToComplex<f32>>,
    ifft: Arc<dyn ComplexToReal<f32>>,
    window: [f32; 2 * HOP],
    /// First bin of each band, and the end.
    edge: [usize; BANDS + 1],
    /// The hop before this one, and the half of the last output frame still to come.
    last: [f32; HOP],
    tail: [f32; HOP],
    /// The last 5 frames' first bins, `now` the newest.
    past: [[Complex<f32>; DF]; 5],
    now: usize,
    time: [f32; 2 * HOP],
    /// This frame's spectrum, and what the model makes of it.
    spec: [Complex<f32>; BINS],
    clean: [Complex<f32>; BINS],
    scratch: Vec<Complex<f32>>,
}

/// The weights are a part of the exe that Windows reads in when it's touched. This does that once,
/// some milliseconds of work, so that it doesn't happen in the middle of a frame.
pub fn preload() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| _ = std::hint::black_box(FILE.0.iter().step_by(4096).fold(0, |a: u8, b| a.wrapping_add(*b))));
}

impl Default for Dfn {
    fn default() -> Self {
        Self::new()
    }
}

impl Dfn {
    /// Takes the best instruction set this CPU has. Not for the audio thread.
    pub fn new() -> Self {
        Self::with(Set::all()[0])
    }

    fn with(set: Set) -> Self {
        let mut p = RealFftPlanner::<f32>::new();
        let (fft, ifft) = (p.plan_fft_forward(2 * HOP), p.plan_fft_inverse(2 * HOP));
        let zero = Complex::default();
        use std::f64::consts::FRAC_PI_2;
        let net = Net::new();
        Dfn {
            skip: true,
            hold: false,
            rest: false,
            level: 1.0,
            heard: 0.0,
            st: Box::new(State::new(&net)),
            net,
            set,
            scratch: vec![zero; fft.get_scratch_len().max(ifft.get_scratch_len())],
            fft,
            ifft,
            // the Vorbis window
            window: std::array::from_fn(|i| (FRAC_PI_2 * (FRAC_PI_2 * (i as f64 + 0.5) / HOP as f64).sin().powi(2)).sin() as f32),
            edge: edges(),
            last: [0.0; HOP],
            tail: [0.0; HOP],
            past: [[zero; DF]; 5],
            now: 0,
            time: [0.0; 2 * HOP],
            spec: [zero; BINS],
            clean: [zero; BINS],
        }
    }

    /// Forgets everything it heard.
    #[allow(dead_code)] // nothing in the app needs it yet
    pub fn reset(&mut self) {
        *self.st = State::new(&self.net);
        self.heard = 0.0;
        (self.last, self.tail) = ([0.0; HOP], [0.0; HOP]);
        self.past = [[Complex::default(); DF]; 5];
    }

    /// Takes a frame in: its spectrum, a bin every 50 Hz. `put` has to follow.
    pub fn take(&mut self, x: &[f32; HOP]) -> &[Complex<f32>; BINS] {
        // a broken driver's NaN would stay in the running means for good
        let x = x.map(|v| if v.is_finite() { v.clamp(-16.0, 16.0) } else { 0.0 });
        let (a, b) = self.time.split_at_mut(HOP);
        for i in 0..HOP {
            a[i] = self.last[i] * self.window[i];
            b[i] = x[i] * self.window[HOP + i];
        }
        self.last = x;
        self.fft.process_with_scratch(&mut self.time, &mut self.spec, &mut self.scratch).expect("the planned lengths");
        for v in &mut self.spec {
            *v *= 1.0 / (2 * HOP) as f32;
        }
        self.now = (self.now + 1) % 5;
        self.past[self.now].copy_from_slice(&self.spec[..DF]);
        &self.spec
    }

    /// Gives the sound of the frame taken in. `shape` gets its spectrum and the model's version of it,
    /// and has the last word on that: what it leaves there is what comes out. It may do something else
    /// every frame, the overlap turns that into a fade.
    pub fn put(&mut self, shape: impl FnOnce(&[Complex<f32>; BINS], &mut [Complex<f32>; BINS], &Info), out: &mut [f32; HOP]) -> Info {
        let mut info = Info { lsnr_db: -15.0, gain: [0.0; BANDS] };
        let mut taps = false;
        if self.last.iter().map(|v| v * v).sum::<f32>() * self.level.powi(2) >= QUIET[!self.skip as usize] * HOP as f32 {
            self.features();
            if !self.rest {
                let (lsnr, stage) = run(self.set, &self.net, &mut self.st, self.skip);
                info.lsnr_db = lsnr;
                info.gain = match stage {
                    Stage::Mute => [0.0; BANDS],
                    Stage::Keep => [1.0; BANDS],
                    Stage::Mask | Stage::Filter => self.st.mask,
                };
                taps = stage == Stage::Filter;
            }
        }

        for (b, g) in info.gain.iter().enumerate() {
            for k in self.edge[b]..self.edge[b + 1] {
                self.clean[k] = self.spec[k] * g;
            }
        }
        if taps {
            for k in 0..DF {
                let mut y = Complex::new(0.0f32, 0.0);
                for (o, c) in self.st.taps[k].as_chunks::<2>().0.iter().enumerate() {
                    y += self.past[(self.now + 1 + o) % 5][k] * Complex::new(c[0], c[1]);
                }
                self.clean[k] = y;
            }
        }
        shape(&self.spec, &mut self.clean, &info);
        (self.clean[0].im, self.clean[HOP].im) = (0.0, 0.0);
        self.ifft.process_with_scratch(&mut self.clean, &mut self.time, &mut self.scratch).expect("the planned lengths");
        for i in 0..HOP {
            out[i] = self.tail[i] + self.time[i] * self.window[i];
            self.tail[i] = self.time[HOP + i] * self.window[HOP + i];
        }
        info
    }

    /// What the encoder sees of this frame: band levels and the first bins, both against their
    /// running means.
    fn features(&mut self) {
        let st = &mut *self.st;
        let mean = if self.hold { 1.0 } else { MEAN };
        if self.heard != self.level {
            // the means come along, so a new level is no news to the model
            let moved = if self.heard > 0.0 { self.level / self.heard } else { 1.0 };
            st.mean_erb.iter_mut().for_each(|m| *m += 20.0 * moved.log10());
            st.mean_bin.iter_mut().for_each(|m| *m *= moved);
            self.heard = self.level;
        }
        st.erb.rotate_left(1);
        st.bins.rotate_left(1);
        for b in 0..BANDS {
            let band = &self.spec[self.edge[b]..self.edge[b + 1]];
            let db = (band.iter().map(|c| c.norm_sqr()).sum::<f32>() * self.level.powi(2) / band.len() as f32 + 1e-10).log10() * 10.0;
            let m = &mut st.mean_erb[b];
            *m = db * (1.0 - mean) + *m * mean;
            st.erb[2][b + 1] = (db - *m) / 40.0;
        }
        let [re, im] = &mut st.bins[2];
        for (k, (c, m)) in self.spec.iter().zip(&mut st.mean_bin).enumerate() {
            // the floor (libDF has none) keeps a bin that stays at zero from dividing by zero
            *m = (c.norm_sqr().sqrt() * self.level * (1.0 - mean) + *m * mean).max(1e-12);
            let g = self.level / m.sqrt();
            (re[k + 1], im[k + 1]) = (c.re * g, c.im * g);
        }
    }
}

/// libDF's erb_fb: 32 bands, even on the ERB scale but at least 2 bins wide.
fn edges() -> [usize; BANDS + 1] {
    let erb = |hz: f32| 9.265 * (hz / (24.7 * 9.265)).ln_1p();
    let hz = |erb: f32| 24.7 * 9.265 * ((erb / 9.265).exp() - 1.0);
    let step = erb(24_000.0) / BANDS as f32;
    let mut edge = [0; BANDS + 1];
    for i in 0..BANDS {
        let bin = (hz((i + 1) as f32 * step) / 50.0).round() as usize;
        edge[i + 1] = bin.max(edge[i] + 2);
    }
    edge[BANDS] = BINS;
    edge
}

/// What libDF does with a frame, by how clean the model thinks it is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    /// Under -10 dB: only noise.
    Mute,
    /// Over 30 dB: clean already.
    Keep,
    /// Over 20 dB: the band gains are enough.
    Mask,
    Filter,
}

fn run(set: Set, net: &Net, st: &mut State, skip: bool) -> (f32, Stage) {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx512f,avx512bw,avx512dq,avx512vl,avx512vnni,avx2,fma")]
        fn avx512(net: &Net, st: &mut State, skip: bool) -> (f32, Stage) {
            nets::<Avx512>(net, st, skip)
        }
        #[target_feature(enable = "avx2,fma")]
        fn avx2(net: &Net, st: &mut State, skip: bool) -> (f32, Stage) {
            nets::<Avx2>(net, st, skip)
        }
        match set {
            // SAFETY: Set::all only lists what the CPU has
            Set::Avx512 => return unsafe { avx512(net, st, skip) },
            // SAFETY: same
            Set::Avx2 => return unsafe { avx2(net, st, skip) },
            Set::Plain => (),
        }
    }
    #[cfg(target_arch = "aarch64")]
    if set == Set::Neon {
        return nets::<Neon>(net, st, skip);
    }
    let _ = set;
    nets::<Plain>(net, st, skip)
}

/// Everything below is inlined into `run`'s functions: that's what compiles it for their
/// instruction sets.
#[inline(always)]
fn nets<S: Simd>(net: &Net, st: &mut State, skip: bool) -> (f32, Stage) {
    // encoder, band side: 32 bands, then 16, 8 and 8 wide
    let (e0_last, e0) = st.e0.step();
    for (f, y) in e0.iter_mut().enumerate() {
        let mut x = [0.0; 10];
        (0..9).for_each(|i| x[i] = st.erb[i / 3][f + i % 3]);
        relu::<S>(mat::<S, 5, 64>(&x, net.e0.0), net.e0.1, y);
    }
    let (e1_last, e1) = st.e1.step();
    conv::<S, 32, 16>(&net.e1, 2, e0_last, e0, e1);
    let (e2_last, e2) = st.e2.step();
    conv::<S, 16, 8>(&net.e2, 2, e1_last, e1, e2);
    let mut e3 = Al([ZERO; 8]);
    conv::<S, 8, 8>(&net.e3, 1, e2_last, e2, &mut e3.0);

    // encoder, bin side: 96 bins, then 48. The first layer is a 3x3 convolution of the real part
    // for half the channels and of the imaginary part for the rest, then a mix of the 64: one
    // matrix from the 18 numbers it sees.
    let (c0_last, c0) = st.c0.step();
    for (f, y) in c0.iter_mut().enumerate() {
        let x: [f32; 18] = std::array::from_fn(|i| st.bins[i % 9 / 3][i / 9][f + i % 3]);
        relu::<S>(mat::<S, 9, 64>(&x, net.c0.0), net.c0.1, y);
    }
    let mut c1 = Al([ZERO; 48]);
    conv::<S, 96, 48>(&net.c1, 2, c0_last, c0, &mut c1.0);

    // both sides together, and what it all remembers
    let (mut x, mut emb) = (Al([0.0; 512]), Al([0.0; 512]));
    groups::<S, 16, 96, 32>(c1.0.as_flattened(), net.c1_emb, Act::Relu, &mut x.0);
    for (x, e) in x.0.iter_mut().zip(e3.0.as_flattened()) {
        *x += e;
    }
    groups::<S, 16, 16, 32>(&x.0, net.enc_in, Act::Relu, &mut emb.0);
    gru::<S>(&net.enc, &mut st.enc, &emb.0);
    groups::<S, 16, 16, 32>(&st.enc.h, net.enc_out, Act::Relu, &mut emb.0);
    let mut sum = S::splat(0.0);
    for i in (0..512).step_by(S::N) {
        sum = S::fma(S::load(&emb.0[i..]), S::load(&net.lsnr.0[i..]), sum);
    }
    let lsnr = 50.0 / (1.0 + (-total::<S>(sum) - net.lsnr.1).exp()) - 15.0;
    // the same limits and order as libDF's apply_stages
    let stage = match lsnr {
        _ if !skip => Stage::Filter,
        l if l < -10.0 => return (lsnr, Stage::Mute),
        l if l > 30.0 => return (lsnr, Stage::Keep),
        l if l > 20.0 => Stage::Mask,
        _ => Stage::Filter,
    };

    // band decoder: the way back up, with the encoder's layers let in at each width
    groups::<S, 16, 16, 32>(&emb.0, net.erb_in, Act::Relu, &mut x.0);
    {
        let [a, b] = &mut st.erb_gru;
        gru::<S>(&net.erb[0], a, &x.0);
        gru::<S>(&net.erb[1], b, &a.h);
    }
    let mut d = Al([ZERO; 8]);
    groups::<S, 16, 16, 32>(&st.erb_gru[1].h, net.erb_out, Act::Relu, d.0.as_flattened_mut());
    let (d3_last, d3) = st.d3.step();
    link::<S, 8>(&net.s3, &e3.0, &d.0, d3);
    conv::<S, 8, 8>(&net.d3, 1, d3_last, d3, &mut d.0);
    let (mut t, mut d2) = (Al([ZERO; 8]), Al([ZERO; 16]));
    link::<S, 8>(&net.s2, e2, &d.0, &mut t.0);
    up::<S, 8, 16>(&net.d2, &t.0, &mut d2.0);
    let (mut t, mut d1) = (Al([ZERO; 16]), Al([ZERO; 32]));
    link::<S, 16>(&net.s1, e1, &d2.0, &mut t.0);
    up::<S, 16, 32>(&net.d1, &t.0, &mut d1.0);
    let (d0_last, d0) = st.d0.step();
    link::<S, 32>(&net.s0, e0, &d1.0, d0);
    let mut y = Al([0.0; BANDS]);
    for (f, y) in y.0.iter_mut().enumerate() {
        let x: [&Row; 6] = std::array::from_fn(|i| near(if i < 3 { d0_last } else { d0 }, f + i % 3));
        let mut sum = [S::splat(0.0); 16];
        for (x, w) in x.iter().zip(net.mask.0) {
            for k in 0..64 / S::N {
                sum[k] = S::fma(S::load(&x[k * S::N..]), S::load(&w[k * S::N..]), sum[k]);
            }
        }
        *y = net.mask.1 + total::<S>(sum[1..64 / S::N].iter().fold(sum[0], |a, b| S::add(a, *b)));
    }
    for i in (0..BANDS).step_by(S::N) {
        S::store(sigmoid::<S>(S::load(&y.0[i..])), &mut st.mask[i..]);
    }

    if stage == Stage::Filter {
        groups::<S, 8, 32, 64>(&emb.0, net.df_in, Act::Relu, &mut x.0);
        let [a, b, c] = &mut st.df_gru;
        gru::<S>(&net.df[0], a, &x.0);
        gru::<S>(&net.df[1], b, &a.h);
        gru::<S>(&net.df[2], c, &b.h);
        groups::<S, 16, 16, 32>(&emb.0, net.df_skip, Act::None, &mut x.0);
        for (x, h) in x.0.iter_mut().zip(&c.h) {
            *x += h;
        }
        let mut y = Al([0.0; 64 * 16]);
        groups::<S, 16, 16, 64>(&x.0, net.df_out, Act::Tanh, &mut y.0);
        // each group makes 6 bins of 10, and 4 of padding
        for (t, y) in st.taps.as_flattened_mut().as_chunks_mut::<60>().0.iter_mut().zip(y.0.as_chunks::<64>().0) {
            t.copy_from_slice(&y[..60]);
        }
    }
    (lsnr, stage)
}

/// x * w
#[inline(always)]
fn mat<S: Simd, const H: usize, const O: usize>(x: &[f32], w: &Mat<H, O>) -> [S::V; 16] {
    // the largest one, found on the bits: whole numbers compare 16 at a time, floats one by one
    let top = x.iter().fold(0, |m, v| m.max(v.to_bits() as i32 & i32::MAX));
    let step = f32::from_bits(top as u32).max(1e-20) / 8191.0;
    let mut q = [[0i16; 2]; H];
    for (q, x) in q.as_flattened_mut().iter_mut().zip(x) {
        *q = nearest(x / step) as i16;
    }
    let mut sums = Al([0; O]);
    S::pairs(&w.w, &q, &mut sums.0);
    let (mut y, step) = ([S::splat(0.0); 16], S::splat(step));
    for k in 0..O / S::N {
        y[k] = S::mul(S::load_i32(&sums.0[k * S::N..]), S::mul(S::load(&w.scale[k * S::N..]), step));
    }
    y
}

/// The nearest whole number, up to 2^22: adding 1.5 * 2^23 leaves it in the low bits.
#[inline(always)]
pub fn nearest(v: f32) -> i32 {
    (v + 12_582_912.0).to_bits() as i32 - 0x4B40_0000
}

/// y = max(a + bias, 0)
#[inline(always)]
fn relu<S: Simd>(a: [S::V; 16], bias: &Row, y: &mut Row) {
    for k in 0..64 / S::N {
        S::store(S::max(S::add(a[k], S::load(&bias[k * S::N..])), S::splat(0.0)), &mut y[k * S::N..]);
    }
}

#[derive(PartialEq)]
enum Act {
    None,
    Relu,
    Tanh,
}

/// A linear layer whose `G` slices of the input each make their own slice of the output.
#[inline(always)]
fn groups<S: Simd, const G: usize, const H: usize, const O: usize>(x: &[f32], w: &[Mat<H, O>; G], act: Act, y: &mut [f32]) {
    for ((x, w), y) in x.chunks_exact(2 * H).zip(w).zip(y.as_chunks_mut::<O>().0) {
        let a = mat::<S, H, O>(x, w);
        for k in 0..O / S::N {
            let v = match act {
                Act::None => a[k],
                Act::Relu => S::max(a[k], S::splat(0.0)),
                Act::Tanh => tanh::<S>(a[k]),
            };
            S::store(v, &mut y[k * S::N..]);
        }
    }
}

/// Row `f - 1`, or zeros past the ends.
#[inline(always)]
fn near<const F: usize>(x: &[Row; F], f: usize) -> &Row {
    x.get(f.wrapping_sub(1)).unwrap_or(&ZERO)
}

/// 3 wide by 2 frames, each channel for itself, then the mix.
#[inline(always)]
fn conv<S: Simd, const F: usize, const G: usize>(c: &Conv<6>, stride: usize, last: &[Row; F], now: &[Row; F], y: &mut [Row; G]) {
    for (f, y) in y.iter_mut().enumerate() {
        let x: [&Row; 6] = std::array::from_fn(|i| near(if i < 3 { last } else { now }, f * stride + i % 3));
        let mut t = Al(ZERO);
        for k in (0..64).step_by(S::N) {
            let mut a = S::mul(S::load(&x[0][k..]), S::load(&c.taps[0][k..]));
            for i in 1..6 {
                a = S::fma(S::load(&x[i][k..]), S::load(&c.taps[i][k..]), a);
            }
            S::store(a, &mut t.0[k..]);
        }
        relu::<S>(mat::<S, 32, 64>(&t.0, c.mix), c.bias, y);
    }
}

/// The transposed 3-wide convolution at stride 2, then the mix: even rows come from one input row,
/// odd ones from the two beside them.
#[inline(always)]
fn up<S: Simd, const F: usize, const G: usize>(c: &Conv<3>, x: &[Row; F], y: &mut [Row; G]) {
    for (f, y) in y.iter_mut().enumerate() {
        let mut t = Al(ZERO);
        for k in (0..64).step_by(S::N) {
            let tap = |row: usize, i: usize| S::mul(S::load(&near(x, row + 1)[k..]), S::load(&c.taps[i][k..]));
            let a = if f % 2 == 0 { tap(f / 2, 1) } else { S::add(tap(f / 2 + 1, 0), tap(f / 2, 2)) };
            S::store(a, &mut t.0[k..]);
        }
        relu::<S>(mat::<S, 32, 64>(&t.0, c.mix), c.bias, y);
    }
}

/// y = max(x * scale + bias, 0) + d
#[inline(always)]
fn link<S: Simd, const F: usize>(s: &Link, x: &[Row; F], d: &[Row; F], y: &mut [Row; F]) {
    for ((x, d), y) in x.iter().zip(d).zip(y) {
        for k in (0..64).step_by(S::N) {
            let v = S::fma(S::load(&x[k..]), S::load(&s.0[k..]), S::load(&s.1[k..]));
            S::store(S::add(S::max(v, S::splat(0.0)), S::load(&d[k..])), &mut y[k..]);
        }
    }
}

#[inline(always)]
pub fn total<S: Simd>(v: S::V) -> f32 {
    let (mut a, mut n) = ([0.0; 16], S::N);
    S::store(v, &mut a);
    while n > 1 {
        n /= 2;
        for i in 0..n {
            a[i] += a[i + n];
        }
    }
    a[0]
}

/// Eigen's rational tanh, within 3e-7.
#[inline(always)]
pub fn tanh<S: Simd>(x: S::V) -> S::V {
    let x = S::max(S::min(x, S::splat(7.905_331_6)), S::splat(-7.905_331_6));
    let q = S::mul(x, x);
    // loops, not fold: that would call a function for every step
    let (mut a, mut b) = (S::splat(-2.760_768_5e-16), S::splat(1.198_258_4e-6));
    for c in [2.000_188e-13, -8.604_672e-11, 5.122_297e-8, 1.485_722_4e-5, 6.372_619_3e-4, 4.893_524_6e-3] {
        a = S::fma(a, q, S::splat(c));
    }
    for c in [1.185_347_1e-4, 2.268_434_6e-3, 4.893_525e-3] {
        b = S::fma(b, q, S::splat(c));
    }
    S::div(S::mul(x, a), b)
}

#[inline(always)]
pub fn sigmoid<S: Simd>(x: S::V) -> S::V {
    let half = S::splat(0.5);
    S::fma(tanh::<S>(S::mul(x, half)), half, half)
}

/// Brings `sums` up to date with `x`, in steps: only what moved gets added.
#[inline(always)]
fn moved<S: Simd, const B: usize>(cols: &Cols<B>, steps: &[f32; 512], wait: &[i16; 512], x: &[f32; 512], at: &mut [i16; 512], sums: &mut [i32; ROWS]) {
    loop {
        let (mut by, mut more) = (Al([0i16; 512]), 0);
        for i in 0..512 {
            #[expect(clippy::manual_clamp, reason = "clamp's NaN rule takes more than one instruction each way")]
            let d = nearest((x[i] * steps[i]).max(-16383.0).min(16383.0)) as i16 - at[i];
            let go = if d > wait[i] || d < -wait[i] { d } else { 0 };
            by.0[i] = go.clamp(-MOST, MOST);
            more |= by.0[i] ^ go;
            at[i] += by.0[i];
        }
        let mut list = List([0; 2050]);
        let (up, down) = S::list(&by.0, &mut list);
        S::columns::<B, false>(cols, sums, &list.0[..up]);
        S::columns::<B, true>(cols, sums, &list.0[down..]);
        if more == 0 {
            break;
        }
    }
}

#[inline(always)]
fn gru<S: Simd>(g: &Gru, st: &mut GruState, x: &[f32; 512]) {
    let old = st.h;
    for (i, x) in [x, &old].into_iter().enumerate() {
        let sums = st.sums[i * 512..].first_chunk_mut().unwrap();
        moved::<S, ROWS>(&g.upper[i], &g.steps[i], &g.wait[0][i], x, &mut st.at[0][i], sums);
        moved::<S, { ROWS / 2 }>(&g.lower[i], &g.steps[i], &g.wait[1][i], x, &mut st.at[1][i], sums);
    }
    for i in (0..512).step_by(S::N) {
        let row = |part: usize| S::mul(S::load_i32(&st.sums[part * 512 + i..]), S::load(&g.scale[part * 512 + i..]));
        let (update, reset) = (sigmoid::<S>(row(1)), sigmoid::<S>(row(2)));
        let new = tanh::<S>(S::fma(reset, row(3), row(0)));
        // (1 - update) * new + update * old
        S::store(S::fma(update, S::add(S::load(&old[i..]), S::mul(new, S::splat(-1.0))), new), &mut st.h[i..]);
    }
}
