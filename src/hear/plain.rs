//! A Mac's side of Hear myself: cpal's streams with small buffers, raw in the helper process and
//! cleaned in Tacet itself. Not tried on a Mac yet: neither the sound, nor whether the helper may
//! use the mic with Tacet's permission. Windows' tests build it too, and can run it on the test cables.

use super::flow::{Flow, Voice};
use super::{Goes, Knobs, Say, Source, tell};
use crate::audio::{find, mix_down};
use crate::dsp::SR;
use cpal::traits::{DeviceTrait, StreamTrait};
use ringbuf::HeapRb;
use ringbuf::traits::{Consumer, Producer, Split};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Nothing to wake here: the headphones ask when they want more.
#[cfg(not(windows))]
pub struct Wake;

#[cfg(not(windows))]
impl Wake {
    pub fn new() -> Self {
        Self
    }

    pub fn wake(&self) {}
}

/// As the device runs, but so many frames at a time where it can.
fn small(c: &cpal::SupportedStreamConfig, frames: u32) -> cpal::StreamConfig {
    let buffer_size = match *c.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => cpal::BufferSize::Fixed(frames.clamp(min, max)),
        cpal::SupportedBufferSize::Unknown => cpal::BufferSize::Default,
    };
    cpal::StreamConfig { buffer_size, ..c.config() }
}

/// Plays `from` on `out` until `knobs` stop it.
pub fn listen(from: Source, out: &str, knobs: &Arc<Knobs>, say: &mut dyn FnMut(Say)) -> Result<(), String> {
    let es = |e: cpal::Error| e.to_string();
    let error = Arc::new(Mutex::new(None));
    let on_error = || {
        let error = error.clone();
        move |e: cpal::Error| {
            if !matches!(e.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied) {
                *error.lock().unwrap() = Some(e.to_string());
            }
        }
    };
    let (top, cushion) = from.limits();
    // A process of its own has buffers of its own. In Tacet a device has the same one for all.
    let frames = if matches!(from, Source::Mic(..)) { 64 } else { 128 };
    // How old the mic's last sample was when it came here, and the whole way, in microseconds.
    let (age, whole) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let (mut ring, rate_in, _mic) = match from {
        Source::Tacet(ring, _) => (ring, SR as u32, None),
        Source::Mic(name, channel, _) => {
            let mic = find(true, &name)?;
            let cfg = mic.default_input_config().map_err(es)?;
            let (rate, ch, age) = (cfg.sample_rate(), cfg.channels() as usize, age.clone());
            let channel = channel.map(usize::from).filter(|&c| c < ch);
            let (mut to, ring) = HeapRb::<f32>::new(rate as usize / 2).split();
            let mut mono = Vec::new();
            let heard = move |d: &[f32], info: &cpal::InputCallbackInfo| {
                mix_down(d, ch, channel, &mut mono);
                to.push_slice(&mono);
                let (ts, len) = (info.timestamp(), Duration::from_secs_f64(mono.len() as f64 / rate as f64));
                age.store(ts.callback.duration_since(ts.capture).saturating_sub(len).as_micros() as u32, Relaxed);
            };
            let stream = mic.build_input_stream(small(&cfg, frames), heard, on_error(), None).map_err(es)?;
            stream.play().map_err(es)?;
            (ring, rate, Some(stream))
        }
    };
    let ears = find(false, out)?;
    let cfg = ears.default_output_config().map_err(es)?;
    let (rate, ch) = (cfg.sample_rate() as f64, cfg.channels() as usize);
    let mut flow = Flow::new(Voice::new(rate_in as f32, top), rate_in, rate as u32, frames as usize, cushion);
    let mut new = Vec::with_capacity(rate_in as usize);
    let (start, k, w) = (Instant::now(), knobs.clone(), whole.clone());
    let play = move |d: &mut [f32], info: &cpal::OutputCallbackInfo| {
        let now = start.elapsed().as_secs_f64() * rate;
        new.clear();
        new.extend(ring.pop_iter());
        if !new.is_empty() {
            flow.block(now, 0, &mut new, &k);
        }
        // The devices' own numbers, and what's in line here.
        let (ts, had) = (info.timestamp(), flow.queue.len());
        let ahead = ts.playback.duration_since(ts.callback) + Duration::from_secs_f64(had as f64 / rate);
        w.store(age.load(Relaxed) + ahead.as_micros() as u32, Relaxed);
        flow.pull(now, had, d.len() / ch);
        for fr in d.chunks_mut(ch) {
            fr.fill(flow.queue.pop_front().unwrap_or(0.0));
        }
    };
    let stream = ears.build_output_stream(small(&cfg, frames), play, on_error(), None).map_err(es)?;
    stream.play().map_err(es)?;
    say(Say::Ready { goes: Goes::Mac, bluetooth: super::bluetooth(out) });
    let mut told = f32::NEG_INFINITY;
    while !knobs.stop.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
        if knobs.howled.swap(false, Relaxed) {
            say(Say::Howl);
        }
        if let Some(e) = error.lock().unwrap().take() {
            return Err(e);
        }
        tell(&mut told, whole.load(Relaxed) as f32 / 1000.0, say);
    }
    std::thread::sleep(Duration::from_millis(50)); // time for the fade to get out
    Ok(())
}
