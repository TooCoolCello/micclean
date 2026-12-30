//! VST2's plugin interface (the AEffect struct, its opcodes and our host callback), written out
//! from the long-public layout every VST2 host shares: Steinberg no longer licenses the SDK.

use super::{Lib, on_main_thread};
use crate::dsp::{FRAME, SR};
use std::ffi::{CStr, c_char, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering::Relaxed};

pub type Dispatcher = unsafe extern "C" fn(*mut AEffect, i32, i32, isize, *mut c_void, f32) -> isize;
pub type ProcessFn = unsafe extern "C" fn(*mut AEffect, *const *const f32, *mut *mut f32, i32);
pub type HostCallback = unsafe extern "C" fn(*mut AEffect, i32, i32, isize, *mut c_void, f32) -> isize;
type Main = unsafe extern "C" fn(HostCallback) -> *mut AEffect;

#[repr(C)]
pub struct AEffect {
    pub magic: i32,
    pub dispatcher: Option<Dispatcher>,
    _process: Option<ProcessFn>,
    pub set_parameter: Option<unsafe extern "C" fn(*mut AEffect, i32, f32)>,
    pub get_parameter: Option<unsafe extern "C" fn(*mut AEffect, i32) -> f32>,
    pub num_programs: i32,
    pub num_params: i32,
    pub num_inputs: i32,
    pub num_outputs: i32,
    pub flags: i32,
    _reserved1: isize,
    _reserved2: isize,
    pub initial_delay: i32,
    _real_qualities: i32,
    _off_qualities: i32,
    _io_ratio: f32,
    _object: *mut c_void,
    _user: *mut c_void,
    pub unique_id: i32,
    pub version: i32,
    pub process_replacing: Option<ProcessFn>,
    _process_double: Option<unsafe extern "C" fn(*mut AEffect, *const *const f64, *mut *mut f64, i32)>,
    _future: [u8; 56],
}

const MAGIC: i32 = i32::from_be_bytes(*b"VstP");

// Plugin opcodes (effXxx).
pub const OPEN: i32 = 0;
pub const CLOSE: i32 = 1;
pub const SET_SAMPLE_RATE: i32 = 10;
pub const SET_BLOCK_SIZE: i32 = 11;
pub const MAINS_CHANGED: i32 = 12;
pub const EDIT_GET_RECT: i32 = 13;
pub const EDIT_OPEN: i32 = 14;
pub const EDIT_CLOSE: i32 = 15;
pub const EDIT_IDLE: i32 = 19;
pub const GET_CHUNK: i32 = 23;
pub const SET_CHUNK: i32 = 24;
const GET_PLUG_CATEGORY: i32 = 35;
const GET_EFFECT_NAME: i32 = 45;
const GET_VENDOR_STRING: i32 = 47;
pub const VENDOR_SPECIFIC: i32 = 50;
const SHELL_GET_NEXT_PLUGIN: i32 = 70;
pub const START_PROCESS: i32 = 71;
pub const STOP_PROCESS: i32 = 72;

pub const FLAG_HAS_EDITOR: i32 = 1;
const FLAG_CAN_REPLACING: i32 = 1 << 4;
pub const FLAG_PROGRAM_CHUNKS: i32 = 1 << 5;
const FLAG_IS_SYNTH: i32 = 1 << 8;

const CATEGORY_SHELL: isize = 10;

/// The editor's size, as effEditGetRect hands it back.
#[repr(C)]
pub struct ERect {
    pub top: i16,
    pub left: i16,
    pub bottom: i16,
    pub right: i16,
}

#[repr(C)]
struct TimeInfo {
    sample_pos: f64,
    sample_rate: f64,
    nanoseconds: f64,
    ppq_pos: f64,
    tempo: f64,
    bar_start_pos: f64,
    cycle_start_pos: f64,
    cycle_end_pos: f64,
    time_sig_numerator: i32,
    time_sig_denominator: i32,
    smpte_offset: i32,
    smpte_frame_rate: i32,
    samples_to_next_clock: i32,
    flags: i32,
}

/// What audioMasterGetTime hands out: stopped, 120 bpm, 4/4.
/// ponytail: the position never moves (VST3's does); count samples here if a plugin needs it.
static TIME: TimeInfo = TimeInfo {
    sample_pos: 0.0,
    sample_rate: SR as f64,
    nanoseconds: 0.0,
    ppq_pos: 0.0,
    tempo: 120.0,
    bar_start_pos: 0.0,
    cycle_start_pos: 0.0,
    cycle_end_pos: 0.0,
    time_sig_numerator: 4,
    time_sig_denominator: 4,
    smpte_offset: 0,
    smpte_frame_rate: 0,
    samples_to_next_clock: 0,
    flags: (1 << 9) | (1 << 10) | (1 << 13), // ppq, tempo and time signature valid
};

/// Which plugin of a shell (Waves' WaveShell) to make: audioMasterCurrentId's answer while the
/// shell's entry point runs. 0 for the shell itself. One plugin per process, so one value.
static SHELL_ID: AtomicI32 = AtomicI32::new(0);

/// The open editor's window, for audioMasterSizeWindow.
pub static EDITOR_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe fn copy_str(dst: *mut c_void, s: &CStr) {
    if !dst.is_null() {
        // SAFETY: the plugin hands a buffer of at least 64 bytes for these strings.
        unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), dst as *mut c_char, s.count_bytes() + 1) };
    }
}

unsafe extern "C" fn host(_: *mut AEffect, op: i32, index: i32, value: isize, ptr: *mut c_void, _: f32) -> isize {
    match op {
        1 => 2400,                                 // version
        2 => SHELL_ID.load(Relaxed) as isize,      // current id
        7 => &TIME as *const TimeInfo as isize,    // get time
        16 => SR as isize,                         // sample rate
        17 => FRAME as isize,                      // block size
        23 => if on_main_thread() { 1 } else { 2 }, // process level: user, realtime
        24 => 1,                                   // automation state: off
        15 => {
            // size window: the plugin's editor grew or shrank.
            let hwnd = EDITOR_HWND.load(Relaxed) as super::HWND;
            if hwnd.is_null() {
                return 0;
            }
            if let Some(w) = unsafe { super::win_state(hwnd) } {
                w.last.set((index, value as i32));
            }
            super::set_client_size(hwnd, index, value as i32);
            1
        }
        32 | 33 => {
            unsafe { copy_str(ptr, c"Tacet") };
            1
        }
        34 => 1,
        37 => {
            // can do
            if ptr.is_null() {
                return 0;
            }
            let ask = unsafe { CStr::from_ptr(ptr as *const c_char) }.to_bytes();
            matches!(ask, b"sizeWindow" | b"sendVstTimeInfo" | b"startStopProcess" | b"supportShell" | b"shellCategory") as isize
        }
        38 => 1, // language: English
        _ => 0,
    }
}

/// A made plugin: still to be opened with OPEN.
pub struct Effect(pub *mut AEffect);

impl Effect {
    /// Calls the plugin's dispatcher.
    ///
    /// # Safety
    /// The effect is live, and `ptr` is what `op` expects.
    pub unsafe fn call(&self, op: i32, index: i32, value: isize, ptr: *mut c_void, opt: f32) -> isize {
        match unsafe { (*self.0).dispatcher } {
            Some(d) => unsafe { d(self.0, op, index, value, ptr, opt) },
            None => 0,
        }
    }

    pub fn get(&self) -> &AEffect {
        // SAFETY: live until CLOSE, after which the Effect isn't used.
        unsafe { &*self.0 }
    }

    /// A string the plugin writes into a buffer.
    unsafe fn text(&self, op: i32) -> String {
        let mut b = [0u8; 256];
        unsafe { self.call(op, 0, 0, b.as_mut_ptr() as *mut c_void, 0.0) };
        CStr::from_bytes_until_nul(&b).map(|s| s.to_string_lossy().trim().to_string()).unwrap_or_default()
    }
}

/// Makes the plugin `uid` names ("<id>", or "shell:<id>" for one inside a shell).
///
/// # Safety
/// `lib` is a loaded VST2 library; GUI thread.
pub unsafe fn make(lib: &Lib, uid: &str) -> Result<Effect, String> {
    let shell = uid.strip_prefix("shell:").and_then(|s| s.parse().ok()).unwrap_or(0);
    SHELL_ID.store(shell, Relaxed);
    let main = lib.sym(c"VSTPluginMain").or_else(|| lib.sym(c"main")).ok_or("Not a VST2 plugin")?;
    // SAFETY: VST2's entry point, with the signature it's defined with.
    let e = unsafe { std::mem::transmute::<*const c_void, Main>(main)(host) };
    if e.is_null() || unsafe { (*e).magic } != MAGIC {
        return Err("The plugin couldn't be made".into());
    }
    let e = Effect(e);
    unsafe { e.call(OPEN, 0, 0, null_mut(), 0.0) };
    Ok(e)
}

/// The uid, name and vendor of an effect.
type About = (String, String, String);

/// The effects in the library, and whether it is a shell (Waves' WaveShell): then these are the
/// plugins inside, or none if nothing is installed for it yet.
///
/// # Safety
/// `lib` is a loaded VST2 library.
pub unsafe fn list(lib: &Lib) -> Result<(Vec<About>, bool), String> {
    let e = unsafe { make(lib, "")? };
    let a = e.get();
    let vendor = unsafe { e.text(GET_VENDOR_STRING) };
    let mut out = Vec::new();
    let shell = unsafe { e.call(GET_PLUG_CATEGORY, 0, 0, null_mut(), 0.0) } == CATEGORY_SHELL;
    if shell {
        loop {
            let mut b = [0u8; 256];
            let id = unsafe { e.call(SHELL_GET_NEXT_PLUGIN, 0, 0, b.as_mut_ptr() as *mut c_void, 0.0) } as i32;
            if id == 0 {
                break;
            }
            let name = CStr::from_bytes_until_nul(&b).map(|s| s.to_string_lossy().trim().to_string()).unwrap_or_default();
            out.push((format!("shell:{id}"), name, vendor.clone()));
        }
    } else if a.flags & FLAG_IS_SYNTH == 0 && a.num_inputs > 0 && a.num_outputs > 0 && a.flags & FLAG_CAN_REPLACING != 0 {
        // Effects only: an instrument can't take a voice.
        let mut name = unsafe { e.text(GET_EFFECT_NAME) };
        if name.is_empty() {
            name = lib.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        }
        out.push((a.unique_id.to_string(), name, vendor));
    }
    unsafe { e.call(CLOSE, 0, 0, null_mut(), 0.0) };
    Ok((out, shell))
}

/// Whether the plugin can run in Tacet: it processes in place (processReplacing).
pub fn usable(a: &AEffect) -> Result<(), String> {
    if a.flags & FLAG_CAN_REPLACING == 0 || a.process_replacing.is_none() {
        return Err("This plugin is too old to run here (no processReplacing)".into());
    }
    if a.num_outputs <= 0 {
        return Err("The plugin has no audio output".into());
    }
    Ok(())
}
