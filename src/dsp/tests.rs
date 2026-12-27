use super::analysis::Pitch;
use super::eq::EqState;
use super::math::rms_db;
use super::*;
use crate::dfn::Dfn;
use crate::dfn::tests::ALLOCATED;
use crate::rnn::Rnn;
use std::f32::consts::TAU;

/// 16-bit or 32-bit float WAV, first channel, -1..1.
pub(crate) fn read_wav(path: &str) -> Vec<f32> {
    let b = std::fs::read(path).unwrap();
    let word = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let fmt = b.windows(4).position(|w| w == b"fmt ").unwrap() + 8;
    let (ch, bits) = (word(fmt + 2) as usize, word(fmt + 14) as usize);
    let data = b.windows(4).position(|w| w == b"data").unwrap();
    let len = u32::from_le_bytes(b[data + 4..data + 8].try_into().unwrap()) as usize;
    let body = &b[data + 8..(data + 8 + len).min(b.len())];
    body.chunks_exact(ch * bits / 8)
        .map(|f| match bits {
            16 => i16::from_le_bytes([f[0], f[1]]) as f32 / 32768.0,
            32 => f32::from_le_bytes([f[0], f[1], f[2], f[3]]),
            _ => panic!("{bits}-bit WAV"),
        })
        .collect()
}

fn write_wav(path: &str, x: &[f32]) {
    let mut b = Vec::with_capacity(44 + x.len() * 4);
    b.extend(b"RIFF");
    b.extend((36 + x.len() as u32 * 4).to_le_bytes());
    b.extend(b"WAVEfmt \x10\0\0\0\x03\0\x01\0"); // 16-byte header, float, mono
    b.extend(48_000u32.to_le_bytes());
    b.extend(192_000u32.to_le_bytes());
    b.extend(b"\x04\0\x20\0data");
    b.extend((x.len() as u32 * 4).to_le_bytes());
    b.extend(x.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(path, b).unwrap();
}

/// A recording through the chain as the compare player renders it, for before-and-after
/// checks: `MC_WAV=in.wav MC_OUT_WAV=out.wav [MC_SET=params.ron] cargo test --release
/// render_wav -- --ignored`. MC_SET is a `Params` as saved (default: the defaults).
#[test]
#[ignore]
fn render_wav() {
    let p: Params = std::env::var("MC_SET").map_or_else(|_| Params::default(), |f| ron::from_str(&std::fs::read_to_string(f).unwrap()).unwrap());
    let x = read_wav(&std::env::var("MC_WAV").unwrap());
    write_wav(&std::env::var("MC_OUT_WAV").unwrap(), &render(&x, &p, &Profiles::default()));
}

/// Every .f32 (48 kHz mono) in a folder through the chain, once each and cold, for judging noise
/// removal on a set of clips: `MC_IN=folder MC_OUT=folder [MC_P='(denoiser:DeepFilterNet)']
/// cargo test --release render_folder -- --ignored --nocapture`. MC_P is a `Params` as saved. The
/// steps after noise removal are off unless MC_ALL is set. `MC_PACED=1` as in bench_stages.
#[test]
#[ignore]
fn render_folder() {
    let env = |k: &str| std::env::var(k).unwrap();
    let mut p: Params = ron::from_str(&std::env::var("MC_P").unwrap_or("()".into())).unwrap();
    if std::env::var_os("MC_ALL").is_none() {
        (p.gate, p.agc, p.rack) = (false, false, [None; RACK]);
    }
    p.sanitize();
    let paced = std::env::var_os("MC_PACED").is_some();
    std::fs::create_dir_all(env("MC_OUT")).unwrap();
    let files: Vec<_> = std::fs::read_dir(env("MC_IN")).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "f32")).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut us = vec![];
        while let Some(f) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            let mut x: Vec<f32> = std::fs::read(f).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            let mut chain = Chain::default();
            for c in x.chunks_exact_mut(FRAME) {
                if paced {
                    std::thread::sleep(std::time::Duration::from_millis(9));
                }
                let t = std::time::Instant::now();
                chain.process(&p, &Profiles::default(), c);
                us.push(t.elapsed().as_secs_f32() * 1e6);
            }
            let out = std::path::Path::new(&env("MC_OUT")).join(f.file_name().unwrap());
            std::fs::write(out, x.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        us
    };
    let mut us: Vec<f32> = std::thread::scope(|s| {
        let all: Vec<_> = (0..4).map(|_| s.spawn(work)).collect();
        all.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    us.sort_by(f32::total_cmp);
    println!("{} files, us per frame: median {:.1} p10 {:.1} mean {:.1}", files.len(), us[us.len() / 2], us[us.len() / 10], us.iter().sum::<f32>() / us.len() as f32);
}

/// What each stage costs per 10 ms frame, on a recording (default: the pink noise fixture):
/// `MC_WAV=voice.wav cargo test --release bench_stages -- --ignored --nocapture`
/// (16-bit, 48 kHz). `MC_PACED=1` waits 10 ms between frames as live audio does, so caches
/// go cold and the clock drops: slower, and closer to what the task manager shows.
#[test]
#[ignore]
fn bench_stages() {
    let path = std::env::var("MC_WAV").unwrap_or_else(|_| "tests/fixtures/pink.wav".into());
    let clip = read_wav(&path);
    let paced = std::env::var_os("MC_PACED").is_some();
    let bench = |name: &str, f: &mut dyn FnMut(&mut [f32])| {
        // Unpaced frames are timed eight at a time: the clock ticks every 100 ns.
        let per = if paced { 1 } else { 8 };
        let mut t: Vec<f32> = Vec::new();
        for c in clip.chunks_exact(FRAME * per).cycle().take(if paced { 300 } else { 1000 }) {
            let mut x = c.to_vec();
            if paced {
                std::thread::sleep(std::time::Duration::from_millis(9));
            }
            let t0 = std::time::Instant::now();
            x.chunks_exact_mut(FRAME).for_each(&mut *f);
            t.push(t0.elapsed().as_secs_f32() * 1e6 / per as f32);
        }
        t.sort_by(f32::total_cmp);
        let at = |q: f32| t[((t.len() - 1) as f32 * q) as usize];
        println!("{name:<34} {:>8.2} us median {:>8.2} us p10 {:>8.4} % of a core", at(0.5), at(0.1), at(0.5) / 100.0);
    };
    let prof = Profiles::default();
    let mut rnn = Rnn::new();
    let mut wet = [0.0; FRAME];
    bench("rnnoise", &mut |x| {
        rnn.process(x.first_chunk().unwrap(), |_, _, _| (), &mut wet);
    });
    bench("rnnoise, voice detector", &mut |x| {
        rnn.voice(x.first_chunk().unwrap());
    });
    let mut d = Dfn::new();
    bench("deepfilternet", &mut |x| {
        d.process(x.first_chunk().unwrap(), |_, _, _| (), &mut wet);
    });
    let mut pitch = Pitch::default();
    bench("pitch", &mut |x| {
        std::hint::black_box(pitch.push(x));
    });
    let (mut an, mut spec) = (Analyzer::new(), Spec::default());
    bench("analyzer: fft + 16 bands", &mut |x| {
        an.push(x);
        an.run();
        std::hint::black_box(an.features());
    });
    bench("analyzer: display bins", &mut |_| an.display(&mut spec));
    let off = Params { denoise: false, gate: false, agc: false, ..Params::default() }.only_fx(&[]);
    let mut chain = Chain::default();
    bench("chain, everything off", &mut |x| chain.process(&off, &prof, x));
    for (name, kind) in [("tone, 1 band", FxKind::Eq), ("air", FxKind::Air), ("soften s", FxKind::Deess), ("warmth", FxKind::Warmth), ("tame loud parts", FxKind::Comp)] {
        let p = off.clone().only_fx(&[kind]);
        let mut chain = Chain::default();
        bench(&format!("chain + {name}"), &mut |x| chain.process(&p, &prof, x));
    }
    for denoiser in [Denoiser::RNNoise, Denoiser::DeepFilterNet] {
        for (name, denoise_guard, viz) in [("", 1.0, false), (", no guard", 0.0, false), (", window up", 1.0, true)] {
            let p = Params { denoise: true, denoiser, denoise_guard, ..off.clone() };
            let mut chain = Chain { viz, ..Chain::default() };
            bench(&format!("chain + {denoiser:?}{name}"), &mut |x| chain.process(&p, &prof, x));
        }
    }
    let mut p = Params::default();
    p.rack.iter_mut().flatten().for_each(|s| s.on = true);
    let mut chain = Chain::default();
    bench("whole chain, rnnoise, hidden", &mut |x| chain.process(&p, &prof, x));
    let mut chain = Chain { viz: true, ..Chain::default() };
    bench("whole chain, rnnoise, window up", &mut |x| chain.process(&p, &prof, x));
    p.denoiser = Denoiser::DeepFilterNet;
    let mut chain = Chain::default();
    bench("whole chain, deepfilternet, hidden", &mut |x| chain.process(&p, &prof, x));
}


#[test]
fn moving_an_effect_takes_its_state_along() {
    let mut p = only("comp");
    let mut chain = Chain::default();
    let loud: Vec<f32> = (0..FRAME).map(|i| (i as f32 * 0.07).sin() * 0.9).collect();
    for _ in 0..20 {
        chain.process(&p, &Profiles::default(), &mut loud.clone());
    }
    let at = |c: &Chain, id| c.keys.iter().position(|k| k.0 == id).unwrap();
    let comp_id = p.first(FxKind::Comp).unwrap().id;
    let gr = chain.fx[at(&chain, comp_id)].comp.gr_db;
    assert!(gr > 3.0, "the compressor is working: {gr} dB");
    // To the front: it keeps working from where it was instead of starting over.
    let i = p.rack.iter().position(|s| s.is_some_and(|s| s.id == comp_id)).unwrap();
    for k in (1..=i).rev() {
        p.move_fx(k, -1);
    }
    chain.process(&p, &Profiles::default(), &mut loud.clone());
    assert_eq!(at(&chain, comp_id), 0);
    assert!((chain.fx[0].comp.gr_db - gr).abs() < 1.0, "{} dB, was {gr}", chain.fx[0].comp.gr_db);
    // A new one put in above it: the same.
    p.rack.rotate_right(1);
    p.rack[0] = Some(Slot { id: 900, on: true, fx: FxKind::Warmth.new() });
    chain.process(&p, &Profiles::default(), &mut loud.clone());
    assert_eq!(at(&chain, comp_id), 1);
    assert!((chain.fx[1].comp.gr_db - gr).abs() < 1.0, "{} dB, was {gr}", chain.fx[1].comp.gr_db);
    p.remove_fx(0);
    chain.process(&p, &Profiles::default(), &mut loud.clone());
    // Removed and added again (at least a frame apart, as clicks are), it's a new one.
    p.remove_fx(0);
    chain.process(&p, &Profiles::default(), &mut [0.0; FRAME]);
    assert!(p.add_fx(FxKind::Comp.new()));
    // Dragged: to the end, back to the front, onto itself; the others keep their order.
    let order = |p: &Params| p.rack.iter().flatten().map(|s| s.fx.kind()).collect::<Vec<_>>();
    let last = |p: &Params| p.rack.iter().rposition(Option::is_some).unwrap();
    let start = order(&p);
    p.move_fx_to(0, last(&p));
    assert_eq!(order(&p), [&start[1..], &start[..1]].concat());
    p.move_fx_to(last(&p), 0);
    assert_eq!(order(&p), start);
    p.move_fx_to(1, 1);
    assert_eq!(order(&p), start);
    chain.process(&p, &Profiles::default(), &mut [0.0; FRAME]);
    assert_eq!(chain.fx[at(&chain, p.first(FxKind::Comp).unwrap().id)].comp.gr_db, 0.0);
}

fn tone(f0: f32, n: usize, amp: f32) -> Vec<f32> {
    // Five harmonics with 5 Hz vibrato: a crude held sung vowel.
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let ph = TAU * f0 * t + 0.03 * f0 / 5.0 * (TAU * 5.0 * t).sin();
            amp * (1..=5).map(|h| (ph * h as f32).sin() / h as f32).sum::<f32>() / 2.3
        })
        .collect()
}

fn sine(f: f32, n: usize, amp: f32) -> Vec<f32> {
    (0..n).map(|i| (TAU * f * i as f32 / SR).sin() * amp).collect()
}

fn noise(n: usize, amp: f32, seed: &mut u32) -> Vec<f32> {
    (0..n)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 17;
            *seed ^= *seed << 5;
            amp * (*seed as f32 / u32::MAX as f32 * 2.0 - 1.0)
        })
        .collect()
}

/// Only the named stage on, gate open, so a test sees one effect at a time. Every frame
/// counts as voice: test tones don't sound like it to RNNoise.
fn only(stage: &str) -> Params {
    let kinds: &[FxKind] = match stage {
        "eq" => &[FxKind::Eq],
        "deess" => &[FxKind::Deess],
        "comp" => &[FxKind::Comp],
        _ => &[],
    };
    Params { denoise: false, gate: false, vad_threshold: 0.0, agc: stage == "agc", ..Params::default() }.only_fx(kinds)
}

fn run(p: &Params, prof: &Profiles, x: &[f32]) -> (Vec<f32>, Chain) {
    let mut chain = Chain { viz: true, ..Chain::default() };
    let mut y = Vec::new();
    for c in x.chunks(FRAME) {
        let mut f = c.to_vec();
        chain.process(p, prof, &mut f);
        y.extend(f);
    }
    (y, chain)
}

#[test]
fn yin_finds_220() {
    let x = tone(220.0, 2 * FRAME * 3, 0.5);
    let mut p = Pitch::default();
    let mut f = None;
    for c in x.chunks(FRAME) {
        f = p.push(c);
    }
    let f = f.expect("voiced");
    assert!((f / 220.0 - 1.0).abs() < 0.03, "got {f}");
}

#[test]
fn singing_needs_a_voiced_start() {
    let mut hum = Pitch::default();
    for _ in 0..50 {
        hum.track(Some(120.0), false);
    }
    assert!(!hum.singing(), "fan hum counted as singing");

    let mut note = Pitch::default();
    note.track(Some(260.0), true);
    for _ in 0..300 {
        note.track(Some(261.0), false); // RNNoise lost it, the note goes on for 3 s
    }
    assert!(note.singing(), "held note dropped");
}

#[test]
fn rnnoise_latency_is_one_frame() {
    let x = tone(220.0, FRAME * 40, 0.3);
    let mut rnn = Rnn::new();
    let mut y = Vec::new();
    for c in x.as_chunks().0 {
        let mut out = [0.0; FRAME];
        rnn.process(c, |_, _, _| (), &mut out);
        y.extend_from_slice(&out);
    }
    let corr = |lag: usize| (FRAME * 10..FRAME * 38).map(|i| x[i] * y[i + lag]).sum::<f32>();
    let best = (0..FRAME * 2).max_by(|&a, &b| corr(a).total_cmp(&corr(b))).unwrap();
    // The tone repeats every ~218 samples, so accept the nearest lag to 480 within half a period.
    assert!((best as i32 - FRAME as i32).abs() < 100, "lag {best}");
}

#[test]
fn held_note_stays_open_and_noise_alone_is_gated() {
    let mut seed = 1;
    // 3 s of a held note over -40 dB noise, then 1.5 s of the noise alone.
    let mut x = tone(260.0, (SR * 3.0) as usize, 0.3);
    x.extend(vec![0.0; (SR * 1.5) as usize]);
    let n = noise(x.len(), 0.01, &mut seed);
    x.iter_mut().zip(n).for_each(|(s, n)| *s += n);

    // Gate behaviour only: auto level would (rightly) pull the note toward its target.
    let p = Params { agc: false, ..Params::default() }.only_fx(&[]);
    let (y, _) = run(&p, &Profiles::default(), &x);
    let seg = |a: f32, b: f32| rms_db(&y[(SR * a) as usize..(SR * b) as usize]);
    let (note, tail) = (seg(1.0, 2.9), seg(3.8, 4.4));
    assert!(note > -20.0, "held note was cut: {note} dB");
    assert!(tail < -70.0, "noise not gated: {tail} dB");
}

#[test]
fn learned_noise_closes_gate_and_names_it() {
    let mut seed = 7;
    let p = Params { gate: true, ..only("none") };
    let mut chain = Chain::default();
    let hiss = noise(FRAME * 300, 0.1, &mut seed);
    chain.start_learning(Learner::new(Kind::Noise, 2.0, 0.0));
    for c in hiss.chunks(FRAME).take(200) {
        chain.process(&p, &Profiles::default(), &mut c.to_vec());
    }
    let (kind, prof) = chain.take_learned().map(|l| (l.kind, l.finish())).expect("finished");
    assert_eq!(kind, Kind::Noise);
    // A sound nothing like hiss: all lows, no highs.
    let other = Profile { mean: std::array::from_fn(|i| if i < NB / 2 { 15.0 } else { -15.0 }), var: [4.0; NB], floor_raw_db: Some(-200.0), floor_db: None };
    let noises = vec![
        NoiseProfile { name: "dog".into(), enabled: true, profile: other },
        NoiseProfile { name: "fan".into(), enabled: true, profile: prof.expect("loud enough") },
    ];
    let mut profiles = Profiles { noises, keep: None };
    for c in hiss.chunks(FRAME).skip(200) {
        chain.process(&p, &profiles, &mut c.to_vec());
    }
    assert_eq!(chain.meters.reason, "learned noise");
    assert_eq!(chain.meters.noise_match, Some(1));
    let d = chain.meters.match_dist;
    assert!(d[1] < p.learn_match && d[0] > p.learn_match, "match bars {:?}", &d[..2]);
    assert!(d[2].is_infinite() && chain.meters.keep_dist.is_infinite(), "unused bars should be empty");
    assert!(!chain.meters.gate_open);

    profiles.noises[1].enabled = false;
    chain.process(&p, &profiles, &mut hiss[..FRAME].to_vec());
    assert_eq!(chain.meters.noise_match, None, "disabled profile still matched");
}

#[test]
fn a_learned_sound_matches_itself_but_not_the_quiet_room_around_it() {
    // What "stay quiet, then make the sound" records: 1 s of a quiet room, then a hum that
    // starts and stops every 0.3 s over it.
    let mut seed = 3;
    let p = Params { gate: true, ..only("none") };
    let n = (SR * 5.0) as usize;
    let hum = tone(150.0, n, 0.3);
    let on = |i: usize| i >= SR as usize && (i - SR as usize) / (SR * 0.3) as usize % 2 == 0;
    let mut clip = noise(n, 0.003, &mut seed);
    clip.iter_mut().enumerate().filter(|(i, _)| on(*i)).for_each(|(i, s)| *s += hum[i]);
    let mut chain = Chain::default();
    chain.start_learning(Learner::new(Kind::Noise, 5.0, 0.0));
    for c in clip.chunks(FRAME) {
        chain.process(&p, &Profiles::default(), &mut c.to_vec());
    }
    let (_, prof) = chain.take_learned().map(|l| (l.kind, l.finish())).expect("finished");
    let profile = prof.expect("loud enough");
    let profiles = Profiles { noises: vec![NoiseProfile { name: "hum".into(), enabled: true, profile }], keep: None };

    // Share of frames that count as the hum.
    let mut matched = |x: &[f32]| {
        let frames = x.chunks(FRAME).filter(|c| {
            chain.process(&p, &profiles, &mut c.to_vec());
            chain.meters.noise_match.is_some()
        });
        frames.count() as f32 / (x.len() / FRAME) as f32
    };
    let room = matched(&noise(SR as usize, 0.003, &mut seed));
    let louder = matched(&tone(150.0, SR as usize, 0.6));
    assert!(room < 0.05, "the quiet room counts as the hum {:.0}% of the time", room * 100.0);
    assert!(louder > 0.9, "the hum itself, 6 dB louder, matched only {:.0}% of the time", louder * 100.0);
}

#[test]
fn a_learned_sound_still_matches_after_the_input_gain_changes() {
    let p = Params { gate: true, ..only("none") };
    let hum = tone(150.0, SR as usize * 2, 0.1);
    let mut chain = Chain::default();
    chain.start_learning(Learner::new(Kind::Noise, 2.0, p.input_gain_db));
    for c in hum.chunks(FRAME) {
        chain.process(&p, &Profiles::default(), &mut c.to_vec());
    }
    let profile = chain.take_learned().expect("finished").finish().expect("learned");
    let profiles = Profiles { noises: vec![NoiseProfile { name: "hum".into(), enabled: true, profile }], keep: None };
    // Smart setup turned the gain down 14 dB: the same hum, quieter after the gain.
    let quieter = Params { input_gain_db: -14.0, ..p.clone() };
    let mut chain = Chain::default();
    let hits = hum.chunks(FRAME).filter(|c| {
        chain.process(&quieter, &profiles, &mut c.to_vec());
        chain.meters.noise_match.is_some()
    });
    assert!(hits.count() > 180, "the hum stopped matching after a gain change");
}

#[test]
fn old_floors_after_gain_become_floors_before_it() {
    let old = Profile { mean: [0.0; NB], var: [4.0; NB], floor_raw_db: None, floor_db: Some(-60.0) };
    let mut profiles = Profiles { noises: vec![], keep: Some(old) };
    profiles.migrate_floors(10.0);
    let p = profiles.keep.unwrap();
    assert_eq!((p.floor_raw_db, p.floor_db), (Some(-70.0), None));
}

#[test]
fn a_brief_sound_learns_the_sound_or_says_too_short_never_the_room() {
    let mut seed = 4;
    let p = Params { gate: true, ..only("none") };
    let n = (SR * 5.0) as usize;
    // 5 s of a quiet room with one burst of hum `secs` long in the middle.
    let mut learn = |secs: f32| {
        let mut clip = noise(n, 0.003, &mut seed);
        let start = (SR * 2.0) as usize;
        let hum = tone(150.0, (SR * secs) as usize, 0.3);
        clip[start..start + hum.len()].iter_mut().zip(&hum).for_each(|(s, h)| *s += h);
        let mut chain = Chain::default();
        chain.start_learning(Learner::new(Kind::Noise, 5.0, 0.0));
        for c in clip.chunks(FRAME) {
            chain.process(&p, &Profiles::default(), &mut c.to_vec());
        }
        chain.take_learned().map(|l| (l.kind, l.finish())).expect("finished").1
    };
    let profile = learn(0.25).expect("a quarter second is enough");
    let profiles = Profiles { noises: vec![NoiseProfile { name: "bark".into(), enabled: true, profile }], keep: None };
    let mut chain = Chain::default();
    let room = noise(SR as usize, 0.003, &mut 77);
    let hits = room.chunks(FRAME).filter(|c| {
        chain.process(&p, &profiles, &mut c.to_vec());
        chain.meters.noise_match.is_some()
    });
    assert!(hits.count() < 5, "the room counts as the burst");
    assert!(learn(0.04).unwrap_err().contains("too short"));
}

#[test]
fn a_learned_noise_right_after_you_stop_does_not_ride_the_hold() {
    let mut seed = 9;
    let p = Params { gate: true, gate_hold_ms: 400.0, vad_threshold: 0.99, ..only("none") };
    let learn = |x: &[f32]| {
        let mut c = Chain::default();
        c.start_learning(Learner::new(Kind::Noise, x.len() as f32 / SR, 0.0));
        for f in x.chunks(FRAME) {
            c.process(&p, &Profiles::default(), &mut f.to_vec());
        }
        c.take_learned().map(|l| (l.kind, l.finish())).expect("finished").1.expect("learned")
    };
    let (hiss, note) = (noise(FRAME * 200, 0.1, &mut seed), tone(200.0, FRAME * 200, 0.3));
    let keys = NoiseProfile { name: "keys".into(), enabled: true, profile: learn(&hiss) };
    let profiles = Profiles { noises: vec![keys], keep: Some(learn(&note)) };
    let mut chain = Chain::default();
    for f in note.chunks(FRAME) {
        chain.process(&p, &profiles, &mut f.to_vec());
    }
    assert!(chain.meters.gate_open, "the learned voice didn't open it: {}", chain.meters.reason);
    // Without the fix all 40 frames (the 400 ms hold) pass. The analysis window still
    // holds some of the note for the first few.
    let open = hiss.chunks(FRAME).take(40).filter(|f| {
        chain.process(&p, &profiles, &mut f.to_vec());
        chain.meters.gate_open
    });
    assert!(open.count() < 10);
}

#[test]
fn bypass_keeps_the_clip_guard_and_switching_never_replays_old_sound() {
    // A quiet mic turned up 30 dB, then a shout.
    let p = Params { bypass: true, input_gain_db: 30.0, ..Params::default() };
    let (y, chain) = run(&p, &Profiles::default(), &sine(300.0, FRAME * 20, 0.5));
    assert!(y.iter().all(|s| s.abs() <= db2lin(LIMIT_CEIL_DB) + 1e-4), "Bypass clipped");
    assert!(chain.meters.gate_open && chain.meters.reason == "bypassed");

    // Talk with noise removal on, switch it off through a pause, then on again in silence:
    // nothing from before the pause may come out.
    let (on, off) = (Params { denoise: true, ..only("none") }, only("none"));
    let mut chain = Chain::default();
    let mut feed = |p: &Params, x: &[f32]| {
        let mut peak = 0.0f32;
        for c in x.chunks(FRAME) {
            let mut f = c.to_vec();
            chain.process(p, &Profiles::default(), &mut f);
            peak = f.iter().fold(peak, |m, s| m.max(s.abs()));
        }
        peak
    };
    feed(&on, &tone(220.0, FRAME * 50, 0.3));
    feed(&off, &tone(220.0, FRAME * 5, 0.3));
    feed(&off, &vec![0.0; FRAME * 2]);
    let back_on = feed(&on, &vec![0.0; FRAME * 2]);
    assert!(back_on < 1e-3, "an old frame came back at {:.1} dB", 20.0 * back_on.log10());
}

/// Everything that can be switched, over a held note: no click, and nothing left over from before.
#[test]
fn switching_effects_bypass_and_listening_never_clicks_or_replays() {
    let fx = [
        Fx::Eq(Tone { output_db: 6.0, ..Tone::default() }),
        Fx::Deess(Deess { lookahead_ms: 10.0, mode: DeessMode::Wide, threshold_db: -60.0, lo_hz: 1000.0, ..Deess::default() }),
        Fx::Air(Air { amount: 1.0, ..Air::default() }),
        Fx::Warmth(Warmth { amount: 1.0, smooth: true, keep_level: true, ..Warmth::default() }),
        Fx::Comp(Comp { lookahead_ms: 10.0, makeup_db: 6.0, ..Comp::default() }),
    ];
    let quiet = Params { denoise: false, gate: false, agc: false, output_gain_db: -12.0, rack: Default::default(), ..Params::default() };
    let rack = |on: &dyn Fn(usize) -> bool| Params { rack: std::array::from_fn(|i| fx.get(i).map(|fx| Slot { id: i as u32 + 1, on: on(i), fx: *fx })), ..quiet.clone() };
    let all = rack(&|_| true);
    // What's switched, and to what.
    let mut cases: Vec<(String, Params, Listen)> = (0..fx.len()).map(|k| (format!("effect {k} off"), rack(&|i| i != k), Listen::Off)).collect();
    cases.push(("all off".into(), rack(&|_| false), Listen::Off));
    cases.push(("bypass".into(), Params { bypass: true, output_gain_db: 0.0, ..all.clone() }, Listen::Off));
    cases.push(("hearing noise removal".into(), all.clone(), Listen::Denoise));
    cases.push(("hearing the gate".into(), all.clone(), Listen::Gate(Part::Detector)));
    cases.extend((1..=fx.len() as u32).map(|id| (format!("hearing effect {id}"), all.clone(), Listen::Fx(id, Part::Removed))));
    for (name, other, listen) in cases {
        let mut chain = Chain::default();
        let mut feed = |x: &[f32], p: &Params, l: Listen| {
            let mut y = x.to_vec();
            chain.listen = l;
            y.chunks_mut(FRAME).for_each(|f| chain.process(p, &Profiles::default(), f));
            y
        };
        // Its highs over 10 kHz: a click has them, the note doesn't.
        let x = sine(300.0, FRAME * 300, 0.1);
        let part = |k: usize| &x[k * FRAME * 100..][..FRAME * 100];
        let y = [feed(part(0), &all, Listen::Off), feed(part(1), &other, listen), feed(part(2), &all, Listen::Off)].concat();
        let highs = |from: usize| {
            let mut hp = [0, 1].map(|_| filter::Biquad::new(BandKind::LowCut, 10_000.0, 0.707, 0.0));
            let mut y = y[(from - 20) * FRAME..(from + 8) * FRAME].to_vec();
            hp.iter_mut().for_each(|f| f.run_slice(&mut y));
            rms_db(&y[19 * FRAME..])
        };
        for at in [100, 200] {
            let (click, before) = (highs(at), highs(at - 30).max(highs(at + 60)));
            assert!(click < before.max(-90.0) + 6.0, "{name}, frame {at}: {click:.1} dB over 10 kHz, {before:.1} dB around it");
        }
        // Loud, then off through a second of silence, then on again: still silent.
        feed(&noise(FRAME * 20, 0.5, &mut 7), &all, Listen::Off);
        feed(&vec![0.0; FRAME * 100], &other, listen);
        // All but what settles under hearing (Warmth's 10 Hz cut).
        let mut back = feed(&vec![0.0; FRAME * 20], &all, Listen::Off);
        [0, 1].map(|_| filter::Biquad::new(BandKind::LowCut, 40.0, 0.707, 0.0)).iter_mut().for_each(|f| f.run_slice(&mut back));
        let peak = back.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak < 1e-4, "{name}: old sound came back at {:.1} dB", 20.0 * peak.log10());
    }
}

/// Learns your voice from a recording through the real chain (noise removal on): 2 s of a
/// room, then the recording over it, the way people use "Learn your voice". Then counts
/// how often the room alone and the talking match it:
/// `MC_WAV=voice.wav cargo test learning_on_wav -- --ignored --nocapture` (16-bit, 48 kHz).
#[test]
#[ignore]
fn learning_on_wav() {
    let voice = read_wav(&std::env::var("MC_WAV").expect("set MC_WAV"));
    let mut seed = 5;
    let mut clip: Vec<f32> = std::iter::repeat_n(0.0, 2 * SR as usize).chain(voice).collect();
    clip.truncate(clip.len() / FRAME * FRAME);
    let room = noise(clip.len(), 0.004, &mut seed);
    clip.iter_mut().zip(room).for_each(|(s, n)| *s += n);
    let p = Params::default();
    let mut chain = Chain::default();
    chain.start_learning(Learner::new(Kind::Keep, clip.len() as f32 / SR, 0.0));
    for c in clip.chunks(FRAME) {
        chain.process(&p, &Profiles::default(), &mut c.to_vec());
    }
    let keep = chain.take_learned().and_then(|l| l.finish().ok()).expect("learned");
    let profiles = Profiles { noises: vec![], keep: Some(keep) };
    let (mut room, mut talk) = ((0, 0), (0, 0));
    for (i, c) in clip.chunks(FRAME).enumerate() {
        chain.process(&p, &profiles, &mut c.to_vec());
        let hit = (chain.meters.keep_dist < p.learn_match) as u32;
        let slot = if i < 200 { &mut room } else if chain.meters.vad >= 0.5 { &mut talk } else { continue };
        *slot = (slot.0 + hit, slot.1 + 1);
    }
    let share = |(hit, all): (u32, u32)| 100.0 * hit as f32 / all.max(1) as f32;
    println!("room alone matched {:.0}% of {} frames, talking {:.0}% of {}", share(room), room.1, share(talk), talk.1);
    assert!(share(room) < 5.0 && share(talk) > 60.0);
}

#[test]
fn compressor_hits_ratio() {
    let mut p = only("comp");
    *p.comp_mut().unwrap() = Comp { threshold_db: -20.0, ratio: 4.0, makeup_db: 0.0, ..*p.comp().unwrap() };
    let (y, _) = run(&p, &Profiles::default(), &sine(1000.0, FRAME * 100, 0.9));
    // -0.9 dB peak in, 19.1 dB over a -20 dB threshold at 4:1 -> about -15.2 dB out.
    let out = peak_db(&y[FRAME * 80..]);
    assert!((out + 15.2).abs() < 2.0, "got {out}");
}

#[test]
fn flat_eq_is_transparent() {
    let band = |kind, freq| Some(Band::new(kind, freq, 0.707, 0.0));
    // A 0 dB bell and a disabled band must not touch 1 kHz either.
    let off = Some(Band { on: false, ..Band::new(BandKind::Bell, 1000.0, 1.0, 12.0) });
    let bands = Bands::from(&[band(BandKind::LowCut, 20.0), band(BandKind::Bell, 1000.0), off][..]);
    let mut y = sine(1000.0, FRAME * 20, 0.5);
    let x = y.clone();
    EqState::default().run(&Tone { bands, ..Tone::default() }, None, &mut y, &mut FxMeter::default());
    assert!((rms_db(&y[FRAME * 10..]) - rms_db(&x[FRAME * 10..])).abs() < 0.1);
}

#[test]
fn eq_curve_matches_settings() {
    let mut t = Tone::default();
    t.bands[0] = Some(Band::new(BandKind::LowCut, 100.0, 0.707, 0.0));
    t.bands[3] = Some(Band::new(BandKind::Bell, 2000.0, 1.0, 6.0));
    // 450 Hz sits between the low cut and the Q=1 bell's skirt.
    let c = eq_curve(&t, &[0.0; BANDS], &[100.0, 450.0, 2000.0]);
    assert!((c[0] + 3.0).abs() < 0.3, "low cut corner {}", c[0]);
    assert!(c[1].abs() < 0.5, "passband {}", c[1]);
    assert!((c[2] - 6.0).abs() < 0.2, "bell peak {}", c[2]);
}

#[test]
fn band_kinds_have_their_shapes() {
    let at = |kind, f| band_response(&Band::new(kind, 1000.0, 0.707, 9.0), &[f])[0];
    assert!((at(BandKind::HighCut, 1000.0) + 3.0).abs() < 0.3, "high cut corner");
    assert!(at(BandKind::HighCut, 8000.0) < -30.0, "high cut stopband");
    assert!(at(BandKind::Notch, 1000.0) < -40.0, "notch centre");
    assert!(at(BandKind::Notch, 100.0).abs() < 0.2, "notch away from centre");
    assert!((at(BandKind::LowShelf, 50.0) - 9.0).abs() < 0.3, "low shelf plateau");
    assert!((at(BandKind::HighShelf, 15_000.0) - 9.0).abs() < 0.5, "high shelf plateau");
}

#[test]
fn gate_hysteresis_keeps_a_fading_note_open() {
    let p = Params { gate: true, gate_threshold_db: -40.0, gate_hysteresis_db: 6.0, ..only("none") };
    // Loud, then settling at -44 dB RMS: between the -46 close and -40 open thresholds.
    let mut x = sine(300.0, FRAME * 50, 0.3);
    x.extend(sine(300.0, FRAME * 50, 0.0089));
    let (_, chain) = run(&p, &Profiles::default(), &x);
    assert!(chain.meters.gate_open, "faded note closed: {}", chain.meters.reason);
    // The same level from cold never opens it.
    let (_, chain) = run(&p, &Profiles::default(), &sine(300.0, FRAME * 50, 0.0089));
    assert_eq!(chain.meters.reason, "quiet");
}

#[test]
fn deesser_cuts_hiss_not_voice() {
    let mut p = only("deess");
    *p.deess_mut().unwrap() = Deess { threshold_db: -30.0, ..Deess::default() };
    let s = sine(8000.0, FRAME * 50, 0.5);
    let (y, _) = run(&p, &Profiles::default(), &s);
    let cut = rms_db(&s[FRAME * 20..]) - rms_db(&y[FRAME * 20..]);
    assert!((9.0..=12.5).contains(&cut), "8 kHz cut {cut} dB");

    let v = sine(300.0, FRAME * 50, 0.5);
    let (y, _) = run(&p, &Profiles::default(), &v);
    let cut = rms_db(&v[FRAME * 20..]) - rms_db(&y[FRAME * 20..]);
    assert!(cut.abs() < 0.5, "300 Hz changed by {cut} dB");
}

#[test]
fn auto_level_reaches_target() {
    let p = Params { agc_target_db: -22.0, ..only("agc") };
    // Sine RMS is peak - 3 dB, so 0.045 peak = -30 dB RMS: needs +8 dB.
    let (y, chain) = run(&p, &Profiles::default(), &sine(1000.0, FRAME * 500, 0.045));
    let out = rms_db(&y[FRAME * 400..]);
    assert!((out + 22.0).abs() < 1.0, "got {out} dB, gain {}", chain.meters.agc_db);
}

#[test]
fn warmth_meter_reads_nothing_in_silence() {
    let mut p = only("none");
    assert!(p.add_fx(FxKind::Warmth.new()));
    let w = p.rack.iter().position(|s| s.is_some_and(|s| s.on && s.fx.kind() == FxKind::Warmth)).unwrap();
    let mut chain = Chain::default();
    let level = |chain: &mut Chain, x: &[f32]| {
        for c in x.chunks(FRAME) {
            chain.process(&p, &Profiles::default(), &mut c.to_vec());
        }
        chain.meters.fx[w].level_db
    };
    let talking = level(&mut chain, &tone(150.0, FRAME * 30, 0.1));
    assert!((-45.0..-5.0).contains(&talking), "harmonics {talking} dB while talking");
    let quiet = level(&mut chain, &vec![0.0; FRAME * 5]);
    assert!(quiet < -60.0, "harmonics {quiet} dB in silence");
}

#[test]
fn deepfilternet_takes_over_from_rnnoise_and_hands_back() {
    let mut seed = 7;
    let hiss = noise(FRAME * 60, 0.05, &mut seed);
    let deep = Params { denoise: true, denoiser: Denoiser::DeepFilterNet, ..only("none") };
    let mut chain = Chain::default();
    for c in hiss.chunks(FRAME) {
        chain.process(&deep, &Profiles::default(), &mut c.to_vec());
    }
    assert_eq!(chain.noise.deep_mix, 1.0, "DeepFilterNet never came in");
    assert!(chain.meters.denoise_db > 6.0, "denoise {} dB", chain.meters.denoise_db);
    // Back to RNNoise: DeepFilterNet fades out over one frame, then stops running.
    let light = Params { denoiser: Denoiser::RNNoise, ..deep.clone() };
    for c in hiss.chunks(FRAME).take(3) {
        let mut f = c.to_vec();
        chain.process(&light, &Profiles::default(), &mut f);
        assert!(f.iter().all(|s| s.is_finite()));
    }
    assert_eq!((chain.noise.deep_mix, chain.noise.deep_run), (0.0, 0));
}

/// A second of hiss, then a soft hollow note over it, the kind the engines take for noise.
fn soft_note(frames: usize) -> Vec<f32> {
    let hiss = noise(frames * FRAME, 0.004, &mut 5);
    let note = (0..frames * FRAME).map(|i| {
        let t = i as f32 / SR;
        let loud = ((t - 1.0) * 2.0).clamp(0.0, 1.0);
        let ph = TAU * 420.0 * t + 1.5 * (TAU * 5.0 * t).sin();
        loud * 0.02 * (ph.sin() + 0.15 * (2.0 * ph).sin())
    });
    note.zip(hiss).map(|(a, b)| a + b).collect()
}

#[test]
fn the_guard_keeps_a_soft_note_and_only_that() {
    let x = soft_note(800);
    let hiss = noise(x.len(), 0.004, &mut 5);
    let at = |y: &[f32]| rms_db(&y[FRAME * 600..FRAME * 799]);
    for denoiser in [Denoiser::RNNoise, Denoiser::DeepFilterNet] {
        let on = Params { denoise: true, denoiser, ..only("none") };
        let off = Params { denoise_guard: 0.0, ..on.clone() };
        let (kept, chain) = run(&on, &Profiles::default(), &x);
        let (lost, _) = run(&off, &Profiles::default(), &x);
        let (kept, lost, hiss) = (at(&kept) - at(&x), at(&lost) - at(&x), at(&run(&on, &Profiles::default(), &hiss).0) - at(&hiss));
        assert!(chain.meters.holding && kept > -3.0, "{denoiser:?} left {kept} dB of the note");
        assert!(denoiser == Denoiser::RNNoise || lost < -10.0, "nothing to guard: {lost} dB");
        assert!(hiss < -30.0, "{denoiser:?} left {hiss} dB of the hiss");
    }
}

#[test]
fn deepfilternet_rests_in_an_empty_room_until_something_sounds() {
    let mut x = noise(FRAME * 601, 0.002, &mut 7);
    x[FRAME * 600..].iter_mut().zip(tone(220.0, FRAME, 0.03)).for_each(|(s, t)| *s += t);
    let p = Params { denoise: true, denoiser: Denoiser::DeepFilterNet, ..only("none") };
    let mut chain = Chain::default();
    let rests: Vec<bool> = x
        .chunks_mut(FRAME)
        .map(|f| {
            chain.process(&p, &Profiles::default(), f);
            chain.noise.dfn.rest
        })
        .collect();
    let share = rests[200..600].iter().filter(|r| **r).count() as f32 / 400.0;
    assert!(share > 0.7, "runs for nothing in {:.0}% of the frames", (1.0 - share) * 100.0);
    assert!(!rests[600], "slept through the first note");
}

/// One bad sample from a driver must not stay in a filter for good, and nothing here may allocate.
#[test]
fn a_bad_sample_passes_and_nothing_allocates() {
    let mut x = soft_note(500);
    (x[FRAME * 200], x[FRAME * 210]) = (f32::NAN, f32::INFINITY);
    for denoiser in [Denoiser::RNNoise, Denoiser::DeepFilterNet] {
        let p = Params { denoise: true, denoiser, ..only("none") };
        let (mut chain, mut y) = (Chain { viz: true, ..Chain::default() }, x.clone());
        let before = ALLOCATED.get();
        y.chunks_mut(FRAME).for_each(|f| chain.process(&p, &Profiles::default(), f));
        assert_eq!(ALLOCATED.get(), before, "{denoiser:?} allocates");
        assert!(y.iter().all(|s| s.is_finite()), "{denoiser:?} lets it out");
        assert!(chain.meters.holding, "{denoiser:?} never got over it");
    }
}

#[test]
fn an_empty_room_goes_quiet_whatever_the_engine_thinks() {
    // a very quiet room, which DeepFilterNet alone mostly leaves as it is
    let x = noise(FRAME * 500, 0.0002, &mut 7);
    for denoiser in [Denoiser::RNNoise, Denoiser::DeepFilterNet] {
        let (y, _) = run(&Params { denoise: true, denoiser, ..only("none") }, &Profiles::default(), &x);
        let left = rms_db(&y[FRAME * 300..]) - rms_db(&x[FRAME * 300..]);
        assert!(left < -28.0, "{denoiser:?} left {left} dB of the room");
    }
}

/// A mic muted at its switch sends zeros. That isn't the room, so unmuting is as quiet as before.
#[test]
fn a_muted_mic_doesnt_wipe_the_learned_room() {
    // the very quiet room again: only knowing it takes it out
    let mut x = noise(FRAME * 900, 0.0002, &mut 7);
    x[FRAME * 400..FRAME * 800].fill(0.0);
    let on = Params { denoise: true, denoiser: Denoiser::DeepFilterNet, ..only("none") };
    let mut chain = Chain::default();
    let mut left = [1e-12f32; 2];
    for (i, f) in x.chunks_mut(FRAME).enumerate() {
        chain.process(&on, &Profiles::default(), f);
        match i {
            350..400 => left[0] += f.iter().map(|s| s * s).sum::<f32>(),
            802..852 => left[1] += f.iter().map(|s| s * s).sum::<f32>(),
            _ => {}
        }
    }
    let more = 10.0 * (left[1] / left[0]).log10();
    println!("{more} dB more of the room after a mute");
    assert!(more < 6.0, "{more} dB more of the room after a mute");
}

#[test]
fn what_you_hear_removed_and_what_stays_make_the_mic() {
    let x = soft_note(100);
    let p = Params { denoise: true, ..only("none") };
    let (kept, _) = run(&p, &Profiles::default(), &x);
    let mut chain = Chain { listen: Listen::Denoise, ..Chain::default() };
    let mut removed = x.clone();
    removed.chunks_mut(FRAME).for_each(|f| chain.process(&p, &Profiles::default(), f));
    // the limiter adds its own delay to noise removal's frame
    assert!((4000..x.len()).all(|i| (x[i - FRAME] - kept[i] - removed[i]).abs() < 1e-5));
}

#[test]
fn no_control_of_noise_removal_clicks() {
    let mut x = tone(260.0, FRAME * 260, 0.3);
    x.iter_mut().zip(noise(FRAME * 260, 0.002, &mut 9)).for_each(|(s, n)| *s += n);
    let base = Params { denoise: true, ..only("none") };
    let set = |f: fn(&mut Params)| {
        let mut p = base.clone();
        f(&mut p);
        p
    };
    let all = [
        ("engine", set(|p| p.denoiser = Denoiser::DeepFilterNet)),
        ("off", set(|p| p.denoise = false)),
        ("bypass", set(|p| p.bypass = true)),
        ("strength", set(|p| p.denoise_strength = 0.0)),
        ("limit", set(|p| p.denoise_limit_db = 6.0)),
        ("guard", set(|p| p.denoise_guard = 0.0)),
        ("bands", set(|p| p.denoise_bands = [0.0, 1.0, 0.0, 1.0, 0.0])),
        ("strict", set(|p| p.denoise_strict = 1.0)),
        ("level", set(|p| (p.denoise_auto_level, p.denoise_level_db) = (false, 40.0))),
    ];
    for deep in [false, true] {
        for (name, to) in &all {
            let (mut from, mut to) = (base.clone(), to.clone());
            if deep {
                from.denoiser = Denoiser::DeepFilterNet;
                to.denoiser = if *name == "engine" { Denoiser::RNNoise } else { Denoiser::DeepFilterNet };
            }
            let mut chain = Chain::default();
            let mut y = x.clone();
            for (i, f) in y.chunks_mut(FRAME).enumerate() {
                chain.process(if (100..180).contains(&i) { &to } else { &from }, &Profiles::default(), f);
            }
            // a click is a jump: the third difference shows it over the note's harmonics
            let jump = |from: usize, to: usize| y[from * FRAME..to * FRAME].windows(4).map(|w| (w[3] - 3.0 * w[2] + 3.0 * w[1] - w[0]).abs()).fold(0.0f32, f32::max);
            let usual = jump(60, 99).max(jump(150, 179)).max(jump(230, 259));
            let worst = jump(99, 125).max(jump(179, 205)) / usual;
            assert!(worst < 2.5, "{name} clicks: {worst:.1} times the note's own jumps, deep {deep}");
        }
    }
}

#[test]
fn visual_meters_track_their_stages() {
    let mut seed = 3;
    // Noise removal on plain hiss takes a lot out.
    let p = Params { denoise: true, ..only("none") };
    let (_, chain) = run(&p, &Profiles::default(), &noise(FRAME * 100, 0.05, &mut seed));
    assert!(chain.meters.denoise_db > 6.0, "denoise {} dB", chain.meters.denoise_db);
    assert!(chain.meters.spec_clean.0.iter().any(|&d| d > -100.0), "clean spectrum not drawn");
    let off = |i: usize| chain.meters.room.0[i] - chain.meters.spec_in.0[i];
    let over = (0..SPEC_BINS).map(off).sum::<f32>() / SPEC_BINS as f32;
    assert!(over.abs() < 2.0, "the room it learned lies {over:.1} dB beside the hiss that is there");
    assert!(chain.meters.cut.0[30] > 6.0, "cut {} dB", chain.meters.cut.0[30]);

    // +20 dB into the limiter: about 19 dB of limiting, nothing above the ceiling.
    let p = Params { output_gain_db: 20.0, ..only("none") };
    let (y, chain) = run(&p, &Profiles::default(), &sine(1000.0, FRAME * 20, 0.9));
    assert!((chain.meters.lim_db - 19.3).abs() < 1.0, "limiting {} dB", chain.meters.lim_db);
    assert!(y.iter().all(|s| s.abs() <= db2lin(LIMIT_CEIL_DB) + 1e-4));

    // An "s" well over the de-esser threshold shows up on its detector.
    let mut p = only("deess");
    *p.deess_mut().unwrap() = Deess { threshold_db: -30.0, ..Deess::default() };
    let (_, chain) = run(&p, &Profiles::default(), &sine(8000.0, FRAME * 20, 0.5));
    assert!(chain.meters.fx[1].level_db > -30.0, "detector {} dB", chain.meters.fx[1].level_db);
}

#[test]
fn spectrum_peaks_at_the_tone() {
    let (_, chain) = run(&only("none"), &Profiles::default(), &sine(1000.0, FRAME * 10, 0.5));
    let s = chain.meters.spec_out.0;
    let peak = (0..SPEC_BINS).max_by(|&a, &b| s[a].total_cmp(&s[b])).unwrap();
    let lo = SPEC_LO * SPEC_SPAN.powf(peak as f32 / SPEC_BINS as f32);
    let hi = SPEC_LO * SPEC_SPAN.powf((peak + 1) as f32 / SPEC_BINS as f32);
    assert!(lo <= 1000.0 && 1000.0 <= hi * 1.05, "peak bin {lo}-{hi} Hz");
    assert!((s[peak] + 6.0).abs() < 1.5, "0.5 amplitude should read -6 dB, got {}", s[peak]);
}

/// Effects as 0.13 saved them: they load, and sound the same (every newer setting at the value
/// that changes nothing).
#[test]
fn effects_saved_before_their_new_settings_load() {
    let old = "(rack:(\
        Some((id:1,on:true,fx:Eq(bands:(Some((kind:LowCut,freq:80.0,gain_db:0.0,q:0.707,on:true)),None,Some((kind:Bell,freq:2000.0,gain_db:3.0,q:1.0,on:false)),None,None)))),\
        Some((id:2,on:false,fx:Air(amount:0.4))),\
        Some((id:3,on:true,fx:Deess(threshold_db:-31.0))),\
        Some((id:4,on:true,fx:Warmth(amount:0.2))),\
        Some((id:5,on:true,fx:Comp((threshold_db:-19.0,ratio:3.0,attack_ms:5.0,release_ms:120.0,makeup_db:4.0)))),\
        Some((id:6,on:true,fx:Plugin(key:7))),\
        None,None,None,None,None,None))";
    let p: Params = ron::from_str(old).unwrap();
    let mut bands = Bands::default();
    bands[0] = Some(Band::new(BandKind::LowCut, 80.0, 0.707, 0.0));
    bands[2] = Some(Band { on: false, ..Band::new(BandKind::Bell, 2000.0, 1.0, 3.0) });
    let want = [
        (true, Fx::Eq(Tone { bands, ..Tone::default() })),
        (false, Fx::Air(Air { amount: 0.4, ..Air::default() })),
        (true, Fx::Deess(Deess { threshold_db: -31.0, ..Deess::default() })),
        (true, Fx::Warmth(Warmth { amount: 0.2, ..Warmth::default() })),
        (true, Fx::Comp(Comp { threshold_db: -19.0, ..Comp::default() })),
        (true, Fx::Plugin { key: 7 }),
    ];
    let got: Vec<_> = p.rack.iter().flatten().map(|s| (s.on, s.fx)).collect();
    assert_eq!(got, want);
    // And back: what this version saves, it reads, and nothing in it is out of range.
    let mut again: Params = ron::from_str(&ron::to_string(&p).unwrap()).unwrap();
    assert_eq!(again, p);
    again.sanitize();
    assert_eq!(again, p);
    assert_eq!(db2lin(LIMIT_CEIL_DB), 0.97);
}

/// Tone's and Tame loud parts' Character reaches the sound: Warm adds a 2nd harmonic, Clean none.
#[test]
fn character_colours_the_eq_and_the_compressor() {
    let quiet = Params { denoise: false, gate: false, agc: false, rack: Default::default(), ..Params::default() };
    let x = sine(200.0, FRAME * 100, 0.15);
    let second = |fx: Fx| {
        let mut p = quiet.clone();
        p.rack[0] = Some(Slot { id: 1, on: true, fx });
        let y = run(&p, &Profiles::default(), &x).0;
        // A whole number of turns of 400 Hz.
        let part = &y[FRAME * 50..FRAME * 90];
        let (s, c) = part.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, y)| {
            let (sin, cos) = (TAU * 400.0 * i as f32 / SR).sin_cos();
            (s + y * sin, c + y * cos)
        });
        20.0 * (s.hypot(c) * 2.0 / part.len() as f32).max(1e-9).log10()
    };
    for (name, fx) in [
        ("EQ", (|character| Fx::Eq(Tone { character, ..Tone::default() })) as fn(Character) -> Fx),
        ("compressor", |character| Fx::Comp(Comp { character, threshold_db: 0.0, ..Comp::default() })),
    ] {
        let (clean, warm) = (second(fx(Character::Clean)), second(fx(Character::Warm)));
        assert!(clean < -90.0 && warm > -60.0, "{name}: 2nd harmonic {clean:.0} dB clean, {warm:.0} dB warm");
    }
}
