//! What Hear myself does to the sound on its way to your ears: your volume, a ceiling and the howl
//! guard (Voice), and as little waiting as two devices with clocks of their own allow (Flow).
//! No device in here, so all of it is tested without one.

use super::Knobs;
use std::collections::VecDeque;
use std::sync::atomic::Ordering::Relaxed;

/// Your volume, smoothed; nothing over `top`; and off for good once it howls.
pub struct Voice {
    rate: f32,
    top: f32,
    gain: f32,
    /// The loudest lately, after the gain: what the ceiling turns down by. No look-ahead, so no delay.
    peak: f32,
    howl: Howl,
    off: bool,
}

impl Voice {
    pub fn new(rate: f32, top: f32) -> Self {
        Self { rate, top, gain: 0.0, peak: 0.0, howl: Howl::new(rate, top), off: false }
    }

    pub fn process(&mut self, x: &mut [f32], knobs: &Knobs) {
        let to = if self.off { 0.0 } else { knobs.gain() };
        let (glide, fall) = (1.0 / (0.01 * self.rate), (-1.0 / (0.05 * self.rate)).exp());
        for s in x {
            self.gain += (to - self.gain) * glide;
            if (to - self.gain).abs() < 1e-6 {
                self.gain = to;
            }
            let y = *s * self.gain;
            self.peak = y.abs().max(self.peak * fall).max(1e-9);
            *s = y * (self.top / self.peak.max(self.top));
            if self.howl.add(*s) {
                self.off = true;
                knobs.howled.store(true, Relaxed);
            }
        }
    }
}

/// Hears a loop between the headphones (or speakers) and the mic: one steady pure tone, pushed
/// against the ceiling for a second. A voice, however loud, has overtones and moves.
struct Howl {
    top: f32,
    window: u32,
    /// A sine's sample plus the one two lags before it is always the same multiple of the one in
    /// the middle. What's left over measures how much else there is, the multiple is its pitch.
    lag: usize,
    past: [f32; 128],
    at: usize,
    n: u32,
    loud: f32,
    ss: f32,
    sm: f32,
    mm: f32,
    pitch: f32,
    /// 10 ms windows of it lately.
    count: u32,
}

impl Howl {
    fn new(rate: f32, top: f32) -> Self {
        let lag = (rate / 3000.0).clamp(1.0, 64.0) as usize;
        Self { top, window: (rate / 100.0) as u32, lag, past: [0.0; 128], at: 0, n: 0, loud: 0.0, ss: 0.0, sm: 0.0, mm: 0.0, pitch: 0.0, count: 0 }
    }

    /// True once: when it has howled for a second.
    fn add(&mut self, x: f32) -> bool {
        let back = |lag| self.past[(self.at + 128 - lag) % 128];
        let (mid, sum) = (back(self.lag), x + back(2 * self.lag));
        self.past[self.at] = x;
        self.at = (self.at + 1) % 128;
        self.ss += sum * sum;
        self.sm += sum * mid;
        self.mm += mid * mid;
        self.loud = self.loud.max(x.abs());
        self.n += 1;
        if self.n < self.window {
            return false;
        }
        let pitch = self.sm / self.mm.max(1e-9);
        let rest = (self.ss - self.sm * pitch) / self.mm.max(1e-9);
        let howls = self.loud > self.top * 0.7 && rest < 0.01 && (pitch - self.pitch).abs() < 0.02;
        self.count = if howls { self.count + 1 } else { self.count.saturating_sub(2) };
        (self.n, self.loud, self.ss, self.sm, self.mm, self.pitch) = (0, 0.0, 0.0, 0.0, 0.0, pitch);
        self.count == 100
    }
}

/// Frames always left over when the headphones take theirs: a block is never cut to the sample.
const SPARE: f64 = 16.0;

/// From one device's clock to another's. A block goes into the headphones' buffer the moment it
/// comes, so what waits there is what they take at a time and little more. The two clocks are tens
/// of ppm apart: the speed is nudged, by 0.5% at most, so it neither runs dry nor piles up.
/// Times are in the headphones' frames.
pub struct Flow {
    voice: Voice,
    /// Ready for the headphones, at their rate.
    pub queue: VecDeque<f32>,
    rate: f64,
    /// Samples in per sample out, and how far off that it runs now.
    ratio: f64,
    nudge: f64,
    /// 4-point Hermite, as in audio.rs' DriftReader: the read point sits between taps[1] and taps[2].
    taps: [f32; 4],
    t: f64,
    /// What the headphones take at a time and when they last did; when the last block came.
    period: f64,
    pulled: f64,
    came: f64,
    /// The cushion: any block may come this much late and nothing is missed. It starts small,
    /// doubles, up to `most`, when that wasn't enough, and halves again after a clean minute.
    late: f64,
    first: f64,
    most: f64,
    /// How often it doubled, and how often each size wasn't enough: after two times it's never
    /// that small again.
    level: usize,
    short: [u8; 8],
    /// Since when nothing was missed.
    clean: f64,
    /// The blocks that came within `late`: (when, frames).
    blocks: VecDeque<(f64, f64)>,
    /// The least that would have been left without them since the last look, and the next look.
    low: f64,
    look: f64,
    /// Nothing to play: starting, or it ran out.
    dry: bool,
}

impl Flow {
    /// `late`, `most`: in seconds.
    pub fn new(voice: Voice, rate_in: u32, rate: u32, period: usize, (late, most): (f64, f64)) -> Self {
        let r = rate as f64;
        Self {
            voice,
            queue: VecDeque::with_capacity(rate as usize),
            rate: r,
            ratio: rate_in as f64 / r,
            nudge: 0.0,
            taps: [0.0; 4],
            t: 0.0,
            period: period as f64,
            pulled: 0.0,
            came: f64::NEG_INFINITY,
            late: late * r,
            first: late * r,
            most: most * r,
            level: 0,
            short: [0; 8],
            clean: 0.0,
            blocks: VecDeque::with_capacity(64),
            low: f64::INFINITY,
            look: 0.0,
            dry: true,
        }
    }

    /// A block came. `held`: what the headphones' own buffer still has.
    pub fn block(&mut self, now: f64, held: usize, mut x: &mut [f32], knobs: &Knobs) {
        let gap = now - std::mem::replace(&mut self.came, now);
        if self.dry {
            // After a stall only the newest: played in full, it would keep you that far behind.
            let keep = (self.period.max(self.rate * 0.01) * self.ratio).ceil() as usize;
            let skip = x.len().saturating_sub(keep);
            x = &mut x[skip..];
            self.voice.gain = 0.0;
        }
        self.voice.process(x, knobs);
        let had = self.queue.len();
        let step = self.ratio * (1.0 + self.nudge);
        for &s in &*x {
            let [_, a, b, c] = self.taps;
            self.taps = [a, b, c, s];
            let c1 = 0.5 * (c - a);
            let c2 = a - 2.5 * b + 2.0 * c - 0.5 * s;
            let c3 = 0.5 * (s - a) + 1.5 * (b - c);
            while self.t < 1.0 {
                let t = self.t as f32;
                self.queue.push_back(((c3 * t + c2) * t + c1) * t + b);
                self.t += step;
            }
            self.t -= 1.0;
        }
        let n = (self.queue.len() - had) as f64;
        if self.dry && n > 0.0 {
            // Ran out because a block came late. After a longer gap it had only paused, and the
            // first half second is the devices finding their step.
            if gap < self.rate * 0.1 && now > self.rate * 0.5 {
                self.short[self.level] = self.short[self.level].saturating_add(1);
                self.cushion(self.level + (self.late < self.most) as usize, now);
            }
            // Silence first, just enough that the next times they take some all find theirs, also
            // with every block `late` from now on. (Their steps repeat within 16.)
            let next = (self.pulled + self.period - now).max(0.0);
            let need = (0..16).map(f64::from).fold(0.0, |most: f64, k| {
                let here = ((next + k * self.period - self.late) / n).floor() + 1.0;
                most.max((k + 1.0) * self.period - here.max(0.0) * n)
            });
            for _ in held + had..(need + SPARE) as usize {
                self.queue.push_front(0.0);
            }
            self.blocks.clear();
            (self.dry, self.low, self.look, self.nudge) = (false, f64::INFINITY, now + self.rate / 2.0, 0.0);
        }
        self.blocks.push_back((now, n));
    }

    fn cushion(&mut self, level: usize, now: f64) {
        self.late = (self.first * (1u32 << level) as f64).min(self.most);
        (self.level, self.clean) = (level, now);
    }

    /// The headphones took `n` frames; `had`: all there was for them before that.
    pub fn pull(&mut self, now: f64, had: usize, n: usize) {
        (self.pulled, self.period) = (now, n as f64);
        while self.blocks.front().is_some_and(|b| b.0 < now - self.late) {
            self.blocks.pop_front();
        }
        if self.dry {
            return;
        }
        let left = had as f64 - self.period;
        if left < 0.0 {
            self.dry = true;
            return;
        }
        self.low = self.low.min(left - self.blocks.iter().map(|b| b.1).sum::<f64>());
        if now < self.look {
            return;
        }
        let over = self.low - SPARE;
        if over > self.period + self.rate * 0.02 {
            // Far more than clocks drift apart: the headphones stalled. Jump, don't trail behind.
            self.queue.drain(..(over as usize).min(self.queue.len()));
        }
        // Up quickly, before it runs out; down slowly, so it doesn't swing between the two.
        self.nudge = (over / self.rate).clamp(-0.005, 0.001);
        // What's too much then goes by that nudge, a millisecond a second: nobody hears it.
        if self.level > 0 && now - self.clean > self.rate * 60.0 && self.short[self.level - 1] < 2 {
            self.cushion(self.level - 1, now);
        }
        (self.low, self.look) = (f64::INFINITY, now + self.rate / 2.0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Level;
    use super::*;
    use crate::dfn::tests::{Noise, voice};
    use crate::dsp::tests::read_wav;
    use std::f64::consts::TAU;

    fn knobs(db: f32) -> Knobs {
        let k = Knobs::default();
        k.turn(Level { db, mute: false });
        k
    }

    fn howls(x: &[f32], db: f32) -> Option<f32> {
        let (mut v, k) = (Voice::new(48_000.0, 0.708), knobs(db));
        let mut x = x.to_vec();
        x.chunks_mut(64).position(|x| {
            v.process(x, &k);
            k.howled.swap(false, Relaxed)
        }).map(|n| n as f32 * 64.0 / 48_000.0)
    }

    /// Your volume exactly, and never over the ceiling, whatever comes. Muting doesn't click.
    #[test]
    fn your_volume_and_the_ceiling() {
        let sine = |a: f64, n: usize| (0..n).map(|i| (a * (TAU * 200.0 * i as f64 / 48_000.0).sin()) as f32).collect::<Vec<_>>();
        let (mut v, k) = (Voice::new(48_000.0, 0.708), knobs(20.0));
        let x = sine(0.05, 48_000);
        let mut y = x.clone();
        v.process(&mut y, &k);
        let off = x[24_000..].iter().zip(&y[24_000..]).map(|(x, y)| (y - x * 10.0).abs()).fold(0.0, f32::max);
        assert!(off < 1e-4, "20 dB is 10 times, off by {off}");

        k.turn(Level { db: 20.0, mute: true });
        let mut z = x;
        v.process(&mut z, &k);
        let step = z.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(step < 0.02 && z[9600..].iter().all(|s| s.abs() < 1e-6), "faded out, largest step {step}");

        for x in [Noise(3).take(48_000).collect(), sine(1.0, 48_000), voice(100, false)] {
            let (mut v, mut y) = (Voice::new(48_000.0, 0.708), x);
            v.process(&mut y, &knobs(60.0));
            let top = y.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(top < 0.7081 && top > 0.6, "{top}");
        }
    }

    /// A shout: a high voice with strong overtones, driven far into the ceiling. `MC_WAVS`: more
    /// recordings of voices to try, with ; between them.
    #[test]
    fn voices_and_noise_are_no_howl() {
        let mut phase = 0.0;
        let shout = (0..480_000).map(|i| {
            let t = i as f64 / 48_000.0;
            phase += 380.0 * (1.0 + 0.004 * (TAU * 5.0 * t).sin()) / 48_000.0;
            (1..12).map(|h| (TAU * phase * h as f64).sin() * [0.0, 0.5, 1.0, 0.6, 0.3][h.min(4)] / h as f64).sum::<f64>() as f32 * 0.4
        });
        let mut all = vec![("speech".to_string(), voice(1000, false)), ("singing".into(), voice(1000, true)), ("a shout".into(), shout.collect()), ("noise".into(), read_wav("tests/fixtures/pink.wav"))];
        all.extend(std::env::var("MC_WAVS").iter().flat_map(|l| l.split(';')).map(|f| (f.to_string(), read_wav(f))));
        for (what, x) in all {
            for db in [0.0, 15.0, 30.0, 45.0] {
                assert_eq!(howls(&x, db), None, "{what} at {db} dB");
            }
        }
    }

    /// Headphones near the mic: what plays comes back 25 ms later, through a room that likes some
    /// pitches better than others.
    #[test]
    fn a_howl_is_turned_off() {
        for (pitch, back) in [(400.0f64, 3.0), (1100.0, 1.5), (2700.0, 3.0), (5200.0, 6.0)] {
            for loops in [true, false] {
                let (mut v, k, x) = (Voice::new(48_000.0, 0.708), knobs(12.0), voice(1000, false));
                let (mut line, mut z) = (VecDeque::from(vec![0.0f32; 1200]), [0.0f64; 2]);
                let (r, turn) = (0.99, 2.0 * 0.99 * (TAU * pitch / 48_000.0).cos());
                // Its loudest pitch comes back this much louder or, not looping, a bit softer.
                let peak = (0..24_000).map(|f| {
                    let (s, c) = (TAU * f as f64 / 48_000.0).sin_cos();
                    let (re, im) = (1.0 - turn * c + r * r * (2.0 * c * c - 1.0), turn * s - r * r * 2.0 * s * c);
                    1.0 / re.hypot(im)
                }).fold(0.0, f64::max);
                let gain = if loops { back } else { 0.7 } / peak / 10f64.powf(12.0 / 20.0);
                let (mut at, mut quiet) = (None, 0.0f32);
                for (n, x) in x.chunks(64).enumerate() {
                    let mut x: Vec<f32> = x.iter().zip(line.drain(..64)).map(|(x, l)| {
                        let y = l as f64 * gain + turn * z[0] - r * r * z[1];
                        z = [y, z[0]];
                        x * 0.05 + y as f32
                    }).collect();
                    v.process(&mut x, &k);
                    line.extend(&x);
                    let t = n as f32 * 64.0 / 48_000.0;
                    if k.howled.swap(false, Relaxed) {
                        at = Some(t);
                    }
                    if at.is_some_and(|a| t > a + 0.2) {
                        quiet = x.iter().fold(quiet, |m, s| m.max(s.abs()));
                    }
                }
                println!("{pitch} Hz, {}: {at:?}", if loops { "looping" } else { "not quite" });
                assert_eq!(at.is_some(), loops, "{pitch} Hz");
                assert!(!loops || at.unwrap() < 3.5 && quiet < 1e-6, "{pitch} Hz: off at {at:?}, then {quiet}");
            }
        }
    }

    /// What the headphones got, what waited in front of them after each of their pulls (time, frames),
    /// and when they got nothing.
    struct Heard {
        x: Vec<f32>,
        left: Vec<(f64, f64)>,
        gaps: Vec<f64>,
    }

    /// A sine through two devices `ppm` apart: `late` says by how many ms block i comes too late,
    /// `stall` when (from, to) the headphones take nothing. In seconds.
    fn play(rate_in: u32, block: usize, period: usize, ppm: f64, secs: f64, late: impl Fn(usize) -> f64, stall: (f64, f64)) -> Heard {
        let k = knobs(0.0);
        let mut f = Flow::new(Voice::new(rate_in as f32, 1.0), rate_in, 48_000, period, (0.001, 0.02));
        let (size, mut held) = (period.max(480) * 2 + 96, 0usize);
        let every = block as f64 / (rate_in as f64 * (1.0 + ppm * 1e-6)) * 48_000.0;
        let (mut i, mut j, mut buf) = (0, 0, VecDeque::new());
        let mut h = Heard { x: Vec::new(), left: Vec::new(), gaps: Vec::new() };
        let mut came = 0.0f64;
        while (j as f64) < secs * 48_000.0 / period as f64 {
            let block_at = came.max((i + 1) as f64 * every + late(i) * 48.0);
            let mut pull_at = (j as f64 + 1.37) * period as f64;
            if pull_at > stall.0 * 48_000.0 {
                pull_at += (stall.1 - stall.0) * 48_000.0;
            }
            if block_at < pull_at {
                came = block_at;
                let mut x: Vec<f32> = (i * block..(i + 1) * block).map(|n| (TAU * 440.0 * n as f64 / rate_in as f64).sin() as f32 * 0.5).collect();
                f.block(block_at, held, &mut x, &k);
                i += 1;
            } else {
                f.pull(pull_at, held + f.queue.len(), period);
                let got = held.min(period);
                if got < period {
                    h.gaps.push(pull_at / 48_000.0);
                }
                h.x.extend(buf.drain(..got));
                h.x.resize(h.x.len() + period - got, 0.0);
                held -= got;
                h.left.push((pull_at / 48_000.0, (held + f.queue.len()) as f64));
                j += 1;
            }
            let n = f.queue.len().min(size - held);
            buf.extend(f.queue.drain(..n));
            held += n;
        }
        h
    }

    /// Two clocks apart, any sizes, and blocks a little late: no gap, no step, and little waits.
    #[test]
    fn little_waits_and_nothing_is_missed() {
        for (rate_in, block, period) in [(48_000, 480, 480), (48_000, 480, 128), (48_000, 128, 480), (48_000, 64, 96), (44_100, 441, 480), (96_000, 960, 480), (48_000, 480, 96)] {
            for ppm in [-300.0, 0.0, 300.0] {
                let what = format!("{block} at {rate_in} to {period}, {ppm} ppm");
                let h = play(rate_in, block, period, ppm, 60.0, |i| (i * 7919 % 97) as f64 / 97.0 * 0.6, (1e9, 1e9));
                let soon: Vec<f64> = h.gaps.iter().copied().filter(|t| *t > 1.0).collect();
                assert!(soon.is_empty(), "{what}: gaps at {soon:?}");
                // A pure tone's next sample follows from the two before: a jump shows, a tiny change of speed doesn't.
                let turn = 2.0 * (TAU * 440.0 / 48_000.0).cos() as f32;
                let click = h.x[48_000..].windows(3).map(|w| (w[2] + w[0] - turn * w[1]).abs()).fold(0.0, f32::max);
                assert!(click < 0.0003, "{what}: a step of {click}");
                let block = block as f64 * 48_000.0 / rate_in as f64;
                let most = h.left.iter().filter(|l| l.0 > 5.0).map(|l| l.1).fold(0.0, f64::max) / 48.0;
                // The block itself, the cushion and what's spare, once it has settled.
                assert!(most < block / 48.0 + 1.0 + 2.0, "{what}: {most} ms wait");
            }
        }
    }

    /// Late blocks make the cushion grow until they fit in, and no further than allowed.
    #[test]
    fn the_cushion_grows_when_it_must() {
        let least = |h: &Heard, from: f64| h.left.iter().filter(|l| l.0 > from).map(|l| l.1).fold(f64::INFINITY, f64::min) / 48.0;
        let h = play(48_000, 480, 480, 50.0, 60.0, |i| if i % 100 == 99 { 7.0 } else { 0.0 }, (1e9, 1e9));
        println!("7 ms late each second: gaps at {:?}, then at least {:.1} ms", h.gaps, least(&h, 30.0));
        assert!(h.gaps.iter().filter(|t| **t > 1.0).count() <= 4 && h.gaps.last().is_none_or(|t| *t < 10.0), "{:?}", h.gaps);
        let h = play(48_000, 480, 480, 50.0, 60.0, |i| if i % 100 == 99 { 45.0 } else { 0.0 }, (1e9, 1e9));
        let most = h.left.iter().map(|l| l.1).fold(0.0, f64::max) / 48.0;
        assert!(most < 75.0, "{most} ms wait");
    }

    /// A bad moment doesn't keep you late for good, but a size that failed twice stays away.
    #[test]
    fn the_cushion_shrinks_after_clean_minutes() {
        let most = |h: &Heard, from: f64, to: f64| h.left.iter().filter(|l| l.0 > from && l.0 < to).map(|l| l.1).fold(0.0, f64::max) / 48.0;
        let turn = 2.0 * (TAU * 440.0 / 48_000.0).cos() as f32;
        let h = play(48_000, 480, 480, 50.0, 400.0, |i| if i < 1000 && i % 100 == 99 { 7.0 } else { 0.0 }, (1e9, 1e9));
        let (bad, good) = (most(&h, 11.0, 60.0), most(&h, 350.0, 400.0));
        println!("7 ms late for 10 s: {bad:.1} ms wait, later {good:.1}; gaps at {:?}", h.gaps);
        assert!(bad > 17.0 && good < 12.5 && h.gaps.iter().all(|t| *t < 10.0), "{bad} then {good} ms, {:?}", h.gaps);
        let click = h.x[480_000..].windows(3).map(|w| (w[2] + w[0] - turn * w[1]).abs()).fold(0.0, f32::max);
        assert!(click < 0.0003, "a step of {click}");

        // The same each 100 s: 1 ms and 2 ms fail twice each, and 4 ms holds.
        let h = play(48_000, 480, 480, 0.0, 1200.0, |i| if i % 10_000 == 9_999 { 7.0 } else { 0.0 }, (1e9, 1e9));
        let gaps: Vec<f64> = h.gaps.iter().copied().filter(|t| *t > 1.0).collect();
        println!("7 ms late each 100 s: gaps at {gaps:?}");
        assert!(gaps.len() == 4 && gaps.iter().all(|t| *t < 450.0), "{gaps:?}");
    }

    /// Headphones that stopped for a while aren't behind afterwards.
    #[test]
    fn a_stall_is_made_up_for() {
        let h = play(48_000, 480, 480, 0.0, 20.0, |_| 0.0, (5.0, 5.3));
        let most = h.left.iter().filter(|l| l.0 > 7.0).map(|l| l.1).fold(0.0, f64::max) / 48.0;
        assert!(most < 14.0, "{most} ms wait");
    }
}
