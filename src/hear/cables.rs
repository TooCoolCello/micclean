//! How long your voice takes to your ears, measured on the VB-Audio test cables: no sound on any
//! real device. A tone with a chirp each second goes into CABLE-A Input, so CABLE-A Output is "the
//! mic"; Hear myself plays into CABLE-B Input, "the headphones"; CABLE-B Output records that. A
//! cable takes 35 to 60 ms itself, another time at every start, so a second player puts a mark
//! into CABLE-B Input beside Hear myself, at a time known from the cable's own clock.
//! `MC_SECS=60 cargo test -- --ignored on_the_cables --nocapture --test-threads 1`

use super::side::{self, How, Run};
use super::win::{self, Mic};
use super::{Feed, Job, Knobs, Level, Say, Source, Way};
use crate::audio::{self, Devices, Engine, Shared};
use crate::dsp::Params;
use std::f64::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{sleep, spawn};
use std::time::Duration;
use wasapi::Direction;

pub const MIC_IN: &str = "CABLE-A Input (VB-Audio Virtual Cable A)";
pub const MIC: &str = "CABLE-A Output (VB-Audio Virtual Cable A)";
pub const EARS: &str = "CABLE-B Input (VB-Audio Virtual Cable B)";
const EARS_OUT: &str = "CABLE-B Output (VB-Audio Virtual Cable B)";
/// Where the others' sound goes meanwhile.
const SENT: &str = "CABLE-D Input (VB-Audio Cable D)";
const RATE: usize = 48_000;
const CHIRP: usize = 480;

/// A quiet steady tone, so a gap anywhere shows, and a loud 10 ms chirp at the start of each second.
#[derive(Clone, Copy)]
struct Signal {
    tone: f64,
    from: f64,
    to: f64,
}

const VOICE: Signal = Signal { tone: 997.0, from: 1500.0, to: 5000.0 };
const MARK: Signal = Signal { tone: 1777.0, from: 8000.0, to: 12000.0 };

impl Signal {
    fn chirp(self, k: usize) -> f64 {
        let (t, len) = (k as f64 / RATE as f64, CHIRP as f64 / RATE as f64);
        let turns = self.from * t + (self.to - self.from) * t * t / (2.0 * len);
        if k < CHIRP { (TAU * turns).sin() * (std::f64::consts::PI * t / len).sin() * 0.3 } else { 0.0 }
    }

    fn at(self, i: usize) -> f32 {
        let k = i % RATE; // whole periods of the tone in a second, so it repeats
        (self.chirp(k) + (TAU * self.tone * k as f64 / RATE as f64).sin() * 0.05) as f32
    }

    /// Where its chirps are in `x`, in samples and between them: one a second.
    fn chirps(self, x: &[f32]) -> Vec<f64> {
        let like: Vec<f32> = (0..CHIRP).map(|k| self.chirp(k) as f32).collect();
        let score = |at: usize| x[at..at + CHIRP].iter().zip(&like).map(|(a, b)| a * b).sum::<f32>();
        let best = |r: std::ops::Range<usize>| r.max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap();
        // A whole second around each, as far as a delay can jump; one that a gap cut up isn't in it.
        let whole = like.iter().map(|s| s * s).sum::<f32>() * 0.7;
        let (mut out, mut mid) = (Vec::new(), best(1..RATE));
        while mid + RATE / 2 + CHIRP < x.len() {
            let at = best(mid.saturating_sub(RATE / 2).max(1)..mid + RATE / 2);
            // Between the samples, by the parabola through the three around the top.
            let (l, m, r) = (score(at - 1), score(at), score(at + 1));
            if m > whole {
                out.push(at as f64 + (0.5 * (l - r) / (l - 2.0 * m + r)) as f64);
            }
            mid += RATE;
        }
        out
    }
}

/// Plays it until `stop`. Returns when its first sample played by the cable's own clock, as often
/// as it looked (now, that): it moves when the player itself comes too late.
fn player(name: &str, s: Signal, stop: &AtomicBool) -> Vec<(f64, f64)> {
    let _ = wasapi::initialize_mta();
    let dev = win::open(Direction::Render, name, None).expect(name);
    let render = dev.client.get_audiorenderclient().unwrap();
    let clock = dev.client.get_audioclock().unwrap();
    let hz = clock.get_frequency().unwrap() as f64;
    let (size, mut pos, mut starts) = (dev.client.get_buffer_size().unwrap() as usize, 0, Vec::new());
    crate::audio::pro_audio_priority();
    let fill = |pos: &mut usize| {
        let n = size - dev.client.get_current_padding().unwrap() as usize;
        let mono: Vec<f32> = (*pos..*pos + n).map(|i| s.at(i)).collect();
        let mut bytes = vec![0; n * dev.ch * 4];
        crate::audio::encode(&mono, dev.ch, 4, true, &mut bytes);
        render.write_to_device(n, &bytes, None).unwrap();
        *pos += n;
    };
    fill(&mut pos);
    dev.client.start_stream().unwrap();
    while !stop.load(Relaxed) {
        dev.event.wait_for_event(1000).expect("the cable stopped");
        fill(&mut pos);
        let (at, qpc) = clock.get_position().unwrap();
        starts.push((qpc as f64 / 1e7, qpc as f64 / 1e7 - at as f64 / hz));
    }
    starts
}

/// What the cable itself took each time, in seconds: `heard` against when it was played.
fn transit(played: &[(f64, f64)], heard: &[f64]) -> Vec<f64> {
    heard.iter().map(|t| (t - median(&mut played.iter().filter(|p| (p.0 - t).abs() < 0.3).map(|p| p.1).collect::<Vec<_>>())).rem_euclid(1.0)).collect()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

struct Take {
    x: Vec<f32>,
    /// Where the driver says each packet ended: (sample, time).
    ends: Vec<(usize, f64)>,
}

fn recorder(name: &str, stop: &AtomicBool) -> Take {
    let _ = wasapi::initialize_mta();
    let mut mic = Mic::open(name, None, false).expect(name);
    assert_eq!(mic.dev.rate as usize, RATE);
    mic.dev.client.start_stream().unwrap();
    crate::audio::pro_audio_priority();
    let mut t = Take { x: Vec::with_capacity(RATE * 120), ends: Vec::new() };
    while !stop.load(Relaxed) {
        mic.dev.event.wait_for_event(1000).expect("the cable stopped");
        let had = t.x.len();
        let end = mic.take(&mut t.x).unwrap();
        if t.x.len() > had {
            t.ends.push((t.x.len(), end));
        }
    }
    t
}

impl Take {
    /// When a sample was heard: from the packets of the second around it, their middle one.
    fn time(&self, at: f64) -> f64 {
        median(&mut self.ends.iter().filter(|e| (e.0 as f64 - at).abs() < RATE as f64 / 2.0).map(|e| e.1 - (e.0 as f64 - at) / RATE as f64).collect::<Vec<_>>())
    }

    fn times(&self, s: Signal) -> Vec<f64> {
        s.chirps(&self.x).into_iter().map(|at| self.time(at)).collect()
    }

    /// Where the tones break off or jump, away from the chirps (20 ms around each isn't looked at).
    fn gaps(&self, tones: &[Signal]) -> Vec<usize> {
        let mut y: Vec<f64> = self.x.iter().map(|&s| s as f64).collect();
        for s in tones {
            let k = 2.0 * (TAU * s.tone / RATE as f64).cos();
            y = (0..y.len()).map(|i| if i < 2 { 0.0 } else { y[i] + y[i - 2] - k * y[i - 1] }).collect();
        }
        let near: Vec<usize> = tones.iter().flat_map(|s| s.chirps(&self.x)).map(|at| at as usize).collect();
        let mut out: Vec<usize> = Vec::new();
        for (i, y) in y.iter().enumerate().skip(8) {
            let hit = y.abs() > 0.0005 && !near.iter().any(|&c| i + 480 > c && i < c + CHIRP + 480);
            if hit && out.last().is_none_or(|&l| i > l + RATE / 10) {
                out.push(i);
            }
        }
        out
    }

    /// How far `s`'s tone jumped at `i`, against the other one's: 1 = all of it.
    fn jump(&self, i: usize, s: Signal, other: Signal) -> f64 {
        let fit = |from: usize| {
            // Least squares over 20 ms by going round a few times: each tone's share, then what's left.
            let (mut c, n) = ([(0.0, 0.0); 2], 960);
            for _ in 0..8 {
                for (j, tone) in [s.tone, other.tone].into_iter().enumerate() {
                    let w = |t: f64, k: usize| (TAU * t * (from + k) as f64 / RATE as f64).sin_cos();
                    let o = [other.tone, s.tone][j];
                    let (mut a, mut b) = (0.0, 0.0);
                    for k in 0..n {
                        let ((si, co), (so, cc)) = (w(tone, k), w(o, k));
                        let left = self.x[from + k] as f64 - c[1 - j].0 * so - c[1 - j].1 * cc;
                        (a, b) = (a + left * si, b + left * co);
                    }
                    c[j] = (a * 2.0 / n as f64, b * 2.0 / n as f64);
                }
            }
            c[0]
        };
        if i < 1200 || i + 2200 > self.x.len() {
            return 1.0;
        }
        let ((a, b), (c, d)) = (fit(i - 1100), fit(i + 1200));
        (a - c).hypot(b - d) / a.hypot(b)
    }
}

pub struct Heard {
    /// Mic to headphones, per second, in ms.
    pub ms: Vec<f64>,
    /// What CABLE-B took itself, in ms.
    pub cable: f64,
    pub gaps: usize,
    /// Gaps the cables made themselves.
    pub theirs: usize,
}

impl Heard {
    pub fn show(&self, what: &str) {
        let mut v = self.ms.clone();
        v.sort_by(f64::total_cmp);
        println!("{what}: {:.1} ms (lowest {:.1}, highest {:.1}, {} looks), {} gaps; the cable's own {:.1} ms and {} gaps", v[v.len() / 2], v[0], v[v.len() - 1], v.len(), self.gaps, self.cable, self.theirs);
    }
}

fn secs() -> u64 {
    std::env::var("MC_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(10)
}

/// Runs `start`'s Hear myself for MC_SECS between the two cables. `during` gets it once a second.
pub fn heard<T>(start: impl FnOnce() -> T, mut during: impl FnMut(&mut T)) -> Heard {
    // As the app runs, not at the low priority tests are built and run with.
    // SAFETY: only this process' own class.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, NORMAL_PRIORITY_CLASS, SetPriorityClass};
        SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let s = [(); 4].map(|_| stop.clone());
    let [s1, s2, s3, s4] = s;
    let play = spawn(move || player(MIC_IN, VOICE, &s1));
    let mark = spawn(move || player(EARS, MARK, &s2));
    let mut it = start();
    sleep(Duration::from_secs(4)); // it settles
    let (a, b) = (spawn(move || recorder(MIC, &s3)), spawn(move || recorder(EARS_OUT, &s4)));
    for _ in 0..secs() {
        sleep(Duration::from_secs(1));
        during(&mut it);
    }
    stop.store(true, Relaxed);
    let (a, b) = (a.join().unwrap(), b.join().unwrap());
    play.join().unwrap();
    let mark = mark.join().unwrap();
    drop(it);
    let cable = median(&mut transit(&mark, &b.times(MARK)));
    let ta = a.times(VOICE);
    // Which chirp is which: the last one the mic heard before it.
    let ms: Vec<f64> = b.times(VOICE).iter().map(|t| t - cable).filter_map(|t| ta.iter().rev().find(|a| **a < t).map(|a| t - a)).filter(|d| *d < 0.9).collect();
    let delay = median(&mut ms.clone());
    // Not Hear myself's: a gap that the mark has too, or that was in the mic already.
    let mic: Vec<f64> = a.gaps(&[VOICE]).iter().map(|&i| a.time(i as f64) + delay + cable).collect();
    let all = b.gaps(&[VOICE, MARK]);
    let theirs = all.iter().filter(|&&i| b.jump(i, MARK, VOICE) > 0.1 || mic.iter().any(|t| (t - b.time(i as f64)).abs() < 0.02)).count();
    Heard { ms: ms.iter().map(|s| s * 1000.0).collect(), cable: cable * 1000.0, gaps: all.len() - theirs, theirs }
}

/// The cables themselves: from when one says it played a sample to when it says it recorded it.
#[test]
#[ignore]
fn the_cables_own_delay_on_the_cables() {
    for (name, out) in [(MIC_IN, MIC), (EARS, EARS_OUT)] {
        let stop = Arc::new(AtomicBool::new(false));
        let (s, r) = (stop.clone(), stop.clone());
        let (play, rec) = (spawn(move || player(name, VOICE, &s)), spawn(move || recorder(out, &r)));
        sleep(Duration::from_secs(secs()));
        stop.store(true, Relaxed);
        let (start, t) = (play.join().unwrap(), rec.join().unwrap());
        let late = transit(&start, &t.times(VOICE));
        println!("{out}: {:.2} ms, {} gaps", median(&mut late.clone()) * 1000.0, t.gaps(&[VOICE]).len());
    }
}

/// Hear myself as the app runs it: cleaned in a thread, raw in its helper process.
struct Mine {
    run: Option<Run>,
    ear: Arc<Mutex<Option<Feed>>>,
    said: Vec<Say>,
}

impl Mine {
    fn new(ear: Arc<Mutex<Option<Feed>>>) -> Self {
        Self { run: None, ear, said: Vec::new() }
    }

    fn start(&mut self, raw: bool, fast: Option<Way>, out: &str) {
        let mut run = Run::start(&Job { out: out.into(), mic: raw.then(|| (MIC.into(), None)), fast }, &self.ear);
        run.turn(Level { db: 0.0, mute: false });
        self.run = Some(run);
    }

    fn listen(&mut self) {
        self.said.extend(self.run.iter().flat_map(|r| r.says.try_iter()));
    }

    /// Ends it and waits for that.
    fn stop(&mut self) {
        self.listen();
        *self.ear.lock().unwrap() = None;
        if let Some(Run { how, says, .. }) = self.run.take() {
            if let How::Thread(k) = &how {
                k.close();
            }
            drop(how);
            self.said.extend(says.iter());
        }
    }
}

impl Drop for Mine {
    fn drop(&mut self) {
        self.stop();
        let (mut ms, mut rest) = (Vec::new(), Vec::new());
        for s in &self.said {
            if let Say::Delay(d) = s { ms.push(f64::from(*d)) } else { rest.push(s) }
        }
        println!("it said {rest:?} and {:.1} ms", if ms.is_empty() { f64::NAN } else { median(&mut ms) });
    }
}

/// What the helper process runs in these tests, where there's no main() of ours.
#[test]
#[ignore]
fn the_helper() {
    let Ok(args) = std::env::var("MC_HELPER") else { return };
    println!(); // ends the test runner's own line
    let start = std::time::Instant::now();
    side::helper(&args.lines().map(String::from).collect::<Vec<_>>());
    let (t, mut cpu) = (start.elapsed().as_secs_f64(), [0u64; 4]);
    // SAFETY: this process, and four FILETIMEs as the u64 they are.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let [a, b, c, d] = cpu.each_mut().map(|t| std::ptr::from_mut(t).cast());
        GetProcessTimes(GetCurrentProcess(), a, b, c, d);
    }
    println!("{}", serde_json::to_string(&Say::Log(format!("{:.2}% of a core over {t:.0} s", (cpu[2] + cpu[3]) as f64 / 1e5 / t))).unwrap());
    std::process::exit(0);
}

/// Raw, through Windows, in the helper, and then with Windows' smallest steps for the mic too, if
/// the cable has any.
#[test]
#[ignore]
fn raw_on_the_cables() {
    for _ in 0..3 {
        let start = std::time::Instant::now();
        println!("a faster way: {:?}, found in {:.1} ms", win::faster(MIC, None, EARS), start.elapsed().as_secs_f64() * 1000.0);
    }
    let periods = |dir, name| win::look(dir, name).unwrap().2.map(|p| (p.min, p.fundamental, p.default));
    let steps = periods(Direction::Capture, MIC);
    println!("periods (smallest, in steps of, usual): mic {steps:?}, headphones {:?}", periods(Direction::Render, EARS));
    for fast in [None, Some(Way::Steps)].into_iter().take(1 + steps.is_some() as usize) {
        let what = if fast.is_some() { "raw, smallest steps" } else { "raw" };
        let start = || {
            let mut mine = Mine::new(Arc::default());
            mine.start(true, fast, EARS);
            mine
        };
        heard(start, Mine::listen).show(what);
    }
}

/// Tacet's own engine from the mic to `out`, with nothing cleaned: that's its shortest way.
fn engine(out: &str) -> (Engine, Arc<Mutex<Shared>>) {
    let shared = Shared { params: Params { bypass: true, ..Default::default() }, params_ver: 1, ..Default::default() };
    let shared = Arc::new(Mutex::new(shared));
    let d = Devices { input: MIC.into(), output: out.into(), exclusive_output: false, ..Default::default() };
    assert!(audio::test_cables_only(&d));
    (audio::start(&d, shared.clone()).unwrap(), shared)
}

/// What the others get, in your ears too.
#[test]
#[ignore]
fn cleaned_on_the_cables() {
    let start = || {
        let (engine, shared) = engine(SENT);
        let mut mine = Mine::new(shared.lock().unwrap().ear.clone());
        mine.start(false, None, EARS);
        (mine, engine, shared, Vec::new())
    };
    let look = |(mine, _, shared, before): &mut (Mine, Engine, Arc<Mutex<Shared>>, Vec<f64>)| {
        mine.listen();
        let sh = shared.lock().unwrap();
        before.push(side::before(sh.latency.capture_us.load(Relaxed), &sh.meters, &sh.params) as f64);
        if before.len() as u64 == secs() {
            println!("{:.1} ms before Hear myself", median(before));
        }
    };
    heard(start, look).show("cleaned");
}

/// The Mac's way, on Windows' cpal: whether it holds, not how fast it is there.
#[test]
#[ignore]
fn plain_on_the_cables() {
    struct Plain(Arc<Knobs>);
    impl Drop for Plain {
        fn drop(&mut self) {
            self.0.close();
        }
    }
    for raw in [true, false] {
        let start = || {
            let engine = engine(SENT);
            let from = if raw { Source::Mic(MIC.into(), None, false) } else { side::feed(&engine.1.lock().unwrap().ear) };
            let knobs = Arc::new(Knobs::default());
            knobs.turn(Level { db: 0.0, mute: false });
            let k = knobs.clone();
            spawn(move || println!("{:?}", super::plain::listen(from, EARS, &k, &mut |s| println!("it said {s:?}"))));
            (Plain(knobs), engine)
        };
        heard(start, |_| ()).show(if raw { "plain raw" } else { "plain cleaned" });
    }
}

/// What the others hear while Hear myself goes on and off, raw and cleaned, each second.
#[test]
#[ignore]
fn the_others_hear_no_difference_on_the_cables() {
    for busy in [false, true] {
        let start = || {
            let (engine, shared) = engine(EARS);
            let mine = Mine::new(shared.lock().unwrap().ear.clone());
            (mine, engine, 0)
        };
        let turn = |(mine, _, n): &mut (Mine, Engine, u32)| {
            *n += 1;
            match *n % 4 {
                _ if !busy => {}
                1 => mine.start(false, None, SENT),
                3 => mine.start(true, None, SENT),
                _ => mine.stop(),
            }
        };
        heard(start, turn).show(if busy { "sent, Hear myself changing each second" } else { "sent, Hear myself off" });
    }
}
