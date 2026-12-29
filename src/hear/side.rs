//! Keeps the listening side running, whatever the engine does, and the engine whatever this does: the
//! only thing between them is the mailbox the cleaned blocks come through. The raw way on Windows
//! runs in a helper process (`micclean --hear`, win.rs' host_main), everything else in a thread.

use super::*;
use crate::dsp::{Meters, Params, SR};
use crate::{audio, logfile, os};
use ringbuf::traits::Split;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// Seconds from one try to the next. After the last it gives up.
const WAITS: [u64; 4] = [1, 2, 4, 8];

const HOWLED: &str = "It started to howl, so Tacet turned it off. Use headphones.";
const BLUETOOTH: &str = "Your Bluetooth headphones add a delay of their own that Tacet can't shorten; wired ones don't.";

#[derive(Default)]
pub struct Side {
    /// What it plays, or tries to.
    job: Option<Job>,
    run: Option<Run>,
    /// When to start it (again). None: it gave up.
    next: Option<Instant>,
    tries: usize,
    /// The helper crashed, most likely in the driver's maker's code: from then on it goes without.
    crashed: bool,
    /// The headphones, or the mic for the raw way, that aren't plugged in. It waits for them.
    pub missing: Option<String>,
    /// The listening side's share of the delay.
    delay: Option<f32>,
    /// The helper before, until it let go of the devices.
    #[cfg(windows)]
    ending: Option<(std::process::Child, Instant)>,
}

/// The listening side at work. It ended when `says` does.
pub struct Run {
    pub how: How,
    pub says: Receiver<Say>,
    told: Option<Level>,
    start: Instant,
    ready: bool,
    why: Option<String>,
}

pub enum How {
    Thread(Arc<Knobs>),
    /// It ends when its stdin does.
    #[cfg(windows)]
    Helper(std::process::Child, std::process::ChildStdin),
}

impl Run {
    fn new(how: How, says: Receiver<Say>, why: Option<String>) -> Self {
        Self { how, says, told: None, start: Instant::now(), ready: false, why }
    }

    pub fn start(job: &Job, use_asio: bool, ear: &Mutex<Option<Feed>>) -> Self {
        #[cfg(windows)]
        if job.mic.is_some() {
            return Self::helper(job, use_asio).unwrap_or_else(|e| Self::new(How::Thread(Arc::default()), channel().1, Some(e)));
        }
        let _ = use_asio; // only the helper has it
        #[cfg(not(windows))]
        use plain::listen;
        #[cfg(windows)]
        use win::listen;
        let from = match job.mic.clone() {
            Some((mic, channel)) => Source::Mic(mic, channel),
            None => feed(ear),
        };
        let (tx, says) = channel();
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
        Self::new(How::Thread(knobs), says, None)
    }

    #[cfg(windows)]
    fn helper(job: &Job, use_asio: bool) -> Result<Self, String> {
        use std::io::BufRead;
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        use std::process::{Command, Stdio};
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, HIGH_PRIORITY_CLASS};
        let args = [serde_json::to_string(job).map_err(|e| e.to_string())?, if use_asio { "asio" } else { "windows" }.to_string()];
        let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        // A test program has no main() of ours: one of its tests is the helper (cables.rs).
        if cfg!(test) {
            cmd.args(["--exact", "hear::cables::the_helper", "--ignored", "--nocapture"]).env("MC_HELPER", args.join("\n"));
        } else {
            cmd.arg("--hear").args(args);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW | HIGH_PRIORITY_CLASS);
        let mut child = cmd.spawn().map_err(|e| format!("its process didn't start ({e})"))?;
        // SAFETY: the job and the child's handle are live.
        unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(crate::plugins::job(), child.as_raw_handle()) };
        let (stdin, stdout) = (child.stdin.take().expect("piped above"), child.stdout.take().expect("piped above"));
        let (tx, says) = channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(s) = serde_json::from_str(&line) {
                    hand_over(&tx, s);
                }
            }
            drop(tx);
            crate::wake();
        });
        Ok(Self::new(How::Helper(child, stdin), says, None))
    }

    /// Passes a new level on.
    pub fn turn(&mut self, l: Level) {
        if self.told.replace(l) == Some(l) {
            return;
        }
        match &mut self.how {
            How::Thread(knobs) => knobs.turn(l),
            // One that's gone says so itself, at the end of its `says`.
            #[cfg(windows)]
            How::Helper(_, stdin) => {
                use std::io::Write;
                let _ = serde_json::to_string(&l).map(|l| writeln!(stdin, "{l}").and_then(|()| stdin.flush()));
            }
        }
    }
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
            #[cfg(windows)]
            Some(How::Helper(child, _)) => self.ending = Some((child, Instant::now())),
            None => {}
        }
        self.delay = None;
    }

    /// Whether the helper before is gone. A driver of a headphone maker may only let one in.
    fn free(&mut self) -> bool {
        #[cfg(windows)]
        if let Some((child, since)) = &mut self.ending {
            if matches!(child.try_wait(), Ok(None)) {
                if since.elapsed() > Duration::from_secs(2) {
                    let _ = child.kill();
                }
                return false;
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
        let (d, raw) = (&self.saved.devices, self.saved.hear.raw);
        // Beside the real Tacet a test build stays off the headphones, too.
        let may = !d.input.is_empty() && (os::TEST_FEED.is_none() || audio::test_cables_only(d));
        let job = d.monitor.clone().filter(|_| may).map(|out| Job { out, mic: raw.then(|| (d.input.clone(), d.input_channel)) });
        if job != self.side.job {
            self.stop_hearing();
            self.hearing = Hearing::default();
            self.side = Side { job, next: Some(now), ..std::mem::take(&mut self.side) };
            (self.side.tries, self.side.crashed, self.side.missing) = (0, false, None);
        }
        let Some(job) = self.side.job.clone() else { return };

        let level = self.hear_level();
        let (mut howled, mut ended) = (false, None);
        if let Some(run) = &mut self.side.run {
            run.turn(level);
            loop {
                match run.says.try_recv() {
                    Ok(Say::Ready { way, bluetooth }) => {
                        run.ready = true;
                        self.hearing.note = bluetooth.then(|| BLUETOOTH.into());
                        logfile::line(&format!("Hear myself plays {} on {} ({way})", if raw { "the mic" } else { "the cleaned voice" }, job.out));
                    }
                    Ok(Say::Delay(ms)) => self.side.delay = Some(ms),
                    Ok(Say::Howl) => howled = true,
                    Ok(Say::Log(what)) => logfile::line(&format!("Hear myself: {what}")),
                    Ok(Say::Failed(why)) => run.why = Some(why),
                    Err(TryRecvError::Empty) => {
                        if !run.ready && run.start.elapsed() > Duration::from_secs(10) {
                            ended = Some((Some(format!("{} didn't answer", job.out)), false));
                        }
                        break;
                    }
                    Err(TryRecvError::Disconnected) => {
                        ended = Some((run.why.take(), run.ready && run.start.elapsed() > Duration::from_secs(60)));
                        break;
                    }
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
        if let Some((why, held)) = ended {
            self.stop_hearing();
            self.side.crashed |= why.is_none();
            let why = why.unwrap_or("it stopped by itself".into());
            logfile::line(&format!("Hear myself ended: {why}"));
            self.side.tries = if held { 0 } else { self.side.tries };
            self.side.next = WAITS.get(self.side.tries).map(|&s| now + Duration::from_secs(s));
            self.side.tries += 1;
            let then = if self.side.next.is_some() { "Tacet is trying again" } else { "Turn it off and on to try again" };
            self.hearing.note = Some(format!("It can't play: {why}. {then}."));
            self.refresh_devices(); // is it still there?
        }

        if self.side.run.is_none() && self.side.free() {
            let gone = Some(&job.out).filter(|o| !self.outputs.contains(o)).or(job.mic.as_ref().map(|m| &m.0).filter(|m| !self.inputs.contains(m)));
            if gone.is_some() {
                // The watchdog looks for it. Once it's back it starts afresh.
                (self.side.missing, self.side.next, self.side.tries, self.hearing.note) = (gone.cloned(), Some(now), 0, None);
            } else if self.side.next.is_some_and(|t| now >= t) {
                self.side.missing = None;
                if cfg!(test) {
                    return; // tests never open a device
                }
                let ear = self.shared.lock().unwrap().ear.clone();
                let mut run = Run::start(&job, !self.side.crashed, &ear);
                run.turn(level);
                self.side.run = Some(run);
            }
        }
        let before = if raw { Some(0.0) } else { self.engine.as_ref().map(|_| before(self.latency_us.0, &self.meters, &self.saved.params)) };
        let whole = before.zip(self.side.delay).map(|(a, b)| a + b);
        // The mic's part jumps about from block to block.
        self.hearing.delay = whole.map(|ms| self.hearing.delay.map_or(ms, |was| if raw { ms } else { was + (ms - was) * 0.05 }));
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
        s
    }

    fn logic(s: &mut Shot) {
        s.app.next_update_check = Instant::now() + Duration::from_secs(3600); // never asks GitHub
        let ctx = s.ctx.clone();
        eframe::App::logic(&mut s.app, &ctx, &mut eframe::Frame::_new_kittest());
    }

    /// Puts a listening side in that says this, and then ends if `ends`.
    fn says(s: &mut Shot, what: Vec<Say>, ends: bool) -> Option<std::sync::mpsc::Sender<Say>> {
        let (tx, rx) = channel();
        what.into_iter().for_each(|w| tx.send(w).unwrap());
        s.app.side.run = Some(Run::new(How::Thread(Arc::default()), rx, None));
        (!ends).then_some(tx)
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
        let on = says(&mut s, vec![Say::Ready { way: "a test".into(), bluetooth: true }, Say::Delay(4.0)], false);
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
        for s in [Say::Ready { way: "a \"b\"\nc".into(), bluetooth: false }, Say::Delay(3.25), Say::Howl, Say::Log("é".into())] {
            let line = serde_json::to_string(&s).unwrap();
            assert!(!line.contains('\n') && serde_json::from_str::<Say>(&line).unwrap() == s, "{line}");
        }
        let job = Job { out: "No such headphones".into(), mic: Some(("No such mic".into(), Some(1))) };
        let mut run = Run::start(&job, false, &Mutex::default());
        run.turn(Level { db: -4.5, mute: true });
        let said: Vec<Say> = std::iter::from_fn(|| run.says.recv_timeout(Duration::from_secs(20)).ok()).collect();
        assert!(said.iter().any(|s| matches!(s, Say::Failed(why) if why.contains("No such"))), "{said:?}");
        assert_eq!(run.says.try_recv(), Err(TryRecvError::Disconnected));
    }
}
