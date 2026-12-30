//! Whether a faster way for Hear myself disturbs what the others hear: judged by the gaps Tacet
//! counts in it anyway. No device and no clock in here, so all of it is tested without one.

use super::Went;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long it plays before it's trusted.
const TRIAL: Duration = Duration::from_secs(30);
/// From its start: a driver may interrupt the mic once while it starts. Seen after about 1 s.
const START: Duration = Duration::from_secs(5);
/// Losses closer together than this are one gap.
const ONE: Duration = Duration::from_millis(500);
const MINUTE: Duration = Duration::from_secs(60);
/// Longer between two looks than Tacet ever takes, hidden or not: the PC slept.
const AWAY: Duration = Duration::from_secs(5);
/// How long its devices take to come back after that.
const WAKES: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct Watch {
    /// The gaps of the last minute without a faster way: what's usual here.
    gaps: VecDeque<Instant>,
    /// The last one, whatever played.
    last: Option<Instant>,
    /// When it was last looked at.
    seen: Option<Instant>,
    /// Nothing that happens before then counts.
    wakes: Option<Instant>,
    way: Option<Way>,
}

/// The faster way at work.
struct Way {
    trial: bool,
    /// Since when it plays.
    plays: Option<Instant>,
    /// Gaps in the minute before it: this PC has those without it.
    usual: usize,
    /// The one while it started.
    blip: bool,
    /// It took the mic to be opened again.
    reopened: bool,
    /// Something came from the mic since then.
    heard: bool,
    /// The ones after that.
    gaps: VecDeque<Instant>,
}

fn last_minute(gaps: &mut VecDeque<Instant>, now: Instant) -> usize {
    while gaps.front().is_some_and(|&t| now.duration_since(t) > MINUTE) {
        gaps.pop_front();
    }
    gaps.len()
}

impl Watch {
    /// The faster way is about to be opened.
    pub fn start(&mut self, now: Instant, trial: bool) {
        self.way = Some(Way { trial, plays: None, usual: last_minute(&mut self.gaps, now), blip: false, reopened: false, heard: false, gaps: VecDeque::new() });
    }

    /// It plays: from here on the trial counts.
    pub fn plays(&mut self, now: Instant) {
        if let Some(w) = &mut self.way {
            w.plays = Some(self.wakes.map_or(now, |t| t.max(now)));
        }
    }

    /// The PC slept, or Tacet's engine was off: nobody watched, so a trial starts over, once the
    /// devices are back.
    fn slept(&mut self, now: Instant) {
        if self.seen.replace(now).is_none_or(|t| now.duration_since(t) <= AWAY) {
            return;
        }
        self.wakes = Some(now + WAKES);
        if let Some(w) = &mut self.way {
            (w.plays, w.blip, w.reopened, w.heard) = (w.plays.and(self.wakes), false, false, false);
            w.gaps.clear();
        }
    }

    /// The mic broke at `at` and was just opened again: whether that's the one interruption a driver
    /// may cause while it starts. One that switches its buffer takes the mic away from Windows, and
    /// a gap before that is part of it.
    pub fn excuses(&mut self, at: Instant, now: Instant) -> bool {
        if self.waking(now) {
            return false;
        }
        let Some(w) = self.way.as_mut().filter(|w| !w.reopened && w.plays.is_none_or(|t| at.duration_since(t) < START)) else { return false };
        // Nobody could watch meanwhile, so a trial starts over, with a mic that has to be heard again.
        (w.blip, w.reopened, w.heard, w.plays) = (true, true, false, w.plays.and(Some(now)));
        true
    }

    /// The mic had to be started again: whether that's the faster way's fault.
    pub fn blames(&mut self, now: Instant) -> bool {
        !self.waking(now) && self.on()
    }

    /// The PC slept, and its devices may still be coming back.
    pub fn waking(&mut self, now: Instant) -> bool {
        self.slept(now);
        self.wakes.is_some_and(|t| now < t)
    }

    pub fn stop(&mut self) {
        self.way = None;
    }

    fn on(&self) -> bool {
        self.way.is_some()
    }

    pub fn trial(&self) -> bool {
        self.way.as_ref().is_some_and(|w| w.trial)
    }

    /// The mic isn't silent, if only by its noise.
    pub fn hears(&mut self, now: Instant) {
        if let Some(w) = &mut self.way {
            w.heard |= w.plays.is_some_and(|t| now.duration_since(t) >= START);
        }
    }

    /// Something of the sound was lost.
    pub fn gap(&mut self, now: Instant) {
        if self.last.is_some_and(|t| now.duration_since(t) < ONE) || self.wakes.is_some_and(|t| now < t) {
            return;
        }
        self.last = Some(now);
        match &mut self.way {
            Some(w) if !w.blip && w.plays.is_none_or(|t| now.duration_since(t) < START) => w.blip = true,
            Some(w) => w.gaps.push_back(now),
            None => {
                last_minute(&mut self.gaps, now);
                self.gaps.push_back(now);
            }
        }
    }

    /// What it came to: Well after a clean trial, once; Badly as soon as it disturbs the mic.
    pub fn look(&mut self, now: Instant) -> Option<Went> {
        self.slept(now);
        let w = self.way.as_mut()?;
        let gaps = last_minute(&mut w.gaps, now);
        if w.trial {
            // A trial is half a minute.
            if gaps > w.usual.div_ceil(2) {
                return Some(Went::Badly("The sound had a gap while Tacet tried it.".into()));
            }
            if w.plays.is_some_and(|t| now.duration_since(t) >= TRIAL) {
                w.trial = false;
                // A driver can leave Windows' mic open and silent: no gap, but the others hear nothing.
                return Some(if w.heard { Went::Well { blip: w.blip } } else { Went::Badly("Nothing came from your mic while Tacet tried it.".into()) });
            }
        } else if gaps >= 3 + w.usual {
            return Some(Went::Badly(format!("The sound had {gaps} gaps within a minute.")));
        } else if w.reopened && !w.heard && w.plays.is_some_and(|t| now.duration_since(t) >= TRIAL) {
            // It did well before, but this time the mic it took came back silent.
            return Some(Went::Badly("Nothing came from your mic after it started.".into()));
        }
        None
    }
}

#[cfg(test)]
impl Watch {
    /// As if `by` had passed since all of it.
    pub fn age(&mut self, by: Duration) {
        let way = self.way.iter_mut().flat_map(|w| w.gaps.iter_mut().chain(&mut w.plays));
        self.gaps.iter_mut().chain(&mut self.last).chain(&mut self.wakes).chain(way).for_each(|t| *t -= by);
    }

    /// As if the PC had slept since the last look.
    pub fn sleep(&mut self) {
        self.seen.iter_mut().for_each(|t| *t -= MINUTE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minute with gaps at `before`, then it starts at 0, plays from 1 s on, with gaps at `after`,
    /// looked at ten times a second for `secs`: what it came to, and when.
    fn run(trial: bool, before: &[f64], after: &[f64], secs: f64) -> Vec<(f64, Went)> {
        let zero = Instant::now() + Duration::from_secs(100);
        let at = |s: f64| zero + Duration::from_secs_f64(s + 100.0) - Duration::from_secs(100);
        let mut w = Watch::default();
        before.iter().for_each(|&t| w.gap(at(t)));
        w.start(zero, trial);
        let mut out = Vec::new();
        for n in 0..(secs * 10.0) as usize {
            let t = n as f64 / 10.0;
            if n == 10 {
                w.plays(at(t));
            }
            w.hears(at(t));
            after.iter().filter(|&&g| g >= t && g < t + 0.1).for_each(|_| w.gap(at(t)));
            out.extend(w.look(at(t)).map(|went| (t, went)));
            if matches!(out.last(), Some((_, Went::Badly(_)))) {
                break;
            }
        }
        out
    }

    fn well(blip: bool) -> Vec<(f64, Went)> {
        vec![(31.0, Went::Well { blip })]
    }

    fn badly(all: &[(f64, Went)]) -> Option<f64> {
        all.iter().find(|w| matches!(w.1, Went::Badly(_))).map(|w| w.0)
    }

    #[test]
    fn a_trial_ends_well_or_at_its_first_gap() {
        assert_eq!(run(true, &[], &[], 40.0), well(false), "clean");
        assert_eq!(run(true, &[], &[], 30.9), [], "not before its 30 s are over");
        assert_eq!(run(true, &[], &[0.4], 40.0), well(true), "a blip while it opens");
        assert_eq!(run(true, &[], &[2.5, 2.6, 2.7], 40.0), well(true), "one while it starts, in three pieces");
        assert_eq!(badly(&run(true, &[], &[0.4, 2.0], 40.0)), Some(2.0), "two while it starts");
        assert_eq!(badly(&run(true, &[], &[0.5, 0.6, 0.7, 0.8, 0.9, 1.25], 40.0)), Some(1.2), "a long one is no blip");
        assert_eq!(badly(&run(true, &[], &[6.5], 40.0)), Some(6.5), "any later");
        assert_eq!(badly(&run(true, &[], &[30.5], 40.0)), Some(30.5), "to its end");
    }

    /// What it did itself is no excuse for it when it's tried again.
    #[test]
    fn its_own_gaps_dont_count_as_usual() {
        let zero = Instant::now();
        let at = |s: u64| zero + Duration::from_secs(s);
        let mut w = Watch::default();
        w.start(at(0), true);
        w.plays(at(0));
        w.gap(at(10));
        assert!(matches!(w.look(at(10)), Some(Went::Badly(_))));
        w.stop();
        w.start(at(11), true);
        w.plays(at(11));
        assert_eq!(w.look(at(14)), None);
        w.gap(at(17));
        assert!(matches!(w.look(at(17)), Some(Went::Badly(_))), "the second time as well");
    }

    /// The PC slept, or Tacet's engine was off: that's no time without a gap, and what happens
    /// while the devices come back is nobody's fault.
    #[test]
    fn only_a_minute_that_was_watched_counts() {
        let zero = Instant::now();
        let at = |s: u64| zero + Duration::from_secs(s);
        let mut w = Watch::default();
        w.start(at(0), true);
        w.plays(at(0));
        assert!(w.look(at(1)).is_none() && w.blames(at(1)));
        w.gap(at(100));
        assert!(w.look(at(100)).is_none() && !w.blames(at(103)));
        w.gap(at(104));
        w.gap(at(110));
        for s in 101..145 {
            w.hears(at(s));
            assert_eq!(w.look(at(s)), None, "{s}");
        }
        assert!(w.blames(at(145)));
        assert_eq!(w.look(at(145)), Some(Went::Well { blip: false }));
        // It counts from there on, and one that was opened meanwhile does too.
        assert!(w.look(at(200)).is_none());
        w.start(at(201), true);
        w.plays(at(202));
        assert!(!w.blames(at(204)));
        (205..230).for_each(|s| assert!(w.look(at(s)).is_none(), "{s}"));
        w.gap(at(230));
        assert!(matches!(w.look(at(230)), Some(Went::Badly(_))));
    }

    #[test]
    fn a_trial_needs_a_mic_that_isnt_silent() {
        for (heard, kept) in [(4, false), (5, true), (29, true)] {
            let zero = Instant::now();
            let at = |s: u64| zero + Duration::from_secs(s);
            let mut w = Watch::default();
            w.start(at(0), true);
            w.plays(at(0));
            w.hears(at(heard));
            assert_eq!(matches!(w.look(at(30)), Some(Went::Well { .. })), kept, "only at {heard} s");
        }
    }

    /// The mic broke `broke` s after it started to play and was open again after `open` s: that's
    /// excused once, at its start, and a trial counts from there.
    #[test]
    fn the_mic_may_break_once_while_it_starts() {
        let zero = Instant::now();
        let at = |s: f64| zero + Duration::from_secs_f64(s);
        let playing = |trial| {
            let mut w = Watch::default();
            w.start(at(0.0), trial);
            w.plays(at(0.0));
            w
        };
        for (broke, open, excused) in [(0.0, 0.2, true), (1.0, 2.0, true), (4.9, 9.0, true), (5.0, 5.1, false), (20.0, 21.0, false)] {
            for trial in [true, false] {
                let mut w = playing(trial);
                (1..=open as u64).for_each(|s| assert_eq!(w.look(at(s as f64)), None));
                assert_eq!(w.excuses(at(broke), at(open)), excused, "{broke} s, trial {trial}");
                assert!(!w.excuses(at(open + 0.1), at(open + 1.0)), "a second one");
                assert!(w.blames(at(open + 1.0)));
            }
        }
        // Its half minute starts over, and only what comes from the mic after that counts: also for
        // one that did well before.
        for (trial, heard) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut w = playing(trial);
            w.gap(at(0.4));
            assert!(w.excuses(at(1.0), at(2.0)), "a gap before it is part of it");
            for s in 3..32 {
                if heard {
                    w.hears(at(s as f64));
                }
                assert_eq!(w.look(at(s as f64)), None, "{s}");
            }
            let went = w.look(at(32.0));
            let well = trial.then_some(Went::Well { blip: true });
            assert!(if heard { went == well } else { matches!(went, Some(Went::Badly(_))) }, "trial {trial}, heard {heard}: {went:?}");
        }
        // One that's trusted and didn't break has nothing to prove.
        let mut w = playing(false);
        (1..60).for_each(|s| assert_eq!(w.look(at(s as f64)), None));
        // A gap after it is one more.
        let mut w = playing(true);
        assert!(w.excuses(at(1.0), at(2.0)));
        w.gap(at(3.0));
        assert!(matches!(w.look(at(3.0)), Some(Went::Badly(_))));
        // No faster way, or it broke before that was open.
        assert!(!Watch::default().excuses(at(1.0), at(2.0)));
        let mut w = Watch::default();
        w.start(at(0.0), true);
        assert!(w.excuses(at(0.5), at(1.0)) && w.look(at(40.0)).is_none(), "the trial waits until it plays");
    }

    #[test]
    fn once_trusted_it_takes_three_gaps_in_a_minute() {
        assert_eq!(run(false, &[], &[10.0, 20.0, 75.0, 100.0], 150.0), [], "never three within one");
        assert_eq!(badly(&run(false, &[], &[10.0, 20.0, 65.0], 150.0)), Some(65.0));
        assert_eq!(badly(&run(false, &[], &[1.0, 10.0, 20.0], 150.0)), None, "the one at its start doesn't count");
        // Straight after its trial, too.
        assert_eq!(badly(&run(true, &[], &[40.0, 45.0, 50.0], 60.0)), Some(50.0));
    }

    /// A PC with gaps of its own doesn't blame the driver for them, only for more.
    #[test]
    fn gaps_there_were_before_dont_count_against_it() {
        assert_eq!(run(true, &[-40.0, -20.0], &[10.0], 40.0), well(false));
        assert_eq!(badly(&run(true, &[-40.0, -20.0], &[10.0, 15.0], 40.0)), Some(15.0));
        assert_eq!(badly(&run(true, &[-90.0, -70.0], &[10.0], 40.0)), Some(10.0), "longer ago than a minute");
        assert_eq!(run(false, &[-30.0, -10.0], &[10.0, 20.0, 30.0, 40.0], 60.0), []);
        assert_eq!(badly(&run(false, &[-30.0, -10.0], &[10.0, 20.0, 30.0, 40.0, 50.0], 60.0)), Some(50.0));
    }
}
