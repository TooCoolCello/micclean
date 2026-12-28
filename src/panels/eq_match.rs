//! EQ match: bands that give what's heard the tone of a recording.

use super::eq::{four, knob};
use crate::dsp::{self, Analyzer, BANDS, Band, SR, Scope, Side, Tone};
use crate::{plugins, ui};
use eframe::egui::{self, RichText, Vec2};
use std::io::Read;
use std::path::Path;

/// Where the two sounds are compared: 12 to an octave from 20 Hz, a third of an octave wide each.
const POINTS: usize = 120;
const SIZE: usize = 8192;
/// How much sound of the voice is enough.
const SECS: f32 = 10.0;
/// The most a match turns up or down, dB.
const MOST: f32 = 12.0;

fn freq(i: usize) -> f32 {
    20.0 * 2f32.powf(i as f32 / 12.0)
}

type Tones = [f32; POINTS];

/// One look at a sound at `rate` samples a second, dB. What the rate can't hold is NaN.
fn look(an: &Analyzer, rate: f32) -> Tones {
    let half = 2f32.powf(1.0 / 6.0);
    std::array::from_fn(|i| {
        let f = freq(i);
        if f * half > rate / 2.0 { f32::NAN } else { an.total(f / half * SR / rate, f * half * SR / rate) }
    })
}

fn sum(v: &Tones) -> f32 {
    v.iter().filter(|v| v.is_finite()).map(|v| 10f32.powf(v / 10.0)).sum()
}

/// The looks near the loudest one, and the ones in the pauses between.
fn sort(looks: &[Tones]) -> (Vec<&Tones>, Vec<&Tones>) {
    let loudest = looks.iter().map(sum).fold(1e-6, f32::max);
    (looks.iter().filter(|v| sum(v) > loudest * 3e-3).collect(), looks.iter().filter(|v| sum(v) < loudest * 3e-4).collect())
}

/// The average of the loud looks, dB; NaN where that's no more than the noise in the pauses.
fn average(looks: &[Tones]) -> Option<Tones> {
    let mean = |of: &[&Tones]| -> Tones { std::array::from_fn(|i| 10.0 * (of.iter().map(|v| 10f32.powf(v[i] / 10.0)).sum::<f32>() / of.len() as f32).log10()) };
    let (loud, pauses) = sort(looks);
    if loud.len() < 6 {
        return None;
    }
    let (sound, noise) = (mean(&loud), (pauses.len() >= 3).then(|| mean(&pauses)));
    let top = sound.iter().copied().fold(f32::MIN, f32::max);
    Some(std::array::from_fn(|i| if sound[i] > top - 60.0 && noise.is_none_or(|n| sound[i] > n[i] + 6.0) { sound[i] } else { f32::NAN }))
}

/// What has to be added to `own` for the tone of `wanted`, dB. The loudness of the two doesn't count.
fn difference(wanted: &Tones, own: &Tones) -> Tones {
    let d: Tones = std::array::from_fn(|i| wanted[i] - own[i]);
    let voice: Vec<f32> = (0..POINTS).filter(|&i| (100.0..8000.0).contains(&freq(i)) && d[i].is_finite()).map(|i| d[i]).collect();
    let mean = voice.iter().sum::<f32>() / voice.len().max(1) as f32;
    d.map(|d| (d - mean).clamp(-MOST, MOST))
}

/// The looks at a WAV file. Up to 5 minutes of it.
// ponytail: read and worked out while the window waits, about a second for the longest; a thread if
// that ever feels slow.
fn file(path: &Path) -> Result<Tones, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("It can't be opened: {e}"))?;
    let (x, rate) = decode(std::io::BufReader::new(f))?;
    let mut an = Analyzer::sized(SIZE);
    let looks: Vec<Tones> = x
        .as_chunks::<SIZE>()
        .0
        .iter()
        .map(|x| {
            an.push(x);
            an.run();
            look(&an, rate)
        })
        .collect();
    average(&looks).ok_or_else(|| "There's too little sound in it. A few seconds are enough.".into())
}

/// A WAV file's samples, its channels mixed together, and its rate.
fn decode(mut f: impl Read) -> Result<(Vec<f32>, f32), String> {
    let mut head = [0; 12];
    let ok = f.read_exact(&mut head).is_ok();
    if !ok || &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return Err("It isn't a WAV file.".into());
    }
    let mut format = None;
    loop {
        let mut chunk = [0; 8];
        f.read_exact(&mut chunk).map_err(|_| "There's no sound in it.")?;
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        // Chunks start at even bytes.
        let mut body = f.by_ref().take(size + size % 2);
        match &chunk[..4] {
            b"fmt " => {
                let mut b = [0; 26];
                body.read_exact(&mut b[..size.min(26) as usize]).map_err(|_| "It's damaged.")?;
                let word = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
                let kind = if word(0) == 0xfffe { word(24) } else { word(0) };
                format = Some((kind, word(2) as usize, u32::from_le_bytes([b[4], b[5], b[6], b[7]]), word(12) as usize));
            }
            b"data" => {
                let (kind, channels, rate, step) = format.ok_or("It's damaged.")?;
                if channels == 0 || step == 0 || step % channels != 0 || !(8000..=768_000).contains(&rate) {
                    return Err("It's damaged.".into());
                }
                let mut bytes = Vec::new();
                body.take(300 * u64::from(rate) * step as u64).read_to_end(&mut bytes).map_err(|e| format!("It can't be read: {e}"))?;
                let one: fn(&[u8]) -> f32 = match (kind, step / channels) {
                    (1, 1) => |b| (f32::from(b[0]) - 128.0) / 128.0,
                    (1, 2) => |b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
                    (1, 3) => |b| i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2_147_483_648.0,
                    (1, 4) => |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
                    (3, 4) => |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                    (3, 8) => |b| f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
                    _ => return Err("It's a compressed WAV. Save it as an ordinary one (PCM) first.".into()),
                };
                let mix = |frame: &[u8]| frame.chunks_exact(step / channels).map(one).filter(|s| s.is_finite()).sum::<f32>() / channels as f32;
                return Ok((bytes.chunks_exact(step).map(mix).collect(), rate as f32));
            }
            _ => {}
        }
        std::io::copy(&mut body, &mut std::io::sink()).map_err(|e| format!("It can't be read: {e}"))?;
    }
}

pub enum Done {
    Apply,
    Cancel,
}

pub struct Match {
    wanted: Option<(String, Tones)>,
    error: Option<String>,
    an: Analyzer,
    /// Where the scope was at the last look.
    at: usize,
    own: Vec<Tones>,
    secs: f32,
    strength: f32,
    count: f32,
    /// What `want` and `fit` were worked out from.
    of: (usize, usize),
    want: Vec<f32>,
    fit: Vec<Band>,
    /// What the bands leave over, dB.
    level: f32,
    /// For the graph, at the strength it was last drawn for: Hz with the dB that's wanted there, and
    /// what the bands make of it.
    drawn: f32,
    pub target: Vec<(f32, f32)>,
    pub curve: Vec<(f32, f32)>,
}

impl Match {
    pub fn new() -> Self {
        let an = Analyzer::sized(SIZE);
        Self {
            wanted: None,
            error: None,
            an,
            at: 0,
            own: Vec::new(),
            secs: 0.0,
            strength: 1.0,
            count: 6.0,
            of: (0, 0),
            want: Vec::new(),
            fit: Vec::new(),
            level: 0.0,
            drawn: f32::NAN,
            target: Vec::new(),
            curve: Vec::new(),
        }
    }

    pub fn open(&mut self, path: &Path) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.of = (0, 0);
        (self.wanted, self.error) = match file(path) {
            Ok(tones) => (Some((name, tones)), None),
            Err(why) => (None, Some(format!("{name}: {why}"))),
        };
    }

    /// Once per painted frame: takes in the voice until there's enough of it, and works out the bands,
    /// `max` at most.
    pub fn update(&mut self, scope: &Scope, max: usize) {
        const HOP: usize = SIZE / 2;
        if self.at == 0 {
            // The first look waits for sound that came after the button.
            self.at = scope.heard().max(1);
        }
        if self.secs < SECS && scope.heard() >= self.at + SIZE {
            self.at = scope.heard() - HOP;
            self.an.load(scope, Side::Out);
            self.an.run();
            let look = look(&self.an, SR);
            // Quieter than -70 dB there's nobody.
            if sum(&look) > 1e-7 || !self.own.is_empty() {
                self.own.push(look);
                self.secs = sort(&self.own).0.len() as f32 * HOP as f32 / SR;
            }
            // Pauses all the way: the last minute has to do.
            if self.own.len() > 700 {
                self.own.remove(0);
            }
        }
        // A first impression every 2 seconds.
        let of = (self.own.len() / 24 + usize::from(self.secs >= SECS), max.min(self.count as usize));
        if self.of != of
            && let Some((_, wanted)) = &self.wanted
            && let Some(own) = average(&self.own)
        {
            self.of = of;
            let (freqs, want): (Vec<f32>, Tones) = ((0..POINTS).map(freq).collect(), difference(wanted, &own));
            (self.fit, self.level) = dsp::match_bands(&freqs, &want, of.1);
            self.want = want.iter().map(|w| w - self.level).collect();
            self.drawn = f32::NAN;
        }
        if self.drawn != self.strength {
            self.drawn = self.strength;
            self.target = self.want.iter().enumerate().filter(|(_, d)| d.is_finite()).map(|(i, d)| (freq(i), d * self.strength)).collect();
            let mut t = Tone::default();
            t.bands.iter_mut().zip(self.bands()).for_each(|(slot, b)| *slot = Some(b));
            let freqs: Vec<f32> = (0..=240).map(|i| 20.0 * 1000f32.powf(i as f32 / 240.0)).collect();
            self.curve = if self.fit.is_empty() { Vec::new() } else { freqs.iter().copied().zip(dsp::eq_curve(&t, &[0.0; BANDS], &freqs)).collect() };
        }
    }

    /// The bands to add, at the strength that's set.
    pub fn bands(&self) -> impl Iterator<Item = Band> + '_ {
        self.fit.iter().map(|b| Band { gain_db: b.gain_db * self.strength, ..*b })
    }

    /// What the output needs with these bands for the voice to stay as loud, dB.
    pub fn output(&self) -> f32 {
        self.level * self.strength
    }

    /// As high as a band's card, so the graph stays where it is.
    pub fn show(&mut self, ui: &mut egui::Ui, owner: Option<isize>, max: usize) -> Option<Done> {
        let p = ui::pal(ui);
        let mut done = None;
        let line = |ui: &mut egui::Ui, text: &str, color| drop(ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate()));
        ui::card(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), egui::Sense::hover());
            ui::line_at(ui, rect, egui::Align2::LEFT_CENTER, "Match a recording", ui::semibold(14.0), p.text);
            let mut right = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
            right.spacing_mut().item_spacing.x = 8.0;
            if ui::button(&mut right, true, "Cancel").clicked() {
                done = Some(Done::Cancel);
            }
            let ready = !self.fit.is_empty();
            let tip = if ready {
                "Adds them to the ones you have, and sets Output so your voice stays as loud."
            } else if max == 0 {
                "All bands are in use. Remove some first."
            } else if !self.want.is_empty() {
                "They sound alike already"
            } else {
                "It needs a recording and a few seconds of your voice"
            };
            if ui::Btn::new("Add these bands").accent().enabled(ready).show(&mut right).on_hover_text(tip).clicked() {
                done = Some(Done::Apply);
            }
            match &self.error {
                Some(why) => line(ui, why, p.warn),
                None if ready => line(ui, "Dashed: what it takes to sound like the recording. Thin: what these bands do.", p.text2),
                None => line(ui, "Adds bands that give you the tone of a recording, not its loudness. Nothing leaves this PC.", p.text2),
            }
            ui.add_space(8.0);
            four(ui, 65.0, |ui, n| match n {
                0 => under(ui, |ui| {
                    let pick = ui::icon_button(ui, true, ui::icon::FOLDER, "Choose a WAV").on_hover_text("One voice, or one song, that sounds the way you want to. A few seconds are enough.");
                    if pick.clicked()
                        && let Some(path) = plugins::pick_wav(owner)
                    {
                        self.open(&path);
                    }
                    match &self.wanted {
                        Some((name, _)) => line(ui, name, p.text),
                        None => line(ui, "No recording yet", p.text2),
                    }
                }),
                1 => under(ui, |ui| {
                    let again = ui::icon_button(ui, true, ui::icon::MIC, "Listen again").on_hover_text("Takes in your voice anew, as it comes out of this EQ now");
                    if again.clicked() {
                        (self.own, self.secs, self.at) = (Vec::new(), 0.0, 0);
                    }
                    if self.secs >= SECS {
                        line(ui, "Your voice: heard enough", p.good);
                    } else {
                        line(ui, &format!("Talk or sing: {:.0} of {SECS:.0} s", self.secs), p.text);
                    }
                }),
                2 => drop(knob(ui, ui::Slider::new("Strength", &mut self.strength, 0.0, 1.0, 0.01, 1.0, "").percent(), None, "How far to go. Half is often enough.")),
                _ => drop(knob(ui, ui::Slider::new("Bands", &mut self.count, 1.0, 10.0, 1.0, 6.0, ""), None, "The most bands it may use. Fewer only do the broad strokes.")),
            });
        });
        done
    }
}

/// A button, and a line below it.
fn under(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        add(ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(kind: u16, bits: u16, channels: u16, rate: u32, extensible: bool, data: &[u8]) -> Vec<u8> {
        let step = channels * bits / 8;
        let mut fmt: Vec<u8> = Vec::new();
        fmt.extend(if extensible { 0xfffe } else { kind }.to_le_bytes());
        fmt.extend(channels.to_le_bytes());
        fmt.extend(rate.to_le_bytes());
        fmt.extend((rate * u32::from(step)).to_le_bytes());
        fmt.extend(step.to_le_bytes());
        fmt.extend(bits.to_le_bytes());
        if extensible {
            fmt.extend([22, 0, bits as u8, 0, 0, 0, 0, 0]);
            fmt.extend(kind.to_le_bytes());
            fmt.extend([0; 14]);
        }
        let mut b = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt ".to_vec();
        b.extend((fmt.len() as u32).to_le_bytes());
        b.extend(fmt);
        b.extend(b"data");
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(data);
        b
    }

    #[test]
    fn every_ordinary_wav_is_read() {
        let same = |b: Vec<u8>, rate: f32| {
            let (x, r) = decode(&b[..]).unwrap();
            assert!(r == rate && x.len() == 2 && (x[0] - 0.5).abs() < 0.01 && (x[1] + 0.25).abs() < 0.01, "{x:?} at {r}");
        };
        same(wav(1, 8, 1, 8000, false, &[192, 96]), 8000.0);
        same(wav(1, 16, 1, 44_100, false, &[0, 0x40, 0, 0xe0]), 44_100.0);
        same(wav(1, 24, 1, 48_000, true, &[0, 0, 0x40, 0, 0, 0xe0]), 48_000.0);
        same(wav(1, 32, 1, 96_000, false, &[0, 0, 0, 0x40, 0, 0, 0, 0xe0]), 96_000.0);
        // Two channels, mixed.
        let float: Vec<u8> = [1.0f32, 0.0, 0.0, -0.5].iter().flat_map(|s| s.to_le_bytes()).collect();
        same(wav(3, 32, 2, 48_000, true, &float), 48_000.0);
        let double: Vec<u8> = [0.5f64, -0.25].iter().flat_map(|s| s.to_le_bytes()).collect();
        same(wav(3, 64, 1, 48_000, false, &double), 48_000.0);
        // Broken ones are refused, not trusted.
        let good = wav(1, 16, 1, 48_000, false, &[0; 64]);
        for cut in 0..good.len() - 64 {
            assert!(decode(&good[..cut]).is_err(), "cut at {cut}");
        }
        assert!(decode(&wav(1, 16, 0, 48_000, false, &[0; 64])[..]).is_err());
        assert!(decode(&wav(2, 4, 2, 48_000, false, &[0; 64])[..]).is_err());
    }

    /// Pink noise through an EQ is the recording, the plain noise the voice: the match finds that EQ.
    #[test]
    fn a_match_finds_the_tone_of_a_recording() {
        let x = dsp::tests::read_wav("tests/fixtures/pink.wav");
        let mut set = Tone::default();
        set.bands[0] = Some(Band::new(dsp::BandKind::Bell, 300.0, 1.0, 6.0));
        set.bands[1] = Some(Band::new(dsp::BandKind::HighShelf, 4000.0, 0.7, -8.0));
        let mut p = dsp::Params::default().with_bands(&*set.bands).only_fx(&[dsp::FxKind::Eq]);
        (p.denoise, p.gate, p.agc) = (false, false, false);
        let looks = |x: &[f32]| {
            let mut an = Analyzer::sized(SIZE);
            let v: Vec<Tones> = x.as_chunks::<SIZE>().0.iter().map(|x| {
                an.push(x);
                an.run();
                look(&an, SR)
            }).collect();
            average(&v).unwrap()
        };
        let plain = dsp::Params { rack: Default::default(), ..p.clone() };
        let (wanted, own) = (dsp::render(&x, &p, &Default::default()), dsp::render(&x, &plain, &Default::default()));
        let d = difference(&looks(&wanted), &looks(&own));
        let freqs: Vec<f32> = (0..POINTS).map(freq).collect();
        let (bands, level) = dsp::match_bands(&freqs, &d, 6);
        let mut t = Tone::default();
        t.bands.iter_mut().zip(bands).for_each(|(s, b)| *s = Some(b));
        let (got, real) = (dsp::eq_curve(&t, &[0.0; BANDS], &freqs), dsp::eq_curve(&set, &[0.0; BANDS], &freqs));
        let off: Vec<f32> = (0..POINTS).filter(|&i| (60.0..15_000.0).contains(&freqs[i])).map(|i| got[i] - real[i]).collect();
        let mean = off.iter().sum::<f32>() / off.len() as f32;
        let worst = off.iter().map(|o| (o - mean).abs()).fold(0.0, f32::max);
        assert!(worst < 1.5, "{worst} dB off, level {level}");
    }
}
