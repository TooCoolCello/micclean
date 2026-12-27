use super::*;
use crate::dfn::tests::{ALLOCATED, Noise, fan, residual, signals, voice};
use nnnoiseless::{DenoiseState, RnnModel};
use std::time::{Duration, Instant};

fn as_is(_: &[Complex32; BINS], _: &mut [Complex32; BINS], _: f32) {}

/// The sound, and the voice probability of each frame.
fn ours(r: &mut Rnn, x: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let (mut o, mut all) = ([0.0; HOP], vec![]);
    let vad = x.as_chunks::<HOP>().0.iter().map(|h| {
        let v = r.process(h, as_is, &mut o);
        all.extend(o);
        v
    }).collect();
    (all, vad)
}

fn original(x: &[f32]) -> (Vec<f32>, Vec<f32>) {
    nnnoiseless(DenoiseState::new(), x)
}

fn nnnoiseless(mut d: Box<DenoiseState>, x: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let (mut o, mut all) = ([0.0; HOP], vec![]);
    let vad = x.as_chunks::<HOP>().0.iter().map(|h| {
        let v = d.process_frame(&mut o, &h.map(|v| v * FULL));
        all.extend(o.map(|v| v / FULL));
        v
    }).collect();
    (all, vad)
}

/// How far apart they are in dB of full scale, and the largest difference of the probabilities.
fn apart(a: &(Vec<f32>, Vec<f32>), b: &(Vec<f32>, Vec<f32>)) -> (f64, f32) {
    let sum: f64 = a.0.iter().zip(&b.0).map(|(a, b)| (a - b) as f64 * (a - b) as f64).sum();
    (10.0 * (sum / a.0.len() as f64 + 1e-20).log10(), a.1.iter().zip(&b.1).fold(0.0, |m, (a, b)| m.max((a - b).abs())))
}

/// nnnoiseless does the same to the last bit with our file as with its own.
#[test]
fn the_weights_are_the_originals() {
    let model = RnnModel::from_bytes(include_bytes!("../../assets/rnnoise.bin")).unwrap();
    let x = signals(100).map(|s| s.1).concat();
    assert!(nnnoiseless(DenoiseState::from_model(model), &x) == original(&x));
}

/// Every instruction set against nnnoiseless, sound and voice probability.
#[test]
fn does_what_the_original_does() {
    for (name, mut x) in signals(400) {
        x.extend([0.0; 20 * HOP]);
        x.extend(fan(20, 0.0002)); // too quiet for it to do anything
        let want = original(&x);
        for set in Set::all() {
            let (db, vad) = apart(&ours(&mut Rnn::with(set), &x), &want);
            println!("{set:?} {name}: {db:.1} dB apart, probability {vad:.6}");
            assert!(db < -80.0 && vad < 1e-3, "{set:?} {name}: {db} dB, {vad}");
        }
    }
}

/// `raw` is the input's spectrum, by the sums written out, and the way back is one: with it in place
/// of what RNNoise made, the input comes out 480 samples later.
#[test]
fn the_untouched_spectrum_is_the_input() {
    let x: Vec<f32> = Noise(5).take(20 * HOP).map(|v| v * 0.5).collect();
    for set in Set::all() {
        let (mut r, mut o, mut y, mut raw) = (Rnn::with(set), [0.0; HOP], vec![], [Complex32::ZERO; BINS]);
        for h in x.as_chunks::<HOP>().0 {
            r.process(h, |a, b, _| (*b, raw) = (*a, *a), &mut o);
            y.extend(o);
        }
        let back = residual(&y[HOP..], &x[..x.len() - HOP]);
        let mut want = vec![];
        for k in 0..BINS {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, x) in x[18 * HOP..].iter().enumerate() {
                let w = (FRAC_PI_2 * (PI * (i as f64 + 0.5) / 960.0).sin().powi(2)).sin();
                let (sin, cos) = (TAU * (i * k % 960) as f64 / 960.0).sin_cos();
                re += *x as f64 * w * cos / 960.0;
                im -= *x as f64 * w * sin / 960.0;
            }
            want.extend([re as f32, im as f32]);
        }
        let got: Vec<f32> = raw.iter().flat_map(|c| [c.re, c.im]).collect();
        let there = residual(&got, &want);
        println!("{set:?}: spectrum {there:.1} dB, and back {back:.1} dB");
        assert!(there < -120.0 && back < -120.0, "{set:?}: {there} dB, {back} dB");
    }
}

/// `voice` and `process` in turns tell voice exactly as `process` alone does.
#[test]
fn voice_hears_the_same() {
    let x = signals(200).map(|s| s.1).concat();
    for set in Set::all() {
        let (_, want) = ours(&mut Rnn::with(set), &x);
        let (mut r, mut o) = (Rnn::with(set), [0.0; HOP]);
        for (i, (h, want)) in x.as_chunks::<HOP>().0.iter().zip(want).enumerate() {
            let got = if i / 7 % 3 == 0 { r.process(h, as_is, &mut o) } else { r.voice(h) };
            assert_eq!(got, want, "{set:?}, frame {i}");
        }
    }
}

/// Back from `voice`, while something else made the sound: nothing from before it, no gap and no
/// burst. With a cleaner that changes nothing on both sides the seam can't be told from the input.
#[test]
fn turns_leave_no_seam() {
    let x = voice(120, true);
    let (mut r, mut o, mut y) = (Rnn::new(), [0.0; HOP], vec![]);
    let mut before = [0.0; HOP];
    for (i, h) in x.as_chunks::<HOP>().0.iter().enumerate() {
        if i / 5 % 2 == 0 {
            r.process(h, |raw, made, _| *made = *raw, &mut o);
            y.extend(o);
        } else {
            r.voice(h);
            y.extend(before);
        }
        before = *h;
    }
    let db = residual(&y[HOP..], &x[..x.len() - HOP]);
    assert!(db < -120.0, "{db} dB");

    // back in the middle of a noise: turned down from the first frame, and soon for good
    let x = fan(120, 0.1);
    let level = |y: &[f32]| 10.0 * (y.iter().map(|v| v * v).sum::<f32>() / y.len() as f32 + 1e-20).log10();
    let (h, _) = x.as_chunks::<HOP>();
    let mut r = Rnn::new();
    h[..100].iter().for_each(|h| _ = r.voice(h));
    let back: Vec<f32> = h[100..].iter().map(|h| {
        r.process(h, as_is, &mut o);
        level(&o) - level(&x)
    }).collect();
    println!("noise, first frames back: {back:.0?} dB");
    assert!(back[0] < -15.0 && back[5..].iter().all(|b| *b < -30.0), "{back:?}");

    // and what was loud before the pause is gone
    let mut r = Rnn::new();
    ours(&mut r, &voice(50, true));
    (0..60).for_each(|_| _ = r.voice(&[0.0; HOP]));
    r.process(&[0.0; HOP], as_is, &mut o);
    assert_eq!(o, [0.0; HOP]);
}

/// The sums of every instruction set against ones done one by one, with weights and inputs at the
/// ends of their ranges, where an i32 is closest to its own.
#[test]
fn bytes_add_up_exactly() {
    fn all<S: Simd>(w: &[[Al<[u8; 64]>; 2]], x: &[[i16; 2]], start: i32) -> [[i32; 32]; 3] {
        let (mut two, mut one) = ([[7; 32]; 2], [[7; 32]; 1]);
        S::bytes(w, x, start, &mut two);
        S::bytes(&w.as_flattened().as_chunks::<1>().0[..x.len()], x, start, &mut one);
        [two[0], two[1], one[0]]
    }
    let mut noise = Noise(42);
    for round in 0..8 {
        let mut near = |low: i32, high: i32| match round % 4 {
            0 => high,
            1 => low,
            2 => [low, high][(noise.next().unwrap() > 0.0) as usize],
            _ => low + ((noise.next().unwrap() + 1.0) / 2.0 * (high - low) as f32) as i32,
        };
        let n = [57, 12][round / 4];
        let w: Vec<[Al<[u8; 64]>; 2]> = (0..n).map(|_| [(); 2].map(|_| Al([(); 64].map(|_| near(0, 255) as u8)))).collect();
        let x: Vec<[i16; 2]> = (0..n).map(|_| [near(-32767, 32767) as i16, near(-32767, 32767) as i16]).collect();
        let mut want = [[1234; 32]; 3];
        for (b, want) in want.iter_mut().enumerate() {
            for (row, want) in want.iter_mut().enumerate() {
                for (i, x) in x.iter().enumerate() {
                    let w = if b == 2 { &w.as_flattened()[i] } else { &w[i][b] };
                    *want += w.0[byte(row)] as i32 * x[0] as i32 + w.0[byte(row) + 2] as i32 * x[1] as i32;
                }
            }
        }
        for set in Set::all() {
            let got = match set {
                #[cfg(target_arch = "x86_64")]
                Set::Avx512 => all::<Avx512>(&w, &x, 1234),
                #[cfg(target_arch = "x86_64")]
                Set::Avx2 => all::<Avx2>(&w, &x, 1234),
                #[cfg(target_arch = "aarch64")]
                Set::Neon => all::<Neon>(&w, &x, 1234),
                Set::Plain => all::<Plain>(&w, &x, 1234),
            };
            assert!(got == want, "{set:?}, round {round}");
        }
    }
}

#[test]
fn never_allocates() {
    let x = signals(60).map(|s| s.1).concat();
    for set in Set::all() {
        let (mut r, mut o) = (Rnn::with(set), [0.0; HOP]);
        let before = ALLOCATED.get();
        for (i, h) in x.as_chunks::<HOP>().0.iter().enumerate() {
            if i % 20 < 10 { r.process(h, as_is, &mut o) } else { r.voice(h) };
        }
        r.reset();
        assert_eq!(ALLOCATED.get(), before, "{set:?}");
    }
}

#[test]
fn reset_is_like_new() {
    let x = &signals(60)[0].1;
    let mut r = Rnn::new();
    let first = ours(&mut r, x);
    r.reset();
    assert!(ours(&mut r, x) == first);
}

/// NaN, infinity, the loudest input there is (debug builds panic if a sum overflows), denormals and
/// silence, then it still works.
#[test]
fn survives_any_input() {
    let x = &signals(120)[1].1;
    let (h, _) = x.as_chunks::<HOP>();
    for set in Set::all() {
        let (mut r, mut o) = (Rnn::with(set), [0.0; HOP]);
        let mut run = |x: [f32; HOP], n| {
            for i in 0..n {
                let v = if i % 3 == 2 { r.voice(&x) } else { r.process(&x, as_is, &mut o) };
                assert!((0.0..=1.0).contains(&v) && o.iter().all(|v| v.is_finite()), "{set:?}");
            }
            o
        };
        h.iter().for_each(|h| _ = run(*h, 1));
        for v in [f32::NAN, f32::INFINITY, f32::MIN, 1e-40] {
            run([v; HOP], 1);
            run(std::array::from_fn(|i| if i % 7 < 3 { v } else { -v }), 5);
            run(h[30], 1);
        }
        assert_eq!(run([0.0; HOP], 61), [0.0; HOP], "{set:?} hums in silence");
        let after = h.iter().fold(0.0f32, |m, h| run(*h, 1).iter().fold(m, |m, v| m.max(v.abs())));
        assert!(after > 0.05, "{set:?} went quiet: {after}");
    }
}

/// Real clips against the original, for every .f32 (raw mono, 48 kHz) in RNN_CLIPS:
/// cargo test --release rnn::tests::clips -- --ignored --nocapture
/// Where two pitches fit as good as equally, the last bit of a sum picks one: `itself` is what the
/// original does to its own answer when every other input sample moves by its last bit.
#[test]
#[ignore = "needs a folder of clips"]
fn clips() {
    let mut files: Vec<_> = std::fs::read_dir(std::env::var("RNN_CLIPS").unwrap()).unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "f32")).collect();
    files.sort();
    let mut missed = vec![0; Set::all().len() + 1];
    for p in &files {
        let x: Vec<f32> = std::fs::read(p).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let nudged: Vec<f32> = x.iter().enumerate().map(|(i, v)| if i % 2 == 1 && *v != 0.0 { f32::from_bits(v.to_bits() ^ 1) } else { *v }).collect();
        let want = original(&x);
        print!("{:32}", p.file_stem().unwrap().to_str().unwrap());
        let rows = Set::all().into_iter().map(|set| (format!("{set:?}"), ours(&mut Rnn::with(set), &x))).chain([("itself".into(), original(&nudged))]);
        for ((name, got), missed) in rows.zip(&mut missed) {
            let (db, vad) = apart(&got, &want);
            *missed += (db > -80.0 || vad > 1e-3) as i32;
            print!(" | {name} {db:6.1} dB {vad:.5}");
        }
        println!();
    }
    println!("of {} clips over -80 dB or 0.001: {missed:?}", files.len());
}

/// us per frame: cargo test --release rnn::tests::speed -- --ignored --nocapture
#[test]
#[ignore = "a benchmark"]
fn speed() {
    let x = signals(1000).map(|s| s.1).concat();
    let time = |name: &str, f: &mut dyn FnMut(&[f32; HOP])| {
        print!("{name:18}");
        for paced in [false, true] {
            let mut us: Vec<f32> = x.as_chunks::<HOP>().0.iter().step_by(if paced { 10 } else { 1 }).map(|h| {
                if paced {
                    std::thread::sleep(Duration::from_millis(9));
                }
                let t = Instant::now();
                f(h);
                t.elapsed().as_secs_f32() * 1e6
            }).collect();
            us.sort_by(f32::total_cmp);
            print!(" | {} median {:5.1} p10 {:5.1}", if paced { "every 10 ms" } else { "nonstop" }, us[us.len() / 2], us[us.len() / 10]);
        }
        println!();
    };
    let mut o = [0.0; HOP];
    for set in Set::all() {
        let mut r = Rnn::with(set);
        time(&format!("{set:?} process"), &mut |h| _ = r.process(h, as_is, &mut o));
        time(&format!("{set:?} voice"), &mut |h| _ = r.voice(h));
    }
    let mut d = DenoiseState::new();
    time("nnnoiseless", &mut |h| _ = d.process_frame(&mut o, &h.map(|v| v * FULL)));
}
