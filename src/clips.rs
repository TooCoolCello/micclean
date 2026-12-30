//! Dev-only: MICCLEAN_KEEP_CLIPS=1 (set when starting Tacet, off by default, nowhere in the
//! UI) writes what you read to Smart setup (long pauses closed up, 30 s at most) and each test
//! recording to <data folder>\clips as 48 kHz mono float WAVs, for measuring the chain offline:
//! - `<time>-<smart|test>-raw.wav`: the mic as the chain gets it (after echo cancellation,
//!   before input gain), the clip Tacet itself keeps;
//! - `-clean.wav`: that clip rendered through the chain (dsp::render; echo cancellation isn't
//!   in it), with Smart setup's chosen settings for a Smart setup clip;
//! - `-mic.wav` and `-ref.wav` of a test recording, while echo cancellation is on and both run at
//!   48 kHz: the mic before the echo canceller (before input gain) and the reference it was given,
//!   frame by frame, so the canceller can be replayed;
//! - `-params.ron`: the settings the clean one used.
//!
//! MICCLEAN_RECORD_SECS=<n> (only with keep-clips) makes the test recording n seconds long
//! instead of 10.

use crate::dsp::{Params, Profiles, SR};
use std::path::{Path, PathBuf};

pub fn keep() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MICCLEAN_KEEP_CLIPS").is_ok_and(|v| v == "1"))
}

/// The test recording's length.
pub fn record_secs(default: usize) -> usize {
    let secs = std::env::var("MICCLEAN_RECORD_SECS").ok().and_then(|s| s.parse().ok());
    secs.filter(|&s| keep() && (1..=600).contains(&s)).unwrap_or(default)
}

fn dir() -> PathBuf {
    crate::os::settings_dir().join("clips")
}

/// 32-bit float, mono, 48 kHz.
pub fn write_wav(path: &Path, x: &[f32]) -> std::io::Result<()> {
    let n = (x.len() * 4) as u32;
    let mut b = Vec::with_capacity(44 + n as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + n).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&(SR as u32).to_le_bytes());
    b.extend_from_slice(&(SR as u32 * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&n.to_le_bytes());
    x.iter().for_each(|s| b.extend_from_slice(&s.to_le_bytes()));
    std::fs::write(path, b)
}

/// Writes one clip and its rendering, on a thread of its own (DeepFilterNet takes seconds).
/// `taps`: the mic before echo cancellation and the reference, when there were any.
pub fn save(kind: &'static str, raw: Vec<f32>, taps: Option<(Vec<f32>, Vec<f32>)>, p: Params, prof: Profiles) {
    if !keep() {
        return;
    }
    std::thread::spawn(move || {
        let t = crate::logfile::local_time();
        let stem = format!("{:04}-{:02}-{:02}-{:02}{:02}{:02}-{kind}", t.year, t.month, t.day, t.hour, t.minute, t.second);
        let d = dir();
        let go = || -> std::io::Result<()> {
            std::fs::create_dir_all(&d)?;
            write_wav(&d.join(format!("{stem}-raw.wav")), &raw)?;
            if let Some((mic, refs)) = &taps {
                write_wav(&d.join(format!("{stem}-mic.wav")), mic)?;
                write_wav(&d.join(format!("{stem}-ref.wav")), refs)?;
            }
            let p = Params { bypass: false, ..p };
            std::fs::write(d.join(format!("{stem}-params.ron")), ron::to_string(&p).unwrap_or_default())?;
            write_wav(&d.join(format!("{stem}-clean.wav")), &crate::dsp::render(&raw, &p, &prof))
        };
        // Not micclean.log: that's written from the GUI thread only.
        if let Err(e) = go() {
            let _ = std::fs::write(d.join(format!("{stem}-error.txt")), e.to_string());
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn wav_is_48k_mono_float() {
        let p = std::env::temp_dir().join(format!("micclean-clip-{}.wav", std::process::id()));
        super::write_wav(&p, &[0.5, -0.25]).unwrap();
        let b = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!((&b[..4], &b[8..16], b.len()), (&b"RIFF"[..], &b"WAVEfmt "[..], 52));
        assert_eq!((u16::from_le_bytes([b[20], b[21]]), u32::from_le_bytes(b[24..28].try_into().unwrap())), (3, 48000));
        assert_eq!(f32::from_le_bytes(b[48..52].try_into().unwrap()), -0.25);
    }
}
