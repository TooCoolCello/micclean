use super::*;
use df::tract::{DfParams, DfTract, RuntimeParams};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

type Bins = [Complex<f32>; BINS];
/// Leaves the model's sound as it is.
fn keep(_: &Bins, _: &mut Bins, _: &Info) {}

/// White noise.
pub struct Noise(pub u32);

impl Iterator for Noise {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        Some(self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0)
    }
}

/// Something like a voice: harmonics under three moving formants. `sung` holds each note for a
/// second with vibrato; spoken, four syllables a second glide and end in a hiss.
pub fn voice(frames: usize, sung: bool) -> Vec<f32> {
    let (mut phase, mut hiss) = (0.0, Noise(7));
    (0..frames * HOP)
        .map(|i| {
            let t = i as f32 / 48000.0;
            let (n, u) = if sung { (t as usize, t % 1.0) } else { ((t * 4.0) as usize, t * 4.0 % 1.0) };
            let f0 = if sung { 220.0 * [1.0, 1.2, 1.5, 1.33][n % 4] * (1.0 + 0.01 * (TAU * 5.5 * t).sin()) } else { 150.0 - 50.0 * u + 10.0 * (n % 3) as f32 };
            phase = (phase + f0 / 48000.0) % 1.0;
            let open = (u * 12.0).min(1.0) * ((0.8 - u) * 8.0).clamp(0.0, 1.0);
            let formants = [[700.0, 1200.0, 2600.0], [400.0, 2000.0, 2800.0], [500.0, 900.0, 2400.0]][n % 3];
            let tone: f32 = (1..30)
                .map(|h| {
                    let f = f0 * h as f32;
                    let loud: f32 = formants.iter().map(|c| 1.0 / (1.0 + ((f - c) / 120.0).powi(2))).sum();
                    (TAU * phase * h as f32).sin() * (loud + 0.03) / h as f32
                })
                .sum();
            0.3 * tone * open + 0.05 * hiss.next().unwrap() * if !sung && u > 0.8 { 1.0 } else { 0.0 }
        })
        .collect()
}

/// A fan: noise with less and less of it going up.
pub fn fan(frames: usize, level: f32) -> Vec<f32> {
    let mut low = 0.0;
    Noise(99).take(frames * HOP).map(|v| {
        low += (v - low) * 0.1;
        low * level
    }).collect()
}

/// Speech in noise, singing in a little, noise alone.
pub fn signals(frames: usize) -> [(&'static str, Vec<f32>); 3] {
    let mix = |v: Vec<f32>, level| v.iter().zip(fan(frames, level)).map(|(a, b)| a + b).collect();
    [("speech", mix(voice(frames, false), 0.05)), ("singing", mix(voice(frames, true), 0.01)), ("noise", fan(frames, 0.1))]
}

/// The original, and the lsnr of each frame. `skip` as in `Dfn`.
fn libdf(x: &[f32], skip: bool) -> (Vec<f32>, Vec<f32>) {
    let p = RuntimeParams::default_with_ch(1);
    let mut d = DfTract::new(DfParams::default(), &if skip { p } else { p.with_thresholds(-100.0, 100.0, 100.0) }).unwrap();
    let (mut a, mut y) = (ndarray::Array2::zeros((1, HOP)), ndarray::Array2::zeros((1, HOP)));
    let mut all = vec![];
    let lsnr = x.as_chunks::<HOP>().0.iter().map(|h| {
        a.iter_mut().zip(h).for_each(|(a, b)| *a = *b);
        let l = d.process(a.view(), y.view_mut()).unwrap();
        all.extend(y.iter());
        l
    }).collect();
    (all, lsnr)
}

fn ours(d: &mut Dfn, x: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let (mut o, mut all) = ([0.0; HOP], vec![]);
    let lsnr = x.as_chunks::<HOP>().0.iter().map(|h| {
        let l = d.process(h, keep, &mut o).lsnr_db;
        all.extend(o);
        l
    }).collect();
    (all, lsnr)
}

impl Dfn {
    /// A frame in and out.
    pub fn process(&mut self, x: &[f32; HOP], shape: impl FnOnce(&[Complex<f32>; BINS], &mut [Complex<f32>; BINS], &Info), out: &mut [f32; HOP]) -> Info {
        self.take(x);
        self.put(shape, out)
    }
}

/// How loud the difference is against `b`, in dB.
pub fn residual(a: &[f32], b: &[f32]) -> f32 {
    let sum = |i: &mut dyn Iterator<Item = f32>| i.map(|v| v as f64 * v as f64).sum::<f64>() + 1e-20;
    10.0 * (sum(&mut a.iter().zip(b).map(|(a, b)| a - b)) / sum(&mut b.iter().copied())).log10() as f32
}

/// Every instruction set against libDF on tract, delay included. The difference, against what went
/// in, is the price of the 12-bit weights and mostly of the waiting columns (WAIT in
/// tools/dfn3/pack.py, stretched as far as nobody hears it).
#[test]
fn sounds_like_the_original() {
    let signals = signals(120);
    let x = signals.each_ref().map(|s| &s.1[..]).concat();
    for skip in [false, true] {
        let (want, lsnr) = libdf(&x, skip);
        for set in Set::all() {
            let (got, l) = ours(&mut Dfn { skip, ..Dfn::with(set) }, &x);
            let off = l.iter().zip(&lsnr).fold(0.0, |m: f32, (a, b)| m.max((a - b).abs()));
            for (i, (name, s)) in signals.iter().enumerate() {
                let part = i * s.len()..(i + 1) * s.len();
                let loud = |v: &[f32]| 10.0 * v[part.clone()].iter().map(|v| v * v).sum::<f32>().log10();
                let db = residual(&got[part.clone()], &want[part.clone()]) + loud(&want) - loud(&x);
                println!("skip {skip:5} {set:?} {name}: difference {db:.1} dB, lsnr within {off:.2} dB");
                assert!(db < -30.0 && off < 1.0, "{set:?} {name}: {db} dB, lsnr off by {off}");
            }
        }
    }
}

/// The whole-number kernels of every instruction set against sums done one by one, with weights and
/// moves at the ends of their ranges, where a 16-bit sum would overflow first.
#[test]
fn kernels_add_up_exactly() {
    fn all<S: Simd>(w: &Mat<32, 64>, x: &[[i16; 2]; 32], upper: &Cols<ROWS>, lower: &Cols<{ ROWS / 2 }>, by: &[i16; 512]) -> ([i32; 64], [[i32; ROWS]; 2]) {
        let (mut pairs, mut sums, mut list) = ([0; 64], [[7; ROWS]; 2], List([0; 2050]));
        S::pairs(&w.w, x, &mut pairs);
        let (up, down) = S::list(by, &mut list);
        S::columns::<ROWS, false>(upper, &mut sums[0], &list.0[..up]);
        S::columns::<ROWS, true>(upper, &mut sums[0], &list.0[down..]);
        S::columns::<{ ROWS / 2 }, false>(lower, &mut sums[1], &list.0[..up]);
        S::columns::<{ ROWS / 2 }, true>(lower, &mut sums[1], &list.0[down..]);
        (pairs, sums)
    }
    let mut noise = Noise(42);
    let mut pick = |most: i32| (noise.next().unwrap() * (most as f32 + 0.5)) as i32;
    let (mut upper, mut lower) = (Box::new([[0; ROWS]; 512]), Box::new([[0; ROWS / 2]; 512]));
    for round in 0..16 {
        let mut near = |most: i32| [most, -most, pick(1).signum() * most, pick(most)][round % 4];
        upper.as_flattened_mut().iter_mut().for_each(|v| *v = near(127) as i8 as u8);
        lower.as_flattened_mut().iter_mut().for_each(|v| *v = near(127) as i8 as u8);
        let w = Mat { scale: [1.0; 64], w: std::array::from_fn(|_| std::array::from_fn(|_| [near(4095) as i16, near(4095) as i16])) };
        let x = std::array::from_fn(|_| [near(8191) as i16, near(8191) as i16]);
        let most = [MOST as i32, 300, 3, 0][round / 4];
        let by: [i16; 512] = std::array::from_fn(|i| if i % 50 == 0 { near(MOST as i32) } else { near(most) } as i16);
        let pairs: [i32; 64] = std::array::from_fn(|o| (0..32).flat_map(|h| [0, 1].map(|i| w.w[h][o][i] as i32 * x[h][i] as i32)).sum());
        let mut sums = [[7; ROWS]; 2];
        for (c, by) in by.iter().enumerate() {
            for r in 0..ROWS {
                sums[0][r] += upper[c][r] as i8 as i32 * 16 * *by as i32;
                sums[1][r] += ((lower[c][r / 64 * 32 + r % 32] >> (r / 32 % 2 * 4) & 15) as i32 - 8) * *by as i32;
            }
        }
        for set in Set::all() {
            let got = match set {
                #[cfg(target_arch = "x86_64")]
                Set::Avx512 => all::<Avx512>(&w, &x, &upper, &lower, &by),
                #[cfg(target_arch = "x86_64")]
                Set::Avx2 => all::<Avx2>(&w, &x, &upper, &lower, &by),
                #[cfg(target_arch = "aarch64")]
                Set::Neon => all::<Neon>(&w, &x, &upper, &lower, &by),
                Set::Plain => all::<Plain>(&w, &x, &upper, &lower, &by),
            };
            assert!(got == (pairs, sums), "{set:?}, round {round}");
        }
    }
}

#[test]
fn dry_is_the_input_480_samples_later() {
    let x = &signals(60)[0].1;
    let (mut d, mut o, mut y) = (Dfn::new(), [0.0; HOP], vec![]);
    for h in x.as_chunks::<HOP>().0 {
        d.process(h, |x, y, _| *y = *x, &mut o);
        y.extend(o);
    }
    let db = residual(&y[HOP..], &x[..x.len() - HOP]);
    assert!(db < -120.0, "{db} dB");
}

/// Switching between the noisy sound and the model's every few frames never jumps: a tone the model mutes comes and goes
/// over a frame each time.
#[test]
fn shapes_change_without_a_click() {
    let x: Vec<f32> = (0..400 * HOP).map(|i| (TAU * 300.0 / 48000.0 * i as f32).sin() * 0.3).collect();
    let (mut d, mut o, mut y) = (Dfn::new(), [0.0; HOP], vec![]);
    let (mut quiet, mut loud) = (f32::MAX, 0.0f32);
    for (i, h) in x.as_chunks::<HOP>().0.iter().enumerate() {
        d.process(h, |x, y, _| if i / 3 % 2 == 0 { *y = *x }, &mut o);
        if i >= 300 {
            let peak = o.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            (quiet, loud) = (quiet.min(peak), loud.max(peak));
            y.extend(o);
        }
    }
    let bend = |x: &[f32]| x.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0, f32::max);
    println!("peaks {quiet} to {loud}, sharpest bend {} against {} in the tone", bend(&y), bend(&x));
    assert!(quiet < 0.1 && loud > 0.25, "it never switched: {quiet} to {loud}");
    assert!(bend(&y) < bend(&x) * 1.3);
}

/// Counts what each thread allocates.
struct Counting;
thread_local!(pub static ALLOCATED: Cell<usize> = const { Cell::new(0) });

// SAFETY: hands everything on to the system's allocator
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCATED.set(ALLOCATED.get() + 1);
        // SAFETY: the caller's
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: the caller's
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

#[test]
fn never_allocates() {
    let signals = signals(60);
    for set in Set::all() {
        let (mut d, mut o) = (Dfn::with(set), [0.0; HOP]);
        let before = ALLOCATED.get();
        for (_, x) in &signals {
            for skip in [true, false] {
                d.skip = skip;
                x.as_chunks::<HOP>().0.iter().for_each(|h| _ = d.process(h, keep, &mut o));
            }
        }
        d.reset();
        assert_eq!(ALLOCATED.get(), before, "{set:?}");
    }
}

#[test]
fn reset_is_like_new() {
    let x = &signals(60)[0].1;
    let mut d = Dfn::new();
    let first = ours(&mut d, x);
    d.reset();
    assert!(ours(&mut d, x) == first);
}

/// NaN, infinity, the loudest input there is (debug builds panic if a sum overflows), denormals and
/// silence, then it still works.
#[test]
fn survives_any_input() {
    let x = &signals(60)[0].1;
    let (h, _) = x.as_chunks::<HOP>();
    for set in Set::all() {
        for skip in [true, false] {
            let (mut d, mut o) = (Dfn { skip, ..Dfn::with(set) }, [0.0; HOP]);
            let mut run = |x: [f32; HOP], n| {
                for _ in 0..n {
                    let i = d.process(&x, keep, &mut o);
                    assert!(o.iter().chain(&i.gain).chain([&i.lsnr_db]).all(|v| v.is_finite()), "{set:?}");
                }
                o
            };
            h.iter().for_each(|h| _ = run(*h, 1));
            for v in [f32::NAN, f32::INFINITY, f32::MIN, 1e-40] {
                run([v; HOP], 1);
                run(std::array::from_fn(|i| if i % 7 < 3 { v } else { -v }), 5);
                run(h[30], 1);
            }
            assert_eq!(run([0.0; HOP], 5), [0.0; HOP], "{set:?} hums in silence");
            let after = h.iter().fold(0.0f32, |m, h| run(*h, 1).iter().fold(m, |m, v| m.max(v.abs())));
            assert!(after > 0.05, "{set:?} went quiet: {after}");
        }
    }
}

#[test]
fn tanh_and_sigmoid_are_within_5e_7() {
    for i in -100_000..100_000 {
        let x = i as f32 * 2e-4;
        let (t, s) = (tanh::<Plain>([x; 4])[0] as f64, sigmoid::<Plain>([x; 4])[0] as f64);
        let x = x as f64;
        assert!((t - x.tanh()).abs() < 5e-7, "tanh {x}: {t}");
        assert!((s - 1.0 / (1.0 + (-x).exp())).abs() < 5e-7, "sigmoid {x}: {s}");
    }
}

/// Real clips against the original, for every 16-bit mono 48 kHz .wav in DFN_CLIPS:
/// cargo test --release dfn::tests::clips -- --ignored --nocapture
#[test]
#[ignore = "needs a folder of clips"]
fn clips() {
    let mut files: Vec<_> = std::fs::read_dir(std::env::var("DFN_CLIPS").unwrap()).unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
    files.sort();
    for p in files {
        let b = std::fs::read(&p).unwrap();
        let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
        let x: Vec<f32> = b[at..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0).collect();
        print!("{:24}", p.file_stem().unwrap().to_str().unwrap());
        for skip in [false, true] {
            let (want, lsnr) = libdf(&x, skip);
            print!(" | {}", if skip { "libDF's gates" } else { "every stage" });
            for set in Set::all() {
                let (got, l) = ours(&mut Dfn { skip, ..Dfn::with(set) }, &x);
                let gate = |l: &f32| (*l < -10.0, *l > 20.0, *l > 30.0);
                let flips = l.iter().zip(&lsnr).filter(|(a, b)| gate(a) != gate(b)).count();
                print!(" {set:?} {:.1} dB", residual(&got, &want));
                if skip {
                    print!(" ({flips} frames gated differently)");
                }
            }
        }
        println!();
    }
}

/// us per frame: cargo test --release dfn::tests::speed -- --ignored --nocapture
#[test]
#[ignore = "a benchmark"]
fn speed() {
    let mut rows = vec![];
    for (name, x) in signals(300).into_iter().chain([("silence after speech", [voice(20, false), vec![0.0; 280 * HOP]].concat()), ("denormals after speech", [voice(20, false), vec![1e-40; 280 * HOP]].concat())]) {
        for skip in [false, true] {
            rows.push((name, skip, x.clone()));
        }
    }
    for set in Set::all() {
        for (name, skip, x) in &rows {
            print!("{set:?} {name:23}{:16}", if *skip { "libDF's gates" } else { "every stage" });
            for paced in [false, true] {
                let (mut d, mut o) = (Dfn { skip: *skip, ..Dfn::with(set) }, [0.0; HOP]);
                let mut us: Vec<f32> = x.as_chunks::<HOP>().0.iter().map(|h| {
                    if paced {
                        std::thread::sleep(Duration::from_millis(9));
                    }
                    let t = Instant::now();
                    d.process(h, keep, &mut o);
                    t.elapsed().as_secs_f32() * 1e6
                }).skip(50).collect();
                us.sort_by(f32::total_cmp);
                print!(" | {} median {:6.1} p10 {:6.1} mean {:6.1}", if paced { "every 10 ms" } else { "nonstop" }, us[us.len() / 2], us[us.len() / 10], us.iter().sum::<f32>() / us.len() as f32);
            }
            println!();
        }
    }
}
