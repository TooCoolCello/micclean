//! Hears whether someone is talking, and follows someone reading Smart setup's text aloud: which word
//! they are at. It only listens for that; nothing is kept or sent anywhere.
//!
//! 100 times a second a small network says how likely each speech sound is right now (assets/follow.bin,
//! made by tools/follow/make.py from recordings of 240 people). The text is a row of such sounds, and
//! [Track] keeps the chance of each place in it: people read on, pause for as long as they like, say
//! something else for a while, skip or repeat. Only the text's own words move it on: the next one, or
//! several in a row that fit further on. Any other word fits "something else" better, where every
//! sound is as good as the one heard. Both work on the sound's shape alone, so the voice, its level
//! and a steady noise don't matter much.

use crate::rnn::Rnn;
use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};
use std::sync::Arc;

/// What the network tells apart, silence first. A diphthong is two of them.
const SOUNDS: &str = " iɪɛæaɑɔʌɜʊupbtdkgfvθðszʃʒhmnŋlɹwj";
const KINDS: usize = 34;
/// [crate::PASSAGE] in these sounds, word by word. In brackets: one of them, as people differ.
const SPOKEN: &str = "sʌm dɛɪz stɑɹt slɔʊli aɪ sɪp maɪ k(ɑɔ)fi tʃɛk ð(ʌi) skɛdʒ(uʊʌ)l (æʌ)nd si w(ʌɑ)ts \
    wɛɪ(td)ɪŋ f(ɔɜɹ)(ɹɜ) ʌs sɪks mɛs(ɪʌ)dʒ(ɪʌ)z (ʌɛɪ) mɪst k(ɔɑ)l (æʌ)nd (ʌɛɪ) s(ɔɑ)ŋ stʌk ɪn maɪ hɛd sɪns \
    sʌnd(ɛi)(ɪi) sɔʊ lɛts g(ɛɪ)t stɑɹ(td)(ɪʌ)d sɛɪ h(ʌɛ)lɔʊ ʃɛɹ ð(ʌi) plæn (æʌ)nd kip ɪt sɪmp(ʌɔ)l";

/// 10 and 32 ms.
const HOP: usize = 480;
const WINDOW: usize = 1536;
const BANDS: usize = 32;
/// The running mean's length in hops.
const SETTLE: usize = 300;
const HIDDEN: usize = 192;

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
    ear: Ear,
    rnn: Rnn,
    /// Not yet used.
    audio: Vec<f32>,
    /// How much it sounded like talking lately.
    talk: f32,
    now: bool,
}

impl Talk {
    pub fn new() -> Self {
        Self { ear: Ear::new(), rnn: Rnn::new(), audio: Vec::new(), talk: 0.0, now: false }
    }

    /// The mic as it comes in: mono, 48 kHz, any length, any level.
    pub fn feed(&mut self, audio: &[f32]) {
        self.audio.extend(audio);
        let (hops, rest) = self.audio.as_chunks();
        for hop in hops {
            // Each takes some noises for a voice, but seldom the same ones.
            let voice = self.rnn.voice(hop);
            self.ear.feed(hop, |sounds| {
                self.talk += (sounds[KINDS].exp() * voice - self.talk) * 0.09;
                // A clear voice gets to 1.32. It counts from half of that on (from two thirds on a
                // whisper went unheard), and until it has gone almost, or it would come and go with
                // every word.
                self.now = self.talk > if self.now { 0.13 } else { 0.64 };
            });
        }
        self.audio = rest.to_vec();
    }

    /// Someone is talking, as of the last sound.
    pub fn now(&self) -> bool {
        self.now
    }
}

/// Hears speech sounds: 32 bands every 10 ms, through two GRU layers.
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
    /// Steps since it last heard talking.
    quiet: usize,
    mean: [f32; BANDS],
}

impl Ear {
    fn new() -> Self {
        let mut file: &[u8] = include_bytes!("../assets/follow.bin");
        let mut gru = |width| {
            let (input, hidden) = (Mat::read(&mut file, 3 * HIDDEN, width), Mat::read(&mut file, 3 * HIDDEN, HIDDEN));
            let bias = [table(&mut file, 3 * HIDDEN), table(&mut file, 3 * HIDDEN)];
            Gru { input, hidden, bias, h: vec![0.0; HIDDEN] }
        };
        let layers = [gru(BANDS), gru(HIDDEN)];
        let out = Mat::read(&mut file, KINDS, HIDDEN);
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
            quiet: 0,
            mean: [0.0; BANDS],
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
            self.hops += 1;
            // After 2 s without a voice it stays where it is. Else it sinks to the room's own level, and
            // the first word after a long pause sounds like nothing the network knows.
            let settle = if self.quiet < 200 { 1.0 / self.hops.min(SETTLE) as f32 } else { 0.0 };
            let mut input = [0.0; BANDS];
            for (b, (first, weights)) in self.bands.iter().enumerate() {
                let power: f32 = spectrum[*first..].iter().zip(weights).map(|(c, w)| c.norm_sqr() * w).sum();
                let level = (power / (WINDOW / 2).pow(2) as f32 + 1e-12).ln();
                self.mean[b] += (level - self.mean[b]) * settle;
                input[b] = ((level - self.mean[b]) / 3.0).clamp(-3.0, 3.0);
            }
            let [first, second] = &mut self.layers;
            let mut y = self.out.times(second.step(first.step(&input)));
            y.iter_mut().zip(&self.bias).for_each(|(y, b)| *y += b);
            let all = y.iter().map(|y| y.exp()).sum::<f32>().ln();
            let mut heard = [0.0; KINDS + 1];
            for i in 0..KINDS {
                heard[i] = y[i] - all - self.usual[i];
            }
            // nearly certain silence is still not quite certain
            heard[KINDS] = ((1.0 - (y[0] - all).exp()).max(0.001) / (1.0 - self.usual[0].exp())).ln();
            self.quiet = if heard[KINDS] > 0.0 { 0 } else { self.quiet + 1 };
            step(&heard);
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

/// Row by row, and how wide each is.
struct Mat(Vec<f32>, usize);

impl Mat {
    fn read(file: &mut &[u8], rows: usize, width: usize) -> Self {
        Self(table(file, rows * width), width)
    }
    fn times(&self, x: &[f32]) -> Vec<f32> {
        self.0.chunks(self.1).map(|row| row.iter().zip(x).map(|(w, x)| w * x).sum()).collect()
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
const TRUST: f32 = 0.286;
/// How much better than the usual talking the sound heard fits other talk, which can be any sound. Less,
/// and any word will do for the text's; more, and only a flawless one does.
const FILL: f32 = 0.21;
/// Chances per step of 10 ms, tuned on 40 people of LibriSpeech and 12 synthetic voices the network
/// hasn't learned from: reading on and word by word, with other words among the text's, other talk,
/// noise, words from further on and lost ones.
const STAY: f32 = 0.615; // in half a sound
const PAUSE: f32 = 0.5; // after a word
const RESUME: f32 = 0.00166; // after a pause
const STRAY: f32 = 0.0166; // saying something else after a pause
const SIDE: f32 = 0.184; // or right after a word: that was the start of a longer one
const HUSH: f32 = 0.000152; // a pause after that, the only way back to the text
const AGAIN: f32 = 1.28e-5; // starting the word again
const MISS: f32 = 2.41e-7; // leaving out a word
/// Being at any of the next words after all: it lost some, or the reader left out a line. So small that
/// only several words in a row that fit make up for it, or other talk would get there too.
const JUMP: f32 = 3e-18;
/// How many words further on that goes. Anywhere in the text now and then took a reader for one far ahead.
const REACH: usize = 15;
/// A word is read once it's that likely.
const SURE: f32 = 0.78;

/// The sounds a word is made of, each as one bit per sound it can be.
fn sounds(word: &str) -> Vec<u64> {
    let mut all = Vec::new();
    let mut either = false;
    for c in word.chars() {
        match c {
            '(' => all.push(0),
            ')' => {}
            _ => {
                let sound = 1 << SOUNDS.chars().position(|s| s == c).unwrap();
                if either { *all.last_mut().unwrap() |= sound } else { all.push(sound) }
            }
        }
        either = c == '(' || either && c != ')';
    }
    all
}

/// Where in the text the reader is: how likely each place is, step by step.
struct Track {
    words: usize,
    /// How many words are read at each place, and the sounds that fit there, a bit each: [HUSHED] in
    /// a pause, none in other talk.
    places: Vec<(usize, u64)>,
    /// Each word's first sound.
    starts: Vec<usize>,
    /// From place to place, with its chance.
    ways: Vec<(usize, usize, f32)>,
    at: Vec<f32>,
    word: usize,
}

/// Silence, as a bit.
const HUSHED: u64 = 1;

impl Track {
    fn new(spoken: &str) -> Self {
        // each sound in two halves, so that other talk doesn't rush through a word on a step or two
        // that happen to fit
        let words: Vec<Vec<u64>> =
            spoken.split_whitespace().map(|w| sounds(w).into_iter().flat_map(|s| [s; 2]).collect()).collect();
        // a pause and other talk before each word, its sounds, and a pause after the last word
        let mut places = Vec::new();
        let mut starts = Vec::new();
        for (w, sounds) in words.iter().enumerate() {
            places.extend([(w, HUSHED), (w, 0)]);
            starts.push(places.len());
            places.extend(sounds.iter().map(|s| (w, *s)));
            // halfway through its last sound the word is read: waiting for what comes next takes too long
            places.last_mut().unwrap().0 = w + 1;
        }
        let end = places.len();
        places.push((words.len(), HUSHED));

        let mut ways = Vec::new();
        for (w, sounds) in words.iter().enumerate() {
            let start = starts[w];
            let (pause, other) = (start - 2, start - 1);
            ways.push((pause, start, RESUME));
            if w > 0 {
                ways.push((start - 3, start, (1.0 - STAY) * (1.0 - PAUSE - SIDE - AGAIN - MISS)));
                ways.push((start - 3, other, (1.0 - STAY) * SIDE));
            }
            if w > 1 {
                ways.push((starts[w - 1] - 3, start, (1.0 - STAY) * MISS));
                ways.push((starts[w - 1] - 2, start, RESUME * MISS));
            }
            ways.push((pause, pause, 1.0 - RESUME - STRAY));
            ways.push((pause, other, STRAY));
            ways.push((other, other, 1.0 - HUSH));
            ways.push((other, pause, HUSH));
            let next = start + sounds.len();
            for s in start..next {
                ways.push((s, s, STAY));
                if s + 1 < next {
                    ways.push((s, s + 1, (1.0 - STAY) * (1.0 - AGAIN)));
                    ways.push((s, pause, (1.0 - STAY) * AGAIN));
                }
            }
            ways.push((next - 1, next, (1.0 - STAY) * PAUSE));
            ways.push((next - 1, start, (1.0 - STAY) * AGAIN));
            ways.push((next, start, RESUME * AGAIN));
        }
        // no likelier to last than any other pause, or a long silence would lead here
        ways.push((end, end, 1.0 - RESUME - STRAY));

        let mut at = vec![0.0; places.len()];
        at[0] = 1.0;
        Self { words: words.len(), places, starts, ways, at, word: 0 }
    }

    fn step(&mut self, heard: &[f32; KINDS + 1]) {
        let mut at = vec![0.0; self.at.len()];
        for (from, to, chance) in &self.ways {
            at[*to] += self.at[*from] * chance;
        }
        for start in self.starts.iter().skip(self.word).take(REACH + 1) {
            at[*start] += JUMP;
        }
        let best = heard[1..KINDS].iter().copied().fold(f32::MIN, f32::max);
        let other = FILL * best + (1.0 - FILL) * heard[KINDS];
        for (at, (_, sounds)) in at.iter_mut().zip(&self.places) {
            let fits = (0..KINDS).filter(|i| sounds >> i & 1 == 1).map(|i| heard[i]).fold(f32::MIN, f32::max);
            *at *= (if *sounds == 0 { other } else { fits } * TRUST).exp();
        }
        let all: f32 = at.iter().sum();
        at.iter_mut().for_each(|p| *p /= all);
        self.at = at;

        let mut beyond = 0.0;
        for (p, (read, _)) in self.at.iter().zip(&self.places).rev() {
            beyond += *p;
            if beyond > SURE {
                self.word = self.word.max(*read);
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
            assert_eq!(hear(&mut f, &audio[30 * 48000..]), 17);
        }
    }

    #[test]
    fn waits_for_the_next_word() {
        // read on for a word or a few, then nothing for 5 s
        let parts = [(3.19, 17), (4.01, 19), (4.38, 21), (6.5, 31), (6.98, 33), (7.65, 35), (9.03, 40), (10.05, 44)];
        let reading = reading();
        let mut f = Follow::new();
        let mut from = 0;
        for (seconds, words) in parts {
            let to = (seconds * 48000.0) as usize;
            let audio = noisy(&[&reading[from..to], &silence(5)].concat());
            from = to;
            let soon = audio.len() - 9 * 24000; // half a second into the pause
            assert_eq!(hear(&mut f, &audio[..soon]), words);
            assert_eq!(hear(&mut f, &audio[soon..]), words);
        }
        assert!(f.done());
    }

    #[test]
    fn other_talk_does_not_move_it() {
        let reading = reading();
        let backwards: Vec<f32> = reading.iter().rev().copied().collect();
        let (first, rest) = reading.split_at((3.19 * 48000.0) as usize);
        let mut f = Follow::new();
        let word = hear(&mut f, &noisy(&[first, &silence(1), &backwards, &backwards, &silence(1)].concat()));
        assert!((17..=18).contains(&word), "{word}");
        hear(&mut f, &noisy(&[rest, &silence(1)].concat()));
        assert!(f.done(), "{}", f.word());

        let word = hear(&mut Follow::new(), &noisy(&backwards.repeat(3)));
        assert!(word < 3, "{word}");
    }

    #[test]
    fn takes_no_other_words_for_the_next_one() {
        let reading = reading();
        let part = |from: f32, to: f32| &reading[(from * 48000.0) as usize..(to * 48000.0) as usize];
        // where a few words end, and other words of the text in place of the next one: any but the ones
        // that sound like it
        let ends = [(3.19, 17), (4.01, 19), (4.38, 21), (6.98, 33), (7.65, 35)];
        let others = [(3.19, 4.01), (6.5, 6.98), (6.98, 7.65)];
        for (end, words) in ends {
            for other in others {
                if other.0 == end {
                    continue;
                }
                let mut f = Follow::new();
                let word = hear(&mut f, &noisy(&[part(0.0, end), &silence(1), part(other.0, other.1), &silence(1)].concat()));
                assert_eq!(word, words, "{other:?}");
                hear(&mut f, &noisy(&[part(end, 10.05), &silence(1)].concat()));
                assert!(f.done(), "{}", f.word());
            }
        }
    }

    /// Without waiting for the next one: a quarter of a second after its end at the latest, even cut off
    /// there in the middle of a sentence. Of 1164 words real people said one by one, half came within 60 ms.
    #[test]
    fn a_word_counts_right_away() {
        let reading = reading();
        for (end, words) in [(3.19, 17), (4.01, 19), (4.38, 21), (6.5, 31), (6.98, 33), (7.65, 35), (9.03, 40), (10.05, 44)] {
            let to = (end * 48000.0) as usize;
            assert_eq!(hear(&mut Follow::new(), &noisy(&[&reading[..to], &silence(1)[..12000]].concat())), words);
        }
    }

    #[test]
    fn gets_over_words_read_twice_or_left_out() {
        let reading = reading();
        let part = |from: f32, to: f32| &reading[(from * 48000.0) as usize..(to * 48000.0) as usize];
        let mut f = Follow::new();
        // "six messages, six messages, call and": the marker may wait one word further on
        let word = hear(&mut f, &noisy(&[part(0.0, 4.01), part(3.19, 4.01), &silence(1)].concat()));
        assert!((19..=20).contains(&word), "{word}");
        hear(&mut f, &noisy(&[part(4.38, 10.05), &silence(1)].concat()));
        assert!(f.done(), "{}", f.word());
    }

    #[test]
    fn finds_the_reader_again() {
        let reading = reading();
        let at = |seconds: f32| (seconds * 48000.0) as usize;
        // what it heard, what it lost, and where it has to be again when
        let cases = [
            (0.0, 0.5, 3.19, 17),
            (0.0, 1.5, 4.01, 19),
            (0.0, 3.0, 6.5, 31),
            (3.19, 4.38, 6.5, 31),
            (4.38, 6.5, 9.03, 40),
        ];
        for (from, to, soon, words) in cases {
            let mut f = Follow::new();
            hear(&mut f, &noisy(&[&silence(1), &reading[..at(from)]].concat()));
            let word = hear(&mut f, &noisy(&reading[at(to)..at(soon)]));
            assert!((words - 1..=words + 1).contains(&word), "{from} to {to}: {word}");
            hear(&mut f, &noisy(&[&reading[at(soon)..], &silence(1)].concat()));
            assert!(f.done(), "{from} to {to}: {}", f.word());
        }
    }

    /// Whether [Talk] says someone is talking, every 10 ms.
    fn talking(audio: &[f32]) -> Vec<bool> {
        let mut t = Talk::new();
        let now = |hop| {
            t.feed(hop);
            t.now()
        };
        audio.chunks(480).map(now).collect()
    }

    #[test]
    fn hears_a_voice_start_and_end() {
        let sentence = &reading()[..(3.19 * 48000.0) as usize];
        for lead in [0, 3] {
            let audio = noisy(&[&silence(lead), sentence, &silence(2)].concat());
            // -60, -50 and -10 dBFS at its loudest
            for gain in [0.3, 1.0, 100.0] {
                let talking = talking(&audio.iter().map(|s| s * gain).collect::<Vec<_>>());
                let on = talking.iter().position(|t| *t).unwrap();
                let off = talking.iter().rposition(|t| *t).unwrap();
                assert!((lead * 100..lead * 100 + 50).contains(&on), "{on}");
                assert!((lead * 100 + 300..lead * 100 + 319 + 40).contains(&off), "{off}");
                assert!(talking[on..off].iter().all(|t| *t));
            }
        }
    }

    #[test]
    fn takes_no_noise_for_a_voice() {
        let hum = |i: usize| (1..9).map(|n| (i as f32 * n as f32 * 50.0 / 48000.0 * std::f32::consts::TAU).sin() / n as f32).sum::<f32>();
        let hum: Vec<f32> = (0..3 * 48000).map(|i| hum(i) * 0.01).collect();
        let hiss = |gain: f32| -> Vec<f32> { noisy(&silence(3)).iter().map(|s| s * gain).collect() };
        // a key every 0.15 s
        let click = |i: usize| (-((i % 7200) as f32) / 200.0).exp() * 300.0;
        let keys: Vec<f32> = hiss(1.0).iter().enumerate().map(|(i, s)| s * (1.0 + click(i))).collect();
        let audio = [hiss(1.0), hiss(30.0), silence(3), hiss(1000.0), hum, silence(3), keys, hiss(1.0)].concat();
        assert_eq!(talking(&audio).iter().position(|t| *t), None);
    }
}
