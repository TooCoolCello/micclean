//! VST3, VST2 (64-bit) and CLAP effect plugins in the rack.
//!
//! Searching runs each plugin file in a child copy of Tacet (`--scan-plugin`), so one that
//! crashes or hangs costs that file, not the app. Each plugin in the rack runs in a child copy
//! of its own too (`--plugin-host`, see the end of win.rs): a plugin that crashes or hangs
//! ends only that process, and Tacet carries on without it. The audio thread gets each
//! plugin's `Proc` through the mailbox; the GUI talks to its process through `Host`.
//!
//! The host is Windows only so far. On a Mac the rack has Tacet's own effects, and a plugin
//! in a settings file from Windows stays off.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
#[cfg(not(windows))]
pub use none::*;

/// Whether this build can search for and run plugins.
pub const SUPPORTED: bool = cfg!(windows);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Vst3,
    Clap,
    /// 64-bit only. Settings that hold one can't be read by builds before VST2 support.
    Vst2,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Vst3, Format::Vst2, Format::Clap];

    pub fn name(self) -> &'static str {
        match self {
            Format::Vst3 => "VST3",
            Format::Clap => "CLAP",
            Format::Vst2 => "VST2",
        }
    }

    /// From `name()`, any case: the scan child's argument.
    pub fn parse(s: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.name().eq_ignore_ascii_case(s))
    }
}

/// One effect in a plugin file, as a search found it.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Info {
    pub format: Format,
    /// The DLL itself (inside a .vst3 bundle, the one for this machine).
    pub path: PathBuf,
    /// VST3: the class ID as 32 hex digits. CLAP: the plugin ID. VST2: its unique ID in
    /// decimal, or "shell:<id>" for one inside a shell (Waves' WaveShell).
    pub uid: String,
    pub name: String,
    pub vendor: String,
}

/// A plugin in the rack, or in a preset's: which one, and its settings as it last saved them.
/// `Fx::Plugin { key }` points here.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub key: u32,
    pub info: Info,
    /// The plugin's own settings, hex.
    pub state: String,
    /// It crashed or hung while it ran: it stays unloaded until "Try again". (Before plugins
    /// had their own processes: it crashed Tacet.)
    pub crashed: bool,
}

/// Each loaded plugin's audio half, by key, for the audio thread.
pub type Procs = Vec<(u32, Arc<Mutex<Proc>>)>;

/// Why the window of a plugin without one can't open.
pub const NO_WINDOW: &str = "This plugin has no window";

/// A plugin file as it was when a search opened it. One that is still just so isn't opened again:
/// what it holds is in the saved list, or it holds nothing.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct File {
    pub size: u64,
    /// When it was last changed, in ms.
    pub time: u64,
    /// The way it was read (win::READER).
    pub reader: u32,
    /// Open it again next time all the same, after the search is done: it failed, or its list can
    /// change while it doesn't.
    pub again: bool,
    pub format: Format,
    pub path: PathBuf,
}

/// A search in progress: files opened of those that are new, the folder it is in, and the list (in
/// any order) and the files as they are by now.
#[derive(Default)]
pub struct Search {
    pub progress: (usize, usize),
    pub current_dir: String,
    pub list: Vec<Info>,
    pub files: Vec<File>,
    /// The list or the files changed since this was last cleared.
    pub news: bool,
    /// All that is new is read. Files to open again can still change the list.
    pub done: bool,
}

/// No plugin host: nothing is found and nothing loads.
#[cfg(not(windows))]
mod none {
    use super::*;

    pub struct Proc;

    impl Proc {
        pub fn process(&mut self, _: &mut [f32]) {}
    }

    pub struct Instance {
        pub editor_error: Option<String>,
    }

    impl Instance {
        pub fn editor_open(&self) -> bool {
            false
        }
        pub fn is_popped_out(&self) -> bool {
            false
        }
        pub fn open_editor(&mut self, _: Option<isize>, _: bool) {}
        pub fn pop_out(&mut self, _: Option<isize>, _: bool) {}
        pub fn dock_editor(&mut self, _: Option<isize>, _: i32, _: i32, _: i32, _: i32, _: bool) {}
        pub fn hide_docked(&mut self) {}
        pub fn close_editor(&mut self) {}
    }

    #[derive(Default)]
    pub struct Host {
        pub resend: bool,
    }

    impl Host {
        pub fn sync(&mut self, _: &[u32], _: &mut [Entry]) -> Option<Procs> {
            None
        }
        pub fn get(&self, _: u32) -> Option<&Result<Instance, String>> {
            None
        }
        pub fn get_mut(&mut self, _: u32) -> Option<&mut Result<Instance, String>> {
            None
        }
        pub fn hide_all_docked_except(&mut self, _: Option<u32>) {}
        pub fn retry(&mut self, _: u32) {}
        pub fn put_away(&mut self) {}
        pub fn warm_up(&mut self, _: std::collections::HashSet<PathBuf>) {}
        pub fn read_ahead(&mut self, _: &std::path::Path) {}
        pub fn window_ahead(&mut self, _: u32, _: Option<isize>, _: bool) {}
        pub fn idle(&mut self, _: &mut [Entry]) -> Vec<(u32, String)> {
            Vec::new()
        }
        pub fn settling(&self) -> bool {
            false
        }
        pub fn store(&mut self, _: &mut [Entry], _: std::time::Duration) {}
        pub fn shutdown(&mut self) {}
    }

    pub fn default_dirs() -> Vec<(PathBuf, Format)> {
        Vec::new()
    }

    pub fn search(_: Vec<PathBuf>, _: Vec<PathBuf>, list: Vec<Info>, files: Vec<File>) -> Arc<Mutex<Search>> {
        Arc::new(Mutex::new(Search { list, files, done: true, ..Default::default() }))
    }

    pub fn pick_folder(_: Option<isize>) -> Option<PathBuf> {
        None
    }

    /// The Mac's own file picker, through its script runner.
    pub fn pick_wav(_: Option<isize>) -> Option<PathBuf> {
        let ask = r#"POSIX path of (choose file with prompt "Choose a recording" of type {"wav", "com.microsoft.waveform-audio"})"#;
        let out = std::process::Command::new("/usr/bin/osascript").args(["-e", ask]).output().ok()?;
        let path = String::from_utf8(out.stdout).ok()?;
        Some(path.trim_end()).filter(|p| !p.is_empty()).map(PathBuf::from)
    }

    pub fn scan_main(_: &[String]) {}

    pub fn host_main(_: &[String]) {}
}
