//! Keeps the listening side running, whatever the engine does, and the engine whatever this does: the
//! only thing between them is the mailbox the cleaned blocks come through. The raw way runs in a
//! helper process (`micclean --hear`), so no driver of a headphone maker can hold up or take down
//! Tacet, and on a Mac its small buffers aren't the ones of the voice too. The cleaned way runs in
//! a thread.
//!
//! The helper goes one way only, and ends when that's over. Which one comes next is decided here.

use super::watch::Watch;
use super::*;
use crate::dsp::{Meters, Params, SR};
use crate::{audio, backup, logfile, os};
use ringbuf::traits::Split;
use std::io::{BufRead, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// Seconds from one try to the next. After the last it gives up.
const WAITS: [u64; 4] = [1, 2, 4, 8];

const HOWLED: &str = "It started to howl, so Tacet turned it off. Use headphones.";
const BLUETOOTH: &str = "Your Bluetooth headphones add a delay of their own that Tacet can't shorten; wired ones don't.";

/// A faster way, or why there's none, if that's worth saying.
pub type Found = Result<Way, Option<String>>;

#[derive(Default)]
pub struct Side {
    /// What it plays, or tries to.
    job: Option<Job>,
    run: Option<Run>,
    /// When to start it (again). None: it gave up.
    next: Option<Instant>,
    tries: usize,
    /// The headphones, or the mic for the raw way, that aren't plugged in. It waits for them.
    pub missing: Option<String>,
    /// The listening side's share of the delay.
    delay: Option<f32>,
    /// The helper before, until it let go of the devices.
    ending: Option<(Child, Instant)>,
    watch: Watch,
    /// Why the faster way isn't taken: this time, or (true) until Tacet starts again.
    waits: Option<(String, bool)>,
    /// New starts its driver asked for.
    restarts: u32,
    /// The settings on the disk say it's being tried.
    pub on_disk: bool,
    /// The glitches Tacet counted so far, when the mic broke, and whether it can't be opened again.
    glitches: u32,
    pub broke: Option<Instant>,
    pub down: bool,
    /// Something came from the mic since the last look.
    pub heard: bool,
    /// What the last look for a faster way was about, and what it found, or has to say.
    looked: Option<(Job, Vec<String>, Vec<String>)>,
    found: Option<Receiver<Found>>,
    offer: Option<Found>,
    channels: Option<(String, Receiver<Result<Channels, String>>)>,
    /// What the driver that plays now has. It isn't loaded twice to ask it.
    has: Option<Channels>,
}

/// The listening side at work. It ended when it says why, or `says` does.
pub struct Run {
    pub how: How,
    pub says: Receiver<Say>,
    told: Option<Level>,
    start: Instant,
    ready: bool,
}

pub enum How {
    Thread(Arc<Knobs>),
    /// It ends when its stdin does.
    Helper(Child, ChildStdin),
}

impl Run {
    fn new(how: How, says: Receiver<Say>) -> Self {
        Self { how, says, told: None, start: Instant::now(), ready: false }
    }

    pub fn start(job: &Job, ear: &Mutex<Option<Feed>>) -> Self {
        #[cfg(not(windows))]
        use plain::listen;
        #[cfg(windows)]
        use win::listen;
        let (tx, says) = channel();
        if job.mic.is_some() {
            return Self::helper(job).unwrap_or_else(|e| {
                let _ = tx.send(Say::Failed(e));
                Self::new(How::Thread(Arc::default()), says)
            });
        }
        let from = feed(ear);
        let (knobs, out) = (Arc::new(Knobs::default()), job.out.clone());
        let k = knobs.clone();
        std::thread::spawn(move || {
            let mut say = |s| hand_over(&tx, s);
            if let Err(e) = listen(from, &out, &k, &mut say) {
                say(Say::Failed(e));
            }
            drop(tx);
            crate::wake();
        });
        Self::new(How::Thread(knobs), says)
    }

    fn helper(job: &Job) -> Result<Self, String> {
        let mut child = spawn(&["--hear", &serde_json::to_string(job).map_err(|e| e.to_string())?])?;
        let (stdin, stdout) = (child.stdin.take().expect("piped in spawn"), child.stdout.take().expect("piped in spawn"));
        let (tx, says) = channel();
        std::thread::spawn(move || {
            lines(stdout).for_each(|s| hand_over(&tx, s));
            drop(tx);
            crate::wake();
        });
        Ok(Self::new(How::Helper(child, stdin), says))
    }

    /// Passes a new level on.
    pub fn turn(&mut self, l: Level) {
        if self.told.replace(l) == Some(l) {
            return;
        }
        match &mut self.how {
            How::Thread(knobs) => knobs.turn(l),
            // One that's gone says so itself, at the end of its `says`.
            How::Helper(_, stdin) => {
                let _ = serde_json::to_string(&l).map(|l| writeln!(stdin, "{l}").and_then(|()| stdin.flush()));
            }
        }
    }
}

/// A copy of this program to run vendors' code in: nobody waits for it, and it's gone when Tacet is.
fn spawn(args: &[&str]) -> Result<Child, String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    // A test program has no main() of ours: one of its tests is the helper (cables.rs).
    if cfg!(test) {
        cmd.args(["--exact", "hear::cables::the_helper", "--ignored", "--nocapture"]).env("MC_HELPER", args.join("\n"));
    } else {
        cmd.args(args);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, HIGH_PRIORITY_CLASS};
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW | HIGH_PRIORITY_CLASS);
    }
    let child = cmd.spawn().map_err(|e| format!("Its process didn't start ({e})."))?;
    // SAFETY: the job and the child's handle are live.
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(crate::plugins::job(), std::os::windows::io::AsRawHandle::as_raw_handle(&child))
    };
    Ok(child)
}

/// What it says, one JSON value a line. A line that's none (a driver's own chatter) counts for nothing.
fn lines<T: serde::de::DeserializeOwned>(from: impl std::io::Read) -> impl Iterator<Item = T> {
    std::io::BufReader::new(from).split(b'\n').map_while(Result::ok).filter_map(|l| serde_json::from_slice(&l).ok())
}

fn print(what: &impl Serialize) {
    let mut out = std::io::stdout().lock();
    if let Ok(l) = serde_json::to_string(what) {
        // A driver's chatter may not have ended its line.
        let _ = writeln!(out, "\n{l}").and_then(|()| out.flush());
    }
}

/// The helper's main(), if that's what this copy was started as: `--hear <job as JSON>` reads a
/// Level per line from stdin, says a Say per line on stdout, and ends when stdin does (Tacet closed
/// it, or is gone). `--hear-channels <class id>` prints that ASIO driver's Channels, or why not.
pub fn helper(args: &[String]) -> bool {
    let [what, about] = args else { return false };
    if what != "--hear" && what != "--hear-channels" {
        return false;
    }
    // SAFETY: only stops Windows from showing its crash dialog for this process; Tacet says it.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode};
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
    if what == "--hear-channels" {
        #[cfg(windows)]
        print(&asio::channels(about));
        return true;
    }
    let Ok(Job { out, mic: Some((mic, channel)), fast }) = serde_json::from_str::<Job>(about) else { return true };
    let knobs = Arc::new(Knobs::default());
    let k = knobs.clone();
    std::thread::spawn(move || {
        lines(std::io::stdin()).for_each(|l| k.turn(l));
        k.close();
        // Long enough to let go of the devices, unless a driver hangs.
        std::thread::sleep(Duration::from_millis(2500));
        std::process::exit(0);
    });
    let mut say = |s: Say| print(&s);
    let source = Source::Mic(mic, channel, fast.is_some());
    #[cfg(not(windows))]
    let end = plain::listen(source, &out, &knobs, &mut say);
    #[cfg(windows)]
    let end = match fast {
        Some(way @ Way::Driver { .. }) => win::driver(source, &out, way, &knobs, &mut say),
        _ => win::listen(source, &out, &knobs, &mut say),
    };
    if let Err(e) = end {
        say(Say::Failed(e));
    }
    true
}

/// Has the cleaned blocks come here from now on.
pub fn feed(ear: &Mutex<Option<Feed>>) -> Source {
    let (ring, blocks) = ringbuf::HeapRb::<f32>::new(SR as usize / 2).split();
    let wake = Arc::new(Wake::new());
    *ear.lock().unwrap() = Some(Feed { ring, wake: wake.clone() });
    Source::Tacet(blocks, wake)
}

/// From the mic to where the listening side gets the cleaned blocks, in ms: how long ago the mic
/// heard a block's last sample (its driver counts from the first, 10 ms before), the work on it,
/// noise removal's 10 ms (it always takes them, unless all is bypassed) and the steps that look ahead.
pub fn before(capture_us: u32, m: &Meters, p: &Params) -> f32 {
    capture_us as f32 / 1000.0 - 10.0 + m.dsp_load * 10.0 + if p.bypass { 0.0 } else { 10.0 } + p.latency_ms()
}

/// The delay is only for the window, which looks by itself while it's open; anything else wakes it.
fn hand_over(to: &std::sync::mpsc::Sender<Say>, s: Say) {
    let quiet = matches!(s, Say::Delay(_));
    let _ = to.send(s);
    if !quiet {
        crate::wake();
    }
}

impl Side {
    /// Doesn't wait for it.
    pub fn stop(&mut self) {
        match self.run.take().map(|r| r.how) {
            Some(How::Thread(knobs)) => knobs.close(),
            Some(How::Helper(child, _)) => self.ending = Some((child, Instant::now())),
            None => {}
        }
        (self.delay, self.has) = (None, None);
        self.watch.stop();
    }

    /// Tacet closes: nothing starts any more.
    pub fn quit(&mut self) {
        self.stop();
        self.next = None;
    }

    /// Waits for a driver to be closed properly, not cut off with Tacet.
    pub fn wait(&mut self) {
        while !self.free() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Everything from the start, with the faster way as well.
    pub fn again(&mut self) {
        self.stop();
        (self.job, self.waits, self.restarts) = (None, None, 0);
    }

    /// The faster way is at work on trial: Tacet going down now would be its fault.
    pub fn tries(&self) -> bool {
        self.run.is_some() && self.watch.trial()
    }

    /// Something here is waited for, so Tacet looks more often.
    pub fn busy(&self) -> bool {
        self.tries() || self.ending.is_some()
    }

    /// Has the helper ask that driver, unless it's the one that plays: what that has is known.
    pub fn ask_channels(&mut self, id: &str) -> Option<Channels> {
        self.channels = None; // an answer on its way is about the one before
        if matches!(&self.job, Some(Job { fast: Some(Way::Driver { id: plays, .. }), .. }) if plays == id) && self.has.is_some() {
            return self.has.clone();
        }
        let (tx, answer) = channel();
        let ask = spawn(&["--hear-channels", id]);
        self.channels = Some((id.into(), answer));
        std::thread::spawn(move || {
            let answer = ask.and_then(|mut child| {
                let said = child.stdout.take().expect("piped in spawn");
                // A driver may sit on a message box of its own.
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(5));
                    let _ = child.kill();
                });
                lines(said).next().unwrap_or(Err("The driver didn't answer.".into()))
            });
            let _ = tx.send(answer);
            crate::wake();
        });
        None
    }

    /// Whether the helper before is gone. A driver of a headphone maker may only let one in.
    fn free(&mut self) -> bool {
        if let Some((child, since)) = &mut self.ending {
            if matches!(child.try_wait(), Ok(None)) {
                if since.elapsed() > Duration::from_secs(3) {
                    let _ = child.kill();
                }
                // One stuck in its driver can't be killed. Nothing more to do about it, and Tacet has to end.
                if since.elapsed() < Duration::from_secs(4) {
                    return false;
                }
            }
            self.ending = None;
        }
        true
    }
}

impl App {
    /// The mic gets Tacet's input gain here too, or a quiet one couldn't be heard.
    fn hear_level(&self) -> Level {
        let h = &self.saved.hear;
        let db = if h.raw { self.saved.params.input_gain_db + h.raw_db } else { h.clean_db };
        // The recording plays instead of you.
        Level { db, mute: self.playback.is_some() }
    }

    /// Once per logic(): starts, stops and turns the listening side as Hear myself is set, hears
    /// what it has to say, and tries again when it ended.
    pub fn hear_tick(&mut self) {
        let now = Instant::now();
        self.watch_fast(now);
        let (d, raw) = (&self.saved.devices, self.saved.hear.raw);
        // Beside the real Tacet a test build stays off the headphones, too.
        let may = !d.input.is_empty() && (os::TEST_FEED.is_none() || audio::test_cables_only(d));
        let mut job = d.monitor.clone().filter(|_| may).map(|out| Job { out, mic: raw.then(|| (d.input.clone(), d.input_channel)), fast: None });
        let same = |a: &Job, b: &Job| a.out == b.out && a.mic == b.mic;
        if !job.as_ref().zip(self.side.job.as_ref()).is_some_and(|(a, b)| same(a, b)) {
            self.side.waits.take_if(|w| !w.1);
            (self.side.looked, self.side.offer) = (None, None);
        }
        if let Some(job) = job.as_mut().filter(|j| j.mic.is_some() && self.side.waits.is_none()) {
            job.fast = self.hear_fast().filter(|f| !matches!(f.went, Went::Badly(_))).map(|f| f.way.clone());
        }
        if job != self.side.job {
            self.stop_hearing();
            self.hearing = Hearing { channels: self.hearing.channels.take(), ..Default::default() };
            (self.side.job, self.side.next, self.side.tries, self.side.missing) = (job, Some(now), 0, None);
        }
        if let Some((id, answer)) = &self.side.channels
            && let Ok(all) = answer.try_recv()
        {
            self.hearing.channels = Some((id.clone(), all));
            self.side.channels = None;
        }
        let Some(job) = self.side.job.clone() else { return };

        let level = self.hear_level();
        // Why, if it said so, and whether it can't work at all.
        let faster = raw && self.fast_here().is_some();
        let (mut howled, mut ended) = (false, None::<(Option<String>, bool)>);
        if let Some(run) = &mut self.side.run {
            run.turn(level);
            while ended.is_none() {
                match run.says.try_recv() {
                    Ok(Say::Ready { goes, bluetooth }) => {
                        run.ready = true;
                        self.side.watch.plays(now);
                        let waits = self.side.waits.as_ref().filter(|_| faster);
                        self.hearing.note = if bluetooth { Some(BLUETOOTH.into()) } else { waits.map(|w| w.0.clone()) };
                        logfile::line(&format!("Hear myself plays {} on {} ({goes:?})", if raw { "the mic" } else { "the cleaned voice" }, job.out));
                        self.hearing.goes = Some(goes);
                    }
                    Ok(Say::Has(all)) => self.side.has = Some(all),
                    Ok(Say::Delay(ms)) => self.side.delay = Some(ms),
                    Ok(Say::Howl) => howled = true,
                    Ok(Say::Log(what)) => logfile::line(&format!("Hear myself: {what}")),
                    // Not when its process ends: a driver can hang there.
                    Ok(Say::Never(why)) => ended = Some((Some(why), true)),
                    Ok(Say::Failed(why)) => ended = Some((Some(why), false)),
                    Err(TryRecvError::Empty) => {
                        // A driver may take its time, and says so itself after 6 s.
                        let limit = if job.fast.is_some() { 15 } else { 10 };
                        if !run.ready && run.start.elapsed() > Duration::from_secs(limit) {
                            let why = job.fast.is_none().then(|| format!("{} didn't answer", job.out));
                            ended = Some((why, false));
                        }
                        break;
                    }
                    Err(TryRecvError::Disconnected) => ended = Some((None, false)),
                }
            }
        }
        if howled {
            self.set_hear(false);
            self.stop_hearing();
            (self.side.job, self.hearing) = (None, Hearing { note: Some(HOWLED.into()), ..Hearing::default() });
            logfile::line("Hear myself howled, turned it off");
            return;
        }
        if let (Some((why, never)), Some(run)) = (ended, &self.side.run) {
            let (ready, held) = (run.ready, run.ready && run.start.elapsed() > Duration::from_secs(60));
            if run.start.elapsed() > Duration::from_secs(600) {
                self.side.restarts = 0; // the last one was long ago
            }
            let why = why.map(|w| format!("{}.", w.trim_end_matches('.')));
            self.stop_hearing();
            self.refresh_devices(); // is it still there?
            logfile::line(&format!("Hear myself ended: {}", why.as_deref().unwrap_or("it stopped by itself.")));
            if job.fast.is_some() {
                if self.hear_gone(&job).is_none() {
                    // While the PC wakes it gets another start, whatever it says.
                    let waking = self.side.watch.waking(now);
                    if !waking {
                        self.fast_ended(why, never, ready);
                    }
                    self.side.next = Some(now + Duration::from_secs(waking as u64));
                }
                return; // the next look takes it from here
            }
            let why = why.unwrap_or("it stopped by itself.".into());
            self.side.tries = if held { 0 } else { self.side.tries };
            self.side.next = WAITS.get(self.side.tries).map(|&s| now + Duration::from_secs(s));
            self.side.tries += 1;
            let then = if self.side.next.is_some() { "Tacet is trying again" } else { "Turn it off and on to try again" };
            self.hearing.note = Some(format!("It can't play: {why} {then}."));
        }

        if raw {
            self.look_for_faster(&job);
        }
        if self.side.run.is_none() && self.side.free() {
            let gone = self.hear_gone(&job);
            if gone.is_some() {
                // The watchdog looks for it. Once it's back it starts afresh, the faster way too.
                self.side.waits.take_if(|w| !w.1);
                (self.side.missing, self.side.next, self.side.tries, self.side.restarts, self.hearing.note) = (gone, Some(now), 0, 0, None);
            } else if self.side.next.is_some_and(|t| now >= t) {
                self.side.missing = None;
                if job.fast.is_some() && !self.start_fast(now) {
                    return;
                }
                if cfg!(test) {
                    return; // tests never open a device
                }
                let ear = self.shared.lock().unwrap().ear.clone();
                let mut run = Run::start(&job, &ear);
                run.turn(level);
                self.side.run = Some(run);
            }
        }
        let before = if raw { Some(0.0) } else { self.engine.as_ref().map(|_| before(self.latency_us.0, &self.meters, &self.saved.params)) };
        let whole = before.zip(self.side.delay).map(|(a, b)| a + b);
        // The mic's part jumps about from block to block.
        self.hearing.delay = whole.map(|ms| self.hearing.delay.map_or(ms, |was| if raw { ms } else { was + (ms - was) * 0.05 }));
    }

    /// The device it needs that isn't plugged in.
    fn hear_gone(&self, job: &Job) -> Option<String> {
        let mic = job.mic.as_ref().map(|m| &m.0).filter(|m| !self.inputs.contains(m));
        Some(&job.out).filter(|o| !self.outputs.contains(o)).or(mic).cloned()
    }

    /// Puts what the engine counts anyway together with the faster way, and acts on it.
    fn watch_fast(&mut self, now: Instant) {
        let lost = std::mem::replace(&mut self.side.glitches, self.glitches.0) != self.glitches.0;
        if self.needs_restart {
            // What's lost until the mic is open again is part of that. This is no sleep either.
            self.side.watch.waking(now);
            return;
        }
        // A mic that was pulled out is nobody's fault, also not as the faster way starts.
        let there = self.inputs.contains(&self.saved.devices.input);
        let mut fault = std::mem::take(&mut self.side.down) && there;
        if let Some(at) = self.side.broke.take() {
            if there && self.side.watch.excuses(at, now) {
                logfile::line("The faster way for Hear myself interrupted the mic as it started");
                // One that passed its trial without that may do it at the next start of the PC: the
                // driver is back at its usual buffer then.
                if let Some(Fast { went: Went::Well { blip }, .. }) = self.hear_fast() {
                    *blip = true;
                }
            } else {
                fault = there;
            }
        } else if lost {
            self.side.watch.gap(now);
        }
        if fault && self.side.watch.blames(now) {
            return self.fast_failed("The sound stopped, and Tacet had to start it again.".into());
        }
        if std::mem::take(&mut self.side.heard) {
            self.side.watch.hears(now);
        }
        if !self.running() {
            return; // nobody counts gaps now
        }
        match self.side.watch.look(now) {
            Some(Went::Badly(why)) => self.fast_failed(why),
            Some(well) => {
                logfile::line("The faster way for Hear myself passed its trial");
                if let Some(f) = self.hear_fast() {
                    f.went = well;
                }
            }
            None => {}
        }
    }

    /// On trial it's off until asked for again. One that went well before only rests.
    fn fast_failed(&mut self, why: String) {
        logfile::line(&format!("The faster way for Hear myself is off: {why}"));
        if let Some(f) = self.hear_fast().filter(|f| f.went == Went::Trying) {
            f.went = Went::Badly(why);
        } else {
            self.side.waits = Some((format!("{why} So it goes through Windows until Tacet starts again."), true));
        }
    }

    /// It ended by itself, with both devices still there.
    fn fast_ended(&mut self, why: Option<String>, never: bool, ready: bool) {
        let Some(why) = why else {
            return self.fast_failed("It crashed or didn't answer.".into());
        };
        if ready {
            // Its settings were changed, or another program took it: one new start.
            self.side.restarts += 1;
            if self.side.restarts > 1 {
                self.fast_failed("It stopped by itself twice.".into());
            }
        } else if let Some(f) = self.hear_fast().filter(|f| never || f.went == Went::Trying && f.way == Way::Steps) {
            // Windows' own steps have nothing to wait for that anyone could see.
            f.went = Went::Badly(why);
        } else {
            self.side.waits = Some((format!("{why} So it goes through Windows this time."), false));
        }
    }

    /// Before the faster way is opened. On trial the disk has to know first: if the PC goes down
    /// with it, it isn't tried again by itself.
    fn start_fast(&mut self, now: Instant) -> bool {
        let trial = self.hear_fast().is_some_and(|f| f.went == Went::Trying);
        if trial && !cfg!(test) {
            match ron::to_string(&self.saved).map_err(|e| e.to_string()).and_then(|text| backup::keep(&text).map(|()| text)) {
                Ok(text) => (self.kept, self.side.on_disk) = (text, true),
                Err(e) => {
                    logfile::line(&format!("Couldn't save the settings' safe copy: {e}"));
                    self.fast_failed("Tacet couldn't save its settings first, so it wasn't tried.".into());
                    return false;
                }
            }
        }
        self.side.watch.start(now, trial);
        true
    }

    /// Finds a faster way to offer, once for each pair and list of devices. Windows takes a moment
    /// to answer, so not here.
    fn look_for_faster(&mut self, job: &Job) {
        let usual = Job { fast: None, ..job.clone() };
        if self.side.looked.as_ref().is_none_or(|l| (&l.0, &l.1, &l.2) != (&usual, &self.inputs, &self.outputs)) {
            #[cfg(windows)]
            if let (false, Some((mic, channel))) = (cfg!(test), usual.mic.clone()) {
                let ((tx, found), out) = (std::sync::mpsc::channel(), usual.out.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(win::faster(&mic, channel, &out));
                    crate::wake();
                });
                self.side.found = Some(found);
            }
            self.side.looked = Some((usual, self.inputs.clone(), self.outputs.clone()));
        }
        if let Some(found) = self.side.found.as_ref().and_then(|f| f.try_recv().ok()) {
            (self.side.offer, self.side.found) = (Some(found), None);
        }
        let offer = if self.hear_fast().is_some() { None } else { self.side.offer.clone() };
        if let (Some(Err(why)), None, Some(_)) = (&offer, &self.hearing.note, &self.hearing.goes) {
            self.hearing.note.clone_from(why);
        }
        self.hearing.offer = offer.and_then(Result::ok);
    }

    fn stop_hearing(&mut self) {
        self.side.stop();
        let ear = self.shared.lock().unwrap().ear.clone();
        let old = ear.lock().unwrap().take();
        drop(old); // the lock is let go first
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Saved;
    use crate::audio::Devices;
    use crate::shot::Shot;

    fn app() -> Shot {
        let devices = Devices { input: "Microphone".into(), output: "CABLE Input".into(), ..Default::default() };
        // The device it was on last, or it would take this PC's.
        let hear = Hear { device: Some("Headphones".into()), ..Default::default() };
        let mut s = Shot::new(Saved { devices, hear, ..Default::default() }, Vec::new(), [720, 520], true);
        logic(&mut s);
        // Here every start of the engine fails. Only a test that asks for it lets the watchdog see that.
        s.app.next_check = Instant::now() + Duration::from_secs(3600);
        s
    }

    fn logic(s: &mut Shot) {
        s.app.next_update_check = Instant::now() + Duration::from_secs(3600); // never asks GitHub
        let mut sh = s.app.shared.lock().unwrap();
        sh.channel_peak[0] = 10f32.powf(sh.meters.in_db / 20.0);
        drop(sh);
        let ctx = s.ctx.clone();
        eframe::App::logic(&mut s.app, &ctx, &mut eframe::Frame::_new_kittest());
    }

    /// Puts a listening side in that says this, and then ends if `ends`.
    fn says(s: &mut Shot, what: Vec<Say>, ends: bool) -> Option<std::sync::mpsc::Sender<Say>> {
        let (tx, rx) = channel();
        what.into_iter().for_each(|w| tx.send(w).unwrap());
        s.app.side.run = Some(Run::new(How::Thread(Arc::default()), rx));
        (!ends).then_some(tx)
    }

    /// A driver's chatter in whatever encoding, and one that doesn't end its line.
    #[test]
    fn chatter_between_the_lines_counts_for_nothing() {
        let said = [&b"Treiber l\xe4dt\n\"Howl\"\nno end of line"[..], b"\n{\"Delay\":3.0}\r\n"].concat();
        assert_eq!(lines(&said[..]).collect::<Vec<Say>>(), [Say::Howl, Say::Delay(3.0)]);
    }

    /// A driver can hang while its process ends: it ended when it says so.
    #[test]
    fn it_ends_when_it_says_so() {
        for before in [vec![], vec![Say::Ready { goes: USUAL, bluetooth: false }]] {
            let mut s = tries(driver());
            let n = before.len();
            let _hangs = says(&mut s, before.into_iter().chain([Say::Failed("Another program has it.".into())]).collect(), false);
            logic(&mut s);
            assert!(s.app.side.run.is_none(), "{n}");
            assert_eq!((went(&s), fast(&mut s)), (Went::Trying, n == 1));
        }
    }

    /// Tacet's end waits for the helper, but not forever: one stuck in a driver can't even be killed.
    #[cfg(windows)]
    #[test]
    fn it_gives_up_on_a_helper_that_stays() {
        let mut side = Side::default();
        let child = Command::new("cmd").args(["/c", "pause"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        side.ending = Some((child, Instant::now() - Duration::from_secs(5)));
        assert!(side.free() && !side.busy());
    }

    /// Pulled out twice, while the list of devices still had it: that's not the driver's doing.
    #[test]
    fn unplugged_isnt_stopped_by_itself() {
        let mut s = tries(driver());
        for n in 0..3 {
            assert!(fast(&mut s), "time {n}");
            says(&mut s, vec![Say::Ready { goes: USUAL, bluetooth: false }, Say::Failed("It stopped.".into())], true);
            logic(&mut s);
            let was = std::mem::take(&mut s.app.outputs);
            logic(&mut s);
            assert_eq!(s.app.side.missing.as_deref(), Some("Headphones"));
            s.app.outputs = was;
        }
        assert_eq!(went(&s), Went::Trying);
    }

    /// Without Tacet's engine nobody counts gaps, so the trial waits for it.
    #[test]
    fn no_trial_without_the_engine() {
        let mut s = tries(driver());
        let _on = plays(&mut s);
        (s.app.needs_restart, s.app.next_check) = (true, Instant::now() + Duration::from_secs(3600));
        s.app.side.watch.age(LONG);
        logic(&mut s);
        assert_eq!(went(&s), Went::Trying);
    }

    /// Whole sentences, however the reason came.
    #[test]
    fn one_period_each() {
        for why in ["It's taken", "It's taken."] {
            let mut s = tries(driver());
            says(&mut s, vec![Say::Failed(why.into())], true);
            logic(&mut s);
            windows_with(&mut s, "It's taken. So it goes through Windows this time.");
            says(&mut s, vec![Say::Failed(why.into())], true);
            logic(&mut s);
            assert_eq!(s.app.hearing.note.as_deref(), Some("It can't play: It's taken. Tacet is trying again."));
        }
    }

    /// Whatever changes about Hear myself, the engine isn't restarted: that would empty its stats.
    #[test]
    fn the_engine_doesnt_notice() {
        let mut s = app();
        s.app.shared.lock().unwrap().stats.voiced = 7;
        let changes: [fn(&mut App); 6] = [
            |a| a.set_hear(true),
            |a| a.saved.hear.raw = true,
            |a| (a.saved.hear.raw_db, a.saved.hear.clean_db) = (9.0, -9.0),
            |a| a.saved.devices.monitor = Some("Other headphones".into()),
            |a| a.saved.hear.raw = false,
            |a| a.set_hear(false),
        ];
        for (n, change) in changes.into_iter().enumerate() {
            change(&mut s.app);
            logic(&mut s);
            assert_eq!((s.app.side.job.is_some(), s.app.side.missing.is_some()), (n < 5, n == 3 || n == 4), "change {n}");
            assert_eq!(s.app.shared.lock().unwrap().stats.voiced, 7, "change {n} restarted it");
        }
        s.app.saved.devices.output = "Headphones".into();
        logic(&mut s);
        assert_eq!(s.app.shared.lock().unwrap().stats.voiced, 0, "the output's change does");
    }

    /// Raw gets the mic's gain and yours, cleaned only yours, and a recording plays alone.
    #[test]
    fn each_way_has_its_level() {
        let mut s = app();
        s.app.saved.params.input_gain_db = 20.0;
        s.app.saved.hear = Hear { raw: true, raw_db: 5.0, clean_db: -3.0, ..Default::default() };
        assert_eq!(s.app.hear_level(), Level { db: 25.0, mute: false });
        s.app.saved.hear.raw = false;
        assert_eq!(s.app.hear_level(), Level { db: -3.0, mute: false });
    }

    #[test]
    fn it_waits_for_headphones_that_arent_there() {
        let mut s = app();
        s.app.saved.devices.monitor = Some("Other headphones".into());
        logic(&mut s);
        assert_eq!(s.app.side.missing.as_deref(), Some("Other headphones"));
        assert!(s.app.problems().iter().any(|p| p.0 == "missing" && p.1 == "Hear myself is paused"));
        s.app.outputs.push("Other headphones".into());
        logic(&mut s);
        assert_eq!(s.app.side.missing, None);
    }

    /// It tries again a few times when it ends, then says so; a howl turns it off.
    #[test]
    fn what_it_says_counts() {
        let mut s = app();
        s.app.set_hear(true);
        logic(&mut s);
        let on = says(&mut s, vec![Say::Ready { goes: USUAL, bluetooth: true }, Say::Delay(4.0)], false);
        logic(&mut s);
        assert_eq!((s.app.side.delay, s.app.hearing.note.as_deref()), (Some(4.0), Some(BLUETOOTH)));
        drop(on);
        for n in 1..=5 {
            says(&mut s, vec![Say::Failed("no".into())], true);
            logic(&mut s);
            assert_eq!(s.app.side.next.is_some(), n < 5, "try {n}");
        }
        assert_eq!(s.app.hearing.note.as_deref(), Some("It can't play: no. Turn it off and on to try again."));
        assert!(s.app.hears());

        let on = says(&mut s, vec![Say::Howl], false);
        logic(&mut s);
        assert_eq!((s.app.hears(), s.app.hearing.note.as_deref()), (false, Some(HOWLED)));
        logic(&mut s);
        assert_eq!(s.app.hearing.note.as_deref(), Some(HOWLED), "the note stays");
        s.app.set_hear(true);
        logic(&mut s);
        assert_eq!(s.app.hearing.note, None);
        drop(on);
    }

    /// The real helper, asked for devices nobody has: it says so in a line of its own (among the
    /// test runner's, which count for nothing) and ends.
    #[cfg(windows)]
    #[test]
    fn the_helper_answers_in_lines() {
        for s in [Say::Ready { goes: Goes::Driver { name: "a \"b\"\nc".into(), size: 64, rate: 44_100 }, bluetooth: false }, Say::Delay(3.25), Say::Howl, Say::Log("é".into())] {
            let line = serde_json::to_string(&s).unwrap();
            assert!(!line.contains('\n') && serde_json::from_str::<Say>(&line).unwrap() == s, "{line}");
        }
        let job = Job { out: "No such headphones".into(), mic: Some(("No such mic".into(), Some(1))), fast: None };
        let mut run = Run::start(&job, &Mutex::default());
        run.turn(Level { db: -4.5, mute: true });
        let said: Vec<Say> = std::iter::from_fn(|| run.says.recv_timeout(Duration::from_secs(20)).ok()).collect();
        assert!(said.iter().any(|s| matches!(s, Say::Failed(why) if why.contains("No such"))), "{said:?}");
        assert_eq!(run.says.try_recv(), Err(TryRecvError::Disconnected));

        // A driver that isn't installed: nothing is loaded for that.
        let job = Job { fast: Some(driver()), ..job };
        let says = Run::start(&job, &Mutex::default());
        let said: Vec<Say> = std::iter::from_fn(|| says.says.recv_timeout(Duration::from_secs(20)).ok()).collect();
        assert!(said.iter().any(|s| matches!(s, Say::Failed(_) | Say::Never(_))), "{said:?}");
        let mut s = app();
        s.app.ask_channels("{no such id}");
        for _ in 0..200 {
            logic(&mut s);
            if s.app.hearing.channels.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let (id, all) = s.app.hearing.channels.take().expect("an answer");
        assert!(id == "{no such id}" && all.as_ref().is_err_and(|e| e != "The driver didn't answer."), "{all:?}");
    }

    const USUAL: Goes = Goes::Windows { step: 10.0, fixed: false };
    const LONG: Duration = Duration::from_secs(31);

    fn driver() -> Way {
        Way::Driver { id: "{no such id}".into(), name: "Maker ASIO".into(), picks: None, size: None }
    }

    fn went(s: &Shot) -> Went {
        s.app.saved.hear.fast.clone().expect("a faster way").went
    }

    /// Hear myself is on and raw, and this way was just asked for.
    fn tries(way: Way) -> Shot {
        let mut s = app();
        s.app.set_hear(true);
        (s.app.inputs, s.app.outputs) = (vec!["Microphone".into()], vec!["Headphones".into()]);
        s.app.try_fast(way.clone());
        logic(&mut s);
        assert_eq!((s.app.side.job.clone().unwrap().fast, went(&s)), (Some(way), Went::Trying));
        s
    }

    /// It plays, the way it's asked to right now.
    fn plays(s: &mut Shot) -> std::sync::mpsc::Sender<Say> {
        let fast = s.app.side.job.as_ref().unwrap().fast.clone();
        let goes = if let Some(Way::Driver { name, .. }) = fast { Goes::Driver { name, size: 64, rate: 48_000 } } else { USUAL };
        let on = says(s, vec![Say::Ready { goes: goes.clone(), bluetooth: false }], false).unwrap();
        logic(s);
        assert_eq!(s.app.hearing.goes, Some(goes));
        on
    }

    /// The engine counted one more.
    fn gap(s: &mut Shot) {
        s.app.shared.lock().unwrap().glitches += 1;
        logic(s);
    }

    /// Windows takes the mic away, and the watchdog opens it again.
    fn breaks(s: &mut Shot) {
        let gone = |s: &Shot| s.app.shared.lock().unwrap().error = Some("OS Error -2004287484".into());
        gone(s);
        logic(s);
        assert!(s.app.needs_restart);
        gone(s); // the echo reference says so too, a moment later
        s.app.shared.lock().unwrap().glitches += 1;
        s.app.next_check = Instant::now();
        s.app.watchdog();
        (s.app.next_check, s.app.side.down) = (Instant::now() + Duration::from_secs(3600), false); // it opened
        logic(s);
        assert!(!s.app.needs_restart);
    }

    /// Which way the listening side is to go now, after what just happened.
    fn fast(s: &mut Shot) -> bool {
        logic(s);
        s.app.side.job.as_ref().unwrap().fast.is_some()
    }

    fn windows_with(s: &mut Shot, note: &str) {
        assert!(!fast(s));
        let on = plays(s);
        assert_eq!(s.app.hearing.note.as_deref(), (!note.is_empty()).then_some(note));
        drop(on);
    }

    #[test]
    fn a_clean_trial_is_kept() {
        for blip in [false, true] {
            let mut s = tries(driver());
            let _on = plays(&mut s);
            assert!(s.app.side.tries() && s.app.side.busy());
            if blip {
                gap(&mut s);
            }
            assert_eq!(went(&s), Went::Trying);
            s.app.side.watch.age(LONG);
            logic(&mut s);
            assert_eq!(went(&s), Went::Well { blip });
            assert!(!s.app.side.tries() && s.app.side.run.is_some() && fast(&mut s), "it goes on");
            // Off and on, or Cleaned and back: taken by itself, and closed in between.
            s.app.saved.hear.raw = false;
            assert!(!fast(&mut s) && s.app.side.run.is_none());
            s.app.saved.hear.raw = true;
            assert!(fast(&mut s) && !s.app.side.tries());
            s.app.set_hear(false);
            logic(&mut s);
            assert!(s.app.side.job.is_none());
        }
    }

    #[test]
    fn a_trial_that_disturbs_the_mic_is_over() {
        let ways: [(&str, fn(&mut Shot)); 3] = [
            ("a gap", |s| {
                s.app.side.watch.age(Duration::from_secs(5));
                gap(s);
            }),
            ("stopped", |s| {
                s.app.side.watch.age(Duration::from_secs(5));
                breaks(s);
            }),
            ("crashed", |s| drop(says(s, Vec::new(), true))),
        ];
        for (why, what) in ways {
            let mut s = tries(driver());
            let _on = plays(&mut s);
            what(&mut s);
            logic(&mut s);
            assert!(matches!(went(&s), Went::Badly(w) if w.contains(why)), "{why}: {:?}", went(&s));
            windows_with(&mut s, "");
            // Only when asked.
            s.app.try_fast(driver());
            assert!(fast(&mut s) && went(&s) == Went::Trying);
        }
    }

    /// The log of a real one (2026-12-29): asked for another buffer size, the driver switched, and
    /// Windows took the mic away 1 s after it started to play. 1 s later it was open again, and all
    /// went well from there on. The same comes again after a start of the PC, for one that's trusted.
    #[test]
    fn a_driver_may_take_the_mic_away_once_as_it_starts() {
        let started = |trusted: bool| {
            let mut s = tries(driver());
            if trusted {
                s.app.hear_fast().unwrap().went = Went::Well { blip: false };
                s.app.saved.hear.raw = false;
                logic(&mut s);
                s.app.saved.hear.raw = true;
                assert!(fast(&mut s));
            }
            let on = plays(&mut s);
            assert_eq!(s.app.side.tries(), !trusted);
            s.app.side.watch.age(Duration::from_secs(1));
            breaks(&mut s);
            assert_eq!(went(&s), if trusted { Went::Well { blip: true } } else { Went::Trying });
            assert!(fast(&mut s) && s.app.side.run.is_some() && s.app.hearing.note.is_none(), "it plays on");
            (s, on)
        };
        for trusted in [false, true] {
            // Its half minute starts over.
            let (mut s, _on) = started(trusted);
            s.app.side.watch.age(Duration::from_secs(29));
            assert!(fast(&mut s) && s.app.side.tries() != trusted);
            s.app.side.watch.age(Duration::from_secs(2));
            assert!(fast(&mut s) && !s.app.side.tries());
            assert_eq!(went(&s), Went::Well { blip: true });
            assert!(s.app.hear_lines().iter().any(|l| l.contains("can interrupt your mic")));

            let ends: [(&str, fn(&mut Shot)); 3] = [
                ("a second one", |s| {
                    s.app.side.watch.age(Duration::from_secs(1));
                    breaks(s);
                }),
                ("one later on", |s| {
                    s.app.side.watch.age(Duration::from_secs(20));
                    breaks(s);
                }),
                // The next pass, 3 s later, can't open the mic either.
                ("it stays gone", |s| {
                    s.app.side.watch.age(Duration::from_secs(3));
                    s.app.next_check = Instant::now();
                }),
            ];
            for (what, end) in ends {
                let (mut s, _on) = started(trusted);
                end(&mut s);
                assert!(!fast(&mut s), "{what}, trusted {trusted}");
                assert_eq!(matches!(went(&s), Went::Badly(w) if w.starts_with("The sound stopped")), !trusted, "{what}");
            }
        }
        // Open again, but silent.
        for trusted in [false, true] {
            let (mut s, _on) = started(trusted);
            s.app.shared.lock().unwrap().meters.in_db = f32::NEG_INFINITY;
            logic(&mut s);
            s.app.side.watch.age(LONG);
            assert!(!fast(&mut s), "trusted {trusted}");
            if trusted {
                assert_eq!(went(&s), Went::Well { blip: true });
                windows_with(&mut s, "Nothing came from your mic after it started. So it goes through Windows until Tacet starts again.");
            } else {
                assert!(matches!(went(&s), Went::Badly(w) if w.starts_with("Nothing came")));
            }
        }
    }

    /// The mic is pulled out just as it starts, and stays out: nothing is held against the driver.
    #[test]
    fn a_mic_pulled_out_isnt_its_fault() {
        for was in [Went::Trying, Went::Well { blip: false }] {
            let mut s = tries(driver());
            s.app.hear_fast().unwrap().went = was.clone();
            let _on = plays(&mut s);
            s.app.side.watch.age(Duration::from_secs(1));
            s.app.inputs.clear();
            breaks(&mut s);
            for _ in 0..2 {
                s.app.next_check = Instant::now(); // no mic to open
                assert!(fast(&mut s) && went(&s) == was && s.app.side.waits.is_none(), "{was:?}: {:?}", went(&s));
            }
        }
    }

    /// A driver that keeps the mic for itself, so Tacet's own sound can't start again: excused while
    /// the PC wakes, but not for longer.
    #[test]
    fn an_engine_that_stays_down_is_its_fault() {
        let mut s = tries(driver());
        let _on = plays(&mut s);
        s.app.side.watch.sleep();
        for pass in 0..=5 {
            s.app.next_check = Instant::now();
            assert_eq!(fast(&mut s), pass < 5, "pass {pass}: {:?}", went(&s));
            s.app.side.watch.age(Duration::from_secs(3));
        }
    }

    /// A driver that leaves Windows' mic open but silent. A very quiet one isn't that.
    #[test]
    fn a_trial_without_a_sound_fails() {
        for (db, kept) in [(f32::NEG_INFINITY, false), (-110.0, true)] {
            let mut s = tries(driver());
            s.app.shared.lock().unwrap().meters.in_db = db;
            let _on = plays(&mut s);
            s.app.side.watch.age(LONG);
            assert_eq!(fast(&mut s), kept, "{db} dB: {:?}", went(&s));
            assert_eq!(matches!(went(&s), Went::Well { .. }), kept);
        }
    }

    /// Its interface comes back bit by bit after a sleep: only what it says later counts.
    #[test]
    fn a_driver_may_stop_while_the_pc_wakes() {
        let stop = || Say::Failed("The driver stopped.".into());
        let ready = || Say::Ready { goes: USUAL, bluetooth: false };
        for ends in [|r, s| vec![r, s], |_, s| vec![s], |_, _| vec![Say::Never("It has no outputs.".into())]] {
            for was in [Went::Trying, Went::Well { blip: false }] {
                let mut s = tries(driver());
                s.app.hear_fast().unwrap().went = was.clone();
                let _on = plays(&mut s);
                s.app.side.watch.sleep();
                for n in 0..3 {
                    says(&mut s, ends(ready(), stop()), true);
                    assert!(fast(&mut s) && went(&s) == was, "stop {n}: {:?}, {:?}", went(&s), s.app.side.waits);
                }
                s.app.side.watch.age(Duration::from_secs(16));
                for _ in 0..2 {
                    says(&mut s, ends(ready(), stop()), true);
                    logic(&mut s);
                }
                assert!(!fast(&mut s), "awake");
            }
        }
    }

    /// Nothing wrong with the way: it waits for the next time.
    #[test]
    fn a_busy_driver_is_tried_another_time() {
        for well in [false, true] {
            let mut s = tries(driver());
            if well {
                s.app.hear_fast().unwrap().went = Went::Well { blip: false };
            }
            let was = went(&s);
            says(&mut s, vec![Say::Failed("Another program has it.".into())], true);
            logic(&mut s);
            windows_with(&mut s, "Another program has it. So it goes through Windows this time.");
            assert_eq!(went(&s), was);
            s.app.set_hear(false);
            logic(&mut s);
            s.app.set_hear(true);
            assert!(fast(&mut s), "next time");
            // Unplugged: that's waited for, and then it's the faster way again.
            s.app.outputs.clear();
            says(&mut s, vec![Say::Failed("It isn't connected.".into())], true);
            logic(&mut s);
            logic(&mut s);
            assert_eq!((s.app.side.missing.as_deref(), went(&s)), (Some("Headphones"), was));
            s.app.outputs.push("Headphones".into());
            assert!(fast(&mut s) && s.app.side.missing.is_none());
            // It can't be: for good, but for the person.
            says(&mut s, vec![Say::Never("Its buffer is too large.".into())], true);
            logic(&mut s);
            assert_eq!(went(&s), Went::Badly("Its buffer is too large.".into()));
            windows_with(&mut s, "");
        }
        // Windows' own steps have no one to wait for.
        let mut s = tries(Way::Steps);
        says(&mut s, vec![Say::Failed("No.".into())], true);
        logic(&mut s);
        assert_eq!(went(&s), Went::Badly("No.".into()));
    }

    #[test]
    fn a_driver_gets_one_new_start() {
        for well in [false, true] {
            let mut s = tries(driver());
            for n in 0..2 {
                drop(plays(&mut s));
                if well {
                    s.app.hear_fast().unwrap().went = Went::Well { blip: false };
                }
                says(&mut s, vec![Say::Ready { goes: USUAL, bluetooth: false }, Say::Failed("A new start.".into())], true);
                logic(&mut s);
                assert_eq!(fast(&mut s), n == 0, "start {n}");
            }
            assert_eq!(went(&s), if well { Went::Well { blip: false } } else { Went::Badly("It stopped by itself twice.".into()) });
            windows_with(&mut s, if well { "It stopped by itself twice. So it goes through Windows until Tacet starts again." } else { "" });
        }
    }

    /// Awake again, the mic is started anew: not the driver's doing.
    #[test]
    fn sleep_isnt_the_drivers_fault() {
        let mut s = tries(driver());
        let _on = plays(&mut s);
        s.app.side.watch.sleep();
        breaks(&mut s);
        gap(&mut s);
        assert!(fast(&mut s) && went(&s) == Went::Trying);
        s.app.side.watch.age(LONG);
        breaks(&mut s);
        assert!(matches!(went(&s), Went::Badly(_)), "later on it is");
    }

    /// Two in a row are too many, not two in an evening.
    #[test]
    fn a_new_start_long_ago_is_forgotten() {
        let mut s = tries(driver());
        for n in 0..3 {
            says(&mut s, vec![Say::Ready { goes: USUAL, bluetooth: false }, Say::Failed("A new start.".into())], true);
            s.app.side.run.as_mut().unwrap().start -= Duration::from_secs(601);
            logic(&mut s);
            assert!(fast(&mut s), "start {n}");
        }
    }

    /// The driver that plays isn't loaded a second time to ask what it has.
    #[test]
    fn what_plays_isnt_asked_again() {
        let mut s = tries(driver());
        let Way::Driver { id, .. } = driver() else { unreachable!() };
        let has = Channels { ins: vec!["In 1".into()], outs: vec!["Out 1".into(), "Out 2".into()], sizes: vec![64] };
        let _on = says(&mut s, vec![Say::Has(has.clone())], false);
        logic(&mut s);
        assert_eq!(s.app.side.ask_channels(&id), Some(has));
        assert!(s.app.side.channels.is_none());
    }

    /// One that went well before stays saved, but rests until the next start or until it's asked for.
    #[test]
    fn three_gaps_in_a_minute_end_it_for_today() {
        let mut s = tries(driver());
        let _on = plays(&mut s);
        s.app.side.watch.age(LONG);
        logic(&mut s);
        for n in 0..3 {
            assert!(fast(&mut s), "gap {n}");
            gap(&mut s);
            s.app.side.watch.age(Duration::from_secs(5));
        }
        assert_eq!(went(&s), Went::Well { blip: false });
        let note = "The sound had 3 gaps within a minute. So it goes through Windows until Tacet starts again.";
        windows_with(&mut s, note);
        s.app.set_hear(false);
        logic(&mut s);
        s.app.set_hear(true);
        windows_with(&mut s, note);
        s.app.try_fast(driver());
        assert!(fast(&mut s));
    }

    /// Gaps there were before don't count against it (watch.rs has the numbers).
    #[test]
    fn a_pc_with_gaps_of_its_own_can_keep_it() {
        let mut s = app();
        s.app.set_hear(true);
        for _ in 0..2 {
            gap(&mut s);
            s.app.side.watch.age(Duration::from_secs(10));
        }
        s.app.try_fast(Way::Steps);
        logic(&mut s);
        let _on = plays(&mut s);
        s.app.side.watch.age(Duration::from_secs(15));
        gap(&mut s);
        s.app.side.watch.age(Duration::from_secs(16));
        logic(&mut s);
        assert_eq!(went(&s), Went::Well { blip: false });
    }

    #[test]
    fn it_is_for_one_mic_on_one_pair_of_headphones() {
        let changes: [fn(&mut App); 3] = [
            |a| a.saved.devices.input = "Other mic".into(),
            |a| a.saved.devices.input_channel = Some(1),
            |a| a.saved.devices.monitor = Some("Other headphones".into()),
        ];
        for (n, change) in changes.into_iter().enumerate() {
            let mut s = tries(driver());
            change(&mut s.app);
            assert!(!fast(&mut s), "change {n}");
            s.app.stop_fast();
            assert_eq!(went(&s), Went::Trying, "change {n}: it's another one's");
        }
        let mut s = tries(driver());
        s.app.stop_fast();
        assert!(!fast(&mut s) && matches!(went(&s), Went::Badly(_)));
        s.app.set_hear(false);
        s.app.saved.hear.fast = None;
        s.app.try_fast(driver());
        assert_eq!((s.app.saved.hear.fast.take(), s.app.hearing.note.as_deref()), (None, Some("Turn on Hear myself first.")));
    }

    #[test]
    fn an_offer_is_only_an_offer() {
        let mut s = app();
        s.app.set_hear(true);
        s.app.saved.hear.raw = true;
        logic(&mut s);
        let found = |s: &mut Shot, what: Found| {
            let (tx, rx) = channel();
            tx.send(what).unwrap();
            s.app.side.found = Some(rx);
            logic(s);
        };
        found(&mut s, Ok(driver()));
        assert!(s.app.hearing.offer == Some(driver()) && !fast(&mut s) && s.app.saved.hear.fast.is_none());
        s.app.try_fast(driver());
        logic(&mut s);
        found(&mut s, Ok(driver()));
        assert_eq!(s.app.hearing.offer, None, "it's taken");
        // Another device: asked again. Why there's none is said once it plays.
        s.app.saved.devices.input = "Other mic".into();
        logic(&mut s);
        found(&mut s, Err(Some("Why not.".into())));
        assert_eq!((s.app.hearing.offer.clone(), s.app.hearing.note.clone()), (None, None));
        let _on = plays(&mut s);
        logic(&mut s);
        assert_eq!(s.app.hearing.note.as_deref(), Some("Why not."));
    }

    /// What's on the disk after a crash, and in saves from before all this.
    #[test]
    fn the_next_start_knows_how_it_went() {
        let of = |way, went| Hear { raw: true, fast: Some(Fast { mic: "Microphone".into(), channel: Some(1), out: "Headphones".into(), way, went }), ..Default::default() };
        let picked = Way::Driver { id: "{1}".into(), name: "Maker \"ASIO\"".into(), picks: Some([0, 2, 3]), size: Some(32) };
        for way in [Way::Steps, driver(), picked] {
            for went in [Went::Trying, Went::Well { blip: true }, Went::Well { blip: false }, Went::Badly("Why.".into())] {
                let mut hear = of(way.clone(), went.clone());
                let saved = Saved { hear: hear.clone(), ..Default::default() };
                assert!(crate::parse_saved(Some(&ron::to_string(&saved).unwrap())).unwrap().hear == hear);
                hear.at_start(None);
                let now = hear.fast.unwrap().went;
                assert_eq!(now, if went == Went::Trying { Went::Badly("Tacet or the PC stopped while it was tried.".into()) } else { went });
            }
        }
        // The safe copy is the newer one: eframe's file is from before the try.
        let mut hear = Hear::default();
        hear.at_start(Some(of(driver(), Went::Trying)));
        assert!(!hear.raw && matches!(hear.fast.unwrap().went, Went::Badly(_)));
        assert!(crate::parse_saved(Some("(hear:(raw:true,raw_db:3.0))")).unwrap().hear == Hear { raw: true, raw_db: 3.0, ..Default::default() });
    }
}
