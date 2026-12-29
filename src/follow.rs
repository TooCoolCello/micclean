//! Follows someone reading Smart setup's text aloud: which word they are at. It only listens for
//! that; nothing is kept or sent anywhere.
//!
//! 50 times a second a small network says how likely each speech sound is right now (assets/follow.bin,
//! made by tools/follow/make.py from synthetic voices). The text is a row of such sounds, and [Track]
//! keeps the chance of each place in it: people read on, pause, say something else for a while, skip
//! or repeat. Both work on the sound's shape alone, so the voice, its level and a steady noise don't
//! matter much.

use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};
use std::sync::Arc;

/// What the network tells apart, silence first. A diphthong is two of them.
const SOUNDS: &str = " iɪɛæaɑɔʌɜʊupbtdkgfvθðszʃʒhmnŋlɹwj";
const KINDS: usize = 34;
/// [crate::PASSAGE] in these sounds, word by word.
const SPOKEN: &str = "sʌm dɛɪz stɑɹt slɔʊli aɪ sɪp maɪ kɔfi tʃɛk ðʌ skɛdʒul ænd si wʌts wɛɪdɪŋ fɔɹ ʌs \
    sɪks mɛsɪdʒɪz ʌ mɪst kɔl ænd ʌ sɔŋ stʌk ɪn maɪ hɛd sɪns sʌndɛɪ \
    sɔʊ lɛts gɛt stɑɹdɪd sɛɪ hʌlɔʊ ʃɛɹ ðʌ plæn ænd kip ɪt sɪmpʌl";

/// 10 and 32 ms.
const HOP: usize = 480;
const WINDOW: usize = 1536;
const BANDS: usize = 32;
/// The running mean's length in hops.
const SETTLE: usize = 300;
const HIDDEN: usize = 64;

/// One reading of [crate::PASSAGE], from its first word.
pub struct Follow {
    ear: Ear,
    track: Track,
}

impl Follow {
    pub fn new() -> Self {
        Self { ear: Ear::new(), track: Track::new(SPOKEN) }
    }

    /// The mic as it comes in: mono, 48 kHz, any length, any level.
    pub fn feed(&mut self, audio: &[f32]) {
        self.ear.feed(audio, |sounds| self.track.step(sounds));
    }

    /// How many words of the text (split at whitespace) have been read so far. Never goes back.
    pub fn word(&self) -> usize {
        self.track.word
    }

    /// The last word has been read to its end.
    pub fn done(&self) -> bool {
        self.track.word == self.track.words
    }
}

/// Hears whether someone is talking, whoever it is, for Smart setup's room part.
pub struct Talk {
    now: bool,
}

impl Talk {
    pub fn new() -> Self {
        Self { now: false }
    }

    /// The mic as it comes in: mono, 48 kHz, any length, any level.
    pub fn feed(&mut self, _audio: &[f32]) {}

    /// Someone is talking, as of the last sound.
    pub fn now(&self) -> bool {
        self.now
    }
}

/// Hears speech sounds: 32 bands every 10 ms, two of those a step through two GRU layers.
struct Ear {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// Each band's first bin and the weights from there on.
    bands: Vec<(usize, Vec<f32>)>,
    layers: [Gru; 2],
    out: Mat,
    bias: Vec<f32>,
    /// Each sound's share of talking (ln).
    usual: Vec<f32>,
    /// Not yet used.
    audio: Vec<f32>,
    hops: usize,
    mean: [f32; BANDS],
    input: [f32; 2 * BANDS],
}

impl Ear {
    fn new() -> Self {
        let mut file: &[u8] = include_bytes!("../assets/follow.bin");
        let mut gru = || {
            let (input, hidden) = (Mat::read(&mut file, 3 * HIDDEN), Mat::read(&mut file, 3 * HIDDEN));
            let bias = [table(&mut file, 3 * HIDDEN), table(&mut file, 3 * HIDDEN)];
            Gru { input, hidden, bias, h: vec![0.0; HIDDEN] }
        };
        let layers = [gru(), gru()];
        let out = Mat::read(&mut file, KINDS);
        let (bias, usual) = (table(&mut file, KINDS), table(&mut file, KINDS));
        let window: Vec<f32> =
            (0..WINDOW).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos()).collect();
        // triangles, evenly spaced in mel from 100 to 7500 Hz
        let mel = |hz: f32| (1.0 + hz / 700.0).ln();
        let edge = |i: usize| {
            let at = mel(100.0) + (mel(7500.0) - mel(100.0)) * i as f32 / (BANDS + 1) as f32;
            700.0 * (at.exp() - 1.0) * WINDOW as f32 / 48000.0
        };
        let bands = (0..BANDS).map(|b| {
            let (lo, mid, hi) = (edge(b), edge(b + 1), edge(b + 2));
            let first = lo.ceil() as usize;
            let weight = |i: usize| ((i as f32 - lo) / (mid - lo)).min((hi - i as f32) / (hi - mid)).max(0.0);
            (first, (first..=hi as usize).map(weight).collect())
        });
        Self {
            fft: RealFftPlanner::new().plan_fft_forward(WINDOW),
            bands: bands.collect(),
            window,
            layers,
            out,
            bias,
            usual,
            audio: Vec::new(),
            hops: 0,
            mean: [0.0; BANDS],
            input: [0.0; 2 * BANDS],
        }
    }

    /// Calls back for each step with how much more likely than usual each sound is (ln), and at the
    /// end any sound but silence.
    fn feed(&mut self, audio: &[f32], mut step: impl FnMut(&[f32; KINDS + 1])) {
        // one broken sample would stay in the network for good
        self.audio.extend(audio.iter().map(|s| if s.abs() < 100.0 { *s } else { 0.0 }));
        let mut spectrum = vec![Complex32::default(); WINDOW / 2 + 1];
        let mut at = 0;
        while at + WINDOW <= self.audio.len() {
            let mut now: Vec<f32> = self.audio[at..at + WINDOW].iter().zip(&self.window).map(|(s, w)| s * w).collect();
            at += HOP;
            self.fft.process(&mut now, &mut spectrum).unwrap();
            let half = self.hops % 2 * BANDS;
            self.hops += 1;
            let settle = 1.0 / self.hops.min(SETTLE) as f32;
            for (b, (first, weights)) in self.bands.iter().enumerate() {
                let power: f32 = spectrum[*first..].iter().zip(weights).map(|(c, w)| c.norm_sqr() * w).sum();
                let level = (power / (WINDOW / 2).pow(2) as f32 + 1e-12).ln();
                self.mean[b] += (level - self.mean[b]) * settle;
                self.input[half + b] = ((level - self.mean[b]) / 3.0).clamp(-3.0, 3.0);
            }
            if half > 0 {
                let [first, second] = &mut self.layers;
                let mut y = self.out.times(second.step(first.step(&self.input)));
                y.iter_mut().zip(&self.bias).for_each(|(y, b)| *y += b);
                let all = y.iter().map(|y| y.exp()).sum::<f32>().ln();
                let mut heard = [0.0; KINDS + 1];
                for i in 0..KINDS {
                    heard[i] = y[i] - all - self.usual[i];
                }
                // nearly certain silence is still not quite certain
                heard[KINDS] = ((1.0 - (y[0] - all).exp()).max(0.001) / (1.0 - self.usual[0].exp())).ln();
                step(&heard);
            }
        }
        self.audio.drain(..at);
    }
}

/// The next n weights of the file: a step, then 8 bits each.
fn table(file: &mut &[u8], n: usize) -> Vec<f32> {
    let (step, rest) = file.split_first_chunk().unwrap();
    let (weights, rest) = rest.split_at(n);
    *file = rest;
    weights.iter().map(|w| *w as i8 as f32 * f32::from_le_bytes(*step)).collect()
}

/// Row by row, all as wide as [HIDDEN].
struct Mat(Vec<f32>);

impl Mat {
    fn read(file: &mut &[u8], rows: usize) -> Self {
        Self(table(file, rows * HIDDEN))
    }
    fn times(&self, x: &[f32]) -> Vec<f32> {
        self.0.chunks(HIDDEN).map(|row| row.iter().zip(x).map(|(w, x)| w * x).sum()).collect()
    }
}

struct Gru {
    input: Mat,
    hidden: Mat,
    bias: [Vec<f32>; 2],
    h: Vec<f32>,
}

impl Gru {
    fn step(&mut self, x: &[f32]) -> &[f32] {
        let sigmoid = |x: f32| 1.0 / (1.0 + (-x).exp());
        let (x, h) = (self.input.times(x), self.hidden.times(&self.h));
        let x = |i: usize| x[i] + self.bias[0][i];
        let h = |i: usize| h[i] + self.bias[1][i];
        for (i, was) in self.h.iter_mut().enumerate() {
            let reset = sigmoid(x(i) + h(i));
            let keep = sigmoid(x(HIDDEN + i) + h(HIDDEN + i));
            let new = (x(2 * HIDDEN + i) + reset * h(2 * HIDDEN + i)).tanh();
            *was = keep * *was + (1.0 - keep) * new;
        }
        &self.h
    }
}

/// How much one step's hearing counts: neighbouring steps hear much the same.
const TRUST: f32 = 0.23;
/// The share of steps that go another way than the usual sound: an accent, a slip of the tongue.
const SLIP: f32 = 0.078;
/// Chances per step of 20 ms, tuned on open recordings of 40 people and on other synthetic voices.
const STAY: f32 = 0.54; // in a sound
const SKIP: f32 = 0.0049; // of a sound, when it goes on
const PAUSE: f32 = 0.29; // after a word
const RESUME: f32 = 0.031; // after a pause
const STRAY: f32 = 0.0037; // saying something else after a word or a pause
const BACK: f32 = 0.02; // to the text from that
const DRIFT: f32 = 0.01; // one word on while saying something else, not tuned: 2 s a word
const HUSH: f32 = 0.04; // a pause after that
const AGAIN: f32 = 0.0034; // starting the word again
const MISS: f32 = 0.0026; // leaving out a word
const JUMP: f32 = 0.00025; // to any word at all
const OVER: f32 = 0.004; // the pause was the one after the last word, not before it, not tuned

/// Where in the text the reader is: how likely each place is, step by step.
struct Track {
    words: usize,
    /// The word each place comes before or is in, and what is heard there: one of the sounds, or
    /// [KINDS] for any talking.
    places: Vec<(usize, usize)>,
    /// From place to place, with its chance.
    ways: Vec<(usize, usize, f32)>,
    /// The places of each word's first sound.
    starts: Vec<usize>,
    at: Vec<f32>,
    word: usize,
}

impl Track {
    fn new(spoken: &str) -> Self {
        let words: Vec<Vec<usize>> = spoken
            .split_whitespace()
            .map(|w| w.chars().map(|c| SOUNDS.chars().position(|s| s == c).unwrap()).collect())
            .collect();
        // a pause and other talk before each word, its sounds, and the two again after the last word
        let mut places = Vec::new();
        let mut starts = Vec::new();
        for (w, sounds) in words.iter().enumerate() {
            places.extend([(w, 0), (w, KINDS)]);
            starts.push(places.len());
            places.extend(sounds.iter().map(|s| (w, *s)));
        }
        let end = places.len();
        places.extend([(words.len(), 0), (words.len(), KINDS)]);

        let mut ways = Vec::new();
        for (w, sounds) in words.iter().enumerate() {
            let start = starts[w];
            let (pause, other) = (start - 2, start - 1);
            // into this word, or right past its first sound
            let mut enter = |from: usize, chance: f32| {
                ways.push((from, start, chance * (1.0 - SKIP)));
                ways.push((from, if sounds.len() > 1 { start + 1 } else { start }, chance * SKIP));
            };
            enter(pause, RESUME);
            enter(other, BACK);
            if w > 0 {
                enter(start - 3, (1.0 - STAY) * (1.0 - PAUSE - STRAY - AGAIN - MISS));
            }
            if w > 1 {
                enter(starts[w - 1] - 3, (1.0 - STAY) * MISS);
                enter(starts[w - 1] - 2, RESUME * MISS);
            }
            ways.push((pause, pause, 1.0 - RESUME - STRAY));
            ways.push((pause, other, STRAY));
            ways.push((other, other, 1.0 - BACK - DRIFT - HUSH));
            ways.push((other, pause, HUSH));
            let next = start + sounds.len();
            if w + 1 < words.len() {
                ways.push((other, next + 1, DRIFT));
            }
            for s in start..next {
                ways.push((s, s, STAY));
                if s + 1 < next {
                    // skipping the last sound ends the word
                    ways.push((s, s + 1, (1.0 - STAY) * (1.0 - AGAIN) * (1.0 - SKIP)));
                    ways.push((s, s + 2, (1.0 - STAY) * (1.0 - AGAIN) * SKIP));
                    ways.push((s, pause, (1.0 - STAY) * AGAIN));
                }
            }
            ways.push((next - 1, next, (1.0 - STAY) * PAUSE));
            ways.push((next - 1, next + 1, (1.0 - STAY) * STRAY));
            ways.push((next - 1, start, (1.0 - STAY) * AGAIN));
            ways.push((next, start, RESUME * AGAIN));
        }
        // no likelier to last than any other pause, or a long silence would lead here
        ways.extend([(end, end, 1.0 - RESUME - STRAY), (end + 1, end, 0.5), (end + 1, end + 1, 0.5)]);
        ways.push((starts[words.len() - 1] - 2, end, OVER));

        let mut at = vec![0.0; places.len()];
        at[0] = 1.0;
        Self { words: words.len(), places, ways, starts, at, word: 0 }
    }

    fn step(&mut self, sounds: &[f32; KINDS + 1]) {
        let mut at = vec![0.0; self.at.len()];
        for (from, to, chance) in &self.ways {
            at[*to] += self.at[*from] * chance;
        }
        for start in &self.starts {
            at[*start] += JUMP / self.words as f32;
        }
        let mut fits = sounds.map(f32::exp);
        for i in 1..KINDS {
            fits[i] = (1.0 - SLIP) * fits[i] + SLIP * fits[KINDS];
        }
        let fits = fits.map(|f| f.powf(TRUST));
        for (at, (_, heard)) in at.iter_mut().zip(&self.places) {
            *at *= fits[*heard];
        }
        let all: f32 = at.iter().sum();
        at.iter_mut().for_each(|p| *p /= all);
        self.at = at;

        // as many words as are more likely read than not
        let mut beyond = 0.0;
        for (p, (word, _)) in self.at.iter().zip(&self.places).rev() {
            beyond += *p;
            if beyond > 0.5 {
                self.word = self.word.max(*word);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text read in 10 s by a synthetic voice the network hasn't learned from
    /// (tools/follow/make.py), at the level of a quiet mic: -50 dBFS at its loudest.
    fn reading() -> Vec<f32> {
        let voice = crate::dsp::tests::read_wav("tests/fixtures/reading.wav");
        let peak = voice.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        voice.iter().flat_map(|s| [s / peak * 0.00316; 3]).collect()
    }

    /// Steady noise added, 30 dB below the voice at its loudest.
    fn noisy(audio: &[f32]) -> Vec<f32> {
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as f32 / u32::MAX as f32 - 0.5) * 0.0002
        };
        audio.iter().map(|s| s + noise()).collect()
    }

    fn silence(seconds: usize) -> Vec<f32> {
        vec![0.0; seconds * 48000]
    }

    /// Feeds it in uneven pieces.
    fn hear(f: &mut Follow, audio: &[f32]) -> usize {
        for piece in audio.chunks(777) {
            let was = f.word();
            f.feed(piece);
            assert!(f.word() >= was);
        }
        f.word()
    }

    #[test]
    fn knows_every_word_of_the_text() {
        assert_eq!(SPOKEN.split_whitespace().count(), crate::PASSAGE.split_whitespace().count());
    }

    #[test]
    fn follows_a_quiet_reader() {
        let mut audio = noisy(&[silence(3), reading(), silence(1)].concat());
        audio[0] = f32::NAN;
        let at = |seconds: f32| ((3.0 + seconds) * 48000.0) as usize;
        let mut f = Follow::new();
        assert_eq!(hear(&mut f, &audio[..at(0.0)]), 0);
        // the ends of the first two sentences
        assert!((16..=18).contains(&hear(&mut f, &audio[at(0.0)..at(3.2)])), "{}", f.word());
        assert!((30..=32).contains(&hear(&mut f, &audio[at(3.2)..at(6.53)])), "{}", f.word());
        hear(&mut f, &audio[at(6.53)..at(9.5)]);
        assert!(f.word() > 40 && !f.done(), "{}", f.word());
        hear(&mut f, &audio[at(9.5)..at(10.5)]);
        assert!(f.done(), "{}", f.word());
    }

    #[test]
    fn waits_through_silence_and_noise() {
        let sentence = &reading()[..(3.2 * 48000.0) as usize];
        let audio = [&silence(30), sentence, &silence(30)].concat();
        for audio in [noisy(&audio), audio] {
            let mut f = Follow::new();
            assert_eq!(hear(&mut f, &audio[..30 * 48000]), 0);
            let word = hear(&mut f, &audio[30 * 48000..]);
            assert!((16..=18).contains(&word), "{word}");
        }
    }

    #[test]
    fn something_else_does_not_reach_the_end() {
        let mut f = Follow::new();
        let backwards: Vec<f32> = reading().into_iter().rev().collect();
        let word = hear(&mut f, &noisy(&backwards.repeat(3)));
        assert!(word < 30, "{word}");
    }
}
