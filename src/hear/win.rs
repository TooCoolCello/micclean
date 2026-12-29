//! Windows' side of Hear myself: the headphones (and for the raw way the mic) through WASAPI, shared
//! with every other app. The headphones get short steps where they have any. The mic keeps its usual
//! ones: Windows would change them for Tacet's own stream of it too, so that's a faster way to try.

use super::flow::{Flow, Voice};
use super::side::Found;
use super::{Goes, Knobs, Say, Source, Way, asio, tell};
use crate::audio::{encode, mix_down, pro_audio_priority, wasapi_err};
use crate::dsp::SR;
use crate::logfile;
use ringbuf::traits::Consumer;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use wasapi::{AudioCaptureClient, AudioClient, AudioClientProperties, DeviceEnumerator, Direction, SampleType, StreamCategory, StreamMode, StreamOption, TimingMode};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};

/// Wakes the listening side when Tacet has the next cleaned block for it.
pub struct Wake(HANDLE);

// SAFETY: an event handle works from any thread, and is only closed with the last owner.
unsafe impl Send for Wake {}
unsafe impl Sync for Wake {}

impl Wake {
    pub fn new() -> Self {
        // SAFETY: no name, default security; resets itself when a wait sees it.
        Self(unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) })
    }

    pub fn wake(&self) {
        // SAFETY: open as long as this lives.
        unsafe { SetEvent(self.0) };
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        // SAFETY: made in new(), closed only here.
        unsafe { CloseHandle(self.0) };
    }
}

/// A device opened shared and event driven.
pub(super) struct Dev {
    pub client: AudioClient,
    pub event: wasapi::Handle,
    pub rate: u32,
    pub ch: usize,
    width: usize,
    float: bool,
    /// Frames it moves at a time.
    pub period: usize,
    /// It has no shorter period than its usual one.
    pub fixed: bool,
}

/// Its usual period, or the shortest from `least` frames (at 48 kHz) on.
pub(super) fn open(dir: Direction, name: &str, least: Option<u32>) -> Result<Dev, String> {
    open_at(dir, name, least).map_err(wasapi_err)
}

/// Not opened yet: only its format and its periods, the shorter ones if it has any. Those take
/// Windows 10 1607.
pub(super) fn look(dir: Direction, name: &str) -> Result<(AudioClient, wasapi::WaveFormat, Option<wasapi::SharedModeEnginePeriod>), wasapi::WasapiError> {
    let client = DeviceEnumerator::new()?.get_device_collection(&dir)?.get_device_with_name(name)?.get_iaudioclient()?;
    // Without the driver's own effects, which take time. A device that has no such way keeps them.
    let _ = client.set_properties(AudioClientProperties::new().set_category(StreamCategory::Other).set_option(StreamOption::Raw));
    let fmt = client.get_mixformat()?;
    let shorter = client.get_shared_mode_engine_period(&fmt).ok().filter(|p| p.min < p.default);
    Ok((client, fmt, shorter))
}

fn open_at(dir: Direction, name: &str, least: Option<u32>) -> Result<Dev, wasapi::WasapiError> {
    let (mut client, fmt, shorter) = look(dir, name)?;
    let rate = fmt.get_samplespersec();
    let period = if let Some((least, p)) = least.zip(shorter.as_ref()) {
        let period = (least * rate / 48_000).max(p.min).next_multiple_of(p.fundamental.max(1)).min(p.default);
        client.initialize_shared_audio_stream(&fmt, TimingMode::Events, period)?;
        period as usize
    } else {
        let (period, _) = client.get_device_period()?;
        client.initialize_client(&fmt, &dir, &StreamMode::EventsShared { autoconvert: false, buffer_duration_hns: period })?;
        // Rounded: 448 frames at 44.1 kHz are 101587.3 of these, and one frame short counts each step as two.
        ((period * rate as i64 + 5_000_000) / 10_000_000) as usize
    };
    let event = client.set_get_eventhandle()?;
    let (ch, width) = (fmt.get_nchannels() as usize, fmt.get_bitspersample() as usize / 8);
    Ok(Dev { client, event, rate, ch, width, float: matches!(fmt.get_subformat(), Ok(SampleType::Float)), period, fixed: shorter.is_none() })
}

/// A faster way there is for this mic on these headphones, or what to say about why there's none.
/// Nothing is opened.
pub fn faster(mic: &str, channel: Option<u16>, out: &str) -> Found {
    let start = Instant::now();
    let _ = wasapi::initialize_mta();
    let found = asio::find(mic, channel, out).map(|(id, name)| Way::Driver { id, name, picks: None, size: None });
    let found = found.or_else(|why| if look(Direction::Capture, mic).is_ok_and(|l| l.2.is_some()) { Ok(Way::Steps) } else { Err(why) });
    logfile::line(&format!("A faster way for Hear myself: {found:?} (looked for {} ms)", start.elapsed().as_millis()));
    found.map_err(|why| why.contains("same audio interface").then(|| "Your mic and headphones are on different devices.".into()))
}

/// A mic (or a cable's output), read as mono.
pub(super) struct Mic {
    pub dev: Dev,
    capture: AudioCaptureClient,
    channel: Option<usize>,
    bytes: Vec<u8>,
    wide: Vec<f32>,
    mono: Vec<f32>,
}

impl Mic {
    /// `steps`: the shortest there are.
    pub fn open(name: &str, channel: Option<u16>, steps: bool) -> Result<Self, String> {
        let dev = open(Direction::Capture, name, steps.then_some(0))?;
        if !dev.float || dev.width != 4 {
            return Err(format!("{name} gives its sound in a format Tacet can't read"));
        }
        let capture = dev.client.get_audiocaptureclient().map_err(wasapi_err)?;
        let bytes = vec![0; dev.client.get_buffer_size().map_err(wasapi_err)? as usize * dev.ch * 4];
        // A channel the device no longer has mixes them all, as in audio.rs.
        let channel = channel.map(usize::from).filter(|&c| c < dev.ch);
        Ok(Self { capture, channel, bytes, wide: Vec::new(), mono: Vec::new(), dev })
    }

    /// Adds all it has to `out`. Returns when the last of it reached the device, in seconds on
    /// Windows' performance clock.
    pub fn take(&mut self, out: &mut Vec<f32>) -> Result<f64, String> {
        let mut end = 0.0;
        while let Some(n) = self.capture.get_next_packet_size().map_err(wasapi_err)?.filter(|&n| n > 0) {
            let n = (n as usize * self.dev.ch * 4).min(self.bytes.len());
            let (got, info) = self.capture.read_from_device(&mut self.bytes[..n]).map_err(wasapi_err)?;
            let bytes = &mut self.bytes[..got as usize * self.dev.ch * 4];
            if info.flags.silent {
                bytes.fill(0);
            }
            self.wide.clear();
            self.wide.extend(bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)));
            mix_down(&self.wide, self.dev.ch, self.channel, &mut self.mono);
            out.extend_from_slice(&self.mono);
            end = info.timestamp as f64 / 1e7 + got as f64 / self.dev.rate as f64;
        }
        Ok(end)
    }
}

/// Plays `from` on `out` until `knobs` stop it. Everything waits in one place, the headphones'
/// buffer, and each block goes there the moment it comes.
pub fn listen(from: Source, out: &str, knobs: &Knobs, say: &mut dyn FnMut(Say)) -> Result<(), String> {
    let _ = wasapi::initialize_mta();
    // Fewer than 2 ms would be missed more easily, and win little beside the mic's 10 ms. The usual
    // way when another program holds the period where it is.
    let ears = open(Direction::Render, out, Some(96)).or_else(|_| open(Direction::Render, out, None))?;
    let render = ears.client.get_audiorenderclient().map_err(wasapi_err)?;
    let clock = ears.client.get_audioclock().map_err(wasapi_err)?;
    let hz = clock.get_frequency().map_err(wasapi_err)?.max(1) as f64;
    let size = ears.client.get_buffer_size().map_err(wasapi_err)? as usize;
    let (top, cushion) = from.limits();
    let (mut mic, mut tacet) = match from {
        Source::Mic(name, channel, steps) => (Some(Mic::open(&name, channel, steps)?), None),
        Source::Tacet(ring, wake) => (None, Some((ring, wake))),
    };
    let rate_in = mic.as_ref().map_or(SR as u32, |m| m.dev.rate);
    let mut flow = Flow::new(Voice::new(rate_in as f32, top), rate_in, ears.rate, ears.period, cushion);
    let wakes = [ears.event.as_handle().0, mic.as_ref().map(|m| m.dev.event.as_handle().0).or(tacet.as_ref().map(|t| t.1.0)).expect("one of the two")];
    let (mut new, mut mono, mut bytes) = (Vec::with_capacity(rate_in as usize), Vec::with_capacity(size), vec![0; size * ears.ch * ears.width]);
    let bluetooth = super::bluetooth(out);
    ears.client.start_stream().map_err(wasapi_err)?;
    if let Some(m) = &mic {
        m.dev.client.start_stream().map_err(wasapi_err)?;
    }
    pro_audio_priority();
    let step = |d: &Dev| (d.period as f32 * 1000.0 / d.rate as f32, d.fixed);
    let (step, fixed) = mic.iter().map(|m| step(&m.dev)).fold(step(&ears), |a, b| if b.0 > a.0 { b } else { a });
    say(Say::Ready { goes: Goes::Windows { step, fixed }, bluetooth });
    let rate = ears.rate as f64;
    let start = Instant::now();
    // Frames in the headphones' buffer, and all that ever went in.
    let (mut held, mut written) = (0usize, 0u64);
    let (mut last_pull, mut last_mic) = (start, start);
    let (mut sum, mut looks, mut told, mut next) = (0.0, 0, f32::NEG_INFINITY, start + Duration::from_millis(500));
    let mut end = None;
    loop {
        // SAFETY: both handles live as long as what they came from.
        let woke = unsafe { WaitForMultipleObjects(2, wakes.as_ptr(), 0, 100) };
        let at = Instant::now();
        // Time for the fade to get out.
        if knobs.stop.load(Relaxed) && at >= *end.get_or_insert(at + Duration::from_millis(50)) {
            break;
        }
        let now = at.duration_since(start).as_secs_f64() * rate;
        if woke == WAIT_OBJECT_0 {
            // The headphones took a period (or two, when this thread was late).
            last_pull = at;
            let left = ears.client.get_current_padding().map_err(wasapi_err)? as usize;
            let times = held.saturating_sub(left).div_ceil(ears.period).max(1);
            flow.pull(now, held + flow.queue.len(), times * ears.period);
            held = left;
        } else if woke == WAIT_OBJECT_0 + 1 {
            new.clear();
            let mut heard = None;
            if let Some(m) = &mut mic {
                heard = Some(m.take(&mut new)?);
                last_mic = at;
            } else if let Some((ring, _)) = &mut tacet {
                new.extend(ring.pop_iter());
            }
            if new.is_empty() {
                continue;
            }
            flow.block(now, held, &mut new, knobs);
            // The driver's own numbers: when the last frame in line will play (what waits here and
            // in its buffer, plus what the headphones' clock says is still on its way), against
            // when the mic says it heard it. What a device keeps to itself isn't in there.
            let (played, qpc) = clock.get_position().map_err(wasapi_err)?;
            let plays = qpc as f64 / 1e7 + (written + flow.queue.len() as u64) as f64 / rate - played as f64 / hz;
            sum += plays - heard.unwrap_or_else(crate::audio::clock);
            looks += 1;
        }
        let n = flow.queue.len().min(size - held.min(size));
        if n > 0 {
            mono.clear();
            mono.extend(flow.queue.drain(..n));
            let bytes = &mut bytes[..n * ears.ch * ears.width];
            encode(&mono, ears.ch, ears.width, ears.float, bytes);
            render.write_to_device(n, bytes, None).map_err(wasapi_err)?;
            (held, written) = (held + n, written + n as u64);
        }
        if at >= next {
            if looks > 0 {
                tell(&mut told, (sum / looks as f64 * 1000.0) as f32, say);
            }
            (sum, looks, next) = (0.0, 0, at + Duration::from_millis(500));
        }
        if knobs.howled.swap(false, Relaxed) {
            say(Say::Howl);
        }
        if at - last_pull > Duration::from_secs(2) {
            return Err(format!("{out} stopped asking for sound"));
        }
        if mic.is_some() && at - last_mic > Duration::from_secs(2) {
            return Err("the mic stopped giving sound".into());
        }
    }
    let _ = ears.client.stop_stream();
    Ok(())
}

/// The interface's own driver. One stream of it, and what comes after that is hear/side.rs' choice.
pub fn driver(from: Source, out: &str, way: Way, knobs: &Arc<Knobs>, say: &mut dyn FnMut(Say)) -> Result<(), String> {
    let top = from.limits().0;
    let (Source::Mic(mic, channel, _), Way::Driver { id, name, picks, size }) = (from, way) else { return Ok(()) };
    let k = knobs.clone();
    let process = move |rate| {
        let mut voice = Voice::new(rate as f32, top);
        move |x: &mut [f32]| voice.process(x, &k)
    };
    let stream = match asio::open(&mic, channel, out, &id, picks, size, process) {
        Ok(s) => s,
        Err(asio::Refused::Busy(why)) => return Err(why),
        Err(asio::Refused::Never(why)) => {
            say(Say::Never(why));
            return Ok(());
        }
    };
    say(Say::Has(stream.has().clone()));
    say(Say::Ready { goes: Goes::Driver { name, size: stream.size(), rate: stream.rate() }, bluetooth: false });
    let mut told = f32::NEG_INFINITY;
    while !knobs.stop.load(Relaxed) {
        if !stream.running() {
            return Err("The driver stopped or asked for a new start.".into());
        }
        tell(&mut told, stream.delay_ms(), say);
        if knobs.howled.swap(false, Relaxed) {
            say(Say::Howl);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(50)); // time for the fade to get out
    Ok(())
}
