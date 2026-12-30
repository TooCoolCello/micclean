//! The live spectrum behind an effect's curve: what goes in and what comes out.

use crate::dsp::{Analyzer, Scope, Side};

/// Points across the picture, log-spaced from LO to HI Hz.
pub const POINTS: usize = 400;
pub const LO: f32 = 20.0;
pub const HI: f32 = 20_000.0;
const SILENT: f32 = -120.0;

pub fn freq(i: usize) -> f32 {
    LO * (HI / LO).powf(i as f32 / (POINTS - 1) as f32)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Show {
    Before,
    After,
    Both,
    Off,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Speed {
    Slow,
    Medium,
    Fast,
}

/// The picture and how it's drawn. None of this touches the sound, so none of it is saved.
pub struct Spectrum {
    an: Analyzer,
    /// The effect it was last drawn for, so another one's sound doesn't fade out of its picture.
    id: u32,
    /// Where the scope was when it was last worked out, and how long ago that is.
    at: usize,
    since: f32,
    /// Octaves from 1 kHz at each point: what the tilt works with.
    octave: Vec<f32>,
    pub show: Show,
    pub freeze: bool,
    /// Keep the loudest so far as a line.
    pub hold: bool,
    pub speed: Speed,
    /// Voices and music fall off towards the top; tilting the picture around 1 kHz by this many dB
    /// per octave evens that out.
    pub tilt: f32,
    /// Samples it looks at together.
    pub size: usize,
    /// dB at `freq(i)`, before and after the effect, without the tilt.
    before: Vec<f32>,
    after: Vec<f32>,
    top: Vec<f32>,
    /// What's shown, falling slowly: peaks that stay put long enough to be picked up.
    calm: Vec<f32>,
}

impl Default for Spectrum {
    fn default() -> Self {
        let [before, after, top, calm] = std::array::from_fn(|_| vec![SILENT; POINTS]);
        Self {
            an: Analyzer::sized(8192),
            id: 0,
            at: 0,
            since: 0.0,
            octave: (0..POINTS).map(|i| (freq(i) / 1000.0).log2()).collect(),
            show: Show::Both,
            freeze: false,
            hold: false,
            speed: Speed::Medium,
            tilt: 4.5,
            size: 8192,
            before,
            after,
            top,
            calm,
        }
    }
}

impl Spectrum {
    /// Once per painted frame; `dt` is how long ago the last one was.
    pub fn update(&mut self, scope: &Scope, id: u32, dt: f32) {
        if self.id != id {
            (self.id, self.freeze) = (id, false);
            for v in [&mut self.before, &mut self.after, &mut self.top, &mut self.calm] {
                v.fill(SILENT);
            }
        }
        if !self.hold {
            self.top.fill(SILENT);
        }
        self.since += dt;
        if self.freeze || self.show == Show::Off {
            return;
        }
        // Without new sound there's nothing to work out; after a while it falls to silence.
        let new = scope.heard() != self.at;
        if !new && self.since < 0.2 {
            return;
        }
        self.at = scope.heard();
        let dt = std::mem::take(&mut self.since);
        if self.an.size() != self.size {
            self.an = Analyzer::sized(self.size);
        }
        // How fast it falls, in dB per second, and how much of a rise it takes on at once.
        let (fall, rise) = match self.speed {
            Speed::Slow => (12.0, 1.0 - (-dt / 0.2).exp()),
            Speed::Medium => (40.0, 1.0),
            Speed::Fast => (150.0, 1.0),
        };
        let half = (HI / LO).powf(0.5 / (POINTS - 1) as f32);
        // Both, also when one is hidden, so it's there once that's shown again.
        for (side, out) in [(Side::In, &mut self.before), (Side::Out, &mut self.after)] {
            if new {
                self.an.load(scope, side);
                self.an.run();
            }
            for (i, v) in out.iter_mut().enumerate() {
                let f = freq(i);
                let new = if new { self.an.level(f / half, f * half) } else { SILENT };
                *v = if new > *v { *v + (new - *v) * rise } else { new.max(*v - fall * dt) };
            }
        }
        let shown = if self.show == Show::Before { &self.before } else { &self.after };
        for ((v, top), calm) in shown.iter().zip(&mut self.top).zip(&mut self.calm) {
            *top = top.max(*v);
            *calm = v.max(*calm - 8.0 * dt);
        }
    }

    /// The lines to draw, tilted: before, after and the loudest so far.
    pub fn before(&self) -> Option<Vec<f32>> {
        matches!(self.show, Show::Before | Show::Both).then(|| self.tilted(&self.before))
    }

    pub fn after(&self) -> Option<Vec<f32>> {
        matches!(self.show, Show::After | Show::Both).then(|| self.tilted(&self.after))
    }

    pub fn top(&self) -> Option<Vec<f32>> {
        (self.hold && self.show != Show::Off).then(|| self.tilted(&self.top))
    }

    /// The line its peaks are on.
    pub fn calm(&self) -> Vec<f32> {
        self.tilted(&self.calm)
    }

    fn tilted(&self, v: &[f32]) -> Vec<f32> {
        v.iter().zip(&self.octave).map(|(v, o)| v + self.tilt * o).collect()
    }

    /// The level at `f` Hz as it is and as it's drawn.
    pub fn level(&self, f: f32) -> Option<(f32, f32)> {
        let i = ((f / LO).ln() / (HI / LO).ln() * (POINTS - 1) as f32).round() as usize;
        let v = if self.show == Show::Before { &self.before } else { &self.after };
        let db = *v.get(i).filter(|_| self.show != Show::Off)?;
        (db > -110.0).then(|| (db, db + self.tilt * self.octave[i]))
    }

    /// Up to 5 of the strongest peaks, at least `apart` points from each other.
    pub fn peaks(&self, apart: usize) -> Vec<Peak> {
        let v = self.calm();
        const PER_OCTAVE: usize = 40;
        let mut all: Vec<(f32, Peak)> = Vec::new();
        for i in 4..POINTS - 4 {
            if v[i] < -85.0 || (i - 4..=i + 4).any(|k| v[k] > v[i] || (v[k] == v[i] && k < i)) {
                continue;
            }
            let near = &v[i.saturating_sub(PER_OCTAVE / 2)..(i + PER_OCTAVE / 2).min(POINTS)];
            let above = v[i] - near.iter().sum::<f32>() / near.len() as f32;
            if above < 4.0 {
                continue;
            }
            // As wide as the peak is 6 dB down.
            let down = |k: &usize| v[*k] < v[i] - 6.0;
            let (a, b) = ((0..i).rev().find(down).unwrap_or(0), (i..POINTS).find(down).unwrap_or(POINTS - 1));
            let wide = 2f32.powf((b - a) as f32 / PER_OCTAVE as f32);
            all.push((v[i] + above, Peak { freq: freq(i), db: v[i], q: (wide.sqrt() / (wide - 1.0)).clamp(1.0, 8.0) }));
        }
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out: Vec<Peak> = Vec::new();
        let at = |p: &Peak| (p.freq / LO).log2() * PER_OCTAVE as f32;
        for (_, p) in all {
            if out.len() < 5 && out.iter().all(|o| (at(o) - at(&p)).abs() >= apart as f32) {
                out.push(p);
            }
        }
        out
    }
}

/// A peak of the spectrum: its height as it's drawn, and the Q of a bell as wide.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Peak {
    pub freq: f32,
    pub db: f32,
    pub q: f32,
}
