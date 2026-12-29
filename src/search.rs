//! Find a setting: the table of everything that can be found, and its box in the title bar.

use crate::dsp::FxKind;
use crate::frame::{Fit, Page};
use crate::ui::{self, icon};
use crate::{App, os};
use eframe::egui::{self, Key, Modifiers, Pos2, Rect, Ui};

/// Where an entry leads.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Where {
    At(Page),
    /// The first effect of this kind. It isn't found while the list has none.
    Fx(FxKind),
    /// The list on the left, whatever the page.
    List,
}

/// Everything to find: per page the names its controls carry (see [ui::spot]) and other words
/// people look for them with. A page itself is the entry without a name.
const TABLE: &[(Where, &[(&str, &str)])] = &[
    (Where::At(Page::Overview), &[("", "home status start sounds good problem level peak delay latency processor cpu"), ("Smart setup", "automatic wizard tune calibrate set up my voice read aloud text room noise quiet words"), ("Set up Discord or OBS", "steps help voice app stream krisp")]),
    (Where::At(Page::Mic), &[
        ("", "microphone input device mic audio interface"),
        ("Your microphone", "input device choose interface usb"),
        ("Input gain", "volume louder quiet boost microphone preamp"),
        ("Input to use", "left right both stereo channel jack"),
    ]),
    (Where::At(Page::Echo), &[
        ("", "aec speakers acoustic echo canceller"),
        ("What plays on your speakers", "sound to cancel reference device loopback delay"),
        ("When to use it", "headphones open closed leak"),
    ]),
    (Where::At(Page::Noise), &[
        ("", "denoise suppression background fan keyboard hiss rnnoise deepfilternet"),
        ("Strength", "amount suppression denoise"),
        ("At most", "limit room watery most"),
        ("Keep notes", "singing whisper held notes music"),
        ("Between words", "strict pauses silence"),
        ("Rumble", "band low frequency desk"),
        ("Lows", "band bass hum"),
        ("Mids", "band"),
        ("Presence", "band"),
        ("Hiss", "band high treble"),
        ("Engine", "model cpu processor"),
        ("DeepFilterNet", "engine model dfn"),
        ("RNNoise", "engine model light"),
        ("Find my level by itself", "automatic engine loudness"),
        ("Hears you", "engine level gain"),
        ("Hear what it takes away", "listen removed noise"),
        ("Learned sounds", "teach mute keyboard chair profile"),
        ("Learn a sound", "teach mute keyboard chair noise"),
    ]),
    (Where::At(Page::Gate), &[
        ("", "mute between words noise gate expander"),
        ("Goes by", "voice level loudness mode"),
        ("Threshold", "level opens sensitivity"),
        ("Closes lower by", "hysteresis"),
        ("Floor", "range reduction"),
        ("Ratio", "expander steep"),
        ("Attack", "fast opens speed ms"),
        ("Hold", "stays open ms"),
        ("Release", "closes speed ms"),
        ("Knee", "soft"),
        ("Look ahead", "lookahead delay latency ms"),
        ("Voice confidence", "detection vad"),
        ("Low cut", "side chain filter rumble"),
        ("High cut", "side chain filter hiss"),
        ("Hear what's muted", "listen removed"),
        ("Hear what it goes by", "listen side chain filter"),
        ("Looseness", "learned sounds match"),
        ("Singing detector", "pitch note"),
    ]),
    (Where::At(Page::Level), &[
        ("", "agc even out volume automatic gain loudness leveler"),
        ("Target", "level loudness lufs"),
        ("Tolerance", "range"),
        ("Max boost", "gain louder most"),
        ("Max cut", "quieter most"),
        ("Speed", "fast slow"),
        ("Measure like the ear", "loudness lufs k weighting"),
        ("What it did", "history past graph gain 30 seconds"),
        ("Natural", "quick start preset"),
        ("Steady", "quick start preset"),
        ("Ride", "quick start preset"),
        ("Strong", "quick start preset"),
    ]),
    (Where::Fx(FxKind::Eq), &[
        ("", "equalizer tone bass treble band bell shelf curve parametric"),
        ("Analyzer", "spectrum show speed detail resolution tilt freeze hold peaks before after"),
        ("Graph range", "zoom db"),
        ("Match", "recording reference tone wav"),
        ("Undo", "back"),
        ("Redo", "again"),
        ("Mouse and keys", "help shortcuts gestures"),
        ("Scale", "stronger gentler amount"),
        ("Output", "volume level gain"),
        ("Auto gain", "loudness automatic"),
        ("Copy all bands", ""),
        ("Paste", "bands"),
        ("Remove all bands", "clear reset flat"),
        ("Hear what it removes", "listen difference delta"),
        ("Hear what moves the bands", "listen side chain detector"),
        ("Character", "clean subtle warm transformer tubes"),
        ("Add band", "new"),
        ("Shape", "bell shelf cut notch tilt pass type"),
        ("Slope", "steep db oct"),
        ("Listen", "solo band"),
        ("Frequency", "band where hz pitch"),
        ("Gain", "band boost cut louder quieter"),
        ("Width", "band q bandwidth narrow wide"),
        ("Dynamic", "band moves loud duck"),
        ("Range", "dynamic band how far"),
        ("Attack", "dynamic band speed ms"),
        ("Release", "dynamic band speed ms"),
        ("Auto threshold", "dynamic band automatic"),
        ("Spectral", "resonance whistle harsh"),
        ("Density", "spectral"),
        ("Other sounds", "side chain from to"),
    ]),
    (Where::Fx(FxKind::Air), &[
        ("", "exciter top end brighter high shelf"),
        ("Air", "amount lift"),
        ("Shimmer", "overtones harmonics exciter"),
        ("Frequency", "where"),
        ("S guard", "esser sibilance duck"),
        ("Hear what's added", "listen overtones"),
        ("Hear the top end", "listen highs"),
    ]),
    (Where::Fx(FxKind::Deess), &[
        ("", "deesser soften s sounds sibilance esses sharp"),
        ("Go by my voice", "relative fixed"),
        ("Shelf", "highs above from"),
        ("Band", "between from and to"),
        ("Wide", "whole voice"),
        ("Threshold", "level"),
        ("Range", "most cut depth"),
        ("Ratio", "firm"),
        ("From", "frequency low"),
        ("To", "frequency high"),
        ("Attack", "speed ms"),
        ("Release", "speed ms"),
        ("Look ahead", "lookahead delay latency ms"),
        ("Hear S sounds", "listen sibilance"),
        ("Hear what's cut", "listen removed"),
    ]),
    (Where::Fx(FxKind::Warmth), &[
        ("", "saturation harmonics tube tape distortion"),
        ("Tube", "type harmonics"),
        ("Tape", "type harmonics"),
        ("Iron", "type transformer harmonics"),
        ("Soft", "type gentle harmonics"),
        ("Hard", "type edge clip harmonics"),
        ("Drive", "amount saturation"),
        ("Even", "harmonics octave"),
        ("From", "frequency low driven"),
        ("To", "frequency high driven"),
        ("Smooth", "oversampling delay"),
        ("Follow my level", "loud quiet"),
        ("Keep my level", "volume makeup"),
        ("Tone", "darker brighter"),
        ("Level", "volume harmonics"),
        ("Hear what's driven", "listen"),
        ("Hear what's added", "listen harmonics"),
    ]),
    (Where::Fx(FxKind::Comp), &[
        ("", "tame loud parts dynamics even punch"),
        ("Quick start", "preset style radio singing gentle parallel"),
        ("Threshold", "level"),
        ("Ratio", "firm"),
        ("Knee", "soft hard"),
        ("Range", "most cut"),
        ("Attack", "fast speed ms"),
        ("Release", "speed ms"),
        ("Hold", "ms"),
        ("Look ahead", "lookahead delay latency ms"),
        ("Auto release", "automatic"),
        ("Lift", "upward quiet"),
        ("Make-up", "makeup gain volume louder"),
        ("Mix", "parallel dry wet"),
        ("Auto gain", "makeup automatic"),
        ("Character", "tube warm color transformer"),
        ("Hear what's cut", "listen removed"),
        ("Hear what it goes by", "listen side chain filter"),
        ("What it listens to", "side chain filter spectrum"),
        ("Average", "rms peak"),
        ("Low cut", "side chain filter"),
        ("High cut", "side chain filter"),
        ("Bell frequency", "side chain filter"),
        ("Bell gain", "side chain filter"),
        ("Bell width", "side chain filter q"),
    ]),
    (Where::At(Page::Limiter), &[
        ("", "clip guard clipping peaks distortion"),
        ("Ceiling", "maximum peak"),
        ("Soft", "knee clip"),
        ("Release", "speed ms"),
        ("Auto release", "automatic"),
        ("Look ahead", "lookahead delay latency ms"),
        ("True peak", "between samples oversampling"),
    ]),
    (Where::At(Page::Output), &[
        ("", "device virtual cable vb-cable send"),
        ("Send to", "output device virtual cable vb-cable"),
        ("Loudness for others", "volume output gain louder quieter"),
        ("Hear myself", "monitor sidetone headphones listen"),
        ("Raw or cleaned", "direct instant processed hear myself sidetone latency delay"),
        ("Your volume", "hear myself sidetone headphones louder quieter"),
        ("Delay", "latency lag instant hear myself ms"),
        ("Set it up by hand", "driver asio buffer size samples steps channel input output raw faster way windows"),
        ("Test tone", "beep check sound"),
        ("Keep my voice out of screen shares", "exclusive discord stream"),
        ("Set up Discord or OBS", "voice app microphone krisp steps help"),
    ]),
    (Where::At(Page::Tools), &[
        ("", "help extras"),
        ("Presets", "save load delete name profile f5 manage"),
        ("Restart audio", "stuck frozen no sound device reconnect refresh f12"),
    ]),
    (Where::At(Page::TestMic), &[("", "record playback try hear"), ("Hear the difference", "record play original cleaned before after")]),
    (Where::At(Page::Learn), &[("", "teach profile noise voice"), ("Learn a noise", "teach mute dog click sound"), ("Learn your voice", "teach profile speaker"), ("Looseness", "how close a match strict")]),
    (Where::At(Page::Scope), &[("", "spectrum meters pitch analyzer levels"), ("Pitch", "note singing tuner"), ("Bypass", "off compare original everything")]),
    (Where::At(Page::Setup), &[("", "first start wizard steps begin"), ("Headphones or speakers", "echo")]),
    (Where::At(Page::Settings), &[
        ("", "options preferences"),
        ("Theme", "dark light mode look appearance windows"),
        ("Accent color", "colour mint blue graphite windows look"),
        ("Easy view", "simple small basic window beginner mode"),
        (os::AUTOSTART, "autostart boot login sign in launch startup"),
        ("When I close the window", "tray minimize quit exit"),
        ("Updates", "tacet version check new download"),
        ("Look for updates once a day", "automatic check"),
        ("Tell me when one is ready", "update popup window notify"),
        ("Install updates automatically", "auto update"),
        ("Backups", "settings restore export import save folder"),
        ("Plugin folders", "vst vst3 clap scan search refresh"),
        ("Reset all settings", "default factory clear"),
        ("Licenses", "open source third party about"),
        ("Open log file", "error crash debug"),
    ]),
    (Where::List, &[("Add an effect", "plugin vst eq equalizer air deesser de-esser warmth saturation compressor new plus")]),
];

/// One answer: where it is, with what that place is called.
#[derive(Clone)]
struct Hit {
    at: Option<Page>,
    title: String,
    /// The control to flash, "" for the page itself.
    control: &'static str,
    place: String,
    icon: &'static str,
}

#[derive(Default)]
pub struct Find {
    /// Ctrl+F was pressed.
    pub focus: bool,
    text: String,
    /// Its answers show.
    pub open: bool,
    picked: usize,
    hits: Vec<Hit>,
}

/// Most answers that show.
const MOST: usize = 8;

/// The box and its answers.
impl App {
    pub fn find_box(&mut self, ui: &mut Ui, rect: Rect) {
        let find = &mut self.find;
        if find.open {
            let (up, down) = ui.input_mut(|i| (i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp), i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown)));
            find.picked = (find.picked + down).saturating_sub(up).min(find.hits.len().saturating_sub(1));
        }
        let resp = crate::frame::inside(ui, rect, |ui| ui::text_box(ui, &mut find.text, "Find a setting", rect.width()));
        let glass = Pos2::new(rect.right() - 18.0, rect.center().y);
        ui.painter().text(glass, egui::Align2::CENTER_CENTER, icon::SEARCH, ui::icon_font(14.0), ui::pal(ui).text2);
        if std::mem::take(&mut find.focus) {
            resp.request_focus();
        }
        let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        if resp.changed() || resp.gained_focus() {
            find.open = !find.text.trim().is_empty();
        }
        if resp.changed() {
            let hits = self.find_hits(&self.find.text);
            (self.find.hits, self.find.picked) = (hits, 0);
        }
        let find = &mut self.find;
        let mut chosen = (resp.lost_focus() && enter && find.open).then_some(find.picked);
        if escape && (find.open || resp.lost_focus()) {
            (find.open, find.text) = (false, String::new());
        }
        if !find.open && !resp.has_focus() {
            resp.on_hover_text(format!("Any setting, by its name or what it does ({}+F)", os::CMD));
        } else if find.open {
            // Under the whole box, not only its text.
            let mut under = resp.clone();
            (under.rect, under.interact_rect) = (rect, rect);
            let shown = ui::suggestions(&under, 332.0, |ui| {
                for (i, hit) in find.hits.iter().enumerate() {
                    if ui.push_id(i, |ui| ui::item(ui, true, i == find.picked, hit.icon, &hit.title, &hit.place)).inner.clicked() {
                        chosen = Some(i);
                    }
                }
                if find.hits.is_empty() {
                    egui::Frame::new().inner_margin(12).show(ui, |ui| ui::caption(ui, "Nothing has that name. Try another word."));
                }
            });
            find.open = !(resp.clicked_elsewhere() && shown.is_none_or(|r| r.clicked_elsewhere()));
        }
        if let Some(hit) = chosen.and_then(|i| self.find.hits.get(i).cloned()) {
            (self.find.open, self.find.text) = (false, String::new());
            self.open_hit(ui.ctx(), &hit);
        }
    }

    fn open_hit(&mut self, ctx: &egui::Context, hit: &Hit) {
        match hit.at {
            Some(page) => self.goto(page),
            None => self.list_over = Fit::new(ctx.content_rect().size(), self.saved.list_folded).rail,
        }
        if !hit.control.is_empty() {
            ui::flash(ctx, hit.control);
        }
    }

    /// Everything there is to find just now.
    fn findable(&self) -> impl Iterator<Item = (Hit, &'static str)> {
        let p = &self.saved.params;
        TABLE.iter().filter_map(move |&(at, entries)| {
            let page = match at {
                Where::At(page) => Some(page),
                Where::Fx(kind) => Some(Page::Fx(p.first(kind)?.id)),
                Where::List => None,
            };
            let node = page.and_then(|page| page.node(p));
            let place = match (page, node) {
                (_, Some(n)) => n.name(p, &self.saved.plugins),
                (Some(page), _) => self.page_name(page),
                _ => String::new(),
            };
            let icon = page.map_or(icon::ADD, |page| self.page_icon(page));
            Some(entries.iter().filter(|e| self.offers(e.0)).map(move |&(control, words)| {
                let (title, place) = if control.is_empty() { (place.clone(), String::new()) } else { (control.into(), place.clone()) };
                (Hit { at: page, title, control, place, icon }, words)
            }))
        }).flatten()
    }

    /// Whether a setting is there on this system and with these devices.
    fn offers(&self, control: &str) -> bool {
        match control {
            "Keep my voice out of screen shares" => crate::audio::can_be_exclusive(&self.saved.devices.output),
            "Input to use" => self.in_channels > 1,
            "Set it up by hand" => cfg!(windows),
            "Plugin folders" => crate::plugins::SUPPORTED,
            "Install updates automatically" => crate::update::ONE_CLICK,
            _ => true,
        }
    }

    fn find_hits(&self, text: &str) -> Vec<Hit> {
        let typed = text.to_lowercase();
        let find = |slips| self.findable().filter_map(|(hit, words)| Some((score(&typed, &hit.title, words, &hit.place, slips)?, hit))).collect();
        let mut hits: Vec<(u32, Hit)> = find(false);
        if hits.is_empty() {
            hits = find(true);
        }
        // Of two that fit as well, the shorter name is closer to what was typed.
        hits.sort_by_key(|h| (std::cmp::Reverse(h.0), h.1.title.len()));
        hits.into_iter().take(MOST).map(|h| h.1).collect()
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// How well an entry fits what was typed (in lower case), `slips` allowed or not. None when a typed
/// word fits nothing.
fn score(typed: &str, title: &str, more: &str, place: &str, slips: bool) -> Option<u32> {
    let title = title.to_lowercase();
    let place = place.to_lowercase();
    let mut sum = 0;
    for t in words(typed) {
        let best = |text: &str, whole: u32| {
            let fit = |w: &str| match w {
                w if w == t => whole,
                w if w.starts_with(t) => whole - 2,
                w if t.len() > 2 && w.contains(t) => whole - 5,
                w if slips && near(w, t) => whole - 7,
                _ => 0,
            };
            words(text).map(fit).max().unwrap_or(0)
        };
        match best(&title, 20).max(best(more, 12)).max(best(&place, 11)) {
            0 => return None,
            n => sum += n,
        }
    }
    (sum > 0).then(|| if title.starts_with(typed.trim()) { sum + 10 } else { sum })
}

/// Whether t is the start of w with one slip in it: a letter wrong, missing, too many or two
/// swapped. The first letter has to be right.
fn near(w: &str, t: &str) -> bool {
    let (w, t): (Vec<char>, Vec<char>) = (w.chars().collect(), t.chars().collect());
    let same = w.iter().zip(&t).take_while(|(a, b)| a == b).count();
    if same == 0 || t.len() < 4 {
        return false;
    }
    let (w, t) = (&w[same..], &t[same..]);
    let rest = |a: usize, b: usize| a <= w.len() && b <= t.len() && w[a..].starts_with(&t[b..]);
    rest(1, 1) || rest(1, 0) || rest(0, 1) || w.len() > 1 && t.len() > 1 && w[0] == t[1] && w[1] == t[0] && rest(2, 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Params;
    use crate::shot::Shot;
    use crate::{Devices, Saved};

    /// Every effect once.
    fn shot(size: [usize; 2]) -> Shot {
        let mut params = Params { rack: Default::default(), ..Params::default() };
        for kind in FxKind::ALL {
            params.add_fx(kind.new());
        }
        let devices = Devices { output: "CABLE Input".into(), ..Devices::default() };
        Shot::new(Saved { params, devices, ..Saved::default() }, Vec::new(), size, true)
    }

    #[test]
    fn every_entry_leads_to_a_control_on_its_page() {
        // In the small window too, where the list and the page's commands are folded.
        for size in [[1320, 820], [720, 520]] {
            let mut s = shot(size);
            let all: Vec<Hit> = s.app.findable().map(|f| f.0).collect();
            let mut lost = Vec::new();
            for hit in all {
                let ctx = s.ctx.clone();
                s.app.open_hit(&ctx, &hit);
                s.run(0.2, vec![]);
                if s.app.page != hit.at.unwrap_or(s.app.page) || !hit.control.is_empty() && !ui::flash_found(&ctx) {
                    lost.push(format!("{} on {}", hit.title, hit.place));
                }
            }
            assert!(lost.is_empty(), "at {size:?} nothing there is called: {lost:#?}");
        }
    }

    #[test]
    fn people_find_what_they_type() {
        let s = shot([1320, 820]);
        let find = |text: &str| s.app.find_hits(text).into_iter().map(|h| if h.place.is_empty() { h.title } else { format!("{}: {}", h.place, h.title) }).collect::<Vec<_>>();
        assert_eq!(find("esser")[0], "De-esser");
        assert_eq!(find(&os::AUTOSTART.to_lowercase())[0], format!("Settings: {}", os::AUTOSTART));
        assert_eq!(find("autostart")[0], format!("Settings: {}", os::AUTOSTART));
        for typed in ["threshold", "Thresh", "treshold", "thershold", "threshhold"] {
            let hits = find(typed);
            assert!(["Gate: Threshold", "Compressor: Threshold", "De-esser: Threshold"].iter().all(|t| hits[..3].contains(&t.to_string())), "{typed}: {hits:?}");
        }
        assert_eq!(find("gate threshold")[0], "Gate: Threshold");
        assert_eq!(find("equalizer")[0], "EQ");
        assert_eq!(find("discord")[0], "Overview: Set up Discord or OBS");
        assert!(find("room noise").contains(&"Overview: Smart setup".into()));
        assert!(find("xylophone").is_empty() && find(" ").is_empty());
        assert!(find("gain").len() <= MOST);
    }

    /// Typed, picked with the arrow keys and opened with Enter; Escape leaves.
    #[test]
    fn the_box_works_from_the_keyboard() {
        let mut s = shot([1320, 820]);
        s.run(0.2, vec![]);
        s.act("hold ctrl; key F; hold none; type ceiling");
        assert!(s.find("Ceiling").is_some(), "no answers");
        s.act("key Enter");
        assert_eq!(s.app.page, Page::Limiter);
        s.act("hold ctrl; key F; hold none; type threshold");
        let second = s.app.find.hits[1].at.unwrap();
        s.act("key Down; key Enter");
        assert_eq!(s.app.page, second);
        s.act("hold ctrl; key F; hold none; type noise; key Escape");
        assert!(!s.app.find.open && s.app.find.text.is_empty() && s.app.page == second);
    }
}
