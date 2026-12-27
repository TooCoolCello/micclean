//! The window without a window, for tests: the app is laid out and painted into a picture by a
//! small rasterizer, with a recording playing through the real chain, so its meters and graphs
//! show something. Nothing opens on the screen and no audio device is touched.
//!
//! `MC_PNG=out.png MC_SET=settings.ron cargo test --release screenshot -- --ignored`
//! MC_SET   a Params file, as render_wav reads (default: the built-in settings)
//! MC_WAV   what plays (default: the pink noise fixture); MC_AT = seconds of it (default 6)
//! MC_TAB   input, cleanup, effects (default), protect, output or settings
//! MC_STEP  which step of the list is open, from 0
//! MC_SIZE  1320x820; MC_LIGHT=1 for the light theme; MC_HEAR=1 turns Hear myself on
//! MC_DO    mouse and keys once the recording has played, in window points, ';' between them:
//!          "move 700,400; click 700,400; rclick 700,400; dclick 700,400; drag 700,400 760,350;
//!          press 700,400; release 700,400; scroll 700,400 -3; key Escape; type 1200; wait 0.5"
//!          (press leaves the button down, for the hold buttons; scroll is in notches; "hold ctrl",
//!          "hold shift+alt" and so on keep those keys down until "hold none")
//! MC_RON   writes the settings as the clicks left them, to check what a click did

use super::*;
use eframe::egui::epaint::{ImageData, Primitive, textures::TexturesDelta};
use egui::{Color32, Event, Modifiers, MouseWheelUnit, PointerButton, TextureId, TouchPhase, Vec2};
use std::collections::HashMap;

/// A texture as the GPU would hold it: size, then premultiplied pixels.
type Texture = ([usize; 2], Vec<Color32>);

struct Canvas {
    size: [usize; 2],
    scale: f32,
    textures: HashMap<TextureId, Texture>,
    pixels: Vec<[f32; 3]>,
}

impl Canvas {
    fn upload(&mut self, mut delta: TexturesDelta) {
        for (id, images) in std::mem::take(&mut delta.set) {
            for d in images {
                let ImageData::Color(img) = d.image;
                let Some([x0, y0]) = d.pos else {
                    self.textures.insert(id, (img.size, img.pixels.clone()));
                    continue;
                };
                let (size, px) = self.textures.get_mut(&id).unwrap();
                for (y, row) in img.pixels.chunks_exact(img.size[0]).enumerate() {
                    let at = (y0 + y) * size[0] + x0;
                    px[at..at + row.len()].copy_from_slice(row);
                }
            }
        }
    }

    fn paint(&mut self, prims: &[egui::ClippedPrimitive]) {
        self.pixels = vec![[0.0; 3]; self.size[0] * self.size[1]];
        for p in prims {
            let Primitive::Mesh(m) = &p.primitive else { continue };
            let Some(tex) = self.textures.get(&m.texture_id) else { continue };
            let s = self.scale;
            let clip = [p.clip_rect.min.x, p.clip_rect.min.y, p.clip_rect.max.x, p.clip_rect.max.y].map(|v| (v * s).round().max(0.0));
            let clip = [clip[0], clip[1], clip[2].min(self.size[0] as f32), clip[3].min(self.size[1] as f32)];
            for t in m.indices.chunks_exact(3) {
                let v = [0, 1, 2].map(|i| m.vertices[t[i] as usize]);
                triangle(&mut self.pixels, self.size[0], clip, s, v, tex);
            }
        }
    }

    fn save(&self, path: &str) {
        let f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut e = png::Encoder::new(f, self.size[0] as u32, self.size[1] as u32);
        e.set_color(png::ColorType::Rgb);
        let bytes: Vec<u8> = self.pixels.iter().flatten().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8).collect();
        e.write_header().unwrap().write_image_data(&bytes).unwrap();
    }
}

/// One triangle: pixel centres inside it, colour times texture, blended as egui's shader does.
fn triangle(out: &mut [[f32; 3]], width: usize, clip: [f32; 4], s: f32, mut v: [egui::epaint::Vertex; 3], tex: &Texture) {
    let edge = |a: Pos2, b: Pos2, p: Pos2| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
    v.iter_mut().for_each(|v| v.pos = Pos2::new(v.pos.x * s, v.pos.y * s));
    let mut area = edge(v[0].pos, v[1].pos, v[2].pos);
    if area < 0.0 {
        v.swap(1, 2);
        area = -area;
    }
    if area < 1e-6 {
        return;
    }
    let (xs, ys) = (v.map(|v| v.pos.x), v.map(|v| v.pos.y));
    let lo = |a: [f32; 3], c: f32| a.into_iter().fold(f32::MAX, f32::min).max(c).floor() as usize;
    let hi = |a: [f32; 3], c: f32| a.into_iter().fold(f32::MIN, f32::max).min(c).ceil().max(0.0) as usize;
    let rgba = v.map(|v| v.color.to_array().map(|c| f32::from(c) / 255.0));
    for y in lo(ys, clip[1])..hi(ys, clip[3]) {
        for x in lo(xs, clip[0])..hi(xs, clip[2]) {
            let p = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
            let mut w = [0.0; 3];
            let inside = (0..3).all(|i| {
                let (a, b) = (v[(i + 1) % 3].pos, v[(i + 2) % 3].pos);
                w[i] = edge(a, b, p) / area;
                // A pixel right on an edge two triangles share is painted by one of them.
                w[i] > 0.0 || (w[i] == 0.0 && (b.y < a.y || (b.y == a.y && b.x > a.x)))
            });
            if !inside {
                continue;
            }
            let mix = |f: &dyn Fn(usize) -> f32| w[0] * f(0) + w[1] * f(1) + w[2] * f(2);
            let t = sample(tex, mix(&|i| v[i].uv.x), mix(&|i| v[i].uv.y));
            let c: [f32; 4] = std::array::from_fn(|k| mix(&|i| rgba[i][k]) * t[k]);
            let d = &mut out[y * width + x];
            *d = std::array::from_fn(|k| c[k] + d[k] * (1.0 - c[3]));
        }
    }
}

/// The texture at (u, v), blended from its four nearest texels.
fn sample(([w, h], px): &Texture, u: f32, v: f32) -> [f32; 4] {
    let (x, y) = (u * *w as f32 - 0.5, v * *h as f32 - 0.5);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let at = |dx: f32, dy: f32| {
        let c = |v: f32, n: usize| v.clamp(0.0, n as f32 - 1.0) as usize;
        px[c(y.floor() + dy, *h) * w + c(x.floor() + dx, *w)].to_array()
    };
    let (a, b, c, d) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0));
    std::array::from_fn(|k| {
        let top = f32::from(a[k]) * (1.0 - fx) + f32::from(b[k]) * fx;
        let bottom = f32::from(c[k]) * (1.0 - fx) + f32::from(d[k]) * fx;
        (top * (1.0 - fy) + bottom * fy) / 255.0
    })
}

/// The app, the recording playing through it, and the picture of its window.
pub struct Shot {
    pub app: App,
    pub ctx: egui::Context,
    canvas: Canvas,
    chain: dsp::Chain,
    clip: Vec<f32>,
    frame: usize,
    start: Instant,
    /// The keys a script holds down.
    mods: Modifiers,
    prims: Vec<egui::ClippedPrimitive>,
    /// How long App::ui and turning what it drew into triangles took, per frame, in ms.
    pub ms: Vec<[f32; 2]>,
    /// The texts in view and where, for the mouse to aim at.
    texts: Vec<(String, Rect)>,
}

impl Shot {
    pub fn new(saved: Saved, clip: Vec<f32>, size: [usize; 2], dark: bool) -> Self {
        let ctx = egui::Context::default();
        ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
        app.saved = saved;
        app.saved.setup_done = true;
        (app.tab, app.prev_tab, app.tool) = (Tab::Effects, Tab::Effects, None);
        // Under one name everywhere, and nothing of this PC's in the pictures.
        app.inputs = vec!["Microphone".into()];
        app.outputs = vec!["CABLE Input".into(), "Headphones".into()];
        let canvas = Canvas { size, scale: 1.0, textures: HashMap::new(), pixels: Vec::new() };
        let mut chain = dsp::Chain::default();
        chain.scope = Some(app.shared.lock().unwrap().scope.clone());
        Self { app, ctx, canvas, chain, clip, frame: 0, start: Instant::now(), mods: Modifiers::NONE, prims: Vec::new(), ms: Vec::new(), texts: Vec::new() }
    }

    /// `secs` of the recording and the frames painted meanwhile, the first with `events`.
    pub fn run(&mut self, secs: f32, mut events: Vec<Event>) {
        let mut out = vec![0.0; dsp::FRAME];
        for _ in 0..(secs * 30.0).ceil().max(1.0) as usize {
            for _ in 0..if self.clip.is_empty() { 0 } else { 3 } {
                let at = self.frame * dsp::FRAME % (self.clip.len() - dsp::FRAME + 1);
                out.copy_from_slice(&self.clip[at..at + dsp::FRAME]);
                let sh = self.app.shared.lock().unwrap();
                (self.chain.viz, self.chain.listen, self.chain.watch) = (sh.viz, sh.listen, sh.watch);
                let (params, profiles) = (sh.params.clone(), sh.profiles.clone());
                drop(sh);
                self.chain.process(&params, &profiles, &mut out);
                self.frame += 1;
            }
            self.app.shared.lock().unwrap().meters = self.chain.meters.clone();
            // The part of logic() that isn't about devices, updates or the tray.
            self.app.sync(0.5);
            self.app.meters = self.chain.meters.clone();
            let now = self.start + Duration::from_millis(self.frame as u64 * 10);
            self.app.agc_hist.push(self.app.meters.agc_db, now);
            self.app.pitch_hist.push((self.app.meters.pitch_hz.unwrap_or(f32::NAN), self.app.meters.gate_open), now);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(self.canvas.size[0] as f32, self.canvas.size[1] as f32))),
                time: Some(self.frame as f64 / 100.0),
                events: std::mem::take(&mut events),
                ..Default::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let mut ui_ms = 0.0;
            let out = self.ctx.clone().run_ui(input, |ui| {
                let t = Instant::now();
                eframe::App::ui(&mut self.app, ui, &mut frame);
                ui_ms = t.elapsed().as_secs_f32() * 1000.0;
            });
            self.texts.clear();
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape
                    && s.clip_rect.contains_rect(t.visual_bounding_rect())
                {
                    self.texts.push((t.galley.text().into(), t.visual_bounding_rect()));
                }
            }
            let t = Instant::now();
            self.prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
            self.ms.push([ui_ms, t.elapsed().as_secs_f32() * 1000.0]);
            self.canvas.upload(out.textures_delta);
        }
    }

    /// Where the first text that starts or (after an icon) ends with this is. Texts cut off by
    /// the page don't count.
    pub fn find(&self, text: &str) -> Option<Rect> {
        self.texts.iter().find(|t| t.0.starts_with(text) || t.0.ends_with(text)).map(|t| t.1)
    }

    /// Every text in view and where.
    pub fn texts(&self) -> impl Iterator<Item = &(String, Rect)> {
        self.texts.iter()
    }

    /// The mouse and keyboard script described at the top.
    pub fn act(&mut self, script: &str) {
        let at = |s: &str| {
            let (x, y) = s.split_once(',').expect("x,y");
            Pos2::new(x.trim().parse().unwrap(), y.trim().parse().unwrap())
        };
        for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let modifiers = self.mods;
            let button = |pos, button, pressed| Event::PointerButton { pos, button, pressed, modifiers };
            let w: Vec<&str> = step.split_whitespace().collect();
            let click = |b, n: usize| -> Vec<Vec<Event>> { (0..n).flat_map(|_| [vec![button(at(w[1]), b, true)], vec![button(at(w[1]), b, false)]]).collect() };
            let mut frames = match w[0] {
                "move" => vec![],
                "click" => click(PointerButton::Primary, 1),
                "dclick" => click(PointerButton::Primary, 2),
                "rclick" => click(PointerButton::Secondary, 1),
                "press" => vec![vec![button(at(w[1]), PointerButton::Primary, true)]],
                "release" => vec![vec![button(at(w[1]), PointerButton::Primary, false)]],
                "drag" => {
                    let (a, b) = (at(w[1]), at(w[2]));
                    let mut f = vec![vec![button(a, PointerButton::Primary, true)]];
                    f.extend((1..=8).map(|i| vec![Event::PointerMoved(a.lerp(b, i as f32 / 8.0))]));
                    f.push(vec![button(b, PointerButton::Primary, false)]);
                    f
                }
                "scroll" => vec![vec![Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta: Vec2::new(0.0, w[2].parse().unwrap()),
                    phase: TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers,
                }]],
                "key" => {
                    let key = egui::Key::from_name(w[1]).expect("a key name");
                    let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
                    vec![vec![ev(true)], vec![ev(false)]]
                }
                "type" => vec![vec![Event::Text(step["type".len()..].trim().into())]],
                "hold" => {
                    let has = |k: &str| w[1].contains(k);
                    self.mods = Modifiers { alt: has("alt"), ctrl: has("ctrl"), shift: has("shift"), mac_cmd: false, command: has("ctrl") };
                    vec![vec![Event::ModifiersChanged(self.mods)]]
                }
                "wait" => {
                    self.run(w[1].parse().unwrap(), vec![]);
                    continue;
                }
                other => panic!("no such step: {other}"),
            };
            if w.len() > 1 && w[1].contains(',') {
                // The pointer arrives a frame before anything is pressed, as a hand's does.
                frames.insert(0, vec![Event::PointerMoved(at(w[1]))]);
            }
            for f in frames {
                self.run(0.0, f);
            }
            self.run(0.1, vec![]);
        }
    }

    pub fn save(&mut self, path: &str) {
        self.canvas.paint(&self.prims);
        self.canvas.save(path);
    }
}

#[test]
#[ignore = "writes a picture: see the top of shot.rs"]
fn screenshot() {
    let var = |k: &str| std::env::var(k).ok();
    let params = var("MC_SET").map_or_else(Params::default, |f| ron::from_str(&std::fs::read_to_string(f).unwrap()).unwrap());
    let size = var("MC_SIZE").unwrap_or("1320x820".into());
    let (w, h) = size.split_once('x').expect("MC_SIZE=1320x820");
    let clip = dsp::tests::read_wav(&var("MC_WAV").unwrap_or("tests/fixtures/pink.wav".into()));
    let mut devices = Devices { input: "Microphone".into(), output: "CABLE Input".into(), ..Default::default() };
    devices.monitor = var("MC_HEAR").map(|_| "Headphones".into());
    let saved = Saved { params, devices, ..Default::default() };
    let mut s = Shot::new(saved, clip, [w.parse().unwrap(), h.parse().unwrap()], var("MC_LIGHT").is_none());
    s.app.tab = match var("MC_TAB").as_deref() {
        None | Some("effects") => Tab::Effects,
        Some("input") => Tab::Input,
        Some("cleanup") => Tab::CleanUp,
        Some("protect") => Tab::Protect,
        Some("output") => Tab::Output,
        Some("settings") => Tab::Settings,
        Some(t) => panic!("no such tab: {t}"),
    };
    let step = var("MC_STEP").map_or(0, |s| s.parse().unwrap());
    (s.app.sel_cleanup, s.app.sel_effect) = (step, step);
    s.run(var("MC_AT").map_or(6.0, |s| s.parse().unwrap()), vec![]);
    s.act(&var("MC_DO").unwrap_or_default());
    std::thread::sleep(Duration::from_millis(250)); // the app's own slides go by the clock
    s.run(0.1, vec![]);
    if let Some(f) = var("MC_RON") {
        std::fs::write(f, ron::ser::to_string_pretty(&s.app.saved.params, Default::default()).unwrap()).unwrap();
    }
    s.save(&var("MC_PNG").expect("MC_PNG=where to write"));
}

/// Every page and step lays out at the smallest, usual and a large window, in both themes.
#[test]
fn every_page_paints_at_every_size() {
    for (size, dark) in [([720, 520], true), ([1320, 820], false), ([2200, 1300], true)] {
        let mut s = Shot::new(Saved::default(), Vec::new(), size, dark);
        for tab in [Tab::Input, Tab::CleanUp, Tab::Effects, Tab::Protect, Tab::Output, Tab::Settings] {
            s.app.tab = tab;
            for step in 0..5 {
                (s.app.sel_cleanup, s.app.sel_effect) = (step, step);
                s.run(0.1, vec![]);
                assert!(!s.prims.is_empty(), "nothing painted");
            }
        }
    }
}
