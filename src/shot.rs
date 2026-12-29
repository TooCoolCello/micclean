//! The window without a window, for tests: the app is laid out and painted into a picture by a
//! small rasterizer, with a recording playing through the real chain, so its meters and graphs
//! show something. Nothing opens on the screen and no audio device is touched.
//!
//! `MC_PNG=out.png MC_SET=settings.ron cargo test --release screenshot -- --ignored`
//! MC_SET   a Params file, as render_wav reads (default: the built-in settings)
//! MC_WAV   what plays (default: the pink noise fixture); MC_AT = seconds of it (default 6)
//! MC_PAGE  overview (default), mic, echo, noise, gate, level, fx0 to fx7 (the rack's places),
//!          limiter, output, tools, testmic, learn, scope, setup, settings, tray for the tray's
//!          own little window, or update for the window that offers one; easy for Easy view, and
//!          first1, first2 or first3 for its first steps
//! MC_STATE what [Shot::state] does once the recording has played, ' ' between several: "muted tuned"
//! MC_SIZE  1320x820 (Easy view 440x690), in points; MC_SCALE=1.5 paints that many pixels per point
//! MC_LIGHT=1 for the light theme; MC_ACCENT=blue, graphite or windows; MC_HEAR=clean or raw turns Hear myself on,
//!          or one of the other states of [Shot::hear]; MC_NOTE is what it has to say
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
    /// In pixels.
    size: [usize; 2],
    /// Pixels per point.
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
    pub chain: dsp::Chain,
    clip: Vec<f32>,
    frame: usize,
    start: Instant,
    /// Paint the tray's window instead of the main one.
    pub tray: bool,
    /// The keys a script holds down.
    mods: Modifiers,
    prims: Vec<egui::ClippedPrimitive>,
    /// How long App::ui and turning what it drew into triangles took, per frame, in ms.
    pub ms: Vec<[f32; 2]>,
    /// The texts in view and where, for the mouse to aim at.
    texts: Vec<(String, Rect)>,
    /// What the window was told: sizes, places, to close.
    pub sent: Vec<ViewportCommand>,
}

impl Shot {
    pub fn new(saved: Saved, clip: Vec<f32>, size: [usize; 2], dark: bool) -> Self {
        let ctx = egui::Context::default();
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), false);
        app.saved = saved;
        app.saved.setup_done = true;
        app.saved.theme = if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light };
        app.page = Page::Overview;
        // Under one name everywhere, and nothing of this PC's in the pictures.
        app.inputs = vec!["Microphone".into()];
        app.outputs = vec!["CABLE Input".into(), "Headphones".into()];
        let canvas = Canvas { size, scale: 1.0, textures: HashMap::new(), pixels: Vec::new() };
        let mut chain = dsp::Chain::default();
        chain.scope = Some(app.shared.lock().unwrap().scope.clone());
        // Silence until a recording plays, as live_meters() says without audio.
        (chain.meters.in_db, chain.meters.out_db) = (-120.0, -120.0);
        Self { app, ctx, canvas, chain, clip, frame: 0, start: Instant::now(), tray: false, mods: Modifiers::NONE, prims: Vec::new(), ms: Vec::new(), texts: Vec::new(), sent: Vec::new() }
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
            if self.clip.is_empty() {
                self.frame += 3; // time passes without sound too, or nothing scrolls or fades
            }
            let now = self.start + Duration::from_millis(self.frame as u64 * 10);
            let mut sh = self.app.shared.lock().unwrap();
            sh.meters = self.chain.meters.clone();
            if !self.clip.is_empty() {
                sh.stats.look(&self.chain.meters, &self.app.saved.params, 0.0, now);
            }
            drop(sh);
            // The part of logic() that isn't about devices, updates or the tray.
            self.app.sync(0.5);
            self.app.meters = self.chain.meters.clone();
            self.app.watch(1.0);
            self.app.agc_hist.push(self.app.meters.agc_db, now);
            self.app.pitch_hist.push((self.app.meters.pitch_hz.unwrap_or(f32::NAN), self.app.meters.gate_open), now);
            let scale = self.canvas.scale;
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::from(self.canvas.size.map(|v| v as f32 / scale)))),
                time: Some(self.frame as f64 / 100.0),
                events: std::mem::take(&mut events),
                ..Default::default()
            };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(scale);
            let mut frame = eframe::Frame::_new_kittest();
            let mut ui_ms = 0.0;
            let out = self.ctx.clone().run_ui(input, |ui| {
                let t = Instant::now();
                if self.tray {
                    ui.ctx().set_theme(self.app.saved.theme);
                    // The main window eases them.
                    (self.app.meter_in_smooth, self.app.meter_out_smooth) = (self.app.meters.in_db, self.app.meters.out_db);
                    self.app.tray_flyout(ui, &self.app.meters.clone());
                } else {
                    eframe::App::ui(&mut self.app, ui, &mut frame);
                }
                ui_ms = t.elapsed().as_secs_f32() * 1000.0;
            });
            self.texts.clear();
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape
                    && s.clip_rect.contains_rect(t.visual_bounding_rect())
                {
                    // The galley's text is the whole one, also when it was cut to fit.
                    let cut = if t.galley.elided { "…" } else { "" };
                    self.texts.push((format!("{}{cut}", t.galley.text()), t.visual_bounding_rect()));
                }
            }
            self.sent.extend(out.viewport_output.get(&egui::ViewportId::ROOT).iter().flat_map(|v| v.commands.iter().cloned()));
            let t = Instant::now();
            self.prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
            self.ms.push([ui_ms, t.elapsed().as_secs_f32() * 1000.0]);
            self.canvas.upload(out.textures_delta);
        }
    }

    /// Puts the app in a state Easy view shows, by a short name.
    pub fn state(&mut self, name: &str) {
        let a = &mut self.app;
        let level = |a: &App, db| (a.shared.lock().unwrap().stats.voiced, a.shared.lock().unwrap().stats.out_peak) = (500, db);
        match name {
            "muted" => a.saved.muted = true,
            "nomic" => a.saved.devices.input.clear(),
            "gone" => a.inputs.clear(),
            "nocable" => a.saved.devices.output.clear(),
            "output_gone" => a.saved.devices.output = "Voicemeeter Input".into(),
            "stopped" => a.needs_restart = true,
            "miccable" => {
                a.inputs.push("CABLE Output".into());
                a.saved.devices.input = "CABLE Output".into();
            }
            // The first steps: from the second on you said what you listen on, the last has the cable.
            "first1" | "first2" | "first3" => {
                (a.first_start, a.saved.auto_update, a.saved.setup_done, a.listen_picked) = (true, cfg!(windows), false, name != "first1");
                if name == "first2" {
                    a.outputs.retain(|n| !os::cable::is_send(n));
                    a.saved.devices.output.clear();
                }
            }
            "bypass" => a.saved.params.bypass = true,
            "recording" => a.shared.lock().unwrap().record_progress = Some(0.4),
            "clip" => a.clip = Some(vec![0.0; 100]),
            "playing" => (a.clip, a.plays_cleaned, a.rendering) = (Some(vec![0.0; 100]), true, Some(std::thread::spawn(Vec::new))),
            "asks" => (a.smart_undo, a.ask_save) = (Some(Params::default()), true),
            "default_saved" => frame::save_preset(&mut a.saved, MY_DEFAULT, true),
            "default_left" => {
                frame::save_preset(&mut a.saved, MY_DEFAULT, true);
                a.saved.params.output_gain_db -= 3.0;
            }
            "tuned" => (a.smart_report, a.smart_undo, a.saved.smart) = (vec!["Gate".into()], Some(Params::default()), Some(Params::default())),
            "tuned_before" => a.saved.smart = Some(Params::default()),
            "tuning_failed" => (a.smart_report, a.smart_undo) = (vec!["Too quiet".into()], None),
            "pc_into_cable" => a.default_is_cable = true,
            "hears_itself" => (a.saved.devices.monitor, a.saved.devices.echo_ref) = (Some("Headphones".into()), Some("Headphones".into())),
            "good" => level(a, -12.0),
            "low" => level(a, -26.0),
            "loud" => level(a, -2.0),
            // Nothing from the mic, for longer than a pause.
            "silent" => {
                self.clip.clear();
                (self.chain.meters.in_db, self.chain.meters.out_db) = (-120.0, -120.0);
                (a.raw_hold, a.heard) = (-120.0, Instant::now() - Duration::from_secs(60));
            }
            // Smart setup's room part: quiet, someone talks, a TV never stops, the mic gives nothing.
            "tuning" | "voice" | "tv" | "deaf" => {
                a.start_smart();
                let c = a.calib.as_mut().unwrap();
                (c.part, c.room) = (0.4, vec![(smart::tests::quiet(-70.0)[0], SEC / 30, true); 30]);
                match name {
                    "voice" => c.vain = SEC,
                    "tv" => c.vain = 8 * SEC,
                    "deaf" => c.alive -= Duration::from_secs(8),
                    _ => {}
                }
            }
            // Its reading part, at the word in the name: "read20", "read0" with nothing heard for a
            // while, "stuck20" with no new word, "faint20" with too quiet a voice.
            _ if ["read", "stuck", "faint"].iter().any(|n| name.starts_with(n)) => {
                a.start_smart();
                let word = name.trim_start_matches(char::is_alphabetic).parse().unwrap();
                let c = a.calib.as_mut().unwrap();
                c.start_reading(false);
                c.fake.0 = Some(word);
                let past = Duration::from_secs(9);
                match name.trim_end_matches(char::is_numeric) {
                    "read" if word == 0 => c.voice -= past,
                    "read" => {}
                    "stuck" => (c.talk, c.moved) = (vec![smart::tests::take(-26.0, -20.0, -40.0); ENOUGH], c.moved - past),
                    _ => (c.talk, c.vain, c.moved) = (vec![smart::tests::take(-26.0, -20.0, -40.0); LEAST], 10 * SEC, c.moved - past),
                }
            }
            _ => panic!("no such state: {name}"),
        }
    }

    /// Turns Hear myself on, in a state by a short name.
    pub fn hear(&mut self, name: &str) {
        use hear::{Channels, Fast, Goes, Hear, Hearing, Way, Went};
        let a = &mut self.app;
        let d = &mut a.saved.devices;
        d.monitor = Some("Headphones".into());
        let driver = |picks| Way::Driver { id: "{1}".into(), name: "Interface USB ASIO Driver".into(), picks, size: None };
        let fast = |way, went| Some(Fast { mic: d.input.clone(), channel: d.input_channel, out: "Headphones".into(), way, went });
        let by_driver = Some(Goes::Driver { name: "Interface USB ASIO Driver".into(), size: 64, rate: 48000 });
        let windows = |step, fixed| Some(Goes::Windows { step, fixed });
        let names = |what: &str, n| (1..=n).map(|i| format!("{what} {i}")).collect();
        let has = Channels { ins: names("Analogue", 4), outs: names("Output", 4), sizes: vec![32, 64, 128, 256] };
        // The way kept, how it goes, how late, an offer, a note, the driver's channels.
        let (fast, goes, delay, offer, note, channels) = match name {
            "clean" => (None, windows(10.0, false), 36.0, None, None, None),
            "raw" => (None, windows(2.7, false), 3.4, None, None, None),
            "offer" => (None, windows(10.0, false), 24.0, Some(driver(None)), None, None),
            "offer_steps" => (None, windows(10.0, false), 24.0, Some(Way::Steps), None, None),
            "trying" => (fast(driver(None), Went::Trying), by_driver, 9.0, None, None, None),
            "well" => (fast(driver(None), Went::Well { blip: false }), by_driver, 9.0, None, None, None),
            "blip" => (fast(driver(None), Went::Well { blip: true }), by_driver, 9.0, None, None, None),
            "failed" => (fast(driver(None), Went::Badly("Your mic had gaps 12 seconds after it started.".into())), windows(10.0, false), 24.0, None, None, None),
            "waits" => (fast(driver(None), Went::Well { blip: false }), windows(10.0, false), 24.0, None, Some("Another program is using your interface's driver.".into()), None),
            "steps" => (None, windows(10.0, true), 24.0, None, None, None),
            "apart" => (None, windows(10.0, false), 24.0, None, Some("Your mic and headphones are on different devices.".into()), None),
            "hand" => (fast(driver(Some([1, 2, 3])), Went::Well { blip: false }), by_driver, 9.0, None, None, Some(("{1}".into(), Ok(has)))),
            "refused" => (fast(driver(Some([1, 2, 3])), Went::Well { blip: false }), by_driver, 9.0, None, None, Some(("{1}".into(), Err("The driver didn't start.".into())))),
            _ => panic!("no such state of Hear myself: {name}"),
        };
        a.hearing = Hearing { delay: Some(delay), note, goes, offer, channels };
        a.saved.hear = Hear { raw: name != "clean", fast, ..Default::default() };
    }

    /// Where the first text that starts or (after an icon) ends with this is, on the page if it's
    /// there. Texts cut off by the page don't count.
    pub fn find(&self, text: &str) -> Option<Rect> {
        let page = self.page();
        let hits = || self.texts.iter().filter(|t| t.0.starts_with(text) || t.0.ends_with(text));
        hits().find(|t| page.contains(t.1.center())).or_else(|| hits().next()).map(|t| t.1)
    }

    /// Where the page is: right of the list, between the title bar and the live bar.
    pub fn page(&self) -> Rect {
        crate::frame::page_rect(self.ctx.content_rect(), self.app.saved.list_folded)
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

    /// Paints `scale` pixels per point from now on. The window keeps its size in points.
    fn zoom(&mut self, scale: f32) {
        self.canvas.size = self.canvas.size.map(|v| (v as f32 * scale / self.canvas.scale).round() as usize);
        self.canvas.scale = scale;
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
    let mut page = var("MC_PAGE").unwrap_or("overview".into());
    let first = page.starts_with("first").then(|| std::mem::replace(&mut page, "easy".into()));
    let easy = page == "easy";
    let size = var("MC_SIZE").unwrap_or(if easy { "440x690" } else { "1320x820" }.into());
    let (w, h) = size.split_once('x').expect("MC_SIZE=1320x820");
    let clip = dsp::tests::read_wav(&var("MC_WAV").unwrap_or("tests/fixtures/pink.wav".into()));
    let devices = Devices { input: "Microphone".into(), output: "CABLE Input".into(), ..Default::default() };
    let saved = Saved { params, devices, ..Default::default() };
    let mut s = Shot::new(saved, clip, [w.parse().unwrap(), h.parse().unwrap()], var("MC_LIGHT").is_none());
    s.app.saved.accent_color = match var("MC_ACCENT").as_deref() {
        None | Some("mint") => ui::Accent::Mint,
        Some("blue") => ui::Accent::Blue,
        Some("windows") => ui::Accent::Windows,
        Some("graphite") => ui::Accent::Graphite,
        Some(a) => panic!("no such accent: {a}"),
    };
    var("MC_HEAR").iter().for_each(|name| s.hear(name));
    s.app.hearing.note = var("MC_NOTE").or(s.app.hearing.note.take());
    s.zoom(var("MC_SCALE").map_or(1.0, |s| s.parse().unwrap()));
    s.app.saved.easy = easy;
    if easy {
        page = "overview".into();
    }
    if page == "update" {
        s.app.updater.set(update::State::Available(update::Release::sample("9.9.9")));
        s.app.update_prompt = true;
        page = "overview".into();
    }
    s.tray = page == "tray";
    if s.tray {
        s.canvas.size = [tray::SIZE.x, tray::SIZE.y].map(|v| (v * s.canvas.scale) as usize);
    } else {
        s.app.page = page_named(&page, &s.app.saved.params);
    }
    s.run(var("MC_AT").map_or(6.0, |s| s.parse().unwrap()), vec![]);
    first.iter().for_each(|name| s.state(name));
    var("MC_STATE").unwrap_or_default().split_whitespace().for_each(|name| s.state(name));
    s.act(&var("MC_DO").unwrap_or_default());
    std::thread::sleep(Duration::from_millis(250)); // the app's own slides go by the clock
    s.run(0.1, vec![]);
    if let Some(f) = var("MC_RON") {
        std::fs::write(f, ron::ser::to_string_pretty(&s.app.saved.params, Default::default()).unwrap()).unwrap();
    }
    s.save(&var("MC_PNG").expect("MC_PNG=where to write"));
}

/// The page MC_PAGE names.
fn page_named(name: &str, p: &Params) -> Page {
    if let Some(place) = name.strip_prefix("fx") {
        let place: usize = place.parse().expect("fx0 to fx7");
        return Page::Fx(p.rack[place].expect("nothing at that place of the rack").id);
    }
    *PAGES.iter().find(|p| format!("{p:?}").to_lowercase() == name).unwrap_or_else(|| panic!("no such page: {name}"))
}

/// Every page but the effects'.
pub const PAGES: [Page; 14] = [
    Page::Overview,
    Page::Mic,
    Page::Echo,
    Page::Noise,
    Page::Gate,
    Page::Level,
    Page::Limiter,
    Page::Output,
    Page::Tools,
    Page::TestMic,
    Page::Learn,
    Page::Scope,
    Page::Setup,
    Page::Settings,
];

/// An effect of every kind but plugins, for the tests that go through all pages.
pub fn full_rack() -> Params {
    let mut p = Params::default();
    for (i, kind) in FxKind::ALL.into_iter().enumerate() {
        p.rack[i] = Some(dsp::Slot { id: 100 + i as u32, on: i % 2 == 0, fx: kind.new() });
    }
    p
}

/// Every page lays out at the smallest, the usual and a large window, in both themes: its name is
/// there and no text lies on another.
#[test]
fn every_page_paints_at_every_size() {
    for size in [[720, 520], [1320, 820], [2200, 1300]] {
        for dark in [true, false] {
            let mut s = Shot::new(Saved { params: full_rack(), ..Default::default() }, Vec::new(), size, dark);
            let effects = s.app.saved.params.rack.iter().flatten().map(|f| Page::Fx(f.id));
            for page in PAGES.into_iter().chain(effects.collect::<Vec<_>>()) {
                s.app.goto(page);
                s.run(0.1, vec![]);
                assert!(!s.prims.is_empty(), "nothing painted");
                assert_eq!(s.app.page, page);
                // Overview's title is how your mic is doing.
                let title = match page {
                    Page::Overview => s.app.headline(&s.app.meters).0.to_string(),
                    Page::Mic | Page::Output => page.node(&s.app.saved.params).unwrap().title().to_string(),
                    _ => s.app.page_name(page),
                };
                let on_page = s.page();
                assert!(s.texts().any(|(t, r)| *t == title && on_page.contains_rect(*r)), "{page:?} doesn't show its name at {size:?}");
                let texts: Vec<_> = s.texts().filter(|(t, _)| !t.trim().is_empty()).collect();
                for (i, (a, at)) in texts.iter().enumerate() {
                    let over = texts[i + 1..].iter().find(|(_, other)| other.shrink(1.0).intersects(at.shrink(1.0)));
                    assert!(over.is_none(), "{page:?} at {size:?}: {a:?} lies on {over:?}");
                }
            }
        }
    }
}

/// Picking a row in the list shows it's picked, and that's all: no text in there moves, grows,
/// shrinks or changes.
#[test]
fn picking_a_row_moves_no_text_in_the_list() {
    let mut s = Shot::new(Saved { params: full_rack(), ..Default::default() }, Vec::new(), [1320, 820], true);
    s.run(1.0, vec![]);
    let list = |s: &Shot| -> Vec<(String, Rect)> { s.texts().filter(|(_, r)| r.right() < 320.0 && r.top() > 48.0 && r.bottom() < 756.0).cloned().collect() };
    let (before, rows) = (list(&s), s.app.saved.params.rack.iter().flatten().map(|f| Page::Fx(f.id)).collect::<Vec<_>>());
    let fixed = [Page::Mic, Page::Echo, Page::Noise, Page::Gate, Page::Level, Page::Limiter, Page::Output, Page::Tools, Page::Settings, Page::Overview];
    for page in fixed.into_iter().chain(rows) {
        let name = s.app.page_name(page);
        let at = before.iter().find(|t| t.0 == name).unwrap_or_else(|| panic!("no row for {name}")).1.center();
        s.act(&format!("click {},{}; wait 0.4", at.x, at.y));
        assert_eq!(s.app.page, page, "a click on {name}");
        assert_eq!(list(&s), before, "after picking {name}");
    }
}
