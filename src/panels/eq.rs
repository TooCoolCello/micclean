//! Tone's controls: the graph with its bands, the settings of the picked ones and of the whole EQ.

use super::Cx;
use super::eq_match::{Done, Match};
use super::spectrum::{self, Peak, Show, Speed, Spectrum};
use crate::dsp::{self, BANDS, BRICKWALL, Band, BandKind, Bands, Character, Listen, Part, Tone};
use crate::graphs::{band_fill, note_name};
use crate::ui;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Vec2};
use std::sync::OnceLock;

const F_LO: f32 = spectrum::LO;
const F_HI: f32 = spectrum::HI;
/// What the graph can span, dB up and down.
const RANGES: [f32; 4] = [3.0, 6.0, 12.0, 30.0];
/// A band's most gain, dB.
const MOST: f32 = 30.0;
/// The bottom of the spectrum's own scale, dBFS; its top is 0.
const FLOOR: f32 = -90.0;
/// They come round again after the last.
const COLORS: [Color32; 8] = [
    Color32::from_rgb(255, 122, 92),
    Color32::from_rgb(245, 190, 60),
    Color32::from_rgb(110, 205, 120),
    Color32::from_rgb(80, 170, 250),
    Color32::from_rgb(190, 125, 250),
    Color32::from_rgb(250, 120, 180),
    Color32::from_rgb(80, 205, 205),
    Color32::from_rgb(190, 200, 80),
];
const DYNAMIC_FIRST: &str = "Turn on Dynamic first";
const NO_GAIN: &str = "This shape has no gain to move";

fn color(band: usize) -> Color32 {
    COLORS[band % COLORS.len()]
}

fn hz(f: f32) -> String {
    if f >= 1000.0 { format!("{:.2} kHz", f / 1000.0) } else { format!("{f:.0} Hz") }
}

fn db(v: f32) -> String {
    let sign = if v <= -0.05 { "−" } else if v >= 0.05 { "+" } else { "" };
    format!("{sign}{:.1} dB", v.abs())
}

fn slope_text(slope: u8) -> String {
    if slope == BRICKWALL { "Brickwall".into() } else { format!("{slope} dB/oct") }
}

/// The slope a shape really has when it's set to `slope`.
fn fit(kind: BandKind, slope: u8) -> u8 {
    let all = kind.slopes();
    all.iter().copied().find(|s| *s >= slope).or(all.last().copied()).unwrap_or(slope)
}

/// Why turning the Width of this band does nothing, if so.
fn width_idle(b: &Band) -> Option<&'static str> {
    let sided = matches!(b.kind, BandKind::LowCut | BandKind::HighCut | BandKind::LowShelf | BandKind::HighShelf | BandKind::Tilt);
    match b.kind {
        BandKind::FlatTilt => Some("A flat tilt has no width"),
        BandKind::LowCut | BandKind::HighCut if b.slope == BRICKWALL => Some("A brickwall has no width"),
        _ if sided && b.slope < 12 => Some("At 6 dB per octave there's nothing to sharpen"),
        _ => None,
    }
}

/// Changes another picked band the way `was` became `now`: frequency and width in proportion, gains by
/// as much, the rest alike.
fn follow(b: &mut Band, was: &Band, now: &Band) {
    b.freq = if now.freq == was.freq { b.freq } else { (b.freq * now.freq / was.freq).clamp(F_LO, F_HI) };
    b.q = if now.q == was.q { b.q } else { (b.q * now.q / was.q).clamp(0.1, 40.0) };
    if now.gain_db != was.gain_db && b.kind.has_gain() {
        b.gain_db = (b.gain_db + now.gain_db - was.gain_db).clamp(-MOST, MOST);
    }
    if now.dyn_db != was.dyn_db && b.kind.has_gain() {
        let switched = now.dyn_db == 0.0 || was.dyn_db == 0.0;
        b.dyn_db = if switched { now.dyn_db } else { (b.dyn_db + now.dyn_db - was.dyn_db).clamp(-MOST, MOST) };
    }
    macro_rules! same {
        ($($f:ident),*) => { $(if now.$f != was.$f { b.$f = now.$f; })* };
    }
    same!(kind, on, slope, dyn_auto, dyn_threshold_db, dyn_attack_ms, dyn_release_ms, sc_free, sc_lo, sc_hi, spectral, density);
    b.slope = if now.kind == was.kind && now.slope == was.slope { b.slope } else { fit(b.kind, b.slope) };
}

/// How high the rows of buttons are.
const ROW: f32 = 30.0;

/// Part of a wrapping row that wraps as one piece, greyed out unless `on`.
fn cell<R>(ui: &mut egui::Ui, size: Vec2, on: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let row = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(size, row, |ui| {
        ui.set_min_size(size);
        if !on {
            ui.disable();
        }
        add(ui)
    })
    .inner
}

/// How high a row of knobs is, and one's width.
pub const KNOB: Vec2 = Vec2::new(82.0, 104.0);

/// A small knob of the strip. `idle`: why it does nothing just now. Returns the dial.
pub fn knob(ui: &mut egui::Ui, k: ui::Knob, idle: Option<&str>, tip: &str) -> egui::Response {
    let r = cell(ui, KNOB, idle.is_none(), |ui| k.size(ui::KnobSize::Small).show(ui));
    r.on_hover_text(tip).on_disabled_hover_text(idle.unwrap_or("This effect is off"))
}

/// Things under each other in a row of knobs.
pub fn column<R>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let size = Vec2::new(width, KNOB.y);
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::LEFT), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 5.0);
        add(ui)
    })
    .inner
}

/// Where things are in the graph.
#[derive(Clone, Copy)]
struct Map {
    rect: Rect,
    /// dB from the middle to the top edge.
    range: f32,
    /// What Scale makes of the bands' gains. They're drawn as they sound.
    k: f32,
}

impl Map {
    fn x(&self, f: f32) -> f32 {
        self.rect.left() + self.rect.width() * (f / F_LO).ln() / (F_HI / F_LO).ln()
    }

    fn f(&self, x: f32) -> f32 {
        F_LO * (F_HI / F_LO).powf(((x - self.rect.left()) / self.rect.width()).clamp(0.0, 1.0))
    }

    fn y(&self, db: f32) -> f32 {
        self.rect.center().y - self.rect.height() * 0.5 * (db / self.range).clamp(-3.0, 3.0)
    }

    /// The gain a band has to be set to, to move by this many points up.
    fn gain(&self, up: f32) -> f32 {
        up / (self.rect.height() * 0.5) * self.range / self.k
    }

    fn spot(&self, f: f32, db: f32) -> Pos2 {
        let r = self.rect.shrink(8.0);
        Pos2::new(self.x(f).clamp(r.left(), r.right()), self.y(db).clamp(r.top(), r.bottom()))
    }

    fn node(&self, b: &Band) -> Pos2 {
        self.spot(b.freq, b.reach(self.k).0)
    }

    /// Where a dynamic band goes when its sound is loud.
    fn far(&self, b: &Band) -> Option<Pos2> {
        let (gain, moved) = b.reach(self.k);
        b.dynamic().then(|| self.spot(b.freq, gain + moved))
    }

    fn y_sound(&self, db: f32) -> f32 {
        self.rect.bottom() - self.rect.height() * (1.0 - db / FLOOR).clamp(0.0, 1.0)
    }
}

/// What's under the pointer.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Node(usize),
    /// The far end of a dynamic band's range.
    Far(usize),
    /// A peak of the spectrum that's lit up.
    Peak(usize),
    Empty,
}

/// The mouse button is down in the graph.
struct Drag {
    what: Hit,
    from: Pos2,
    at: Pos2,
    /// How far the bands go: the pointer's way, but slower with Shift.
    way: Vec2,
    /// With Alt or Ctrl: the way since, and whether it goes along (true) or up and down.
    since: Vec2,
    along: Option<bool>,
    moved: bool,
    /// The second press of a double click.
    again: bool,
    /// A Ctrl click on a picked band: it's let go again unless it's dragged.
    toggle: bool,
    was: Bands,
    was_sel: u32,
}

/// The curves, worked out only when a setting changes.
#[derive(Default)]
struct Curves {
    of: Option<Tone>,
    freqs: Vec<f32>,
    /// Each band's own at rest and at the end of its range, once it's been asked for.
    own: [[Vec<f32>; 2]; BANDS],
    /// All that stand still, together, and the ones that move.
    still: Vec<f32>,
    moving: Tone,
    moved: [f32; BANDS],
    total: Vec<f32>,
    auto_db: f32,
}

impl Curves {
    fn update(&mut self, t: &Tone, moved: [f32; BANDS]) {
        if self.of != Some(*t) {
            let of = |b: &Band| -> Vec<f32> {
                // A narrow band's tip would fall between the points.
                let near = |k: i32| (b.freq * (k as f32 * 0.12 / b.q).exp()).clamp(F_LO, F_HI);
                if b.q > 3.0 { (-4..=4).map(near).collect() } else { vec![b.freq] }
            };
            const POINTS: usize = 300;
            self.freqs = (0..=POINTS).map(|i| F_LO * (F_HI / F_LO).powf(i as f32 / POINTS as f32)).chain(t.bands.iter().flatten().flat_map(of)).collect();
            self.freqs.sort_by(f32::total_cmp);
            let goes = |b: &Band| b.on && b.dynamic() && !b.spectral;
            let only = |moving: bool| Tone { bands: Bands(t.bands.map(|b| b.filter(|b| goes(b) == moving))), ..*t };
            self.moving = only(true);
            self.still = dsp::eq_curve(&only(false), &[0.0; BANDS], &self.freqs);
            self.own = Default::default();
            self.auto_db = dsp::auto_gain_db(t);
            self.total.clear();
            self.of = Some(*t);
        }
        if self.total.is_empty() || self.moved.iter().zip(&moved).any(|(a, b)| (a - b).abs() > 0.02) {
            self.moved = moved;
            self.total.clone_from(&self.still);
            if self.moving.bands.iter().any(Option::is_some) {
                self.total.iter_mut().zip(dsp::eq_curve(&self.moving, &moved, &self.freqs)).for_each(|(s, g)| *s += g);
            }
        }
    }

    /// Works out band `i`'s own curves, if that isn't done yet.
    fn own(&mut self, i: usize, b: &Band, k: f32) {
        let (gain, moved) = b.reach(k);
        if self.own[i][0].is_empty() {
            let at = |gain_db| dsp::band_response(&Band { gain_db, ..*b }, &self.freqs);
            self.own[i] = [at(gain), if b.dynamic() { at(gain + moved) } else { Vec::new() }];
        }
    }

    fn at(&self, f: f32) -> f32 {
        let i = self.freqs.partition_point(|x| *x < f).clamp(1, self.freqs.len() - 1);
        let ([a, b], [from, to]) = ([i - 1, i].map(|i| self.freqs[i]), [i - 1, i].map(|i| self.total[i]));
        from + (to - from) * if b > a { ((f - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 }
    }
}

/// What the editor keeps while the app runs. None of it is a setting of the sound.
pub struct EqEditor {
    /// The effect that's shown (Slot::id).
    id: u32,
    /// The picked bands, a bit each, and the one of them whose settings are shown.
    sel: u32,
    lead: usize,
    /// The last press was in this panel, so the keys mean its bands.
    active: bool,
    drag: Option<Drag>,
    /// The last press in the graph, to know a double click by.
    last: Option<(f64, Pos2, Hit)>,
    /// While the wheel turns: the band it turned over at first. The page gets it otherwise.
    wheel: Option<Option<usize>>,
    menu_open: bool,
    menu_pos: Pos2,
    /// The range that was picked, and the one that's shown: wider if a band needs it.
    picked: f32,
    range: f32,
    curves: Curves,
    spectrum: Spectrum,
    /// The peaks that are lit up, since when, and where the pointer rests since when.
    peaks: Vec<Peak>,
    looked: f64,
    rests: (Pos2, f64),
    copied: Option<Tone>,
    /// The settings before each change, what was undone, and what they are since the last one.
    past: Vec<Tone>,
    undone: Vec<Tone>,
    now: Tone,
    /// The range each band had when Dynamic was turned off.
    dyn_was: [f32; BANDS],
    matching: Option<Match>,
    /// The window a file dialog belongs to.
    pub owner: Option<isize>,
    #[cfg(test)]
    map: Option<Map>,
}

impl Default for EqEditor {
    fn default() -> Self {
        Self {
            id: 0,
            sel: 0,
            lead: 0,
            active: false,
            drag: None,
            last: None,
            wheel: None,
            menu_open: false,
            menu_pos: Pos2::ZERO,
            picked: 12.0,
            range: 12.0,
            curves: Curves::default(),
            spectrum: Spectrum::default(),
            peaks: Vec::new(),
            looked: 0.0,
            rests: (Pos2::ZERO, 0.0),
            copied: None,
            past: Vec::new(),
            undone: Vec::new(),
            now: Tone::default(),
            dyn_was: [0.0; BANDS],
            matching: None,
            owner: None,
            #[cfg(test)]
            map: None,
        }
    }
}

pub fn show(ui: &mut egui::Ui, ed: &mut EqEditor, t: &mut Tone, cx: &mut Cx) {
    if ed.id != cx.id {
        let first = t.bands.iter().position(Option::is_some);
        (ed.id, ed.drag, ed.menu_open, ed.matching, ed.dyn_was) = (cx.id, None, false, None, [0.0; BANDS]);
        (ed.sel, ed.lead) = (first.map_or(0, |i| 1 << i), first.unwrap_or(0));
        ed.peaks.clear();
        ed.past.clear();
        ed.undone.clear();
        ed.now = *t;
    }
    ed.remember(ui, t);
    ed.tidy(&t.bands);
    ed.spectrum.update(cx.scope, cx.id, ui.input(|i| i.stable_dt));
    let free = t.bands.iter().filter(|b| b.is_none()).count();
    if let Some(m) = &mut ed.matching {
        m.update(cx.scope, free);
    }
    let top = ui.cursor().top();
    // In a small window the graph comes first, so all of it is in view.
    let small = ui.available_width() < 600.0;
    if !small {
        ed.toolbar(ui, t);
        ui.add_space(6.0);
    }
    // It gets what the rest leaves of the page (which has no height of its own: it scrolls), so a
    // high window shows all there is.
    let page = ui.clip_rect().height() - (ui.cursor().top() - ui.max_rect().top()) - 36.0;
    let (below, least) = if small {
        (190.0, 205.0)
    } else {
        (if ui.available_width() >= WIDE { 310.0 } else { 385.0 }, 330.0)
    };
    ed.graph(ui, (page - below).max(least), t, cx);
    ui.add_space(6.0);
    if small {
        ed.toolbar(ui, t);
        ui.add_space(6.0);
    }
    match ed.matching.as_mut().map(|m| m.show(ui, ed.owner, free)) {
        None => ed.strip(ui, t, cx),
        Some(None) => {
            ui.add_space(8.0);
            ui::faceplate_bay(ui, WHOLE.0, |ui| ed.whole(ui, t, cx));
        }
        Some(Some(done)) => {
            if let (Done::Apply, Some(m)) = (done, &ed.matching) {
                let k = if t.scale < 0.05 { 1.0 } else { t.scale };
                let slots = (0..BANDS).filter(|&i| t.bands[i].is_none()).collect::<Vec<_>>();
                ed.sel = 0;
                for (i, b) in slots.into_iter().zip(m.bands()) {
                    t.bands[i] = Some(Band { gain_db: (b.gain_db / k).clamp(-MOST, MOST), ..b });
                    (ed.sel, ed.lead) = (ed.sel | 1 << i, i);
                }
                // The automatic gain does it by itself.
                if !t.auto_gain {
                    t.output_db = (t.output_db + m.output()).clamp(-24.0, 24.0);
                }
            }
            ed.matching = None;
        }
    }
    let all = ui.min_rect().with_min_y(top);
    if let Some(at) = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten()) {
        ed.active = all.contains(at);
    }
    ed.keys(ui, t);
}

impl EqEditor {
    fn tidy(&mut self, bands: &Bands) {
        self.sel &= bands.iter().enumerate().filter(|(_, b)| b.is_some()).fold(0, |s, (i, _)| s | 1 << i);
        if self.sel >> self.lead & 1 == 0 && self.sel != 0 {
            self.lead = self.sel.trailing_zeros() as usize;
        }
    }

    /// Every change is a step to undo, once the mouse has let go of it.
    fn remember(&mut self, ui: &egui::Ui, t: &Tone) {
        const STEPS: usize = 100;
        if *t != self.now && self.wheel.is_none() && !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            if self.past.len() == STEPS {
                self.past.remove(0);
            }
            self.past.push(std::mem::replace(&mut self.now, *t));
            self.undone.clear();
        }
    }

    /// One change back, or forward again.
    fn undo(&mut self, t: &mut Tone, back: bool) {
        let (from, to) = if back { (&mut self.past, &mut self.undone) } else { (&mut self.undone, &mut self.past) };
        if let Some(then) = from.pop() {
            to.push(std::mem::replace(t, then));
            self.now = *t;
        }
    }

    fn pick(&mut self, i: usize) {
        (self.sel, self.lead) = (1 << i, i);
    }

    fn picked(&self) -> impl Iterator<Item = usize> + use<> {
        let sel = self.sel;
        (0..BANDS).filter(move |i| sel >> i & 1 == 1)
    }

    /// To the next band by frequency, or back.
    fn step(&mut self, bands: &Bands, on: bool) {
        let mut all: Vec<usize> = (0..BANDS).filter(|&i| bands[i].is_some()).collect();
        all.sort_by(|&a, &b| bands[a].unwrap_or_default().freq.total_cmp(&bands[b].unwrap_or_default().freq));
        let Some(n) = all.len().checked_sub(1) else { return };
        let to = match all.iter().position(|i| *i == self.lead && self.sel != 0) {
            Some(at) if on => (at + 1) % (n + 1),
            Some(at) => (at + n) % (n + 1),
            None => if on { 0 } else { n },
        };
        self.pick(all[to]);
    }

    /// A new band under the pointer, picked. `shapes`: the ends of the graph get cuts and shelves.
    fn add(&mut self, map: Map, bands: &mut Bands, at: Pos2, shapes: bool) -> Option<usize> {
        let i = bands.iter().position(Option::is_none)?;
        let freq = map.f(at.x);
        let kind = match freq {
            ..40.0 if shapes => BandKind::LowCut,
            ..110.0 if shapes => BandKind::LowShelf,
            14_000.0.. if shapes => BandKind::HighCut,
            8000.0.. if shapes => BandKind::HighShelf,
            _ => BandKind::Bell,
        };
        // On the curve itself: nothing changes until it's dragged.
        let on_curve = (map.y(self.curves.at(freq)) - at.y).abs() < 8.0;
        let gain = if on_curve || !kind.has_gain() { 0.0 } else { map.gain(map.rect.center().y - at.y).clamp(-MOST, MOST) };
        bands[i] = Some(Band::new(kind, freq, if kind == BandKind::Bell { 1.0 } else { 0.707 }, gain));
        self.pick(i);
        Some(i)
    }

    /// The change from `was` to `now` of the band that's shown, on all the picked ones.
    fn change(&self, bands: &mut Bands, was: &Band, now: Band) {
        if now == *was {
            return;
        }
        for i in self.picked() {
            if let Some(b) = &mut bands[i] {
                follow(b, was, &now);
            }
        }
        bands[self.lead] = Some(now);
    }

    fn remove(&mut self, bands: &mut Bands) {
        self.picked().for_each(|i| bands[i] = None);
        self.sel = 0;
    }

    fn hit(&self, map: Map, bands: &Bands, at: Pos2) -> Hit {
        let near = |spots: &mut dyn Iterator<Item = (Hit, f32)>, within: f32| spots.filter(|(_, d)| *d < within).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(h, _)| h);
        let all = || (0..BANDS).filter_map(|i| bands[i].map(|b| (i, b)));
        // Of two bands in one place the picked one is on top.
        let nodes = &mut all().map(|(i, b)| (Hit::Node(i), map.node(&b).distance(at) - if self.sel >> i & 1 == 1 { 2.0 } else { 0.0 }));
        let fars = &mut all().filter_map(|(i, b)| Some((Hit::Far(i), map.far(&b)?.distance(at))));
        let peaks = &mut self.peaks.iter().enumerate().map(|(i, p)| (Hit::Peak(i), Pos2::new(map.x(p.freq), map.y_sound(p.db)).distance(at)));
        near(nodes, 12.0).or_else(|| near(fars, 10.0)).or_else(|| near(peaks, 10.0)).unwrap_or(Hit::Empty)
    }

    fn graph(&mut self, ui: &mut egui::Ui, height: f32, t: &mut Tone, cx: &mut Cx) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click_and_drag());
        let mut map = Map { rect, range: self.range, k: if t.scale < 0.05 { 1.0 } else { t.scale } };
        let ease = |i: usize, db: f32| if t.bands[i].is_some_and(|b| b.dynamic()) { ui::eased(ui, resp.id.with(i), db, 0.03) } else { 0.0 };
        let moved = std::array::from_fn(|i| ease(i, cx.m.eq_moved_db[i]));
        // Wide enough for every band, but it doesn't change in the hand.
        if self.drag.is_none() {
            let far = |b: &Band| b.reach(map.k).0.abs().max((b.reach(map.k).0 + b.reach(map.k).1).abs());
            let wanted = self.matching.iter().flat_map(|m| &m.target).map(|(_, g)| g.abs());
            let most = t.bands.iter().flatten().filter(|b| b.on).map(far).chain(wanted).fold(self.picked, f32::max);
            self.range = RANGES.into_iter().find(|r| *r >= most - 0.05).unwrap_or(MOST);
        }
        map.range = self.range * 1.08;
        #[cfg(test)]
        {
            self.map = Some(map);
        }
        self.curves.update(t, moved);
        let hot = if ui.is_enabled() { self.pointer(ui, &resp, map, t) } else { Hit::Empty };
        if !ui.is_enabled() {
            self.drag = None;
        }
        self.menu(&resp, t);
        self.curves.update(t, moved);
        self.paint(ui, &resp, map, t, cx, hot);
    }

    /// Takes the mouse; what it's over or holds.
    fn pointer(&mut self, ui: &mut egui::Ui, resp: &egui::Response, map: Map, t: &mut Tone) -> Hit {
        let (pressed, down, latest, origin, time, keys) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.latest_pos(), i.pointer.press_origin(), i.time, i.modifiers));
        if pressed && resp.contains_pointer() && let Some(at) = origin.or(latest) {
            ui.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            let mut what = self.hit(map, &t.bands, at);
            let again = self.last.is_some_and(|(then, pos, was)| time - then < 0.35 && pos.distance(at) < 6.0 && was == what);
            self.last = (!again).then_some((time, at, what));
            let was_sel = self.sel;
            let (mut toggle, mut new) = (false, false);
            match what {
                Hit::Node(i) | Hit::Far(i) => {
                    let has = self.sel >> i & 1 == 1;
                    toggle = has && keys.command;
                    (self.sel, self.lead) = (if has || keys.command { self.sel | 1 << i } else { 1 << i }, i);
                }
                Hit::Empty if again => (what, new) = (self.add(map, &mut t.bands, at, true).map_or(what, Hit::Node), true),
                Hit::Peak(n) if again => (what, new) = (self.grab(&mut t.bands, n), true),
                _ => {}
            }
            self.drag = Some(Drag { what, from: at, at, way: Vec2::ZERO, since: Vec2::ZERO, along: None, moved: new, again, toggle, was: t.bands, was_sel });
        }
        if let (Some(mut d), Some(at)) = (self.drag.take(), latest) {
            self.pull(&mut d, map, t, at, keys);
            if down {
                self.drag = Some(d);
            } else if !d.moved {
                match d.what {
                    Hit::Node(i) if d.again => {
                        if let Some(b) = &mut t.bands[i] {
                            b.on = !b.on;
                        }
                    }
                    Hit::Node(i) | Hit::Far(i) if d.toggle => {
                        self.sel &= !(1 << i);
                        self.tidy(&t.bands);
                    }
                    Hit::Node(i) | Hit::Far(i) if !keys.command => self.pick(i),
                    Hit::Empty if !keys.command => self.sel = 0,
                    _ => {}
                }
            }
        }

        let hover = resp.hover_pos();
        let hot = match (&self.drag, hover) {
            (Some(d), _) => d.what,
            (None, Some(at)) => self.hit(map, &t.bands, at),
            _ => Hit::Empty,
        };
        self.wheel(ui, hot, hover.is_some(), &mut t.bands);
        if self.drag.is_none() {
            self.light(ui, map, hover, hot, time);
        } else if !matches!(hot, Hit::Peak(_)) {
            self.peaks.clear();
        }
        if hot != Hit::Empty {
            ui.ctx().set_cursor_icon(if self.drag.is_some() { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }
        if resp.secondary_clicked() && let Some(at) = resp.interact_pointer_pos().or(hover) {
            match self.hit(map, &t.bands, at) {
                Hit::Node(i) | Hit::Far(i) => {
                    if self.sel >> i & 1 == 0 {
                        self.pick(i);
                    }
                    (self.lead, self.menu_open, self.menu_pos) = (i, true, at);
                }
                _ => drop(self.add(map, &mut t.bands, at, false)),
            }
        }
        hot
    }

    /// One step of a drag, to `at`. Everything moves by the pointer's way since the press, so a band that's
    /// picked up off its middle doesn't jump.
    fn pull(&mut self, d: &mut Drag, map: Map, t: &mut Tone, at: Pos2, keys: egui::Modifiers) {
        if !d.moved && at.distance(d.from) < 2.0 {
            return;
        }
        let mut step = (at - d.at) * if keys.shift { 0.1 } else { 1.0 };
        d.at = at;
        if !d.moved {
            d.moved = true;
            if let Hit::Peak(i) = d.what {
                d.what = self.grab(&mut t.bands, i);
                d.was = t.bands;
            }
        }
        if d.what == Hit::Empty {
            let square = Rect::from_two_pos(d.from, at);
            let inside = |b: &Option<Band>| b.is_some_and(|b| square.contains(map.node(&b)));
            let new = t.bands.iter().enumerate().filter(|(_, b)| inside(b)).fold(0, |s, (i, _)| s | 1 << i);
            self.sel = if keys.command { d.was_sel | new } else { new };
            self.tidy(&t.bands);
            return;
        }
        if keys.alt || keys.command {
            // One direction only: the one it starts in.
            d.since += step;
            if d.along.is_none() && d.since.length() > 3.0 {
                (d.along, step) = (Some(d.since.x.abs() > d.since.y.abs()), d.since);
            }
            match d.along {
                Some(true) => step.y = 0.0,
                Some(false) => step.x = 0.0,
                None => step = Vec2::ZERO,
            }
        } else {
            (d.since, d.along) = (Vec2::ZERO, None);
        }
        d.way += step;
        for i in self.picked() {
            let (Some(b), Some(was)) = (&mut t.bands[i], d.was[i]) else { continue };
            match d.what {
                Hit::Node(_) => {
                    b.freq = if d.way.x == 0.0 { was.freq } else { map.f(map.x(was.freq) + d.way.x) };
                    if was.kind.has_gain() && d.way.y != 0.0 {
                        b.gain_db = (was.gain_db + map.gain(-d.way.y)).clamp(-MOST, MOST);
                    }
                }
                Hit::Far(_) if was.dynamic() => {
                    let to = (was.gain_db + was.dyn_db + map.gain(-d.way.y)).clamp(-MOST, MOST) - was.gain_db;
                    // Back on the band's own dot it stands still.
                    b.dyn_db = if to.abs() < map.gain(4.0) { 0.0 } else { to };
                }
                _ => {}
            }
        }
    }

    /// A bell on a peak of the spectrum, as wide as that is.
    fn grab(&mut self, bands: &mut Bands, peak: usize) -> Hit {
        let (Some(p), Some(i)) = (self.peaks.get(peak).copied(), bands.iter().position(Option::is_none)) else { return Hit::Empty };
        bands[i] = Some(Band::new(BandKind::Bell, p.freq, p.q, 0.0));
        self.pick(i);
        self.peaks.clear();
        Hit::Node(i)
    }

    /// The wheel over a band: its Q, with Ctrl or Shift how far a dynamic one moves.
    fn wheel(&mut self, ui: &mut egui::Ui, hot: Hit, inside: bool, bands: &mut Bands) {
        let (by, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
        if by == Vec2::ZERO && zoom == 1.0 {
            self.wheel = None;
            return;
        }
        // Where it started decides: a band that slides under the pointer as the page scrolls stays as it is.
        let over = match hot {
            Hit::Node(i) | Hit::Far(i) if inside => Some(i),
            _ => None,
        };
        let Some(i) = *self.wheel.get_or_insert(over) else { return };
        ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
        let one = if self.sel >> i & 1 == 1 { self.sel } else { 1 << i };
        for b in bands.iter_mut().enumerate().filter(|(i, _)| one >> i & 1 == 1).filter_map(|(_, b)| b.as_mut()) {
            // Shift turns the wheel sideways; with Ctrl it comes as a zoom.
            let range = if by.x != 0.0 { by.x } else { zoom.ln() * 200.0 };
            if range != 0.0 && b.dynamic() {
                let to = (b.gain_db + b.dyn_db + range * 0.02).clamp(-MOST, MOST) - b.gain_db;
                b.dyn_db = if to == 0.0 { b.dyn_db } else { to };
            }
            if by.y != 0.0 && width_idle(b).is_none() {
                b.q = (b.q * (by.y * 0.004).exp()).clamp(0.1, 40.0);
            }
        }
    }

    /// Lights up the spectrum's peaks while the pointer rests on one of them.
    fn light(&mut self, ui: &egui::Ui, map: Map, hover: Option<Pos2>, hot: Hit, time: f64) {
        const REST: f64 = 0.4;
        let Some(at) = hover.filter(|_| matches!(hot, Hit::Empty | Hit::Peak(_)) && self.spectrum.show != Show::Off) else {
            self.peaks.clear();
            return;
        };
        if at.distance(self.rests.0) > 3.0 {
            self.rests = (at, time);
            // Without sound nothing else would paint again.
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(REST + 0.02));
        }
        // A voice's peaks dance up and down, so up and down counts for less.
        let nearest = |of: &[Peak]| of.iter().map(|p| Vec2::new(map.x(p.freq) - at.x, (map.y_sound(p.db) - at.y) * 0.4).length()).fold(f32::MAX, f32::min);
        if nearest(&self.peaks) > 80.0 {
            self.peaks.clear();
        }
        let lit = !self.peaks.is_empty();
        if time - self.looked > 0.5 && !matches!(hot, Hit::Peak(_)) && (lit || time - self.rests.1 > REST) {
            self.looked = time;
            let new = self.spectrum.peaks((56.0 / map.rect.width() * spectrum::POINTS as f32) as usize + 1);
            self.peaks = if nearest(&new) < if lit { 80.0 } else { 40.0 } { new } else { Vec::new() };
        }
    }

    fn keys(&mut self, ui: &egui::Ui, t: &mut Tone) {
        if self.drag.is_some() || !self.active || !ui.is_enabled() || ui.ctx().egui_wants_keyboard_input() || egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        let (command, shift, z, y) = ui.input(|i| (i.modifiers.command, i.modifiers.shift, i.key_pressed(Key::Z), i.key_pressed(Key::Y)));
        if command && (z || y) {
            self.undo(t, z && !shift);
        }
        let Some(was) = t.bands[self.lead].filter(|_| self.sel != 0) else { return };
        let (remove, x, y, fine) = ui.input(|i| {
            let n = |k: Key| i.num_presses(k) as f32;
            (i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace), n(Key::ArrowRight) - n(Key::ArrowLeft), n(Key::ArrowUp) - n(Key::ArrowDown), i.modifiers.shift)
        });
        if remove {
            self.remove(&mut t.bands);
            return;
        }
        let mut b = was;
        if x != 0.0 {
            b.freq = (b.freq * 2f32.powf(x / if fine { 100.0 } else { 12.0 })).clamp(F_LO, F_HI);
        }
        if y != 0.0 && b.kind.has_gain() {
            b.gain_db = (b.gain_db + y * if fine { 0.1 } else { 0.5 }).clamp(-MOST, MOST);
        }
        self.change(&mut t.bands, &was, b);
    }

    fn menu(&mut self, resp: &egui::Response, t: &mut Tone) {
        let Some(was) = t.bands[self.lead].filter(|_| self.sel != 0) else {
            self.menu_open = false;
            return;
        };
        let (mut b, mut open, free) = (was, self.menu_open, t.bands.iter().any(Option::is_none));
        let mut then: Option<fn(&mut Self, &mut Bands)> = None;
        egui::Popup::from_response(resp)
            .kind(egui::PopupKind::Menu)
            .open_bool(&mut open)
            .at_position(self.menu_pos)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(SHAPES_W);
                let more = self.sel.count_ones() - 1;
                let who = if more > 0 { format!("Band {} and {more} more", self.lead + 1) } else { format!("Band {}", self.lead + 1) };
                ui.label(RichText::new(who).font(ui::semibold(12.0)).color(ui::pal(ui).text_mu));
                shapes(ui, &mut b);
                ui.separator();
                ui.spacing_mut().item_spacing.y = 0.0;
                let gain = b.kind.has_gain();
                let item = |ui: &mut egui::Ui, on: bool, text: &str| {
                    let hit = ui.add_enabled(on, egui::Button::new(text).frame(false).min_size(Vec2::new(SHAPES_W, 22.0))).clicked();
                    if hit {
                        ui.close();
                    }
                    hit
                };
                if item(ui, true, if b.on { "Turn off" } else { "Turn on" }) {
                    b.on = !b.on;
                }
                if item(ui, gain && b.gain_db != 0.0, "Gain to 0") {
                    then = Some(|s, bands| s.picked().for_each(|i| bands[i].iter_mut().for_each(|b| b.gain_db = 0.0)));
                }
                if item(ui, gain && b.gain_db != 0.0, "Swap boost and cut") {
                    then = Some(|s, bands| s.picked().for_each(|i| bands[i].iter_mut().for_each(|b| (b.gain_db, b.dyn_db) = (-b.gain_db, -b.dyn_db))));
                }
                if item(ui, gain, if b.dynamic() { "Make it static" } else { "Make it dynamic" }) {
                    self.switch_dynamic(&mut b);
                }
                if item(ui, free, "Duplicate") {
                    then = Some(|s, bands| {
                        let mut new = 0;
                        for i in s.picked() {
                            if let (Some(b), Some(to)) = (bands[i], bands.iter().position(Option::is_none)) {
                                bands[to] = Some(Band { freq: (b.freq * 1.122).min(F_HI), ..b });
                                (new, s.lead) = (new | 1 << to, to);
                            }
                        }
                        s.sel = if new == 0 { s.sel } else { new };
                    });
                }
                if item(ui, true, "Remove") {
                    then = Some(|s, bands| s.remove(bands));
                }
            });
        self.menu_open = open;
        self.change(&mut t.bands, &was, b);
        if let Some(f) = then {
            f(self, &mut t.bands);
        }
    }

    fn switch_dynamic(&mut self, b: &mut Band) {
        let was = &mut self.dyn_was[self.lead];
        b.dyn_db = if b.dyn_db != 0.0 {
            *was = b.dyn_db;
            0.0
        } else if *was != 0.0 {
            *was
        } else {
            -6.0
        };
    }

    fn paint(&mut self, ui: &egui::Ui, resp: &egui::Response, map: Map, t: &Tone, cx: &Cx, hot: Hit) {
        let (pal, rect) = (ui::pal(ui), map.rect);
        let live = cx.on && ui.is_enabled();
        let painter = ui.painter_at(rect);
        painter.rect(rect, 6.0, pal.bg, Stroke::new(1.0, pal.card_stroke), StrokeKind::Inside);
        // Written on top of the sound and the curves.
        let mut labels: Vec<(Pos2, Align2, String, Color32)> = Vec::new();
        let faint = Stroke::new(1.0, pal.divider.gamma_multiply(0.45));
        for f in [30.0, 40.0, 60.0, 70.0, 80.0, 90.0, 300.0, 400.0, 600.0, 700.0, 800.0, 900.0, 3e3, 4e3, 6e3, 7e3, 8e3, 9e3] {
            painter.vline(map.x(f), rect.y_range(), faint);
        }
        for (f, label) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")] {
            painter.vline(map.x(f), rect.y_range(), Stroke::new(1.0, pal.divider));
            labels.push((Pos2::new(map.x(f) + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, label.into(), pal.text2));
        }
        let step = [(3.0, 1.0), (6.0, 2.0), (12.0, 3.0), (30.0, 10.0)].iter().find(|(r, _)| *r >= self.range).map_or(10.0, |r| r.1);
        for n in -4..=4 {
            let gain = n as f32 * step;
            if gain.abs() > self.range {
                continue;
            }
            let y = map.y(gain);
            painter.hline(rect.x_range(), y, Stroke::new(1.0, if n == 0 { pal.stroke2.gamma_multiply(0.5) } else { pal.divider }));
            let label = if n == 0 { "0".into() } else { format!("{}{:.0}", if n < 0 { "−" } else { "+" }, gain.abs()) };
            labels.push((Pos2::new(rect.right() - 4.0, (y - 1.0).max(rect.top() + 14.0)), Align2::RIGHT_BOTTOM, label, pal.accent));
        }

        // The sound behind the curve, on a scale of its own.
        let line = |v: Vec<f32>| -> Vec<Pos2> {
            let step = rect.width() / (v.len() - 1) as f32;
            v.into_iter().enumerate().map(|(i, level)| Pos2::new(rect.left() + step * i as f32, map.y_sound(level))).collect()
        };
        if let Some(after) = self.spectrum.after().map(line) {
            painter.add(band_fill(after.iter().map(|&p| (p, Pos2::new(p.x, rect.bottom()))), pal.seg.gamma_multiply(0.75)));
            painter.add(Shape::line(after, Stroke::new(1.0, pal.accent.gamma_multiply(0.45))));
        }
        for (v, color) in [(self.spectrum.before(), pal.text2.gamma_multiply(0.5)), (self.spectrum.top(), pal.warn.gamma_multiply(0.5))] {
            if let Some(v) = v.map(line) {
                painter.add(Shape::line(v, Stroke::new(1.0, color)));
            }
        }
        if self.spectrum.show != Show::Off {
            for level in [-80.0, -60.0, -40.0, -20.0] {
                let at = Pos2::new(rect.left() + 4.0, map.y_sound(level));
                labels.push((at, Align2::LEFT_CENTER, format!("−{:.0}", -level), pal.text2));
            }
        }

        let heard = self.dim(&painter, map, t, cx, pal.bg);
        let zero = map.y(0.0);
        let points = |of: &[f32], freqs: &[f32]| -> Vec<Pos2> { freqs.iter().zip(of).map(|(f, g)| Pos2::new(map.x(*f), map.y(*g))).collect() };
        // A band's own curve, and as a lighter one where it goes.
        let sel = self.sel;
        let lit = |i: usize| sel >> i & 1 == 1 || hot == Hit::Node(i) || hot == Hit::Far(i);
        for (i, b) in t.bands.iter().enumerate().filter_map(|(i, b)| Some((i, b.as_ref()?))).filter(|(i, _)| lit(*i)) {
            let color = color(i).gamma_multiply(if b.on && live { 1.0 } else { 0.4 });
            self.curves.own(i, b, map.k);
            let [rest, far] = &self.curves.own[i];
            let rest = points(rest, &self.curves.freqs);
            painter.add(band_fill(rest.iter().map(|&p| (p, Pos2::new(p.x, zero))), color.gamma_multiply(0.16)));
            if b.dynamic() {
                let far = points(far, &self.curves.freqs);
                painter.add(band_fill(far.iter().copied().zip(rest.iter().copied()), color.gamma_multiply(0.10)));
                painter.add(Shape::line(far, Stroke::new(1.0, color.gamma_multiply(0.55))));
            }
            painter.add(Shape::line(rest, Stroke::new(1.0, color.gamma_multiply(0.85))));
            // What it moves by, if that isn't its own sound.
            if b.sc_free && b.dynamic() && !b.spectral {
                let by = Rect::from_x_y_ranges(map.x(b.sc_lo)..=map.x(b.sc_hi), rect.bottom() - 4.0..=rect.bottom());
                painter.rect_filled(by, 0.0, color);
            }
        }
        let total = points(&self.curves.total, &self.curves.freqs);
        painter.add(Shape::line(total, Stroke::new(2.5, if live { pal.accent } else { pal.text2.gamma_multiply(0.5) })));
        if let Some(m) = &self.matching {
            let line = |of: &[(f32, f32)]| of.iter().map(|&(f, g)| Pos2::new(map.x(f), map.y(g))).collect::<Vec<_>>();
            painter.extend(Shape::dashed_line(&line(&m.target), Stroke::new(1.5, pal.warn), 6.0, 4.0));
            painter.add(Shape::line(line(&m.curve), Stroke::new(1.0, pal.warn)));
        }

        let write = |at: Pos2, align: Align2, text: String, size: f32, color: Color32| {
            let words = painter.layout_no_wrap(text, FontId::proportional(size), color);
            let r = align.anchor_size(at, words.size());
            painter.rect_filled(r.expand2(Vec2::new(2.0, 0.0)), 3.0, pal.bg.gamma_multiply(0.75));
            painter.galley(r.min, words, color);
        };
        for (at, align, text, color) in labels {
            write(at, align, text, 10.0, color);
        }
        self.dots(&painter, map, t, hot, pal);
        if let Some(Drag { what: Hit::Empty, from, at, moved: true, .. }) = &self.drag {
            painter.rect(Rect::from_two_pos(*from, *at), 0.0, pal.accent.gamma_multiply(0.08), Stroke::new(1.0, pal.accent.gamma_multiply(0.6)), StrokeKind::Inside);
        }

        // What's under the pointer.
        let corner = rect.left_top() + Vec2::new(30.0, 6.0);
        if let Some(at) = resp.hover_pos().or(self.drag.as_ref().map(|d| d.at)).filter(|at| rect.contains(*at)) {
            painter.vline(at.x, rect.y_range(), Stroke::new(1.0, pal.text2.gamma_multiply(0.35)));
            let f = map.f(at.x);
            let sound = self.spectrum.level(f).map_or_else(String::new, |(l, _)| format!(" · sound −{:.0} dB", l.abs()));
            let text = format!("{} · {}\ncurve {}{sound}", hz(f), note_name(f), db(self.curves.at(f)));
            write(corner, Align2::LEFT_TOP, text, 11.0, pal.text_mu);
        } else if let Some(what) = heard {
            write(corner, Align2::LEFT_TOP, what, 11.0, pal.warn);
        }
        if t.bands.iter().all(Option::is_none) && self.matching.is_none() && self.drag.is_none() {
            let hint = "Double-click to add a band, and drag it on right away.\nLeft end: a low cut. Right end: a high cut. Between: a bell.";
            tag(&painter, rect, Pos2::new(rect.center().x, zero - 5.0), hint.into(), pal);
        }
    }

    /// Darkens what isn't heard while something is listened to, and says what is.
    fn dim(&self, painter: &egui::Painter, map: Map, t: &Tone, cx: &Cx, bg: Color32) -> Option<String> {
        let Listen::Fx(id, part) = cx.heard else { return None };
        let of: Vec<(&Band, bool)> = match part {
            _ if id != cx.id => return None,
            Part::Removed => return Some("You hear what the EQ takes away".into()),
            Part::Detector => t.bands.iter().flatten().filter(|b| b.on && b.dynamic()).map(|b| (b, true)).collect(),
            Part::Band(i) => t.bands.get(i as usize)?.iter().map(|b| (b, false)).collect(),
        };
        let freqs: Vec<f32> = (0..=120).map(|i| F_LO * (F_HI / F_LO).powf(i as f32 / 120.0)).collect();
        let mut heard = vec![0f32; freqs.len()];
        for (b, detector) in of {
            heard.iter_mut().zip(dsp::heard_response(b, detector, &freqs)).for_each(|(h, r)| *h = h.max(dsp::db2lin(r)));
        }
        let mut mesh = egui::Mesh::default();
        for (n, (f, h)) in freqs.iter().zip(heard).enumerate() {
            let color = bg.gamma_multiply(0.85 * (1.0 - h.min(1.0)));
            mesh.colored_vertex(Pos2::new(map.x(*f), map.rect.top()), color);
            mesh.colored_vertex(Pos2::new(map.x(*f), map.rect.bottom()), color);
            if n > 0 {
                let k = 2 * n as u32;
                mesh.add_triangle(k - 2, k - 1, k);
                mesh.add_triangle(k - 1, k, k + 1);
            }
        }
        painter.add(Shape::mesh(mesh));
        Some(match part {
            Part::Band(i) => format!("You hear only band {}", i + 1),
            _ => "You hear what makes the dynamic bands move".into(),
        })
    }

    /// The bands' dots, the far ends of their ranges, the lit peaks and the label of what's pointed at.
    fn dots(&self, painter: &egui::Painter, map: Map, t: &Tone, hot: Hit, pal: ui::Palette) {
        for (i, p) in self.peaks.iter().enumerate() {
            let at = Pos2::new(map.x(p.freq), map.y_sound(p.db));
            let on = hot == Hit::Peak(i);
            painter.circle(at, if on { 6.0 } else { 4.5 }, if on { pal.text } else { pal.bg }, Stroke::new(1.5, pal.text));
            let note = note_name(p.freq);
            let text = format!("{}\n{}", hz(p.freq), note.split(' ').next().unwrap_or(""));
            tag(painter, map.rect, at, text, pal);
        }
        for (i, b) in t.bands.iter().enumerate().filter_map(|(i, b)| Some((i, b.as_ref()?))) {
            let picked = self.sel >> i & 1 == 1;
            let on = picked || hot == Hit::Node(i);
            let color = color(i).gamma_multiply(if b.on { 1.0 } else { 0.4 });
            let at = map.node(b);
            if let Some(far) = map.far(b) {
                painter.line_segment([at, far], Stroke::new(1.0, color.gamma_multiply(0.7)));
                painter.circle(far, if hot == Hit::Far(i) { 6.5 } else { 5.0 }, pal.bg, Stroke::new(1.5, color));
                if !b.spectral {
                    let now = map.spot(b.freq, b.reach(map.k).0 + self.curves.moved[i]);
                    painter.circle_filled(now, 3.0, color);
                }
            }
            if b.spectral && b.dynamic() {
                // Many small pieces instead of one.
                for k in 0..10 {
                    painter.circle_filled(at + Vec2::angled(k as f32 * std::f32::consts::TAU / 10.0) * 12.5, 1.5, color);
                }
            }
            painter.circle(at, if on { 8.5 } else { 7.5 }, pal.bg, Stroke::NONE);
            painter.circle(at, if on { 8.5 } else { 7.5 }, color, Stroke::new(if picked { 2.0 } else { 0.0 }, pal.text));
            let ink = if b.on { Color32::BLACK } else { pal.text };
            painter.text(at, Align2::CENTER_CENTER, (i + 1).to_string(), FontId::proportional(10.0), ink);
        }
        let (at, i) = match hot {
            Hit::Node(i) => (t.bands[i].map(|b| map.node(&b)), i),
            Hit::Far(i) => (t.bands[i].and_then(|b| map.far(&b)), i),
            _ => return,
        };
        let (Some(at), Some(b)) = (at, t.bands[i]) else { return };
        let mut text = format!("{} · {}", b.kind.name(), hz(b.freq));
        if b.kind.has_gain() {
            text += &format!(" · {}", db(b.gain_db));
        }
        if width_idle(&b).is_none() {
            text += &format!(" · Q {:.2}", b.q);
        }
        if b.dynamic() {
            text += &format!("\n{} by up to {}, now {}", if b.spectral { "Spectral" } else { "Dynamic" }, db(b.dyn_db), db(self.curves.moved[i]));
        }
        if !b.on {
            text += "\nOff";
        }
        tag(painter, map.rect, at, text, pal);
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, t: &mut Tone) {
        let p = ui::pal(ui);
        let name = |ui: &mut egui::Ui, text: &str| ui.label(RichText::new(text).size(12.0).color(p.text_mu));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            let menu = ui::icon_button(ui, true, ui::icon::CHEVRON_DOWN, "Analyzer").on_hover_text("How the spectrum behind the curve is drawn. It changes nothing you hear.");
            egui::Popup::menu(&menu).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| analyzer(ui, &mut self.spectrum));
            cell(ui, Vec2::new(92.0, ROW), true, |ui| {
                let r = egui::ComboBox::from_id_salt("range").width(92.0).selected_text(format!("±{:.0} dB", self.range)).show_ui(ui, |ui| {
                    for r in RANGES {
                        ui.selectable_value(&mut self.picked, r, format!("±{r:.0} dB"));
                    }
                });
                r.response.on_hover_text("How much gain the graph spans. It widens by itself when a band needs more.");
            });
            let label = if self.matching.is_some() { "Close match" } else { "Match" };
            if ui::button(ui, true, label).on_hover_text("Finds bands that give your voice the tone of a recording").clicked() {
                self.matching = if self.matching.is_some() { None } else { Some(Match::new()) };
            }
            cell(ui, Vec2::new(100.0, ROW), true, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                name(ui, "Scale");
                let scale = egui::DragValue::new(&mut t.scale)
                    .range(0.0..=2.0)
                    .speed(0.005)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                    .custom_parser(|s| s.trim().trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0));
                let r = ui.add(scale).on_hover_text("Every band's gain times this: the whole curve stronger or gentler. Drag it, or click to type. Right-click for 100%.");
                if r.secondary_clicked() {
                    t.scale = 1.0;
                }
            });
            cell(ui, Vec2::new(122.0, ROW), true, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                name(ui, "Output");
                let out = egui::DragValue::new(&mut t.output_db).range(-24.0..=24.0).speed(0.05).custom_formatter(|v, _| db(v as f32)).custom_parser(|s| {
                    s.replace('−', "-").trim().trim_end_matches(['d', 'B', 'b', 'D']).trim().parse().ok()
                });
                let r = ui.add(out).on_hover_text("The level after all the bands. Right-click for 0 dB.");
                if r.secondary_clicked() {
                    t.output_db = 0.0;
                }
            });
            cell(ui, Vec2::new(186.0, ROW), true, |ui| {
                super::switch(ui, &mut t.auto_gain, "Auto gain")
                    .on_hover_text("Makes up for the loudness the bands add or take away, so you can compare the EQ on and off fairly.");
                let now = db(self.curves.auto_db);
                ui.label(RichText::new(now).size(12.0).color(if t.auto_gain { p.accent } else { p.text2 }))
                    .on_hover_text(if t.auto_gain { "The gain it adds now" } else { "The gain it would add" });
            });
            let help = ui::button(ui, true, "?").on_hover_text("What the mouse and the keys do in the graph");
            egui::Popup::menu(&help).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.spacing_mut().interact_size.y = 16.0;
                egui::Grid::new("eq help").num_columns(2).spacing([16.0, 5.0]).show(ui, |ui| {
                    for (what, does) in HELP {
                        ui.label(RichText::new(what).size(12.0).color(p.text_mu));
                        ui.label(RichText::new(does).size(12.0));
                        ui.end_row();
                    }
                });
            });
        });
    }

    /// What goes for the whole EQ and is needed less.
    fn whole(&mut self, ui: &mut egui::Ui, t: &mut Tone, cx: &mut Cx) {
        // Three groups, on a line of their own each unless there's room.
        let room = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            cell(ui, Vec2::new(180.0, ROW), true, |ui| {
                let all = [(Character::Clean, "Clean"), (Character::Subtle, "Subtle"), (Character::Warm, "Warm")];
                ui.scope(|ui| ui::seg_choice(ui, &mut t.character, &all))
                    .response
                    .on_hover_text("What the EQ adds of its own. Clean: nothing. Subtle: a touch of a transformer, mostly in the lows. Warm: tubes, plainly warmer.");
            });
            if ui::button(ui, !self.past.is_empty(), "Undo").on_hover_text("Takes back the last change of this EQ (Ctrl+Z)").on_disabled_hover_text("Nothing was changed yet").clicked() {
                self.undo(t, true);
            }
            if ui::button(ui, !self.undone.is_empty(), "Redo").on_hover_text("Makes it again (Ctrl+Y)").on_disabled_hover_text("Nothing was undone").clicked() {
                self.undo(t, false);
            }
            if room < 640.0 {
                ui.end_row();
            } else {
                ui.add_space(12.0);
            }
            cell(ui, Vec2::new(66.0, ROW), true, |ui| ui.label(RichText::new("Listen to").size(12.0).color(ui::pal(ui).text_mu)));
            cx.listen_button(ui, "What it removes", Part::Removed);
            if t.bands.iter().flatten().any(|b| b.on && b.dynamic()) {
                cx.listen_button(ui, "Detector", Part::Detector);
            } else {
                ui::hold_button(ui, false, false, "Detector").on_disabled_hover_text("What makes the dynamic bands move. There are none.");
            }
            if room < 880.0 {
                ui.end_row();
            } else {
                ui.add_space(12.0);
            }
            if ui::button(ui, true, "Copy").on_hover_text("Takes a copy of this whole EQ, to paste into another one").clicked() {
                self.copied = Some(*t);
            }
            let paste = ui::button(ui, self.copied.is_some(), "Paste").on_hover_text("Replaces this whole EQ with the copy").on_disabled_hover_text("Copy an EQ first");
            if let (true, Some(c)) = (paste.clicked(), self.copied) {
                *t = c;
                self.sel = 0;
            }
            let any = t.bands.iter().any(Option::is_some);
            if ui::button(ui, any, "Remove all").on_hover_text("Removes every band").on_disabled_hover_text("There are no bands").clicked() {
                t.bands = Bands::default();
                self.sel = 0;
            }
        });
    }

    /// The settings of the picked bands, and of the whole EQ.
    fn strip(&mut self, ui: &mut egui::Ui, t: &mut Tone, cx: &mut Cx) {
        let p = ui::pal(ui);
        let wide = ui.available_width() >= WIDE;
        let used = t.bands.iter().flatten().count();
        let mut to = None;
        let mut arrows = |ui: &mut egui::Ui| {
            cell(ui, Vec2::new(54.0, ROW), used > 0, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (right, tip) in [(false, "The band to the left"), (true, "The band to the right")] {
                    if arrow(ui, right).on_hover_text(tip).clicked() {
                        to = Some(right);
                    }
                }
            });
        };
        let Some(was) = t.bands[self.lead].filter(|_| self.sel != 0) else {
            ui::faceplate_bay(ui, "", |ui| {
                ui.horizontal_wrapped(|ui| {
                    arrows(ui);
                    let text = match used {
                        0 => "No bands yet: double-click the graph to add one.",
                        BANDS => "All 24 bands are in use. Click one to change or remove it.",
                        _ => "Click a band to change it, or double-click the graph to add one.",
                    };
                    ui.label(RichText::new(text).size(12.0).color(p.text_mu));
                });
            });
            if let Some(right) = to {
                self.step(&t.bands, right);
            }
            ui.add_space(8.0);
            ui::faceplate_bay(ui, WHOLE.0, |ui| self.whole(ui, t, cx));
            return;
        };
        let (i, mut b, mut remove) = (self.lead, was, false);
        ui::faceplate_bay(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                arrows(ui);
                cell(ui, Vec2::new(86.0, ROW), true, |ui| {
                    let more = self.sel.count_ones() - 1;
                    let name = if more > 0 { format!("Band {} +{more}", i + 1) } else { format!("Band {}", i + 1) };
                    // The light ones are hard to read on white.
                    let ink = if ui.visuals().dark_mode { color(i) } else { color(i).lerp_to_gamma(p.text, 0.45) };
                    let r = ui.add(egui::Label::new(RichText::new(name).color(ink).font(ui::semibold(13.0))).truncate());
                    if more > 0 {
                        r.on_hover_text("What you change here goes for all the picked bands");
                    }
                });
                ui::toggle(ui, &mut b.on).on_hover_text("This band on or off. Double-clicking its dot does the same.");
                cell(ui, Vec2::new(SHAPES_W, ROW), true, |ui| shapes(ui, &mut b));
                let slopes = b.kind.slopes();
                cell(ui, Vec2::new(112.0, ROW), !slopes.is_empty(), |ui| {
                    let now = if slopes.is_empty() { "No slope".into() } else { slope_text(fit(b.kind, b.slope)) };
                    let r = egui::ComboBox::from_id_salt("slope").width(112.0).selected_text(now).show_ui(ui, |ui| {
                        for &s in slopes {
                            ui.selectable_value(&mut b.slope, s, slope_text(s));
                        }
                    });
                    r.response.on_hover_text("How steep its sides are").on_disabled_hover_text("This shape has no slope");
                });
                cx.listen_button(ui, "Listen", Part::Band(i as u8));
                remove = ui.add(egui::Button::new(RichText::new(ui::icon::DELETE).font(ui::icon_font(13.0))).corner_radius(4)).on_hover_text("Removes the picked bands (Delete)").clicked();
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 8.0);
                self.knobs(ui, &mut b, cx);
                if wide {
                    detector(ui, &mut b);
                }
            });
        });
        ui.add_space(8.0);
        if wide {
            ui::faceplate_bay(ui, WHOLE.0, |ui| self.whole(ui, t, cx));
        } else {
            super::bays(ui, &[("Detector", 435.0), WHOLE], |ui, n| match n {
                0 => {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(5.0, 8.0);
                        detector(ui, &mut b);
                    });
                }
                _ => self.whole(ui, t, cx),
            });
        }
        self.change(&mut t.bands, &was, b);
        if remove {
            self.remove(&mut t.bands);
        }
        if let Some(right) = to {
            self.step(&t.bands, right);
        }
    }

    fn knobs(&mut self, ui: &mut egui::Ui, b: &mut Band, cx: &mut Cx) {
        let (p, i) = (ui::pal(ui), self.lead);
        // How loud what it listens to is and where it starts to move.
        let heard = cx.m.eq_level_db[i].filter(|_| b.on && b.dynamic() && !b.spectral);
        let gain = (!b.kind.has_gain()).then_some(NO_GAIN);
        knob(ui, ui::Knob::new("Frequency", &mut b.freq, F_LO, F_HI, 1.0, 1000.0, "Hz").log(), None, "Where it works: the middle of a bell, the corner of a cut or shelf");
        let idle = (!b.kind.has_gain()).then_some("This shape has no gain");
        knob(ui, ui::Knob::new("Gain", &mut b.gain_db, -MOST, MOST, 0.1, 0.0, "dB"), idle, "How much it turns up or down");
        let idle = width_idle(b);
        knob(ui, ui::Knob::new("Width", &mut b.q, 0.1, 40.0, 0.1, if b.kind == BandKind::Bell { 1.0 } else { 0.707 }, "Q").log().decimals(2), idle, "Q: higher is narrower. On a cut or shelf, over 0.71 adds a bump at the corner.");
        column(ui, 150.0, |ui| {
            let mut row = |on: &mut bool, label: &str, idle: Option<&str>, tip: &str| {
                ui.add_enabled_ui(idle.is_none(), |ui| super::switch(ui, on, label).on_hover_text(tip).on_disabled_hover_text(idle.unwrap_or("This effect is off")).changed()).inner
            };
            let mut dynamic = b.dynamic();
            let name = if dynamic { format!("Dynamic {}", db(self.curves.moved[i]).trim_end_matches(" dB")) } else { "Dynamic".into() };
            if row(&mut dynamic, &name, gain, "The gain moves when the sound in the band gets loud, by up to Range. The number is where it is now.") {
                self.switch_dynamic(b);
            }
            let idle = still(b);
            if row(&mut b.dyn_auto, "Auto threshold", idle, "Follows how loud the band's sound usually is. Off: you set the level it starts at.") && !b.dyn_auto {
                b.dyn_threshold_db = heard.map_or(b.dyn_threshold_db, |h| h.1.round());
            }
            row(&mut b.spectral, "Spectral", idle, "Moves only the narrow bits of the band that stick out, such as a whistle or a harsh tone, and leaves the rest alone.");
        });
        let idle = still(b);
        knob(ui, ui::Knob::new("Range", &mut b.dyn_db, -MOST, MOST, 0.1, 0.0, "dB"), gain, "How far the gain moves when it gets loud. Minus ducks, plus lifts, 0 keeps still. In the graph: the ring.");
        let mut auto = heard.map_or(b.dyn_threshold_db, |h| h.1);
        let set = if b.dyn_auto { &mut auto } else { &mut b.dyn_threshold_db };
        let why = idle.or(b.dyn_auto.then_some(if heard.is_some() { "Where Auto threshold has it now. The dot is how loud the band's sound is." } else { "Auto threshold sets it. This is where it goes when you turn that off." }));
        let dial = knob(ui, ui::Knob::new("Threshold", set, -80.0, 0.0, 0.5, -30.0, "dB"), why, "The level of the band's sound from which it moves. The dot is how loud that is now: it moves the gain once it's past the mark.");
        if let Some((level, from)) = heard {
            let level = ui::eased(ui, dial.id.with("level"), level.clamp(-80.0, 0.0), 0.05);
            let at = dial.rect.center() + Vec2::angled((45.0 + level * 3.375).to_radians()) * dial.rect.width() * 0.44;
            ui.painter().circle(at, 4.0, if level > from { p.warn } else { p.text }, Stroke::new(1.5, p.control));
        }
        knob(ui, ui::Knob::new("Attack", &mut b.dyn_attack_ms, 0.1, 500.0, 0.1, 5.0, "ms").log(), idle, "How fast it moves once the sound gets loud. Slower lets the start of a word through.");
        knob(ui, ui::Knob::new("Release", &mut b.dyn_release_ms, 5.0, 2500.0, 1.0, 100.0, "ms").log(), idle, "How fast it comes back once it's quiet again. Slower sounds smoother.");
    }
}

/// Why the settings of its movement do nothing, if so.
fn still(b: &Band) -> Option<&'static str> {
    if !b.kind.has_gain() { Some(NO_GAIN) } else { (!b.dynamic()).then_some(DYNAMIC_FIRST) }
}

/// What a dynamic band listens to.
fn detector(ui: &mut egui::Ui, b: &mut Band) {
    let idle = still(b);
    let tied = idle.or(b.spectral.then_some("A spectral band always listens to its own range"));
    cell(ui, Vec2::new(144.0, KNOB.y), tied.is_none(), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        super::switch(ui, &mut b.sc_free, "Other sounds")
    })
        .on_hover_text("Off, it moves by the sound it covers itself. On, by what's between From and To (a side chain): the lows can duck when an S comes. The graph marks it along the bottom.")
        .on_disabled_hover_text(tied.unwrap_or("This effect is off"));
    let ends = tied.or((!b.sc_free).then_some("Turn on Other sounds first"));
    let had = (b.sc_lo, b.sc_hi);
    knob(ui, ui::Knob::new("From", &mut b.sc_lo, 20.0, 16_000.0, 1.0, 20.0, "Hz").log(), ends, "The lowest frequency it listens to");
    knob(ui, ui::Knob::new("To", &mut b.sc_hi, 30.0, 20_000.0, 1.0, 20_000.0, "Hz").log(), ends, "The highest frequency it listens to");
    // The one that's turned pushes the other along.
    if b.sc_lo != had.0 {
        b.sc_hi = b.sc_hi.max(b.sc_lo * 1.2);
    } else if b.sc_hi != had.1 {
        b.sc_lo = b.sc_lo.min(b.sc_hi / 1.2);
    }
    let pieces = idle.or((!b.spectral).then_some("Only for a spectral band"));
    knob(ui, ui::Knob::new("Density", &mut b.density, 0.0, 1.0, 0.01, 0.5, "").percent(), pieces, "How narrow the bits it picks out are. More takes out single tones, less is broader and smoother.");
}

/// From this width on all of a band's settings are in one row.
const WIDE: f32 = 1190.0;
/// The bay for the whole EQ: its title and least width.
const WHOLE: (&str, f32) = ("Whole EQ", 345.0);

const HELP: [(&str, &str); 15] = [
    ("Double-click empty space", "Adds a band. Keep holding to drag it"),
    ("Right-click empty space", "Adds a bell"),
    ("Drag a dot", "Frequency and gain"),
    ("Drag the ring of a dynamic band", "How far it moves"),
    ("  with Shift", "Finer"),
    ("  with Alt or Ctrl", "One direction only"),
    ("Scroll on a dot", "Q"),
    ("  with Ctrl or Shift", "Range of a dynamic band"),
    ("Double-click a dot", "On or off"),
    ("Right-click a dot", "Shapes and more"),
    ("Ctrl+click, or drag a box", "Picks several"),
    ("Rest on a peak of the sound", "Marks the peaks. Drag one to get a band there"),
    ("Arrow keys", "Move the picked bands. Shift: finer"),
    ("Delete", "Removes them"),
    ("Ctrl+Z, Ctrl+Y", "Undo and redo"),
];

/// A label by a spot in the graph, above it if there's room.
fn tag(painter: &egui::Painter, rect: Rect, at: Pos2, text: String, pal: ui::Palette) {
    let galley = painter.layout_no_wrap(text, FontId::proportional(11.0), pal.text);
    let size = galley.size() + Vec2::new(12.0, 6.0);
    let half = size / 2.0;
    let y = if at.y - 15.0 - size.y > rect.top() { at.y - 15.0 - half.y } else { at.y + 15.0 + half.y };
    let x = at.x.clamp(rect.left() + half.x + 2.0, (rect.right() - half.x - 2.0).max(rect.left() + half.x + 2.0));
    let r = Rect::from_center_size(Pos2::new(x, y), size);
    painter.rect(r, 4.0, pal.card, Stroke::new(1.0, pal.card_stroke), StrokeKind::Inside);
    painter.galley(r.min + Vec2::new(6.0, 3.0), galley, pal.text);
}

fn analyzer(ui: &mut egui::Ui, s: &mut Spectrum) {
    ui.set_width(290.0);
    ui.spacing_mut().item_spacing = Vec2::new(8.0, 5.0);
    ui.spacing_mut().button_padding = Vec2::new(12.0, 5.0);
    let name = |ui: &mut egui::Ui, text: &str, tip: &str| ui.label(RichText::new(text).size(12.0).color(ui::pal(ui).text_mu)).on_hover_text(tip);
    name(ui, "Show", "Before the EQ is the thin line, after it the filled one");
    ui::seg_choice(ui, &mut s.show, &[(Show::Before, "Before"), (Show::After, "After"), (Show::Both, "Both"), (Show::Off, "Off")]);
    name(ui, "Speed", "How fast it falls back. Slow is easier to read, fast shows more of what happens");
    ui::seg_choice(ui, &mut s.speed, &[(Speed::Slow, "Slow"), (Speed::Medium, "Medium"), (Speed::Fast, "Fast")]);
    name(ui, "Tilt, dB per octave", "Voices and music get weaker towards the top. Tilting the picture evens that out, so what sticks out is easier to see. The numbers on the left hold at 1 kHz.");
    ui::seg_choice(ui, &mut s.tilt, &[(0.0, "0"), (3.0, "3"), (4.5, "4.5"), (6.0, "6")]);
    name(ui, "Resolution", "Fine tells low tones apart, coarse follows quick sounds better");
    ui::seg_choice(ui, &mut s.size, &[(2048, "Coarse"), (4096, "Medium"), (8192, "Fine")]);
    ui.add_space(2.0);
    super::switch(ui, &mut s.freeze, "Freeze").on_hover_text("Holds the picture still");
    super::switch(ui, &mut s.hold, "Hold peaks").on_hover_text("Keeps the loudest of each frequency as a line. Off and on starts over.");
}

const ICON: Vec2 = Vec2::new(28.0, 24.0);
const SHAPES_W: f32 = 10.0 * ICON.x + 9.0 * 2.0;

/// The ten shapes, drawn as what they do.
fn shapes(ui: &mut egui::Ui, b: &mut Band) {
    static CURVES: OnceLock<[Vec<f32>; 10]> = OnceLock::new();
    let curves = CURVES.get_or_init(|| {
        let freqs: Vec<f32> = (0..=26).map(|i| 1000.0 * 2f32.powf(i as f32 / 4.0 - 3.25)).collect();
        BandKind::ALL.map(|kind| {
            let gain = if kind == BandKind::FlatTilt { 15.0 } else { 9.0 };
            dsp::band_response(&Band { slope: 24, ..Band::new(kind, 1000.0, if kind == BandKind::Bell { 1.2 } else { 0.9 }, gain) }, &freqs)
        })
    });
    let p = ui::pal(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (kind, curve) in BandKind::ALL.into_iter().zip(curves) {
            let (rect, r) = ui.allocate_exact_size(ICON, Sense::click());
            let on = b.kind == kind;
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, kind.name()));
            let fill = if on { p.accent } else if r.hovered() { p.control_hover } else { p.control };
            ui.painter().rect_filled(rect, 4.0, fill);
            let ink = Stroke::new(1.5, if on { p.on_accent } else { p.text });
            let area = rect.shrink2(Vec2::new(5.0, 5.0));
            let painter = ui.painter_at(area.expand(1.0));
            // Its shapes with a gain stand on the bottom line, the others hang from the top one.
            let (lo, hi) = match kind {
                BandKind::Bell | BandKind::LowShelf | BandKind::HighShelf => (-1.0, 9.5),
                BandKind::Tilt | BandKind::FlatTilt => (-9.5, 9.5),
                _ => (-24.0, 1.0),
            };
            if kind == BandKind::AllPass {
                painter.circle_stroke(area.center(), 5.0, ink);
                painter.line_segment([area.center() + Vec2::new(-4.5, 6.5), area.center() + Vec2::new(4.5, -6.5)], ink);
            } else {
                let at = |(i, g): (usize, &f32)| Pos2::new(area.left() + area.width() * i as f32 / 26.0, area.bottom() - area.height() * (g - lo) / (hi - lo));
                painter.add(Shape::line(curve.iter().enumerate().map(at).collect(), ink));
            }
            ui::focus_ring(ui, &r, 4.0);
            if r.on_hover_text(kind.name()).clicked() {
                (b.kind, b.slope) = (kind, fit(kind, b.slope));
            }
        }
    });
}

/// A button with an arrow on it.
fn arrow(ui: &mut egui::Ui, right: bool) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::new(25.0, 24.0), Sense::click());
    let p = ui::pal(ui);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), if right { "Next band" } else { "Previous band" }));
    ui.painter().rect_filled(rect, 4.0, if r.hovered() { p.control_hover } else { p.control });
    let (c, d) = (rect.center(), if right { 2.5 } else { -2.5 });
    let line = vec![c + Vec2::new(-d, -5.0), c + Vec2::new(d, 0.0), c + Vec2::new(-d, 5.0)];
    ui.painter().add(Shape::line(line, Stroke::new(1.5, if ui.is_enabled() { p.text } else { p.text2 })));
    ui::focus_ring(ui, &r, 4.0);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Saved, dsp::Params, shot::Shot};

    fn shot(bands: &[Option<Band>], clip: Vec<f32>, size: [usize; 2]) -> Shot {
        let mut s = Shot::new(Saved { params: Params::default().with_bands(bands), ..Default::default() }, clip, size, true);
        s.run(0.2, vec![]);
        s
    }

    /// The clock runs with the clip.
    fn silence() -> Vec<f32> {
        vec![0.0; dsp::FRAME * 100]
    }

    fn bands(s: &Shot) -> Vec<Band> {
        s.app.saved.params.bands().unwrap().iter().flatten().copied().collect()
    }

    fn map(s: &Shot) -> Map {
        s.app.eq_ui.map.unwrap()
    }

    /// A spot in the graph, for a script.
    fn at(s: &Shot, freq: f32, db: f32) -> String {
        format!("{},{}", map(s).x(freq), map(s).y(db))
    }

    /// The middle of a button, for a script.
    fn middle(s: &Shot, text: &str) -> String {
        let p = s.find(text).unwrap_or_else(|| panic!("no {text} in view")).center();
        format!("{},{}", p.x, p.y)
    }

    fn click(s: &mut Shot, text: &str) {
        s.act(&format!("click {}; wait 0.2", middle(s, text)));
    }

    fn near(a: f32, b: f32, by: f32) -> bool {
        (a - b).abs() <= by
    }

    /// Every band in use, every shape, all of them with settings the knobs would never round to.
    fn loaded() -> Params {
        let band = |i: usize| {
            let k = i as f32;
            Some(Band {
                on: i % 7 != 6,
                slope: [6, 7, 18, 13, 48, 100, BRICKWALL, 0][i % 8],
                dyn_db: [0.0, -5.4321, 7.654_321][i % 3],
                dyn_auto: i.is_multiple_of(2),
                dyn_threshold_db: -33.333 - k,
                dyn_attack_ms: 0.1234 * (k + 1.0),
                dyn_release_ms: 77.77 * (k + 1.0),
                sc_free: i % 4 < 2,
                sc_lo: 1234.5,
                sc_hi: if i.is_multiple_of(4) { 1234.5 } else { 5432.1 },
                spectral: i % 5 == 4,
                density: 0.123_45 + 0.03 * k,
                ..Band::new(BandKind::ALL[i % 10], 21.234 * 1.341f32.powf(k), 0.123 * 1.27f32.powf(k), -11.111 + k)
            })
        };
        let mut p = Params::default().with_bands(&std::array::from_fn::<_, BANDS, _>(band));
        let t = p.tone_mut().unwrap();
        (t.scale, t.output_db, t.auto_gain, t.character) = (0.777_77, -1.234_56, true, Character::Warm);
        p
    }

    #[test]
    fn looking_at_it_changes_nothing() {
        for size in [[1320, 820], [1000, 700], [720, 520]] {
            let mut s = Shot::new(Saved { params: loaded(), ..Default::default() }, dsp::tests::read_wav("tests/fixtures/pink.wav"), size, true);
            s.run(0.5, vec![]);
            // Once for all: what the app itself makes of settings it loads.
            let was = ron::to_string(&s.app.saved.params).unwrap();
            for i in 0..BANDS {
                s.app.eq_ui.pick(i);
                s.run(0.1, vec![]);
            }
            s.app.eq_ui.sel = u32::MAX >> (32 - BANDS);
            s.act(&format!("move {}; scroll {} -30; wait 0.5", at(&s, 300.0, -20.0), at(&s, 30.0, 29.0)));
            s.app.eq_ui.matching = Some(Match::new());
            s.run(0.5, vec![]);
            assert_eq!(ron::to_string(&s.app.saved.params).unwrap(), was, "{size:?}");
            assert_eq!(s.app.saved.params, loaded(), "{size:?}");
        }
    }

    #[test]
    fn a_double_click_adds_a_band_and_drags_it_on() {
        let mut s = shot(&[], silence(), [1320, 820]);
        s.act(&format!("dclick {}", at(&s, 1000.0, 6.0)));
        let b = bands(&s)[0];
        assert!(b.kind == BandKind::Bell && near(b.freq, 1000.0, 5.0) && near(b.gain_db, 6.0, 0.1), "{b:?}");
        // The ends of the graph get the shapes that belong there.
        for (f, kind) in [(25.0, BandKind::LowCut), (70.0, BandKind::LowShelf), (10_000.0, BandKind::HighShelf), (18_000.0, BandKind::HighCut)] {
            s.act(&format!("wait 0.5; dclick {}", at(&s, f, 9.0)));
            assert_eq!(bands(&s).last().unwrap().kind, kind, "{f} Hz");
        }
        // Held on to, it goes along; from the curve itself it starts at nothing.
        let mut s = shot(&[], silence(), [1320, 820]);
        let (from, to) = (at(&s, 500.0, 0.0), at(&s, 2000.0, -9.0));
        s.act(&format!("press {from}; release {from}; press {from}"));
        assert!(near(bands(&s)[0].gain_db, 0.0, 0.0));
        s.act(&format!("move {to}; release {to}; move {from}"));
        let b = bands(&s)[0];
        assert!(near(b.freq, 2000.0, 10.0) && near(b.gain_db, -9.0, 0.1), "{b:?}");
        // One click only lets go of it.
        s.act(&format!("wait 0.5; click {}", at(&s, 100.0, 6.0)));
        assert!(bands(&s).len() == 1 && s.app.eq_ui.sel == 0);
    }

    #[test]
    fn a_dragged_band_ends_under_the_pointer() {
        for scale in [1.0, 0.5, 2.0] {
            let mut s = shot(&[Some(Band::new(BandKind::Bell, 300.0, 2.0, 2.0))], silence(), [1320, 820]);
            s.app.saved.params.tone_mut().unwrap().scale = scale;
            s.run(0.1, vec![]);
            s.act(&format!("drag {} {}", at(&s, 300.0, 2.0 * scale), at(&s, 3000.0, -8.0)));
            let b = bands(&s)[0];
            assert!(near(b.freq, 3000.0, 15.0) && near(b.gain_db * scale, -8.0, 0.1), "{scale}: {b:?}");
        }
        // Picked up off its middle it doesn't jump, and it's back when the pointer is.
        let mut s = shot(&[Some(Band::new(BandKind::Bell, 300.0, 2.0, 2.0))], silence(), [1320, 820]);
        let p = map(&s).node(&bands(&s)[0]) + Vec2::new(5.0, 4.0);
        s.act(&format!("press {0},{1}; move {2},{1}; move {0},{1}", p.x, p.y, p.x + 100.0));
        let b = bands(&s)[0];
        assert!(near(b.freq, 300.0, 0.1) && near(b.gain_db, 2.0, 0.001), "{b:?}");
        s.act(&format!("release {},{}", p.x, p.y));
        // Shift: a tenth of the way. Ctrl: only the way it started in.
        let gain = |s: &Shot| bands(s)[0].gain_db;
        s.act(&format!("wait 0.5; hold shift; drag {} {}; hold none", at(&s, 300.0, 2.0), at(&s, 300.0, 12.0)));
        assert!(near(gain(&s), 3.0, 0.1), "{}", gain(&s));
        let g = gain(&s);
        s.act(&format!("wait 0.5; hold alt; drag {} {}; hold none", at(&s, 300.0, g), at(&s, 900.0, g + 1.0)));
        let b = bands(&s)[0];
        assert!(near(b.freq, 900.0, 5.0) && b.gain_db == g, "{b:?}");
    }

    #[test]
    fn the_wheel_turns_q_and_the_range_and_not_the_page() {
        let band = |dyn_db| Some(Band { dyn_db, ..Band::new(BandKind::Bell, 1000.0, 1.0, 3.0) });
        let mut s = shot(&[band(0.0), band(-4.0).map(|b| Band { freq: 200.0, ..b })], silence(), [1000, 700]);
        let rect = map(&s).rect;
        s.act(&format!("scroll {} 2; wait 0.5", at(&s, 1000.0, 3.0)));
        let (a, b) = (bands(&s)[0], bands(&s)[1]);
        assert!(a.q > 1.2 && b.q == 1.0 && a.gain_db == 3.0, "{a:?}");
        assert_eq!(map(&s).rect, rect, "the page moved");
        for keys in ["ctrl", "shift"] {
            let was = bands(&s)[1];
            s.act(&format!("hold {keys}; scroll {} -2; hold none; wait 0.5", at(&s, 200.0, 3.0)));
            let b = bands(&s)[1];
            assert!(b.dyn_db < was.dyn_db - 0.5 && b.q == was.q && b.gain_db == was.gain_db, "{keys}: {b:?}");
        }
        assert_eq!(map(&s).rect, rect, "the page moved");
        // Beside the bands the wheel is the page's.
        let was = bands(&s);
        s.act(&format!("scroll {} -2; wait 0.5", at(&s, 5000.0, 9.0)));
        assert_eq!(bands(&s), was);
        assert_ne!(map(&s).rect, rect);
    }

    #[test]
    fn several_bands_go_together() {
        let bell = |f, g| Some(Band::new(BandKind::Bell, f, 1.0, g));
        let new = || shot(&[bell(200.0, 3.0), bell(1000.0, -3.0), bell(5000.0, 6.0)], silence(), [1320, 820]);
        // A box around the first two, then one of them is dragged.
        let mut s = new();
        s.act(&format!("drag {} {}", at(&s, 100.0, 8.0), at(&s, 2000.0, -8.0)));
        assert_eq!(s.app.eq_ui.sel, 0b011);
        s.act(&format!("wait 0.5; drag {} {}", at(&s, 200.0, 3.0), at(&s, 400.0, 5.0)));
        let b = bands(&s);
        assert!(near(b[0].freq, 400.0, 2.0) && near(b[1].freq, 2000.0, 10.0) && b[2].freq == 5000.0, "{b:?}");
        assert!(near(b[0].gain_db, 5.0, 0.1) && near(b[1].gain_db, -1.0, 0.1) && b[2].gain_db == 6.0, "{b:?}");
        // Ctrl+click picks another and lets go of one, the arrows and Delete are for all the picked ones.
        s.act(&format!("wait 0.5; hold ctrl; click {}; click {}; hold none", at(&s, 5000.0, 6.0), at(&s, 400.0, 5.0)));
        assert_eq!(s.app.eq_ui.sel, 0b110);
        s.act("key ArrowUp; key ArrowRight");
        let c = bands(&s);
        assert!(c[0] == b[0] && near(c[1].gain_db, b[1].gain_db + 0.5, 0.01) && near(c[2].gain_db, 6.5, 0.01) && c[2].freq > 5200.0, "{c:?}");
        s.act("key Delete");
        assert_eq!(bands(&s), [c[0]]);
        // The keys are the page's again once something else was clicked.
        s.act(&format!("wait 0.5; click {}; click 200,600; key Delete", at(&s, c[0].freq, c[0].gain_db)));
        assert_eq!(bands(&s), [c[0]]);
    }

    #[test]
    fn dots_switch_and_the_ring_sets_the_range() {
        let b = Band { dyn_db: -6.0, dyn_auto: false, dyn_threshold_db: 0.0, ..Band::new(BandKind::Bell, 1000.0, 1.0, 3.0) };
        let mut s = shot(&[Some(b)], silence(), [1320, 820]);
        s.act(&format!("drag {} {}", at(&s, 1000.0, -3.0), at(&s, 1000.0, -8.0)));
        let c = bands(&s)[0];
        assert!(near(c.dyn_db, -11.0, 0.1) && Band { dyn_db: b.dyn_db, ..c } == b, "{c:?}");
        s.act(&format!("wait 0.5; dclick {}", at(&s, 1000.0, 3.0)));
        assert_eq!(bands(&s)[0], Band { on: false, ..c });
        s.act(&format!("wait 0.5; dclick {}", at(&s, 1000.0, 3.0)));
        assert_eq!(bands(&s)[0], c);
    }

    #[test]
    fn the_buttons_are_for_the_picked_ones_and_the_whole() {
        let bell = |f| Some(Band::new(BandKind::Bell, f, 1.0, 3.0));
        let mut params = Params::default().with_bands(&[bell(200.0), bell(1000.0)]).only_fx(&[dsp::FxKind::Eq]);
        params.tone_mut().unwrap().scale = 0.5;
        let devices = crate::audio::Devices { input: "Mic".into(), output: "Cable".into(), ..Default::default() };
        let mut s = Shot::new(Saved { params, devices, ..Default::default() }, silence(), [1320, 820], true);
        s.run(0.2, vec![]);
        // A right click on nothing adds a bell, there's no menu to answer.
        s.act(&format!("rclick {}", at(&s, 5000.0, -5.0)));
        assert!(bands(&s).len() == 3 && bands(&s)[2].kind == BandKind::Bell, "{:?}", bands(&s));
        // The notch's button, with the first two in a box.
        s.act(&format!("wait 0.5; drag {} {}", at(&s, 100.0, 8.0), at(&s, 2000.0, -2.0)));
        let shape = s.find("Band 1 +1").unwrap().left_center() + Vec2::new(307.0, 0.0);
        s.act(&format!("click {},{}", shape.x, shape.y));
        let kinds = |s: &Shot| bands(s).iter().map(|b| b.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&s), [BandKind::Notch, BandKind::Notch, BandKind::Bell]);
        let whole = |s: &mut Shot| *s.app.saved.params.tone_mut().unwrap();
        let was = whole(&mut s);
        s.act("wait 0.5; scroll 900,650 -10");
        for button in ["Copy", "Remove all", "Paste"] {
            click(&mut s, button);
            assert_eq!(whole(&mut s) == was, button != "Remove all", "{button}: {:?}", bands(&s));
        }
    }

    /// Everything is a step back and forth, a drag as one of them.
    #[test]
    fn changes_are_undone_and_done_again() {
        let mut s = shot(&[Some(Band::new(BandKind::Bell, 300.0, 2.0, 2.0))], silence(), [1320, 820]);
        let first = bands(&s);
        s.act(&format!("drag {} {}; key ArrowUp", at(&s, 300.0, 2.0), at(&s, 3000.0, -8.0)));
        let moved = bands(&s);
        s.act("key Delete");
        assert!(bands(&s).is_empty());
        s.act("hold ctrl; key Z");
        assert_eq!(bands(&s), moved);
        s.act("key Z; key Z; key Z");
        assert_eq!(bands(&s), first);
        s.act("key Y; key Y; key Y; key Y; hold none");
        assert!(bands(&s).is_empty());
        // The buttons do it too, and something new ends what could be done again.
        s.act("scroll 900,650 -10");
        click(&mut s, "Undo");
        assert_eq!(bands(&s), moved);
        click(&mut s, "Remove all");
        click(&mut s, "Redo");
        assert!(bands(&s).is_empty() && s.app.eq_ui.undone.is_empty());
    }

    /// The right-click menu: each entry on both picked bands.
    #[test]
    fn the_menu_changes_all_the_picked_bands() {
        let bell = |f, gain| Some(Band::new(BandKind::Bell, f, 1.0, gain));
        let start = [bell(300.0, 4.0), bell(3000.0, -2.0)];
        let after = |entry: &str| {
            let mut s = shot(&start, silence(), [1320, 820]);
            s.app.eq_ui.sel = 0b11;
            s.act(&format!("rclick {}; wait 0.2", at(&s, 300.0, 4.0)));
            click(&mut s, entry);
            assert!(!s.app.eq_ui.menu_open, "{entry} leaves the menu open");
            bands(&s)
        };
        let gains = |b: &[Band]| b.iter().map(|b| b.gain_db).collect::<Vec<_>>();
        assert!(after("Turn off").iter().all(|b| !b.on));
        assert_eq!(gains(&after("Gain to 0")), [0.0, 0.0]);
        assert_eq!(gains(&after("Swap boost and cut")), [-4.0, 2.0]);
        assert!(after("Make it dynamic").iter().all(|b| b.dyn_db == -6.0));
        assert_eq!(gains(&after("Duplicate")), [4.0, -2.0, 4.0, -2.0]);
        assert!(after("Remove").is_empty());
    }

    /// Held down, the buttons play their part, and only then.
    #[test]
    fn listening_lasts_as_long_as_the_button_is_held() {
        let band = Band { dyn_db: -6.0, ..Band::new(BandKind::Bell, 1000.0, 1.0, 3.0) };
        let mut s = shot(&[Some(band)], silence(), [1320, 820]);
        s.app.saved.devices.monitor = Some("Speakers".into());
        s.act("scroll 900,650 -10; wait 0.3");
        let id = s.app.eq_ui.id;
        for (button, part) in [("What it removes", Part::Removed), ("Detector", Part::Detector), ("Listen", Part::Band(0))] {
            let p = middle(&s, button);
            s.act(&format!("press {p}; wait 0.1"));
            assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Fx(id, part), "{button}");
            s.act(&format!("release {p}; wait 0.1"));
            assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Off, "{button}");
        }
    }

    /// Tones through the chain come out as far up or down as the graph says, with Scale and Output,
    /// and where a dynamic band has moved to.
    #[test]
    fn the_curve_is_what_the_sound_gets() {
        let moving = Band { dyn_db: -9.0, dyn_auto: false, dyn_threshold_db: -80.0, ..Band::new(BandKind::Bell, 1000.0, 1.0, 4.0) };
        let set = [
            Some(Band { slope: 24, ..Band::new(BandKind::LowCut, 90.0, 0.707, 0.0) }),
            Some(moving),
            Some(Band::new(BandKind::Bell, 3000.0, 8.0, 6.0)),
            Some(Band { slope: 12, ..Band::new(BandKind::HighShelf, 8000.0, 0.707, -5.0) }),
        ];
        let mut p = Params::default().with_bands(&set).only_fx(&[dsp::FxKind::Eq]);
        // Steady tones are noise to it.
        (p.denoise, p.gate, p.agc) = (false, false, false);
        let t = p.tone_mut().unwrap();
        (t.scale, t.output_db) = (1.5, -3.0);
        let plain = Params { rack: Default::default(), ..p.clone() };
        for f in [60.0, 130.0, 600.0, 1000.0, 2900.0, 3000.0, 3200.0, 9000.0] {
            let x: Vec<f32> = (0..dsp::FRAME * 150).map(|i| 0.05 * (std::f32::consts::TAU * f * i as f32 / dsp::SR).sin()).collect();
            let loud = |p: &Params| {
                let y = dsp::render(&x, p, &Default::default());
                10.0 * y[dsp::FRAME * 50..].iter().map(|s| s * s).sum::<f32>().log10()
            };
            let mut s = Shot::new(Saved { params: p.clone(), ..Default::default() }, x.clone(), [1320, 820], true);
            s.run(1.2, vec![]);
            let (got, drawn) = (loud(&p) - loud(&plain) + 3.0, s.app.eq_ui.curves.at(f));
            assert!(near(got, drawn, 0.25), "{f} Hz: {got} dB, drawn {drawn}");
        }
    }

    /// The knob of the threshold knows how loud every band's sound is, not only the busiest one's.
    #[test]
    fn each_band_has_its_own_level() {
        let band = |f| Some(Band { dyn_db: -6.0, dyn_auto: false, dyn_threshold_db: -20.0, ..Band::new(BandKind::Bell, f, 1.0, 0.0) });
        let params = Params::default().with_bands(&[band(1000.0), band(8000.0), Some(Band { spectral: true, ..band(300.0).unwrap() })]).only_fx(&[dsp::FxKind::Eq]);
        let mut s = Shot::new(Saved { params, ..Default::default() }, dsp::tests::read_wav("tests/fixtures/tone_1k.wav"), [1320, 820], true);
        s.run(1.0, vec![]);
        let level = s.app.shared.lock().unwrap().meters.eq_level_db;
        let (on, off) = (level[0].unwrap(), level[1].unwrap());
        assert!(on.0 > off.0 + 15.0 && on.1 == -20.0 && level[2].is_none() && level[3].is_none(), "{level:?}");
    }

    #[test]
    fn a_frozen_picture_stays_and_hidden_sides_are_ready() {
        let mut s = shot(&[], dsp::tests::read_wav("tests/fixtures/pink.wav"), [1320, 820]);
        s.app.eq_ui.spectrum.show = Show::After;
        s.run(0.5, vec![]);
        s.app.eq_ui.spectrum.freeze = true;
        s.run(0.1, vec![]);
        s.app.eq_ui.spectrum.show = Show::Both;
        let was = s.app.eq_ui.spectrum.before().unwrap();
        s.run(0.5, vec![]);
        assert!(was[200] > -80.0 && s.app.eq_ui.spectrum.before().unwrap() == was, "{}", was[200]);
        // Another effect's sound isn't the one that was frozen.
        let scope = s.app.shared.lock().unwrap().scope.clone();
        s.app.eq_ui.spectrum.update(&scope, 77, 0.03);
        assert!(!s.app.eq_ui.spectrum.freeze);
    }

    #[test]
    fn a_peak_of_the_sound_becomes_a_band() {
        let mut s = shot(&[], dsp::tests::read_wav("tests/fixtures/tone_1k.wav"), [1320, 820]);
        s.run(1.0, vec![]);
        let rect = map(&s).rect;
        let level = s.app.eq_ui.spectrum.peaks(20)[0];
        assert!(near(level.freq, 1000.0, 10.0), "{level:?}");
        let p = Pos2::new(map(&s).x(level.freq), map(&s).y_sound(level.db));
        s.act(&format!("move {},{}; wait 0.8", p.x + 6.0, p.y));
        assert!(!s.app.eq_ui.peaks.is_empty(), "no peak lit up");
        assert!(bands(&s).is_empty());
        s.act(&format!("drag {},{} {},{}", p.x, p.y, p.x, p.y + rect.height() / 4.0));
        let b = bands(&s)[0];
        assert!(b.kind == BandKind::Bell && near(b.freq, 1000.0, 10.0) && b.gain_db < -4.0 && b.q > 2.0, "{b:?}");
        // Left alone, nothing lights up.
        s.act("move 100,600; wait 1");
        assert!(s.app.eq_ui.peaks.is_empty());
    }

    /// A band too much in the voice, against the same sound without it: the match takes it away.
    #[test]
    fn a_match_is_added_by_its_button() {
        let boost = Some(Band::new(BandKind::Bell, 1000.0, 1.0, 9.0));
        let mut params = Params::default().with_bands(&[boost]).only_fx(&[dsp::FxKind::Eq]);
        (params.denoise, params.gate, params.agc) = (false, false, false);
        let pink = "tests/fixtures/pink.wav";
        let mut s = Shot::new(Saved { params, ..Default::default() }, dsp::tests::read_wav(pink), [1320, 820], true);
        s.run(0.2, vec![]);
        let mut m = Match::new();
        m.open(std::path::Path::new(pink));
        s.app.eq_ui.matching = Some(m);
        s.run(12.0, vec![]);
        assert_eq!(bands(&s).len(), 1);
        click(&mut s, "Add these bands");
        assert!(s.app.eq_ui.matching.is_none() && bands(&s).len() > 1, "{:?}", bands(&s));
        let freqs: Vec<f32> = (0..40).map(|i| 100.0 * 80f32.powf(i as f32 / 39.0)).collect();
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let mut was = Tone::default();
        was.bands[0] = boost;
        let before = mean(&dsp::eq_curve(&was, &[0.0; BANDS], &freqs));
        let t = s.app.saved.params.tone_mut().unwrap();
        let left = dsp::eq_curve(t, &[0.0; BANDS], &freqs);
        assert!(left.iter().all(|g| near(*g, mean(&left), 1.5)), "{left:?}");
        assert!(near(mean(&left) + t.output_db, before, 1.0), "{} and {} dB, {before} before", mean(&left), t.output_db);
    }

    #[test]
    #[ignore = "a measurement: MC_WAV=... [MC_SET=...] cargo test --release eq_paint_time -- --ignored --nocapture"]
    fn eq_paint_time() {
        let clip = dsp::tests::read_wav(&std::env::var("MC_WAV").unwrap_or("tests/fixtures/pink.wav".into()));
        let params = std::env::var("MC_SET").map_or_else(|_| Params::default(), |f| ron::from_str(&std::fs::read_to_string(f).unwrap()).unwrap());
        let mut s = Shot::new(Saved { params, ..Default::default() }, clip, [1320, 820], true);
        s.run(3.0, vec![]);
        s.ms.clear();
        s.run(10.0, vec![]);
        for (what, k) in [("App::ui", 0), ("triangles", 1)] {
            let mut ms: Vec<f32> = s.ms.iter().map(|m| m[k]).collect();
            ms.sort_by(f32::total_cmp);
            println!("{what}: median {:.3} ms, worst of 20 {:.3} ms over {} frames", ms[ms.len() / 2], ms[ms.len() * 19 / 20], ms.len());
        }
    }
}
