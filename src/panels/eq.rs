//! The EQ's controls: the graph with its bands, the settings of the picked ones and of the whole EQ.

use super::Cx;
use super::eq_match::{Done, Match};
use super::graph::{self, BESIDE, UNDER};
use super::spectrum::{self, Peak, Show, Speed, Spectrum};
use crate::dsp::{self, BANDS, BRICKWALL, Band, BandKind, Bands, Character, Listen, Part, Tone};
use crate::frame::{self, Fit};
use crate::graphs::{band_fill, note_name};
use crate::ui::{self, Btn, hz, icon};
use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Key, Layout, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use std::sync::OnceLock;

const F_LO: f32 = spectrum::LO;
const F_HI: f32 = spectrum::HI;
/// What the graph can span, dB up and down.
const RANGES: [f32; 4] = [3.0, 6.0, 12.0, 30.0];
/// The lines on it for each of them, dB apart.
const STEPS: [f32; 4] = [1.0, 2.0, 3.0, 10.0];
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
/// How high the card under it is, and with "More" open.
const CARD_H: f32 = 158.0;
const MORE_H: f32 = CARD_H + 96.0;
/// One slider with its name.
const KNOB_H: f32 = 44.0;

fn color(band: usize) -> Color32 {
    COLORS[band % COLORS.len()]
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

/// Four things side by side, each as wide as the others.
pub fn four(ui: &mut Ui, height: f32, mut add: impl FnMut(&mut Ui, usize)) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let gap = if rect.width() < 700.0 { 16.0 } else { 32.0 };
    let w = (rect.width() - 3.0 * gap) / 4.0;
    for i in 0..4 {
        let at = Rect::from_min_size(rect.min + Vec2::new((w + gap) * i as f32, 0.0), Vec2::new(w, height));
        frame::inside(ui, at, |ui| add(ui, i));
    }
}

/// A slider. `idle`: why it does nothing just now. Returns its track.
pub fn knob(ui: &mut Ui, k: ui::Slider, idle: Option<&str>, tip: &str) -> Response {
    ui.add_enabled_ui(idle.is_none(), |ui| {
        let r = k.show(ui);
        // Its name and value tell about it too.
        let all = ui.interact(r.rect.with_min_y(r.rect.bottom() - KNOB_H), r.id.with("tip"), Sense::hover());
        all.on_hover_text(tip).on_disabled_hover_text(idle.unwrap_or("This effect is off"));
        r
    })
    .inner
}

/// The same for a check box.
fn tick(ui: &mut Ui, on: &mut bool, label: &str, idle: Option<&str>, tip: &str) -> bool {
    ui.add_enabled_ui(idle.is_none(), |ui| ui::check(ui, on, label).on_hover_text(tip).on_disabled_hover_text(idle.unwrap_or("This effect is off")).changed()).inner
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
        let r = self.rect.shrink(15.0);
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
    /// "More" of a band's settings is open.
    more: bool,
    /// "More" was just opened: scroll to what it shows, where the card doesn't fit.
    reveal: bool,
    /// The first band that's in the row, when not all of them fit in.
    first: usize,
    /// The toolbar has no room for Scale, Output and Auto gain: the "..." menu has them.
    tight: bool,
    /// The range that was picked, and the one that's shown: wider if a band needs it.
    picked: f32,
    range: f32,
    curves: Curves,
    spectrum: Spectrum,
    /// The peaks that are lit up, since when, and where the pointer rests since when.
    peaks: Vec<Peak>,
    looked: f64,
    /// The line of the sound they are on.
    calm: Vec<f32>,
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
            more: false,
            reveal: false,
            first: 0,
            tight: false,
            picked: 12.0,
            range: 12.0,
            curves: Curves::default(),
            spectrum: Spectrum::default(),
            peaks: Vec::new(),
            looked: 0.0,
            calm: Vec::new(),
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

pub fn show(ui: &mut Ui, ed: &mut EqEditor, t: &mut Tone, cx: &mut Cx) {
    if ed.id != cx.id {
        let first = t.bands.iter().position(Option::is_some);
        (ed.id, ed.drag, ed.menu_open, ed.matching, ed.dyn_was) = (cx.id, None, false, None, [0.0; BANDS]);
        (ed.sel, ed.lead, ed.first) = (first.map_or(0, |i| 1 << i), first.unwrap_or(0), 0);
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

    let (fit, all) = (Fit::of(ui), ui.available_rect_before_wrap());
    ui.allocate_rect(all, Sense::hover());
    ed.tight = all.width() < 880.0;
    frame::inside(ui, all.with_max_y(all.top() + 32.0), |ui| ed.toolbar(ui, t));
    // The search looks behind "More" too, and leaves it open if it found its control.
    let look = !ed.more && ui::still_looking(ui.ctx());
    let more = ed.more || look;
    // The card gets what it needs and the graph the rest. In a low window the card scrolls.
    let room = all.with_min_y(all.top() + 32.0 + fit.gap());
    let card = if more && ed.matching.is_none() { MORE_H } else { CARD_H };
    let split = (room.bottom() - card - fit.gap()).max(room.top() + if fit.low { 138.0 } else { 220.0 });
    ed.graph(ui, room.with_max_y(split), t, cx);
    let mut low = ui.new_child(egui::UiBuilder::new().max_rect(room.with_min_y(split + fit.gap())));
    frame::scroll(&mut low, |ui| match ed.matching.as_mut().map(|m| m.show(ui, ed.owner, free)) {
        None => ed.card(ui, t, cx, more),
        Some(None) => {}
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
    });
    ed.more |= look && !ui::still_looking(ui.ctx());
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
    fn remember(&mut self, ui: &Ui, t: &Tone) {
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

    /// A new bell where the others leave the most room, picked. It does nothing until it's moved.
    fn add_between(&mut self, bands: &mut Bands) {
        let Some(i) = bands.iter().position(Option::is_none) else { return };
        let mut at: Vec<f32> = bands.iter().flatten().map(|b| b.freq).chain([F_LO, F_HI]).collect();
        at.sort_by(f32::total_cmp);
        let gap = at.windows(2).max_by(|a, b| (a[1] / a[0]).total_cmp(&(b[1] / b[0])));
        bands[i] = Some(Band::new(BandKind::Bell, gap.map_or(1000.0, |g| (g[0] * g[1]).sqrt().round()), 1.0, 0.0));
        self.pick(i);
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
        near(nodes, 14.0).or_else(|| near(fars, 10.0)).or_else(|| near(peaks, 10.0)).unwrap_or(Hit::Empty)
    }

    fn graph(&mut self, ui: &mut Ui, all: Rect, t: &mut Tone, cx: &mut Cx) {
        let rect = Rect::from_min_max(all.min, all.max - Vec2::new(BESIDE, UNDER));
        let resp = ui.interact(rect, ui.scope_id().with("graph"), Sense::click_and_drag());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::GenericContainer, ui.is_enabled(), "EQ curve"));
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
        // A band at the end of it isn't on the edge.
        map.range = self.range / 0.92;
        #[cfg(test)]
        {
            self.map = Some(map);
        }
        self.curves.update(t, moved);
        let hot = if ui.is_enabled() { self.pointer(ui, &resp, map, t) } else { Hit::Empty };
        if !ui.is_enabled() {
            self.drag = None;
        }
        self.menu(ui, &resp, t);
        self.curves.update(t, moved);
        self.paint(ui, &resp, map, t, cx, hot);
    }

    /// Takes the mouse; what it's over or holds.
    fn pointer(&mut self, ui: &mut Ui, resp: &Response, map: Map, t: &mut Tone) -> Hit {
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
    fn wheel(&mut self, ui: &mut Ui, hot: Hit, inside: bool, bands: &mut Bands) {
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
    fn light(&mut self, ui: &Ui, map: Map, hover: Option<Pos2>, hot: Hit, time: f64) {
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
            self.calm = self.spectrum.calm();
        }
    }

    fn keys(&mut self, ui: &Ui, t: &mut Tone) {
        if self.drag.is_some() || !self.active || !ui.is_enabled() || ui.ctx().egui_wants_keyboard_input() || egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        let (command, shift, z, y) = ui.input(|i| (i.modifiers.command, i.modifiers.shift, i.key_pressed(Key::Z), i.key_pressed(Key::Y)));
        if command && (z || y) {
            self.undo(t, z && !shift);
        }
        for (key, on) in [(Key::PageUp, false), (Key::PageDown, true)] {
            if ui.input(|i| i.key_pressed(key)) {
                self.step(&t.bands, on);
            }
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

    fn menu(&mut self, ui: &Ui, resp: &Response, t: &mut Tone) {
        let Some(was) = t.bands[self.lead].filter(|_| self.sel != 0) else {
            self.menu_open = false;
            return;
        };
        let (mut b, mut open, free) = (was, self.menu_open, t.bands.iter().any(Option::is_none));
        let mut then: Option<fn(&mut Self, &mut Bands)> = None;
        egui::Popup::from_response(resp)
            .kind(egui::PopupKind::Menu)
            .frame(egui::Frame::popup(ui.style()).inner_margin(4))
            .open_bool(&mut open)
            .at_position(self.menu_pos)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(SHAPES_W + 16.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                let more = self.sel.count_ones() - 1;
                let who = if more > 0 { format!("Band {} and {more} more", self.lead + 1) } else { format!("Band {}", self.lead + 1) };
                egui::Frame::new().inner_margin(8).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui::caption_line(ui, who);
                    shapes(ui, &mut b);
                });
                ui::menu_line(ui);
                let gain = b.kind.has_gain();
                let item = |ui: &mut Ui, on: bool, text: &str, key: &str| {
                    let hit = ui::menu_item(ui, on, "", text, key).clicked();
                    if hit {
                        ui.close();
                    }
                    hit
                };
                if item(ui, true, if b.on { "Turn off" } else { "Turn on" }, "Double-click") {
                    b.on = !b.on;
                }
                if item(ui, gain && b.gain_db != 0.0, "Gain to 0", "") {
                    then = Some(|s, bands| s.picked().for_each(|i| bands[i].iter_mut().for_each(|b| b.gain_db = 0.0)));
                }
                if item(ui, gain && b.gain_db != 0.0, "Swap boost and cut", "") {
                    then = Some(|s, bands| s.picked().for_each(|i| bands[i].iter_mut().for_each(|b| (b.gain_db, b.dyn_db) = (-b.gain_db, -b.dyn_db))));
                }
                if item(ui, gain, if b.dynamic() { "Make it static" } else { "Make it dynamic" }, "") {
                    self.switch_dynamic(&mut b);
                }
                if item(ui, free, "Duplicate", "") {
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
                if item(ui, true, "Remove", "Delete") {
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

    fn paint(&mut self, ui: &Ui, resp: &Response, map: Map, t: &Tone, cx: &Cx, hot: Hit) {
        let (pal, rect) = (ui::pal(ui), map.rect);
        // Off, all of it is grey.
        let live = cx.on && ui.is_enabled();
        let color = |i: usize| if live { color(i) } else { pal.text3 };
        let painter = graph::plot(ui, rect);
        graph::hz_lines(ui, &painter, rect, F_LO);
        let step = if rect.height() < 190.0 { self.range / 2.0 } else { RANGES.iter().position(|r| *r >= self.range).map_or(10.0, |i| STEPS[i]) };
        let lines = (self.range / step).round() as i32;
        for n in -lines..=lines {
            let (gain, y) = (n as f32 * step, map.y(n as f32 * step));
            painter.hline(rect.x_range(), y, Stroke::new(1.0, if n == 0 { pal.strong.gamma_multiply(0.5) } else { pal.grid }));
            let label = if n == 0 { "0".into() } else { format!("{}{}", if n < 0 { "−" } else { "+" }, gain.abs()) };
            graph::number(ui, Pos2::new(rect.right() + BESIDE, y), Align2::RIGHT_CENTER, label);
        }

        // The sound behind the curve, on a scale of its own.
        let line = |v: Vec<f32>| -> Vec<Pos2> {
            let step = rect.width() / (v.len() - 1) as f32;
            v.into_iter().enumerate().map(|(i, level)| Pos2::new(rect.left() + step * i as f32, map.y_sound(level))).collect()
        };
        if let Some(after) = self.spectrum.after().map(line) {
            painter.add(band_fill(after.iter().map(|&p| (p, Pos2::new(p.x, rect.bottom()))), pal.track));
            painter.add(Shape::line(after, Stroke::new(1.0, pal.text3.gamma_multiply(0.6))));
        }
        for (v, color) in [(self.spectrum.before(), pal.text3.gamma_multiply(0.6)), (self.spectrum.top(), pal.warn.gamma_multiply(0.6))] {
            if let Some(v) = v.map(line) {
                painter.add(Shape::line(v, Stroke::new(1.0, color)));
            }
        }
        if !self.peaks.is_empty() {
            painter.add(Shape::line(line(self.calm.clone()), Stroke::new(1.0, pal.text2.gamma_multiply(0.6))));
        }

        let heard = self.dim(&painter, map, t, cx, pal.graph);
        let zero = map.y(0.0);
        let points = |of: &[f32], freqs: &[f32]| -> Vec<Pos2> { freqs.iter().zip(of).map(|(f, g)| Pos2::new(map.x(*f), map.y(*g))).collect() };
        // Only where it does something: along 0 dB there's the total already.
        let line = |of: &[Pos2], stroke: Stroke| {
            let idle = |p: &Pos2| (p.y - zero).abs() < 1.0;
            for part in of.chunk_by(|a, b| idle(a) == idle(b)).filter(|part| !idle(&part[0])) {
                painter.add(Shape::line(part.to_vec(), stroke));
            }
        };
        // A band's own curve, and as a lighter one where it goes.
        let sel = self.sel;
        let lit = |i: usize| sel >> i & 1 == 1 || hot == Hit::Node(i) || hot == Hit::Far(i);
        for (i, b) in t.bands.iter().enumerate().filter_map(|(i, b)| Some((i, b.as_ref()?))).filter(|(i, _)| lit(*i)) {
            let color = color(i).gamma_multiply(if b.on { 1.0 } else { 0.4 });
            self.curves.own(i, b, map.k);
            let [rest, far] = &self.curves.own[i];
            let rest = points(rest, &self.curves.freqs);
            painter.add(band_fill(rest.iter().map(|&p| (p, Pos2::new(p.x, zero))), color.gamma_multiply(0.16)));
            if b.dynamic() {
                let far = points(far, &self.curves.freqs);
                painter.add(band_fill(far.iter().copied().zip(rest.iter().copied()), color.gamma_multiply(0.10)));
                line(&far, Stroke::new(1.0, color.gamma_multiply(0.55)));
            }
            line(&rest, Stroke::new(1.0, color.gamma_multiply(0.85)));
            // What it moves by, if that isn't its own sound.
            if b.sc_free && b.dynamic() && !b.spectral {
                let by = Rect::from_x_y_ranges(map.x(b.sc_lo)..=map.x(b.sc_hi), rect.bottom() - 4.0..=rect.bottom());
                painter.rect_filled(by, 0.0, color);
            }
        }
        let total = points(&self.curves.total, &self.curves.freqs);
        painter.add(Shape::line(total, Stroke::new(2.0, if live { pal.accent } else { pal.text3 })));
        if let Some(m) = &self.matching {
            let line = |of: &[(f32, f32)]| of.iter().map(|&(f, g)| Pos2::new(map.x(f), map.y(g))).collect::<Vec<_>>();
            painter.extend(Shape::dashed_line(&line(&m.target), Stroke::new(1.5, pal.warn), 6.0, 4.0));
            painter.add(Shape::line(line(&m.curve), Stroke::new(1.0, pal.warn)));
        }

        // Written on top of the sound and the curves.
        let write = |at: Pos2, align: Align2, text: String, size: f32, color: Color32| {
            let words = painter.layout_no_wrap(text, FontId::proportional(size), color);
            let r = align.anchor_size(at, words.size());
            painter.rect_filled(r.expand2(Vec2::new(2.0, 0.0)), 3.0, pal.graph.gamma_multiply(0.75));
            painter.galley(r.min, words, color);
        };
        if self.spectrum.show != Show::Off && live {
            for level in [-80.0, -60.0, -40.0, -20.0] {
                write(Pos2::new(rect.left() + 6.0, map.y_sound(level)), Align2::LEFT_CENTER, format!("−{:.0}", -level), 11.0, pal.text2);
            }
        }

        // What's under the pointer, in the corner it's further from: it's looking at what is there.
        let at = resp.hover_pos().or(self.drag.as_ref().map(|d| d.at)).filter(|at| rect.contains(*at));
        let says = at.map_or(heard.map(|what| (what, pal.warn)), |at| {
            painter.vline(at.x, rect.y_range(), Stroke::new(1.0, pal.text2.gamma_multiply(0.35)));
            let f = map.f(at.x);
            let sound = self.spectrum.level(f).map_or_else(String::new, |(l, _)| format!(" · sound −{:.0} dB", l.abs()));
            Some((format!("{} · {}\ncurve {}{sound}", hz(f), note_name(f), db(self.curves.at(f))), pal.text2))
        });
        let (corner, align) = match at {
            Some(at) if at.x < rect.center().x => (rect.right_top() + Vec2::new(-6.0, 6.0), Align2::RIGHT_TOP),
            _ => (rect.left_top() + Vec2::new(36.0, 6.0), Align2::LEFT_TOP),
        };
        let taken = says.as_ref().map_or(Rect::NOTHING, |(text, color)| align.anchor_size(corner, painter.layout_no_wrap(text.clone(), FontId::proportional(12.0), *color).size()));
        self.dots(&painter, map, t, hot, pal, live, taken);
        if let Some(Drag { what: Hit::Empty, from, at, moved: true, .. }) = &self.drag {
            painter.rect(Rect::from_two_pos(*from, *at), 0.0, pal.accent.gamma_multiply(0.08), Stroke::new(1.0, pal.accent.gamma_multiply(0.6)), StrokeKind::Inside);
        }
        if let Some((text, color)) = says {
            write(corner, align, text, 12.0, color);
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

    /// The bands' dots, the far ends of their ranges, the lit peaks and the label of what's pointed
    /// at. No peak is named where something else is written (`taken`).
    #[allow(clippy::too_many_arguments)]
    fn dots(&self, painter: &egui::Painter, map: Map, t: &Tone, hot: Hit, pal: &ui::Palette, live: bool, taken: Rect) {
        for (i, p) in self.peaks.iter().enumerate() {
            let at = Pos2::new(map.x(p.freq), map.y_sound(p.db));
            let on = hot == Hit::Peak(i);
            painter.circle(at, if on { 6.0 } else { 4.5 }, if on { pal.text } else { pal.graph }, Stroke::new(1.5, pal.text));
            // About where the label goes; a band's dot in there would hide it.
            let label = Rect::from_center_size(at + Vec2::new(0.0, if at.y > map.rect.top() + 52.0 { -33.0 } else { 33.0 }), Vec2::new(60.0, 38.0));
            if label.intersects(taken) || t.bands.iter().flatten().any(|b| label.expand(DOT).contains(map.node(b))) {
                continue;
            }
            let note = note_name(p.freq);
            let text = format!("{}\n{}", hz(p.freq), note.split(' ').next().unwrap_or(""));
            graph::tag(painter, map.rect, pal, at, text);
        }
        for (i, b) in t.bands.iter().enumerate().filter_map(|(i, b)| Some((i, b.as_ref()?))) {
            let picked = self.sel >> i & 1 == 1;
            let color = if live { color(i) } else { pal.text3 }.gamma_multiply(if b.on { 1.0 } else { 0.4 });
            let at = map.node(b);
            if let Some(far) = map.far(b) {
                painter.extend(Shape::dashed_line(&[at, far], Stroke::new(1.5, color.gamma_multiply(0.8)), 4.0, 3.0));
                painter.circle(far, if hot == Hit::Far(i) { 6.5 } else { 5.0 }, pal.graph, Stroke::new(1.5, color));
                if !b.spectral {
                    let now = map.spot(b.freq, b.reach(map.k).0 + self.curves.moved[i]);
                    painter.circle_filled(now, 3.0, color);
                }
            }
            if b.spectral && b.dynamic() {
                // Many small pieces instead of one.
                for k in 0..10 {
                    painter.circle_filled(at + Vec2::angled(k as f32 * std::f32::consts::TAU / 10.0) * 17.0, 1.5, color);
                }
            }
            painter.circle_filled(at, DOT, pal.graph);
            painter.circle_filled(at, if hot == Hit::Node(i) { DOT + 1.0 } else { DOT }, color);
            if picked {
                painter.circle_stroke(at, DOT + 3.0, Stroke::new(2.0, pal.text));
            }
            painter.text(at, Align2::CENTER_CENTER, (i + 1).to_string(), ui::semibold(12.0), ink(b, pal));
        }
        let (at, i) = match hot {
            Hit::Node(i) => (t.bands[i].map(|b| map.node(&b)), i),
            Hit::Far(i) => (t.bands[i].and_then(|b| map.far(&b)), i),
            _ => return,
        };
        let (Some(at), Some(b)) = (at, t.bands[i]) else { return };
        let mut text = about(&b);
        if b.dynamic() {
            text += &format!("\n{} by up to {}, now {}", if b.spectral { "Spectral" } else { "Dynamic" }, db(b.dyn_db), db(self.curves.moved[i]));
        }
        if !b.on {
            text += "\nOff";
        }
        graph::tag(painter, map.rect, pal, at, text);
    }

    fn toolbar(&mut self, ui: &mut Ui, t: &mut Tone) {
        ui.spacing_mut().item_spacing.x = 8.0;
        let menu = Btn::new("Analyzer").icon(icon::SCOPE).chevron().show(ui);
        ui::flyout(&menu, 344.0, |ui| analyzer(ui, &mut self.spectrum));
        menu.on_hover_text("How the spectrum behind the curve is drawn. It changes nothing you hear.");
        ui::combo(ui, "Graph range", &format!("±{:.0} dB", self.range), 96.0, |ui| {
            for r in RANGES {
                if ui::pick_item(ui, self.picked == r, &format!("±{r:.0} dB")).clicked() {
                    self.picked = r;
                }
            }
        })
        .on_hover_text("How much gain the graph spans. It widens by itself when a band needs more.");
        if Btn::new("Match").on(self.matching.is_some()).show(ui).on_hover_text("Finds bands that give your voice the tone of a recording").clicked() {
            self.matching = if self.matching.is_some() { None } else { Some(Match::new()) };
        }
        ui.spacing_mut().item_spacing.x = 4.0;
        let (back, on) = (!self.past.is_empty(), !self.undone.is_empty());
        let quiet = |name, glyph| Btn::new(name).icon(glyph).subtle().icon_only(true);
        if quiet("Undo", icon::UNDO).enabled(back).tip(if back { "Takes back the last change of this EQ (Ctrl+Z)" } else { "Nothing was changed yet" }).show(ui).clicked() {
            self.undo(t, true);
        }
        if quiet("Redo", icon::REDO).enabled(on).tip(if on { "Makes it again (Ctrl+Y)" } else { "Nothing was undone" }).show(ui).clicked() {
            self.undo(t, false);
        }
        let help = quiet("Mouse and keys", icon::HELP).show(ui);
        ui::flyout(&help, 460.0, |ui| {
            egui::Frame::new().inner_margin(12).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 16.0;
                egui::Grid::new("eq help").num_columns(2).spacing([16.0, 5.0]).show(ui, |ui| {
                    for (what, does) in HELP {
                        ui.label(RichText::new(what).size(12.0).color(ui::pal(ui).text2));
                        ui.label(RichText::new(does).size(12.0));
                        ui.end_row();
                    }
                });
            });
        });
        if !self.tight {
            // From the right to the left.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                self.auto_gain(ui, t);
                ui.add_space(8.0);
                output(ui, t);
                ui.label("Output").on_hover_text(OUTPUT);
                ui.add_space(8.0);
                scale(ui, t);
                ui.label("Scale").on_hover_text(SCALE);
            });
        }
    }

    /// From the right to the left: what it adds, and its check box, in the menu at the left like a name.
    fn auto_gain(&self, ui: &mut Ui, t: &mut Tone) {
        ui::reading(ui, 56.0, db(self.curves.auto_db)).on_hover_text(if t.auto_gain { "The gain it adds now" } else { "The gain it would add" });
        let mut check = |ui: &mut Ui| ui::check(ui, &mut t.auto_gain, "Auto gain").on_hover_text("Makes up for the loudness the bands add or take away, so you can compare the EQ on and off fairly.");
        if self.tight { ui.with_layout(Layout::left_to_right(Align::Center), check).inner } else { check(ui) };
    }

    /// Leads the search to the "..." button for what's behind it.
    pub fn spots(&self, ui: &Ui, button: Rect) {
        for name in ["Copy all bands", "Paste", "Remove all bands", "Hear what it removes", "Hear what moves the bands", "Character"] {
            ui::spot(ui, name, button);
        }
        for name in ["Scale", "Output", "Auto gain"].into_iter().filter(|_| self.tight) {
            ui::spot(ui, name, button);
        }
    }

    /// What goes for the whole EQ: the first part of the "..." menu in the page's header.
    pub fn whole(&mut self, ui: &mut Ui, t: &mut Tone, id: u32, hear_first: Option<&str>, heard: Listen, listen: &mut Listen) {
        let was = *t;
        let side = egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0));
        if self.tight {
            side.show(ui, |ui| {
                for (name, tip, control) in [("Scale", SCALE, scale as fn(&mut Ui, &mut Tone) -> Response), ("Output", OUTPUT, output)] {
                    let mut right = 0.0;
                    let row = ui.scope(|ui| ui::row(ui, name, |ui| right = control(ui, t).rect.left())).response.rect;
                    ui.interact(row.with_max_x(right), ui.scope_id().with(name), Sense::hover()).on_hover_text(tip);
                }
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 36.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.set_min_height(36.0);
                    self.auto_gain(ui, t);
                });
            });
            ui::menu_line(ui);
        }
        if ui::menu_item(ui, true, icon::COPY, "Copy all bands", "").on_hover_text("Takes a copy of this whole EQ, to paste into another one").clicked() {
            self.copied = Some(*t);
            ui.close();
        }
        let tip = if self.copied.is_some() { "Replaces this whole EQ with the copy" } else { "Copy an EQ first" };
        if let (true, Some(c)) = (ui::menu_item(ui, self.copied.is_some(), icon::PASTE, "Paste", "").on_hover_text(tip).clicked(), self.copied) {
            (*t, self.sel) = (c, 0);
            ui.close();
        }
        let any = t.bands.iter().any(Option::is_some);
        if ui::menu_item(ui, any, icon::CLEAR, "Remove all bands", "").on_hover_text(if any { "Removes every band" } else { "There are no bands" }).clicked() {
            (t.bands, self.sel) = (Bands::default(), 0);
            ui.close();
        }
        ui::menu_line(ui);
        let moving = t.bands.iter().flatten().any(|b| b.on && b.dynamic());
        for (part, name, idle) in [(Part::Removed, "Hear what it removes", None), (Part::Detector, "Hear what moves the bands", (!moving).then(|| "None of the bands is dynamic".to_string()))] {
            let idle = idle.or(hear_first.map(|how| format!("{how} to listen")));
            let what = Listen::Fx(id, part);
            let r = ui::item(ui, idle.is_none(), heard == what, icon::HEADPHONE, name, "Hold");
            if idle.is_none() && ui::held(ui, &r) {
                *listen = what;
            }
            r.on_hover_text(idle.as_deref().unwrap_or("Hold to hear only this. Others hear silence meanwhile."));
        }
        ui::menu_line(ui);
        side.show(ui, |ui| {
            ui::row(ui, "Character", |ui| {
                let all = [
                    (Character::Clean, "Clean", "The EQ adds nothing of its own"),
                    (Character::Subtle, "Subtle", "Adds a touch of a transformer, mostly in the lows"),
                    (Character::Warm, "Warm", "Adds tubes, plainly warmer"),
                ];
                ui::choice_with(ui, &mut t.character, &all, false);
            });
        });
        // The keys mean this EQ after a change in here too.
        self.active |= *t != was;
    }

    /// The settings of the picked bands. `more`: the ones behind "More" too.
    fn card(&mut self, ui: &mut Ui, t: &mut Tone, cx: &mut Cx, more: bool) {
        let was = t.bands[self.lead].filter(|_| self.sel != 0);
        ui::card(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
            let (mut b, mut remove, mut left) = (was, false, rect);
            if let Some(b) = &mut b {
                let mut right = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
                remove = self.commands(&mut right, b, cx);
                left.max.x = right.min_rect().left() - 12.0;
            }
            ui.add_space(2.0);
            if let Some(b) = &mut b {
                self.settings(ui, b, cx, more);
            }
            if let (Some(was), Some(b)) = (was, b) {
                self.change(&mut t.bands, &was, b);
                if remove {
                    self.remove(&mut t.bands);
                }
            } else {
                let text = match t.bands.iter().flatten().count() {
                    0 => "No bands yet: double-click the graph to add one.",
                    BANDS => "All 24 bands are in use. Click one to change or remove it.",
                    _ => "Click a band to change it, or double-click the graph to add one.",
                };
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), if more { MORE_H } else { CARD_H } - 66.0), Sense::hover());
                let p = ui::pal(ui);
                ui::line_at(ui, rect, Align2::CENTER_CENTER, text, FontId::proportional(14.0), p.text2);
                if !t.bands.iter().any(Option::is_some) {
                    let about = "Left end: a low cut. Right end: a high cut. Between: a bell.";
                    ui::line_at(ui, rect.translate(Vec2::new(0.0, 22.0)), Align2::CENTER_CENTER, about, FontId::proportional(12.0), p.text2);
                }
                for name in BAND_NAMES {
                    ui::spot(ui, name, rect);
                }
            }
            // Last: what it picks is shown from the next frame on.
            frame::inside(ui, left, |ui| self.chips(ui, &mut t.bands, cx.on));
        });
    }

    /// From the right to the left: a band's switch, Remove, Listen, slope and shape. Whether it's to go.
    fn commands(&mut self, ui: &mut Ui, b: &mut Band, cx: &mut Cx) -> bool {
        let small = ui.available_width() < 700.0;
        ui.spacing_mut().item_spacing.x = 4.0;
        switch(ui, &mut b.on, "Band on or off", cx.on).on_hover_text("This band on or off. Double-clicking its dot does the same.");
        ui.add_space(4.0);
        let remove = Btn::new("Remove band").icon(icon::DELETE).subtle().icon_only(true).tip("Removes the picked bands (Delete)").show(ui).clicked();
        let listen = Btn::new("Listen").icon_only(small);
        cx.hold_as(ui, listen, "Hold to hear only this", Listen::Fx(cx.id, Part::Band(self.lead as u8)));
        ui.add_space(4.0);
        let slopes = b.kind.slopes();
        ui.add_enabled_ui(!slopes.is_empty(), |ui| {
            let now = if slopes.is_empty() { "No slope".into() } else { slope_text(fit(b.kind, b.slope)) };
            let r = ui::combo(ui, "Slope", &now, if small { 108.0 } else { 116.0 }, |ui| {
                for &s in slopes {
                    if ui::pick_item(ui, b.slope == s, &slope_text(s)).clicked() {
                        b.slope = s;
                    }
                }
            });
            r.on_hover_text("How steep its sides are").on_disabled_hover_text("This shape has no slope");
        });
        ui.add_space(4.0);
        let now = b.kind;
        let r = ui::combo_after(ui, "Shape", now.name(), if small { 130.0 } else { 140.0 }, 24.0, |ui| {
            for kind in BandKind::ALL {
                let r = ui::item(ui, true, kind == now, " ", kind.name(), "");
                shape_icon(ui, Rect::from_center_size(r.rect.left_center() + Vec2::new(22.0, 0.0), ICON), kind, ui::pal(ui).text);
                if r.clicked() {
                    (b.kind, b.slope) = (kind, fit(kind, b.slope));
                }
            }
        });
        shape_icon(ui, Rect::from_center_size(r.rect.left_center() + Vec2::new(20.0, 0.0), ICON), now, ui::pal(ui).text);
        r.on_hover_text("What the band does: a bell, a shelf, a cut and more");
        remove
    }

    /// The bands as a row of their dots, and the button for a new one. Those that don't fit in are
    /// in the list of all.
    fn chips(&mut self, ui: &mut Ui, bands: &mut Bands, live: bool) {
        const CHIP: Vec2 = Vec2::new(36.0, 32.0);
        const ALL: f32 = 80.0;
        let p = ui::pal(ui);
        let live = live && ui.is_enabled();
        let color = |i: usize| if live { color(i) } else { p.text3 };
        ui.spacing_mut().item_spacing.x = 0.0;
        let all: Vec<usize> = (0..BANDS).filter(|&i| bands[i].is_some()).collect();
        // Room for so many with "Add band" written out, with only its plus, and with the list too.
        let [words, plus, list] = [118.0, CHIP.x, CHIP.x + ALL].map(|used| ((ui.available_width() - used) / CHIP.x).max(1.0) as usize);
        let shown = if all.len() <= plus { all.len() } else { list };
        if let Some(at) = all.iter().position(|i| *i == self.lead && self.sel != 0) {
            self.first = self.first.clamp((at + 1).saturating_sub(shown), at);
        }
        self.first = self.first.min(all.len() - shown);
        for &i in &all[self.first..][..shown] {
            let Some(b) = &mut bands[i] else { continue };
            let (rect, r) = ui.allocate_exact_size(CHIP, Sense::click());
            let has = self.sel >> i & 1 == 1;
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), has, format!("Band {}", i + 1)));
            if has || r.hovered() {
                ui.painter().rect_filled(rect, 4.0, p.subtle);
            }
            ui.painter().circle_filled(rect.center(), DOT, color(i).gamma_multiply(if b.on { 1.0 } else { 0.4 }));
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, (i + 1).to_string(), ui::semibold(12.0), ink(b, p));
            if has && i == self.lead {
                ui::picked_line(ui, rect);
            }
            ui::focus_ring(ui, &r, 4.0);
            if r.double_clicked() {
                b.on = !b.on;
            } else if r.clicked() {
                if ui.input(|i| i.modifiers.command) {
                    self.sel ^= 1 << i;
                    self.lead = if self.sel >> i & 1 == 1 { i } else { self.lead };
                } else {
                    self.pick(i);
                }
            } else if r.secondary_clicked() {
                self.sel = if has { self.sel } else { 1 << i };
                (self.lead, self.menu_open, self.menu_pos) = (i, true, rect.left_bottom());
            }
            let many = if has && self.sel.count_ones() > 1 { "\nWhat you change here goes for all the picked bands" } else { "" };
            r.on_hover_text(format!("{}{}{many}", about(b), if b.on { "" } else { " · Off" }));
        }
        if shown < all.len() {
            let r = Btn::new(&format!("All {}", all.len())).subtle().chevron().show(ui).on_hover_text("Every band, from low to high");
            let opened = r.clicked();
            ui::menu(&r, |ui| {
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    let mut by = all.clone();
                    by.sort_by(|&a, &b| bands[a].unwrap_or_default().freq.total_cmp(&bands[b].unwrap_or_default().freq));
                    for i in by {
                        let Some(b) = &bands[i] else { continue };
                        let gain = if b.kind.has_gain() { db(b.gain_db) } else { String::new() };
                        let r = ui::item(ui, true, self.sel >> i & 1 == 1, " ", &format!("{} {}", b.kind.name(), hz(b.freq)), &gain);
                        let at = r.rect.left_center() + Vec2::new(22.0, 0.0);
                        ui.painter().circle_filled(at, DOT, color(i).gamma_multiply(if b.on { 1.0 } else { 0.4 }));
                        ui.painter().text(at, Align2::CENTER_CENTER, (i + 1).to_string(), ui::semibold(12.0), ink(b, p));
                        if opened && i == self.lead {
                            ui.scroll_to_rect_animation(r.rect, Some(Align::Center), egui::style::ScrollAnimation::none());
                        }
                        if r.clicked() {
                            self.pick(i);
                            ui.close();
                        }
                    }
                });
            });
        }
        let free = all.len() < BANDS;
        let tip = if free { "A bell where there's the most room. It does nothing until you move it." } else { "All 24 bands are in use" };
        if Btn::new("Add band").icon(icon::ADD).subtle().icon_only(all.len() > words).enabled(free).tip(tip).show(ui).clicked() {
            self.add_between(bands);
        }
    }

    fn settings(&mut self, ui: &mut Ui, b: &mut Band, cx: &mut Cx, more: bool) {
        let (p, i) = (ui::pal(ui), self.lead);
        // How loud what it listens to is and where it starts to move.
        let heard = cx.m.eq_level_db[i].filter(|_| b.on && b.dynamic() && !b.spectral);
        let gain = (!b.kind.has_gain()).then_some(NO_GAIN);
        four(ui, KNOB_H, |ui, n| match n {
            0 => drop(knob(ui, ui::Slider::new("Frequency", &mut b.freq, F_LO, F_HI, 1.0, 1000.0, "Hz").log(), None, "Where it works: the middle of a bell, the corner of a cut or shelf")),
            1 => {
                let idle = (!b.kind.has_gain()).then_some("This shape has no gain");
                knob(ui, ui::Slider::new("Gain", &mut b.gain_db, -MOST, MOST, 0.1, 0.0, "dB"), idle, "How much it turns up or down");
            }
            2 => {
                let idle = width_idle(b);
                knob(ui, ui::Slider::new("Width", &mut b.q, 0.1, 40.0, 0.1, if b.kind == BandKind::Bell { 1.0 } else { 0.707 }, "").log().decimals(2), idle, "Q: higher is narrower. On a cut or shelf, over 0.71 adds a bump at the corner.");
            }
            _ => self.dynamic(ui, b, gain, more, cx.on),
        });
        let idle = still(b);
        four(ui, KNOB_H, |ui, n| match n {
            0 => drop(knob(ui, ui::Slider::new("Range", &mut b.dyn_db, -MOST, MOST, 0.1, 0.0, "dB"), gain, "How far the gain moves when it gets loud. Minus ducks, plus lifts, 0 keeps still. In the graph: the ring.")),
            1 => {
                let mut auto = heard.map_or(b.dyn_threshold_db, |h| h.1);
                let set = if b.dyn_auto { &mut auto } else { &mut b.dyn_threshold_db };
                let why = idle.or(b.dyn_auto.then_some(if heard.is_some() { "Where Auto threshold has it now. The dot is how loud the band's sound is." } else { "Auto threshold sets it. This is where it goes when you turn that off." }));
                let dial = knob(ui, ui::Slider::new("Threshold", set, -80.0, 0.0, 0.5, -30.0, "dB"), why, "The level of the band's sound from which it moves. The dot is how loud that is now: it moves the gain once it's past the mark.");
                if let Some((level, from)) = heard {
                    let level = ui::eased(ui, dial.id.with("level"), level.clamp(-80.0, 0.0), 0.05);
                    let at = Pos2::new(egui::lerp(dial.rect.left() + 10.0..=dial.rect.right() - 10.0, (level + 80.0) / 80.0), dial.rect.center().y);
                    ui.painter().circle(at, 4.0, if level > from { p.warn } else { p.text }, Stroke::new(1.5, p.control));
                }
            }
            2 => drop(knob(ui, ui::Slider::new("Attack", &mut b.dyn_attack_ms, 0.1, 500.0, 0.1, 5.0, "ms").log(), idle, "How fast it moves once the sound gets loud. Slower lets the start of a word through.")),
            _ => drop(knob(ui, ui::Slider::new("Release", &mut b.dyn_release_ms, 5.0, 2500.0, 1.0, 100.0, "ms").log(), idle, "How fast it comes back once it's quiet again. Slower sounds smoother.")),
        });
        if !more {
            return;
        }
        four(ui, KNOB_H, |ui, n| match n {
            0 => {
                if tick(ui, &mut b.dyn_auto, "Auto threshold", idle, "Follows how loud the band's sound usually is. Off: you set the level it starts at.") && !b.dyn_auto {
                    b.dyn_threshold_db = heard.map_or(b.dyn_threshold_db, |h| h.1.round());
                }
            }
            1 => drop(tick(ui, &mut b.spectral, "Spectral", idle, "Moves only the narrow bits of the band that stick out, such as a whistle or a harsh tone, and leaves the rest alone.")),
            2 => {
                let pieces = idle.or((!b.spectral).then_some("Only for a spectral band"));
                knob(ui, ui::Slider::new("Density", &mut b.density, 0.0, 1.0, 0.01, 0.5, "").percent(), pieces, "How narrow the bits it picks out are. More takes out single tones, less is broader and smoother.");
            }
            _ => {
                let btn = Btn::new("Hear what moves it").icon_only(ui.available_width() < 180.0).enabled(b.on && b.dynamic());
                cx.hold_as(ui, btn, "Hold to hear only what moves the dynamic bands", Listen::Fx(cx.id, Part::Detector));
            }
        });
        // What it listens to.
        let tied = idle.or(b.spectral.then_some("A spectral band always listens to its own range"));
        let had = (b.sc_lo, b.sc_hi);
        four(ui, KNOB_H, |ui, n| {
            let ends = tied.or((!b.sc_free).then_some("Turn on Other sounds first"));
            match n {
                0 => drop(tick(ui, &mut b.sc_free, "Other sounds", tied, "Off, it moves by the sound it covers itself. On, by what's between From and To (a side chain): the lows can duck when an S comes. The graph marks it along the bottom.")),
                1 => drop(knob(ui, ui::Slider::new("From", &mut b.sc_lo, 20.0, 16_000.0, 1.0, 20.0, "Hz").log(), ends, "The lowest frequency it listens to")),
                2 => drop(knob(ui, ui::Slider::new("To", &mut b.sc_hi, 30.0, 20_000.0, 1.0, 20_000.0, "Hz").log(), ends, "The highest frequency it listens to")),
                _ => {}
            }
        });
        if std::mem::take(&mut self.reveal) {
            ui.scroll_to_rect(ui.min_rect().expand(16.0), Some(Align::BOTTOM));
        }
        // The one that's turned pushes the other along.
        if b.sc_lo != had.0 {
            b.sc_hi = b.sc_hi.max(b.sc_lo * 1.2);
        } else if b.sc_hi != had.1 {
            b.sc_lo = b.sc_lo.min(b.sc_hi / 1.2);
        }
    }

    /// Whether the band moves with the sound, by how much right now, and the button for more about it.
    fn dynamic(&mut self, ui: &mut Ui, b: &mut Band, idle: Option<&str>, more: bool, live: bool) {
        const ABOUT: &str = "The gain moves when the sound in the band gets loud, by up to Range. The number is where it is now.";
        let (p, rect, small) = (ui::pal(ui), ui.max_rect(), ui.available_width() < 180.0);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
        right.spacing_mut().item_spacing.x = 4.0;
        right.add_enabled_ui(idle.is_none(), |ui| {
            let mut on = b.dynamic();
            let r = switch(ui, &mut on, "Dynamic", live).on_hover_text(ABOUT).on_disabled_hover_text(idle.unwrap_or("This effect is off"));
            if r.changed() {
                self.switch_dynamic(b);
            }
        });
        let btn = Btn::new("More").subtle().tip("What moves the band, and how finely");
        let btn = if small { btn.icon(if more { icon::CHEVRON_UP } else { icon::CHEVRON_DOWN }).icon_only(true) } else { btn.chevron().on(more) };
        if btn.show(&mut right).clicked() {
            self.more = !more;
            self.reveal = !more;
        }
        let text = rect.with_max_x(right.min_rect().left() - 4.0);
        ui.interact(text, ui.scope_id().with("dynamic"), Sense::hover()).on_hover_text(ABOUT);
        let ink = if ui.is_enabled() && idle.is_none() { p.text } else { p.text4 };
        ui::line_at(ui, text.with_max_y(rect.top() + 20.0), Align2::LEFT_CENTER, "Dynamic", FontId::proportional(14.0), ink);
        let now = if b.dynamic() { db(self.curves.moved[self.lead]) } else { "Off".into() };
        let ink = if ui.is_enabled() && idle.is_none() { p.text2 } else { p.text4 };
        ui::line_at(ui, text.with_min_y(rect.top() + 22.0), Align2::LEFT_CENTER, &now, FontId::proportional(12.0), ink);
    }
}

/// The settings of a band by name, for the search when none is picked.
const BAND_NAMES: [&str; 14] = [
    "Shape", "Slope", "Listen", "Frequency", "Gain", "Width", "Dynamic", "Range", "Attack", "Release", "Auto threshold", "Spectral", "Density", "Other sounds",
];

/// A switch in the card: only a tint while the whole EQ is off.
fn switch(ui: &mut Ui, on: &mut bool, name: &str, live: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(40.0, 20.0), Sense::click());
    ui::switch_in(ui, rect, resp, on, name, !live)
}

const SCALE: &str = "Every band's gain times this: the whole curve stronger or gentler. Right-click for 100%.";
const OUTPUT: &str = "The level after all the bands. Right-click for 0 dB.";

fn scale(ui: &mut Ui, t: &mut Tone) -> Response {
    let r = ui::Slider::new("Scale", &mut t.scale, 0.0, 2.0, 0.01, 1.0, "%").percent().width(82.0).number_box(ui);
    r.on_hover_text(SCALE)
}

fn output(ui: &mut Ui, t: &mut Tone) -> Response {
    let r = ui::Slider::new("Output", &mut t.output_db, -24.0, 24.0, 0.1, 0.0, "dB").decimals(1).width(100.0).number_box(ui);
    r.on_hover_text(OUTPUT)
}

/// Why the settings of its movement do nothing, if so.
fn still(b: &Band) -> Option<&'static str> {
    if !b.kind.has_gain() { Some(NO_GAIN) } else { (!b.dynamic()).then_some(DYNAMIC_FIRST) }
}

const HELP: [(&str, &str); 16] = [
    ("Double-click empty space", "Adds a band. Keep holding to drag it"),
    ("Right-click empty space", "Adds a bell"),
    ("Drag a dot", "Frequency and gain"),
    ("Drag the ring of a dynamic band", "How far it moves"),
    ("  with Shift", "Finer"),
    ("  with Alt or Ctrl", "One direction only"),
    ("Scroll on a dot", "Width"),
    ("  with Ctrl or Shift", "Range of a dynamic band"),
    ("Double-click a dot", "On or off"),
    ("Right-click a dot", "Shapes and more"),
    ("Ctrl+click, or drag a box", "Picks several"),
    ("Rest on a peak of the sound", "Marks the peaks. Drag one to get a band there"),
    ("Arrow keys", "Move the picked bands. Shift: finer"),
    ("Page Up, Page Down", "To the next band by frequency"),
    ("Delete", "Removes them"),
    ("Ctrl+Z, Ctrl+Y", "Undo and redo"),
];

/// How big a band's dot is.
const DOT: f32 = 10.0;

/// The number on it.
fn ink(b: &Band, pal: &ui::Palette) -> Color32 {
    if b.on { Color32::BLACK } else { pal.text }
}

/// A band in a few words.
fn about(b: &Band) -> String {
    let mut text = format!("{} · {}", b.kind.name(), hz(b.freq));
    if b.kind.has_gain() {
        text += &format!(" · {}", db(b.gain_db));
    }
    if width_idle(b).is_none() {
        text += &format!(" · Width {:.2}", b.q);
    }
    text
}

fn analyzer(ui: &mut Ui, s: &mut Spectrum) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
        let row = |ui: &mut Ui, label: &str, tip: &str, add: &mut dyn FnMut(&mut Ui)| {
            let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
            r.on_hover_text(tip);
            ui::line_at(ui, rect.with_max_x(rect.left() + 56.0), Align2::LEFT_CENTER, label, FontId::proportional(14.0), ui::pal(ui).text);
            frame::inside(ui, rect.with_min_x(rect.left() + 64.0), add);
        };
        row(ui, "Show", "Before the EQ is the thin line, after it the filled one", &mut |ui| {
            ui::choice_with(ui, &mut s.show, &[(Show::Before, "Before", ""), (Show::After, "After", ""), (Show::Both, "Both", ""), (Show::Off, "Off", "")], true);
        });
        row(ui, "Speed", "How fast it falls back. Slow is easier to read, fast shows more of what happens", &mut |ui| {
            ui::choice_with(ui, &mut s.speed, &[(Speed::Slow, "Slow", ""), (Speed::Medium, "Medium", ""), (Speed::Fast, "Fast", "")], true);
        });
        row(ui, "Detail", "Fine tells low tones apart, coarse follows quick sounds better", &mut |ui| {
            ui::choice_with(ui, &mut s.size, &[(2048, "Coarse", ""), (4096, "Medium", ""), (8192, "Fine", "")], true);
        });
        ui.add_space(4.0);
        let tilt = ui::Slider::new("Tilt", &mut s.tilt, 0.0, 6.0, 0.5, 4.5, "dB/oct");
        knob(ui, tilt, None, "Voices and music get weaker towards the top. Tilting the picture evens that out, so what sticks out is easier to see. The numbers on the left hold at 1 kHz.");
        ui::menu_line(ui);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui::check(ui, &mut s.freeze, "Freeze").on_hover_text("Holds the picture still");
        ui::check(ui, &mut s.hold, "Hold peaks").on_hover_text("Keeps the loudest of each frequency as a line. Off and on starts over.");
    });
}

const ICON: Vec2 = Vec2::new(28.0, 24.0);
const SHAPES_W: f32 = 10.0 * ICON.x + 9.0 * 2.0;

/// The ten shapes, drawn as what they do.
fn shapes(ui: &mut Ui, b: &mut Band) {
    let p = ui::pal(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for kind in BandKind::ALL {
            let (rect, r) = ui.allocate_exact_size(ICON, Sense::click());
            let on = b.kind == kind;
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, kind.name()));
            let fill = if on { p.accent } else if r.hovered() { p.control_hover } else { p.control };
            ui.painter().rect_filled(rect, 4.0, fill);
            shape_icon(ui, rect, kind, if on { p.on_accent } else { p.text });
            ui::focus_ring(ui, &r, 4.0);
            if r.on_hover_text(kind.name()).clicked() {
                (b.kind, b.slope) = (kind, fit(kind, b.slope));
            }
        }
    });
}

/// One of them, 18x14 in the middle of an [ICON].
fn shape_icon(ui: &Ui, rect: Rect, kind: BandKind, color: Color32) {
    static CURVES: OnceLock<[Vec<f32>; 10]> = OnceLock::new();
    let curves = CURVES.get_or_init(|| {
        let freqs: Vec<f32> = (0..=26).map(|i| 1000.0 * 2f32.powf(i as f32 / 4.0 - 3.25)).collect();
        BandKind::ALL.map(|kind| {
            let gain = if kind == BandKind::FlatTilt { 15.0 } else { 9.0 };
            dsp::band_response(&Band { slope: 24, ..Band::new(kind, 1000.0, if kind == BandKind::Bell { 1.2 } else { 0.9 }, gain) }, &freqs)
        })
    });
    let ink = Stroke::new(1.5, color);
    let area = rect.shrink2(Vec2::splat(5.0));
    let painter = ui.painter().with_clip_rect(area.expand(1.0).intersect(ui.clip_rect()));
    // Its shapes with a gain stand on the bottom line, the others hang from the top one.
    let (lo, hi) = match kind {
        BandKind::Bell | BandKind::LowShelf | BandKind::HighShelf => (-1.0, 9.5),
        BandKind::Tilt | BandKind::FlatTilt => (-9.5, 9.5),
        _ => (-24.0, 1.0),
    };
    if kind == BandKind::AllPass {
        painter.circle_stroke(area.center(), 5.0, ink);
        painter.line_segment([area.center() + Vec2::new(-4.5, 6.5), area.center() + Vec2::new(4.5, -6.5)], ink);
    } else if let Some(curve) = BandKind::ALL.iter().position(|k| *k == kind).map(|i| &curves[i]) {
        let at = |(i, g): (usize, &f32)| Pos2::new(area.left() + area.width() * i as f32 / 26.0, area.bottom() - area.height() * (g - lo) / (hi - lo));
        painter.add(Shape::line(curve.iter().enumerate().map(at).collect(), ink));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Page, Saved, dsp::Params, shot::Shot};

    /// The window on the EQ's page, with nothing to say above it.
    fn open(mut saved: Saved, clip: Vec<f32>, size: [usize; 2]) -> Shot {
        (saved.devices.input, saved.devices.output) = ("Microphone".into(), "CABLE Input".into());
        let eq = saved.params.rack.iter().flatten().find(|s| matches!(s.fx, crate::dsp::Fx::Eq(_))).expect("an EQ in the rack").id;
        let mut s = Shot::new(saved, clip, size, true);
        s.app.goto(Page::Fx(eq));
        s
    }

    fn shot(bands: &[Option<Band>], clip: Vec<f32>, size: [usize; 2]) -> Shot {
        let mut s = open(Saved { params: Params::default().with_bands(bands), ..Default::default() }, clip, size);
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

    /// The middle of a button that's only an icon. The header may have the same one.
    fn glyph(s: &Shot, icon: &str) -> String {
        let page = s.page();
        let all = s.texts().filter(|t| t.0 == icon && page.contains_rect(t.1));
        let p = all.max_by(|a, b| a.1.top().total_cmp(&b.1.top())).unwrap_or_else(|| panic!("no {icon:?} in view")).1.center();
        format!("{},{}", p.x, p.y)
    }

    /// Opens the page's "..." menu.
    fn whole_menu(s: &mut Shot) {
        s.act(&format!("wait 0.5; click {}; wait 0.4", glyph(s, icon::MORE)));
    }

    /// A band's button in the card. Its number is on its dot in the graph too.
    fn chip(s: &Shot, band: usize) -> Option<Rect> {
        let (name, graph) = ((band + 1).to_string(), map(s).rect);
        s.texts().find(|t| t.0 == name && t.1.top() > graph.bottom() + UNDER).map(|t| t.1)
    }

    /// Clicks a slider in the card, this far right of the start of its name.
    fn slide(s: &mut Shot, name: &str, x: f32) {
        let p = s.find(name).unwrap_or_else(|| panic!("no {name} in view")).left_center() + Vec2::new(x, 24.0);
        s.act(&format!("wait 0.5; click {},{}", p.x, p.y));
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
            let mut s = open(Saved { params: loaded(), ..Default::default() }, dsp::tests::read_wav("tests/fixtures/pink.wav"), size);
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
        // Beside the bands it changes nothing, and the graph stays where it is.
        let was = bands(&s);
        s.act(&format!("scroll {} -2; wait 0.5", at(&s, 5000.0, 9.0)));
        assert_eq!(bands(&s), was);
        assert_eq!(map(&s).rect, rect);
        // Where not everything fits, only what's under the graph scrolls.
        let mut s = shot(&[band(-4.0)], silence(), [720, 520]);
        s.app.eq_ui.more = true;
        s.run(0.2, vec![]);
        let (rect, name) = (map(&s).rect, s.find("Frequency").unwrap());
        assert!(s.find("Other sounds").is_none(), "it all fits, there's nothing to scroll");
        s.act(&format!("scroll {},{} -10; wait 0.5", name.center().x, name.center().y));
        assert_eq!((map(&s).rect, bands(&s)), (rect, vec![band(-4.0).unwrap()]));
        assert!(s.find("Other sounds").is_some());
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

    /// What's written about the pointer keeps out of its way.
    #[test]
    fn the_readout_is_in_the_corner_the_pointer_is_not_in() {
        let mut s = shot(&[Some(Band::new(BandKind::Bell, 100.0, 1.0, 9.0))], silence(), [720, 520]);
        for (freq, right) in [(100.0, true), (8000.0, false)] {
            s.act(&format!("move {}; wait 0.2", at(&s, freq, 9.0)));
            let (_, says) = s.texts().find(|t| t.0.contains("\ncurve ")).expect("nothing written");
            let rect = map(&s).rect;
            assert!(if right { says.left() > rect.center().x } else { says.right() < rect.center().x }, "{freq}: {says:?} in {rect:?}");
        }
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
        let mut s = open(Saved { params, ..Default::default() }, silence(), [1320, 820]);
        s.run(0.2, vec![]);
        // A right click on nothing adds a bell, there's no menu to answer.
        s.act(&format!("rclick {}", at(&s, 5000.0, -5.0)));
        assert!(bands(&s).len() == 3 && bands(&s)[2].kind == BandKind::Bell, "{:?}", bands(&s));
        // Another shape, with the first two in a box.
        s.act(&format!("wait 0.5; drag {} {}", at(&s, 100.0, 8.0), at(&s, 2000.0, -2.0)));
        assert_eq!(s.app.eq_ui.sel, 0b011);
        click(&mut s, "Bell");
        click(&mut s, "Notch");
        let kinds = |s: &Shot| bands(s).iter().map(|b| b.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&s), [BandKind::Notch, BandKind::Notch, BandKind::Bell]);
        let whole = |s: &mut Shot| *s.app.saved.params.tone_mut().unwrap();
        let was = whole(&mut s);
        for button in ["Copy all bands", "Remove all bands", "Paste"] {
            whole_menu(&mut s);
            click(&mut s, button);
            assert_eq!(whole(&mut s) == was, button != "Remove all bands", "{button}: {:?}", bands(&s));
            assert!(s.find("Copy all bands").is_none(), "{button} leaves the menu open");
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
        s.act(&format!("click {}", glyph(&s, icon::UNDO)));
        assert_eq!(bands(&s), moved);
        s.act(&format!("wait 0.5; click {}", glyph(&s, icon::REDO)));
        assert!(bands(&s).is_empty());
        s.act(&format!("wait 0.5; click {}", glyph(&s, icon::UNDO)));
        whole_menu(&mut s);
        click(&mut s, "Remove all bands");
        s.act(&format!("click {}", glyph(&s, icon::REDO)));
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
        s.app.eq_ui.more = true;
        s.run(0.3, vec![]);
        let id = s.app.eq_ui.id;
        // The last two are in the "..." menu.
        for (button, part) in [("Listen", Part::Band(0)), ("Hear what moves it", Part::Detector), ("Hear what it removes", Part::Removed), ("Hear what moves the bands", Part::Detector)] {
            if button == "Hear what it removes" {
                whole_menu(&mut s);
            }
            let p = middle(&s, button);
            s.act(&format!("press {p}; wait 0.1"));
            assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Fx(id, part), "{button}");
            // Longer than a click can be.
            s.act("wait 1.5");
            assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Fx(id, part), "{button}, still held");
            s.act(&format!("release {p}; wait 0.1"));
            assert_eq!(s.app.shared.lock().unwrap().listen, Listen::Off, "{button}");
        }
    }

    /// Each slider in the card moves its own setting of the picked band, and nothing else.
    #[test]
    fn the_card_sets_the_picked_band() {
        let bell = |f| Band { dyn_db: -4.0, dyn_auto: false, ..Band::new(BandKind::Bell, f, 1.0, 0.0) };
        let mut s = shot(&[Some(bell(200.0)), Some(bell(1000.0))], silence(), [1320, 820]);
        s.app.eq_ui.pick(1);
        s.app.eq_ui.more = true;
        s.run(0.2, vec![]);
        type Read = fn(&Band) -> f32;
        let sliders: [(&str, Read); 7] = [
            ("Frequency", |b| b.freq),
            ("Gain", |b| b.gain_db),
            ("Width", |b| b.q),
            ("Range", |b| b.dyn_db),
            ("Threshold", |b| b.dyn_threshold_db),
            ("Attack", |b| b.dyn_attack_ms),
            ("Release", |b| b.dyn_release_ms),
        ];
        let fields = |b: &Band| ron::to_string(b).unwrap().split(',').map(String::from).collect::<Vec<_>>();
        for (name, value) in sliders {
            let was = bands(&s);
            slide(&mut s, name, 50.0);
            let low = value(&bands(&s)[1]);
            slide(&mut s, name, 170.0);
            let now = bands(&s);
            assert!(value(&now[1]) > low, "{name}: {low}, then {}", value(&now[1]));
            let changed = fields(&now[1]).iter().zip(fields(&was[1])).filter(|(a, b)| *a != b).count();
            assert!(changed == 1 && now[0] == was[0], "{name}: {now:?}, before {was:?}");
        }
        // The menus, the switches and the check boxes.
        let b = |s: &Shot| bands(s)[1];
        click(&mut s, "Bell");
        click(&mut s, "High shelf");
        assert_eq!((b(&s).kind, b(&s).slope), (BandKind::HighShelf, 12));
        click(&mut s, "12 dB/oct");
        click(&mut s, "24 dB/oct");
        assert_eq!(b(&s).slope, 24);
        assert!(!b(&s).spectral && !b(&s).sc_free);
        click(&mut s, "Other sounds");
        assert!(b(&s).sc_free);
        slide(&mut s, "From", 100.0);
        slide(&mut s, "To", 60.0);
        // The one that's turned pushes the other along.
        assert!(b(&s).sc_hi < 2000.0 && near(b(&s).sc_lo, b(&s).sc_hi / 1.2, 1.0), "{:?}", b(&s));
        click(&mut s, "Spectral");
        assert!(b(&s).spectral);
        slide(&mut s, "Density", 170.0);
        assert!(b(&s).density > 0.7);
        click(&mut s, "Auto threshold");
        assert!(b(&s).dyn_auto);
        let (right, dynamic, range) = (map(&s).rect.right() + BESIDE - 40.0, s.find("Dynamic").unwrap().center().y + 10.0, b(&s).dyn_db);
        for want in [0.0, range] {
            s.act(&format!("wait 0.5; click {right},{dynamic}"));
            assert_eq!(b(&s).dyn_db, want, "Dynamic");
        }
        let top = chip(&s, 0).unwrap().center().y;
        s.act(&format!("wait 0.5; click {right},{top}"));
        assert!(!b(&s).on);
        click(&mut s, "More");
        assert!(!s.app.eq_ui.more && s.find("Spectral").is_none());
        s.act(&format!("wait 0.5; click {}", glyph(&s, icon::DELETE)));
        assert_eq!(bands(&s).len(), 1);
    }

    #[test]
    fn the_row_of_bands_picks_switches_and_adds() {
        let bell = |f| Some(Band::new(BandKind::Bell, f, 1.0, 3.0));
        let mut s = shot(&[bell(3000.0), bell(200.0), bell(1000.0)], silence(), [1320, 820]);
        let on = |s: &Shot, i| chip(s, i).map(|r| format!("{},{}", r.center().x, r.center().y)).unwrap();
        s.act(&format!("click {}", on(&s, 1)));
        assert_eq!((s.app.eq_ui.sel, s.app.eq_ui.lead), (0b010, 1));
        s.act(&format!("wait 0.5; hold ctrl; click {}; hold none", on(&s, 2)));
        assert_eq!((s.app.eq_ui.sel, s.app.eq_ui.lead), (0b110, 2));
        s.act(&format!("wait 0.5; dclick {}", on(&s, 0)));
        assert!(!bands(&s)[0].on && bands(&s)[1].on && s.app.eq_ui.sel == 0b001);
        // By frequency, and round again.
        for (key, lead) in [("PageDown", 1), ("PageDown", 2), ("PageDown", 0), ("PageUp", 2)] {
            s.act(&format!("key {key}"));
            assert_eq!(s.app.eq_ui.lead, lead, "{key}");
        }
        s.act(&format!("wait 0.5; rclick {}; wait 0.2", on(&s, 1)));
        click(&mut s, "Gain to 0");
        assert_eq!(bands(&s).iter().map(|b| b.gain_db).collect::<Vec<_>>(), [3.0, 0.0, 3.0]);
        click(&mut s, "Add band");
        let b = bands(&s);
        assert!(b.len() == 4 && b[3].kind == BandKind::Bell && b[3].gain_db == 0.0 && s.app.eq_ui.sel == 0b1000, "{b:?}");
        assert!(b[..3].iter().all(|o| (o.freq / b[3].freq).log2().abs() > 1.0), "{b:?}");
    }

    /// However many there are, the picked one is in the row, and the row ends before the buttons.
    #[test]
    fn every_band_fits_in_at_every_size() {
        for size in [[1320, 820], [1000, 700], [720, 520]] {
            let mut s = open(Saved { params: loaded(), ..Default::default() }, silence(), size);
            for i in 0..BANDS {
                s.app.eq_ui.pick(i);
                s.run(0.1, vec![]);
                let at = chip(&s, i).unwrap_or_else(|| panic!("band {i} at {size:?}"));
                let all = s.find("All 24").unwrap();
                let shape = s.texts().find(|t| t.0 == bands(&s)[i].kind.name() && t.1.top() > map(&s).rect.bottom()).unwrap().1;
                assert!(at.right() < all.left() && all.right() < shape.left() - 60.0, "{size:?}: {at:?} {all:?} {shape:?}");
            }
            // The list opens at the picked one.
            click(&mut s, "All 24");
            let (kind, f) = (bands(&s)[BANDS - 1].kind, bands(&s)[BANDS - 1].freq);
            let last = format!("{} {}", kind.name(), hz(f));
            assert!(s.find(&last).is_some() && s.find("High shelf 38 Hz").is_none(), "{size:?}");
            s.act("key Escape; wait 0.3");
            s.app.eq_ui.pick(1);
            s.run(0.1, vec![]);
            click(&mut s, "All 24");
            click(&mut s, "High shelf 38 Hz");
            assert_eq!(s.app.eq_ui.lead, 2);
        }
    }

    /// The graph has the room, and the settings are all in view where the window isn't small.
    #[test]
    fn the_graph_takes_the_room() {
        for (size, more, high) in [([1320, 820], false, 380.0), ([1320, 820], true, 280.0), ([1000, 700], false, 260.0), ([720, 520], false, 115.0)] {
            let mut s = shot(&[Some(Band::new(BandKind::Bell, 1000.0, 1.0, 3.0))], silence(), size);
            s.app.eq_ui.more = more;
            s.run(0.2, vec![]);
            let rect = map(&s).rect;
            assert!(rect.height() >= high, "{size:?}: {rect:?}");
            for name in ["Release", "Other sounds"].into_iter().take(1 + more as usize) {
                assert!(s.find(name).is_some_and(|r| s.page().contains_rect(r)), "{size:?}: {name}");
            }
            // Nothing is left to scroll.
            let was = s.find("Release");
            s.act(&format!("move {}; scroll {0} -3; wait 0.3", middle(&s, "Dynamic")));
            assert_eq!(s.find("Release"), was, "{size:?}, more: {more}");
            // Finding a match leaves it where it is.
            if !more {
                click(&mut s, "Match");
                assert!(s.app.eq_ui.matching.is_some() && s.find("Choose a WAV").is_some());
                assert_eq!(map(&s).rect, rect, "{size:?}");
                click(&mut s, "Cancel");
                assert!(s.app.eq_ui.matching.is_none());
            }
        }
        // Where the card is too high for the window, "More" shows what it opened.
        let mut s = shot(&[Some(Band::new(BandKind::Bell, 1000.0, 1.0, 3.0))], silence(), [720, 520]);
        let at = s.find("Dynamic").unwrap().left_center() + Vec2::new(75.0, 10.0);
        s.act(&format!("click {},{}; wait 0.6", at.x, at.y));
        assert!(s.app.eq_ui.more);
        assert!(s.find("Other sounds").is_some_and(|r| s.page().contains_rect(r)));
    }

    #[test]
    fn the_toolbar_sets_the_picture_and_the_whole() {
        let mut s = shot(&[Some(Band::new(BandKind::Bell, 1000.0, 1.0, 5.0))], silence(), [1320, 820]);
        let was = bands(&s);
        click(&mut s, "Analyzer");
        click(&mut s, "Fast");
        click(&mut s, "Freeze");
        assert!(s.app.eq_ui.spectrum.speed == Speed::Fast && s.app.eq_ui.spectrum.freeze);
        s.act("key Escape; wait 0.3");
        // It never spans less than the bands need.
        for (pick, spans) in [("±30 dB", 30.0), ("±3 dB", 6.0), ("±12 dB", 12.0)] {
            let now = format!("±{:.0} dB", s.app.eq_ui.range);
            click(&mut s, &now);
            click(&mut s, pick);
            assert_eq!(s.app.eq_ui.range, spans, "{pick}");
        }
        let whole = |s: &mut Shot| *s.app.saved.params.tone_mut().unwrap();
        for (now, typed) in [("100%", "50"), ("0.0 dB", "-3")] {
            let p = s.texts().filter(|t| t.0 == now).min_by(|a, b| (a.1.top() - 147.0).abs().total_cmp(&(b.1.top() - 147.0).abs())).unwrap().1.center();
            s.act(&format!("click {},{}; type {typed}; key Enter", p.x, p.y));
        }
        click(&mut s, "Auto gain");
        assert_eq!((whole(&mut s).scale, whole(&mut s).output_db, whole(&mut s).auto_gain), (0.5, -3.0, true));
        assert_eq!(bands(&s), was);
        whole_menu(&mut s);
        click(&mut s, "Warm");
        assert_eq!(whole(&mut s).character, Character::Warm);
        // A small window has the three in the "..." menu.
        let mut s = shot(&[], silence(), [720, 520]);
        assert!(s.find("Auto gain").is_none());
        whole_menu(&mut s);
        assert!(s.find("Scale").is_some() && s.find("Output").is_some());
        click(&mut s, "Auto gain");
        assert!(whole(&mut s).auto_gain);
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
            let mut s = open(Saved { params: p.clone(), ..Default::default() }, x.clone(), [1320, 820]);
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
        let mut s = open(Saved { params, ..Default::default() }, dsp::tests::read_wav("tests/fixtures/tone_1k.wav"), [1320, 820]);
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
        let mut s = open(Saved { params, ..Default::default() }, dsp::tests::read_wav(pink), [1320, 820]);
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
        let mut s = open(Saved { params, ..Default::default() }, clip, [1320, 820]);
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
