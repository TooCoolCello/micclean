//! A small ASIO host: your mic straight to your headphones through the audio interface's own
//! driver, past Windows' mixer. Written from the driver interface alone, without Steinberg's SDK.
//!
//! A driver calls back without saying which stream it means, so a process has one stream at a time
//! ([`STATE`]). It runs at whatever rate the interface has and never changes it, and the only sound
//! it opens is the one input and the two outputs asked for.

use super::Channels;
use Refused::{Busy, Never};
use std::cell::UnsafeCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};
use windows::Win32::Devices::FunctionDiscovery::{PKEY_Device_ContainerId, PKEY_Device_EnumeratorName};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, DEVICE_STATE_UNPLUGGED, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor, eCapture, eRender};
use windows_sys::Win32::System::Com::{CLSCTX_INPROC_SERVER, CLSIDFromString, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;
use windows_sys::core::{GUID, w};

// ---------------------------------------------------------------------------------------------
// The driver's side of the interface

/// The methods of a driver, in their order; the ones never called are only kept as places.
#[repr(C)]
struct Vtbl {
    _query: usize,
    _add_ref: usize,
    release: unsafe extern "system" fn(*mut Object) -> u32,
    init: unsafe extern "system" fn(*mut Object, *mut c_void) -> i32,
    _name: usize,
    _version: usize,
    _error: usize,
    start: unsafe extern "system" fn(*mut Object) -> i32,
    stop: unsafe extern "system" fn(*mut Object) -> i32,
    channels: unsafe extern "system" fn(*mut Object, *mut i32, *mut i32) -> i32,
    latencies: unsafe extern "system" fn(*mut Object, *mut i32, *mut i32) -> i32,
    sizes: unsafe extern "system" fn(*mut Object, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
    _can_rate: usize,
    rate: unsafe extern "system" fn(*mut Object, *mut f64) -> i32,
    _set_rate: usize,
    _clocks: usize,
    _set_clock: usize,
    _position: usize,
    channel: unsafe extern "system" fn(*mut Object, *mut Channel) -> i32,
    create: unsafe extern "system" fn(*mut Object, *mut Buffer, i32, i32, *const Callbacks) -> i32,
    dispose: unsafe extern "system" fn(*mut Object) -> i32,
    _panel: usize,
    _future: usize,
    output_ready: unsafe extern "system" fn(*mut Object) -> i32,
}

#[repr(C)]
struct Object {
    vtbl: *const Vtbl,
}

#[repr(C)]
struct Channel {
    index: i32,
    input: i32,
    active: i32,
    group: i32,
    kind: i32,
    name: [u8; 32],
}

/// One channel's two halves: the driver plays or records one while the other is ours.
#[repr(C)]
#[derive(Clone, Copy)]
struct Buffer {
    input: i32,
    channel: i32,
    halves: [*mut u8; 2],
}

#[repr(C)]
struct Callbacks {
    switch: extern "C" fn(i32, i32),
    rate_changed: extern "C" fn(f64),
    message: extern "C" fn(i32, i32, *mut c_void, *mut f64) -> i32,
    switch_time: extern "C" fn(*mut c_void, i32, i32) -> *mut c_void,
}

/// A driver object, released when dropped.
struct Driver(*mut Object);

impl Driver {
    fn load(id: &str) -> Result<Driver, Refused> {
        let id: Vec<u16> = id.encode_utf16().chain([0]).collect();
        let (mut class, mut p) = (GUID::from_u128(0), null_mut());
        // SAFETY: COM runs on this thread and the text ends in a zero. A driver's class id is its
        // interface's id too, so what comes back has the methods of a Vtbl.
        let bad = unsafe { CLSIDFromString(id.as_ptr(), &mut class) < 0 || CoCreateInstance(&class, null_mut(), CLSCTX_INPROC_SERVER, &class, &mut p) < 0 };
        if bad || p.is_null() { Err(Busy("The interface's ASIO driver didn't load.".into())) } else { Ok(Driver(p.cast())) }
    }

    fn vtbl(&self) -> &Vtbl {
        // SAFETY: a live COM object, which starts with the pointer to its methods.
        unsafe { &*(*self.0).vtbl }
    }

    fn init(&self, window: *mut c_void) -> bool {
        // SAFETY: a live object, on the thread that made it, as in the calls below.
        unsafe { (self.vtbl().init)(self.0, window) != 0 }
    }

    fn start(&self) -> bool {
        // SAFETY: as above; the buffers exist.
        unsafe { (self.vtbl().start)(self.0) == 0 }
    }

    fn stop(&self) {
        // SAFETY: as above.
        unsafe { (self.vtbl().stop)(self.0) };
    }

    fn rate(&self) -> Option<f64> {
        let mut hz = 0.0;
        // SAFETY: as above; writes one number.
        unsafe { (self.vtbl().rate)(self.0, &mut hz) == 0 }.then_some(hz)
    }

    /// From the converter to the program and back out, in samples.
    fn latency(&self) -> Option<i32> {
        let (mut i, mut o) = (0, 0);
        // SAFETY: as above; writes two numbers.
        unsafe { (self.vtbl().latencies)(self.0, &mut i, &mut o) == 0 }.then_some(i.saturating_add(o))
    }

    /// Smallest, largest, preferred and the step between sizes.
    fn sizes(&self) -> Option<[i32; 4]> {
        let [mut a, mut b, mut c, mut d] = [0; 4];
        // SAFETY: as above; writes four numbers.
        unsafe { (self.vtbl().sizes)(self.0, &mut a, &mut b, &mut c, &mut d) == 0 }.then_some([a, b, c, d])
    }

    /// Every channel's name and sample type: the inputs, then the outputs.
    fn channels(&self) -> Option<[Vec<(String, i32)>; 2]> {
        let (mut ins, mut outs) = (0, 0);
        // SAFETY: as above; writes two numbers.
        if unsafe { (self.vtbl().channels)(self.0, &mut ins, &mut outs) } != 0 {
            return None;
        }
        let list = |input, n| {
            let one = |index| {
                let mut c = Channel { index, input, active: 0, group: 0, kind: -1, name: [0; 32] };
                // SAFETY: as above; fills in the one struct.
                let ok = unsafe { (self.vtbl().channel)(self.0, &mut c) } == 0;
                let name = c.name.split(|&b| b == 0).next().unwrap_or_default();
                ok.then(|| (text(name), c.kind))
            };
            (0..n).map(one).collect::<Option<Vec<_>>>()
        };
        Some([list(1, ins)?, list(0, outs)?])
    }

    fn create(&self, buffers: &mut [Buffer; 3], size: i32) -> bool {
        // SAFETY: as above; the driver fills in the three buffers' halves, and CALLBACKS lives
        // as long as the process, because some drivers keep the pointer.
        unsafe { (self.vtbl().create)(self.0, buffers.as_mut_ptr(), 3, size, &CALLBACKS) == 0 }
    }

    fn dispose(&self) {
        // SAFETY: as above; nobody uses the buffers any more.
        unsafe { (self.vtbl().dispose)(self.0) };
    }

    /// Tells the driver the outputs are filled. False if it doesn't care to know.
    fn output_ready(&self) -> bool {
        // SAFETY: a live object; the one method that is also meant for the driver's own thread.
        unsafe { (self.vtbl().output_ready)(self.0) == 0 }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: gives back the one reference load() got.
        unsafe { (self.vtbl().release)(self.0) };
    }
}

/// A driver's text: UTF-8, or the PC's old code page. Most of those agree with Latin-1 on the letters
/// of western Europe.
fn text(b: &[u8]) -> String {
    str::from_utf8(b).map_or_else(|_| b.iter().map(|&b| b as char).collect(), Into::into)
}

// ---------------------------------------------------------------------------------------------
// The sound

/// The sample types there are here, all little-endian.
#[derive(Clone, Copy)]
enum Kind {
    I16,
    I24,
    I32,
    F32,
    F64,
}

impl Kind {
    fn of(asio: i32) -> Result<Kind, Refused> {
        match asio {
            16 => Ok(Kind::I16),
            17 => Ok(Kind::I24),
            18 => Ok(Kind::I32),
            19 => Ok(Kind::F32),
            20 => Ok(Kind::F64),
            _ => Err(Never("The interface's ASIO driver uses a sample type Tacet doesn't know.".into())),
        }
    }

    fn width(self) -> usize {
        match self {
            Kind::I16 => 2,
            Kind::I24 => 3,
            Kind::I32 | Kind::F32 => 4,
            Kind::F64 => 8,
        }
    }

    fn read(self, b: &[u8]) -> f32 {
        // Integers go to the top of an i32, so one scale fits all three.
        let int = |b: [u8; 4]| i32::from_le_bytes(b) as f32 / 2147483648.0;
        match self {
            Kind::I16 => int([0, 0, b[0], b[1]]),
            Kind::I24 => int([0, b[0], b[1], b[2]]),
            Kind::I32 => int([b[0], b[1], b[2], b[3]]),
            Kind::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Kind::F64 => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
        }
    }

    fn write(self, x: f32, b: &mut [u8]) {
        let int = ((x as f64 * 2147483648.0) as i32).to_le_bytes();
        match self {
            Kind::I16 => b.copy_from_slice(&int[2..]),
            Kind::I24 => b.copy_from_slice(&int[1..]),
            Kind::I32 => b.copy_from_slice(&int),
            Kind::F32 => b.copy_from_slice(&x.to_le_bytes()),
            Kind::F64 => b.copy_from_slice(&(x as f64).to_le_bytes()),
        }
    }
}

type Process = Box<dyn FnMut(&mut [f32]) + Send>;

/// The most the volume moves per sample: all the way in 10 ms, which nobody hears as a click.
fn step(rate: u32) -> f32 {
    100.0 / rate as f32
}

/// What the driver's call needs.
struct Io {
    driver: *mut Object,
    posts: bool,
    input: (Buffer, Kind),
    outputs: [(Buffer, Kind); 2],
    block: Vec<f32>,
    volume: f32,
    step: f32,
    process: Process,
}

impl Io {
    /// Allocates nothing and waits for nothing: the driver's own audio thread runs this.
    fn run(&mut self, half: usize) {
        let (buffer, kind) = self.input;
        // SAFETY: the driver gave this half as so many samples of that type, and it's ours until
        // the next call. Bytes have no alignment to get wrong.
        let input = unsafe { std::slice::from_raw_parts(buffer.halves[half], self.block.len() * kind.width()) };
        for (x, b) in self.block.iter_mut().zip(input.chunks_exact(kind.width())) {
            *x = kind.read(b);
        }
        (self.process)(&mut self.block);
        let ending = ENDING.load(Relaxed);
        let to = if ending > 0 { 0.0 } else { f32::from_bits(VOLUME.load(Relaxed)) };
        for x in &mut self.block {
            self.volume += (to - self.volume).clamp(-self.step, self.step);
            *x = if x.is_finite() { (*x * self.volume).clamp(-1.0, 1.0) } else { 0.0 };
        }
        if ending > 0 && self.volume == 0.0 {
            ENDING.store(ending.saturating_add(1), Relaxed);
        }
        for (buffer, kind) in self.outputs {
            // SAFETY: as above, and no other slice of it is alive.
            let output = unsafe { std::slice::from_raw_parts_mut(buffer.halves[half], self.block.len() * kind.width()) };
            for (x, b) in self.block.iter().zip(output.chunks_exact_mut(kind.width())) {
                kind.write(*x, b);
            }
        }
        if self.posts {
            // SAFETY: the driver is released only after IO is taken back from its calls.
            unsafe { ((*(*self.driver).vtbl).output_ready)(self.driver) };
        }
    }

    fn silence(&self) {
        for (buffer, kind) in self.outputs {
            for half in buffer.halves {
                // SAFETY: the driver's own buffer, as long as this. Zero is silence in every type.
                unsafe { half.write_bytes(0, self.block.len() * kind.width()) };
            }
        }
    }
}

/// Who may touch [`IO`]. FREE: no stream. OURS: the stream's own thread. READY: whichever call of the
/// driver comes first. CALLED: that call. So nothing locks, and nothing is freed under a call.
static STATE: AtomicU8 = AtomicU8::new(FREE);
const FREE: u8 = 0;
const OURS: u8 = 1;
const READY: u8 = 2;
const CALLED: u8 = 3;

struct Slot(UnsafeCell<Option<Io>>);
// SAFETY: only the one STATE names touches it, and each change of hands is an acquire and a release.
unsafe impl Sync for Slot {}
static IO: Slot = Slot(UnsafeCell::new(None));

/// What the output's volume in Windows comes to, as the bits of an f32.
static VOLUME: AtomicU32 = AtomicU32::new(0);
/// Not 0: fade out. Then it counts the blocks that ended silent.
static ENDING: AtomicU8 = AtomicU8::new(0);
/// How often the driver called.
static CALLS: AtomicU32 = AtomicU32::new(0);
/// The rate it was opened at.
static RATE: AtomicU32 = AtomicU32::new(0);
/// Why the driver wants to be opened anew: its delay changed, or something bigger.
static CHANGED: AtomicU8 = AtomicU8::new(0);
const DELAY: u8 = 1;
const RESET: u8 = 2;

static CALLBACKS: Callbacks = Callbacks { switch, rate_changed, message, switch_time };

extern "C" fn switch(half: i32, _direct: i32) {
    CALLS.fetch_add(1, Relaxed);
    if STATE.compare_exchange(READY, CALLED, Acquire, Relaxed).is_err() {
        return; // it isn't started yet, it's over, or another call is still in here
    }
    // SAFETY: STATE says this call has it.
    if let Some(io) = unsafe { &mut *IO.0.get() } {
        io.run(half as usize & 1);
    }
    STATE.store(READY, Release);
}

/// The same call with a time we don't read.
extern "C" fn switch_time(time: *mut c_void, half: i32, direct: i32) -> *mut c_void {
    switch(half, direct);
    time
}

extern "C" fn rate_changed(hz: f64) {
    if hz.round() as u32 != RATE.load(Relaxed) {
        CHANGED.store(RESET, Relaxed);
    }
}

extern "C" fn message(what: i32, value: i32, _: *mut c_void, _: *mut f64) -> i32 {
    match what {
        1 => matches!(value, 1..=4 | 6) as i32, // which of these do we know
        2 => 2,                                 // the version of ASIO we speak
        // Reset, or another buffer size.
        3 | 4 => {
            CHANGED.store(RESET, Relaxed);
            1
        }
        6 => {
            CHANGED.fetch_max(DELAY, Relaxed);
            1
        }
        _ => 0,
    }
}

// ---------------------------------------------------------------------------------------------
// The stream

/// Why there's no stream, in one plain sentence.
#[derive(Clone, PartialEq, Debug)]
pub enum Refused {
    /// It may work next time: unplugged, held by another program, not answering.
    Busy(String),
    /// Not the way things are set up now.
    Never(String),
}

impl From<Refused> for String {
    fn from((Busy(why) | Never(why)): Refused) -> String {
        why
    }
}

/// Your mic in your headphones, until it's dropped.
pub struct Stream {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    going: Going,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    running: AtomicBool,
}

/// What it came to once it plays.
#[derive(Default)]
struct Going {
    size: u16,
    rate: u32,
    delay: f32,
    has: Channels,
}

impl Stream {
    /// Samples at a time.
    pub fn size(&self) -> u16 {
        self.going.size
    }

    /// The interface's rate, in Hz.
    pub fn rate(&self) -> u32 {
        self.going.rate
    }

    /// Mic to headphones by the driver's own count: its buffers and what it says the interface adds.
    pub fn delay_ms(&self) -> f32 {
        self.going.delay
    }

    /// What its driver has to pick from.
    pub fn has(&self) -> &Channels {
        &self.going.has
    }

    /// False once the driver stopped or asked to be opened anew. Dropping this waits for it to close.
    pub fn running(&self) -> bool {
        self.shared.running.load(Acquire)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        // A driver can hang while it closes, too: then its thread is left behind as in start().
        let since = Instant::now();
        while self.thread.as_ref().is_some_and(|t| !t.is_finished()) && since.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The interface's own ASIO driver for this mic on these headphones (class id and name), or why
/// there's none. From names and the registry alone: nothing is loaded or opened.
pub fn find(mic: &str, channel: Option<u16>, out: &str) -> Result<(String, String), String> {
    let com = wasapi::initialize_mta().is_ok();
    let found = devices(eCapture).and_then(|ins| Ok(route(mic, channel, out, &ends(&ins), &ends(&devices(eRender)?), &drivers())?.0));
    if com {
        wasapi::deinitialize();
    }
    Ok(found?)
}

/// What there is to pick from. Loads the driver, so only the helper process may ask.
pub fn channels(id: &str) -> Result<Channels, String> {
    let room = Room::enter();
    Ok(Driver::load(id).and_then(|d| list(&d, &room))?)
}

fn list(driver: &Driver, room: &Room) -> Result<Channels, Refused> {
    if !driver.init(room.0) {
        return Err(Busy(NO_START.into()));
    }
    let ([ins, outs], sizes) = driver.channels().zip(driver.sizes()).ok_or(Busy(NO_LIST.into()))?;
    Ok(offered(&ins, &outs, sizes))
}

fn offered(ins: &[(String, i32)], outs: &[(String, i32)], sizes: [i32; 4]) -> Channels {
    let names = |all: &[(String, i32)]| all.iter().map(|(name, _)| name.clone()).collect();
    Channels { ins: names(ins), outs: names(outs), sizes: [16, 32, 64, 128, 256].into_iter().filter(|&n| allows(sizes, n as i32)).collect() }
}

const NO_START: &str = "The interface's ASIO driver didn't start. It may be unplugged, or in use by another program.";
const NO_LIST: &str = "The interface's ASIO driver doesn't say what it has.";

/// Opens mic to out through the ASIO driver with that class id. mic and out are Windows' names of
/// the two; channel is which channel of the mic, None its first. picks are the driver's own input
/// and its two outputs, None finds them by their names; size is samples at a time, None chooses.
/// process is made once the rate is known. It gets each mono block in place, on the driver's thread,
/// and what it leaves there plays on both sides of out, at the volume out has in Windows.
pub fn open<P: FnMut(&mut [f32]) + Send + 'static>(
    mic: &str,
    channel: Option<u16>,
    out: &str,
    id: &str,
    picks: Option<[u16; 3]>,
    size: Option<u16>,
    process: impl FnOnce(u32) -> P + Send + 'static,
) -> Result<Stream, Refused> {
    let (mic, out, id) = (mic.to_string(), out.to_string(), id.to_string());
    let plan = move || {
        let mut driver = drivers();
        driver.retain(|d| d.0 == id);
        if driver.is_empty() {
            return Err(Never("That ASIO driver isn't installed any more.".into()));
        }
        let outs = devices(eRender)?;
        let to = match picks {
            Some(p) => Where::Picked(p.map(usize::from)),
            None => {
                let (_, mic, out) = route(&mic, channel, &out, &ends(&devices(eCapture)?), &ends(&outs), &driver)?;
                Where::Named(mic, out)
            }
        };
        let device = outs.iter().find(|(n, _)| *n == out).ok_or_else(|| gone(&out))?;
        let volume = windows_volume(&device.1).ok_or(Busy(NO_VOLUME.into()))?;
        Ok(Plan { driver: Driver::load(&id)?, to, size, volume })
    };
    start(plan, process)
}

struct Plan {
    driver: Driver,
    to: Where,
    size: Option<u16>,
    volume: Box<dyn Fn() -> Option<f32>>,
}

/// The input and the two outputs among the driver's channels.
enum Where {
    Named(Spot, Spot),
    Picked([usize; 3]),
}

impl Where {
    fn find(&self, ins: &[(String, i32)], outs: &[(String, i32)]) -> Result<[usize; 3], Refused> {
        match *self {
            Where::Named(ref mic, ref out) => Ok([mic.find(ins, 0)?, out.find(outs, 0)?, out.find(outs, 1)?]),
            Where::Picked([i, l, r]) if i >= ins.len() || l.max(r) >= outs.len() => Err(Never("The interface doesn't have the channels you picked.".into())),
            Where::Picked([_, l, r]) if l == r => Err(Never("Pick two different outputs, left and right.".into())),
            Where::Picked(all) => Ok(all),
        }
    }
}

fn start<P: FnMut(&mut [f32]) + Send + 'static>(plan: impl FnOnce() -> Result<Plan, Refused> + Send + 'static, process: impl FnOnce(u32) -> P + Send + 'static) -> Result<Stream, Refused> {
    let shared = Arc::new(Shared::default());
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let theirs = shared.clone();
    let body = move || {
        let room = Room::enter();
        if let Err(e) = plan().and_then(|p| run(p, |rate| Box::new(process(rate)), &room, &theirs, &tx)) {
            let _ = tx.send(Err(e));
        }
    };
    let thread = std::thread::Builder::new().name("micclean asio".into()).spawn(body).map_err(|e| Busy(e.to_string()))?;
    let mut stream = Stream { shared, thread: Some(thread), going: Going::default() };
    // A driver can sit on a message box of its own. Then nobody waits for it: its thread closes
    // everything again when it gets that far. Tacet gives its helper 10 s, and Windows' way needs
    // some of them.
    match rx.recv_timeout(Duration::from_secs(6)) {
        Ok(going) => {
            stream.going = going?;
            Ok(stream)
        }
        Err(_) => {
            stream.thread = None;
            Err(Busy("The interface's ASIO driver doesn't answer.".into()))
        }
    }
}

/// Everything from the driver's start to its end, on the one thread its objects live on.
fn run(plan: Plan, process: impl FnOnce(u32) -> Process, room: &Room, shared: &Shared, ready: &SyncSender<Result<Going, Refused>>) -> Result<(), Refused> {
    let Plan { driver, to, size, volume } = plan;
    if !driver.init(room.0) {
        return Err(Busy(NO_START.into()));
    }
    let rate = match driver.rate().map(|hz| hz.round() as u32) {
        Some(hz @ 44100..=192000) => hz,
        Some(hz) if hz > 0 => return Err(Busy(format!("The interface runs at {hz} Hz. This needs 44100 to 192000."))),
        _ => return Err(Busy("The interface's ASIO driver doesn't say its sample rate.".into())),
    };
    let ([ins, outs], allowed) = driver.channels().zip(driver.sizes()).ok_or(Busy(NO_LIST.into()))?;
    let at = to.find(&ins, &outs)?;
    let kinds = [Kind::of(ins[at[0]].1)?, Kind::of(outs[at[1]].1)?, Kind::of(outs[at[2]].1)?];
    let (sizes, has) = (sizes(allowed, size, rate)?, offered(&ins, &outs, allowed));
    let loud = volume().ok_or(Busy(NO_VOLUME.into()))?;
    // It took so long that nobody waits any more.
    if shared.stop.load(Relaxed) {
        return Ok(());
    }

    let open = Open::claim(driver)?;
    VOLUME.store(loud.to_bits(), Relaxed);
    RATE.store(rate, Relaxed);
    let mut buffers = [0, 1, 2].map(|n| Buffer { input: (n == 0) as i32, channel: at[n] as i32, halves: [null_mut(); 2] });
    let size = sizes.into_iter().find(|&n| open.driver.create(&mut buffers, n)).ok_or(Busy("The interface's ASIO driver refused its buffers. Another program may be using it.".into()))?;
    if buffers.iter().any(|b| b.halves.contains(&null_mut())) {
        open.driver.dispose();
        return Err(Never("The interface's ASIO driver gave no buffers.".into()));
    }
    let [input, l, r] = std::array::from_fn(|n| (buffers[n], kinds[n]));
    let (posts, process) = (open.driver.output_ready(), process(rate));
    let io = Io { driver: open.driver.0, posts, input, outputs: [l, r], block: vec![0.0; size as usize], volume: 0.0, step: step(rate), process };
    io.silence();
    // SAFETY: OURS until the next line.
    unsafe { *IO.0.get() = Some(io) };
    STATE.store(READY, Release);

    if shared.stop.load(Relaxed) {
        return Ok(()); // the buffers took their time, too
    }
    if !open.driver.start() {
        return Err(Busy(NO_START.into()));
    }
    let since = Instant::now();
    while CALLS.load(Relaxed) == 0 {
        if since.elapsed() > QUIET {
            return Err(Busy("The interface's ASIO driver started, but no sound comes.".into()));
        }
        pump(Duration::from_millis(5));
    }
    let latency = open.driver.latency();
    // One that gives no number has at least a buffer each way.
    let samples = latency.filter(|&n| n > 0).unwrap_or(2 * size);
    shared.running.store(true, Release);
    let _ = ready.send(Ok(Going { size: size as u16, rate, delay: samples as f32 * 1000.0 / rate as f32, has }));

    // An interface that's unplugged often just stops calling.
    let (mut calls, mut since) = (0, Instant::now());
    while !shared.stop.load(Relaxed) && CHANGED.load(Relaxed) != RESET {
        // Some tell of a new delay on every start, and it's the one just read.
        if CHANGED.compare_exchange(DELAY, 0, Relaxed, Relaxed).is_ok() && open.driver.latency() != latency {
            break;
        }
        // The calls first: this thread may itself have been kept waiting.
        let now = CALLS.load(Relaxed);
        if now != calls {
            (calls, since) = (now, Instant::now());
        } else if since.elapsed() > QUIET {
            break;
        }
        if let Some(v) = volume() {
            VOLUME.store(v.to_bits(), Relaxed);
        }
        pump(Duration::from_millis(50));
    }
    // First, because a driver can hang while it closes.
    shared.running.store(false, Release);
    drop(open);
    Ok(())
}

/// How long a driver may go without a call.
const QUIET: Duration = Duration::from_secs(1);

/// The process's one open driver. Dropped, it closes down whatever got opened, in order.
struct Open {
    driver: Driver,
}

impl Open {
    fn claim(driver: Driver) -> Result<Open, Refused> {
        STATE.compare_exchange(FREE, OURS, Acquire, Relaxed).map_err(|_| Busy("Tacet has an ASIO driver open already.".into()))?;
        ENDING.store(0, Relaxed);
        CALLS.store(0, Relaxed);
        CHANGED.store(0, Relaxed);
        Ok(Open { driver })
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // OURS: it never got to its buffers.
        if STATE.load(Relaxed) != OURS {
            // The fade, then a whole block of silence in both halves. Not for long: it may be gone.
            ENDING.store(1, Relaxed);
            let since = Instant::now();
            while ENDING.load(Relaxed) < 4 && since.elapsed() < Duration::from_millis(250) {
                pump(Duration::from_millis(5));
            }
            self.driver.stop();
            while STATE.compare_exchange(READY, OURS, Acquire, Relaxed).is_err() {
                std::thread::sleep(Duration::from_millis(1)); // the last call is still in there
            }
            // SAFETY: OURS.
            if let Some(io) = unsafe { (*IO.0.get()).take() } {
                io.silence();
            }
            self.driver.dispose();
        }
        STATE.store(FREE, Release);
    }
}

/// COM and a window nobody sees, for the drivers that want one, on the stream's own thread.
struct Room(*mut c_void);

impl Room {
    fn enter() -> Room {
        // SAFETY: this thread's own COM and window, given back in drop. A child of HWND_MESSAGE is
        // never shown.
        unsafe {
            CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
            Room(wm::CreateWindowExW(0, w!("STATIC"), null(), 0, 0, 0, 0, 0, wm::HWND_MESSAGE, null_mut(), null_mut(), null()))
        }
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        // SAFETY: made in enter, on this thread.
        unsafe {
            wm::DestroyWindow(self.0);
            CoUninitialize();
        }
    }
}

/// Waits, with this thread's messages moving: drivers send some to themselves.
fn pump(time: Duration) {
    let end = Instant::now() + time;
    loop {
        // SAFETY: plain numbers and pointers that PeekMessage fills in; this thread's own messages.
        unsafe {
            let mut m: wm::MSG = std::mem::zeroed();
            while wm::PeekMessageW(&mut m, null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                wm::TranslateMessage(&m);
                wm::DispatchMessageW(&m);
            }
        }
        let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
        if left == 0 {
            return;
        }
        // SAFETY: waits for no handles, just messages or the time.
        unsafe { wm::MsgWaitForMultipleObjects(0, null(), 0, left, wm::QS_ALLINPUT) };
    }
}

/// Whether the driver takes so many samples at a time. Drivers list their smallest, largest and
/// preferred size and the step between them, -1 for doubling.
fn allows([min, max, preferred, step]: [i32; 4], n: i32) -> bool {
    n > 0 && n == preferred
        || min > 0
            && (min..=max).contains(&n)
            && match step {
                ..0 => n % min == 0 && (n / min).count_ones() == 1,
                0 => min == max,
                _ => (n - min) % step == 0,
            }
}

/// The buffer sizes to ask for, best first: the one picked, or the one the driver prefers when
/// that's quick, because another could change what every program on the interface gets. Else 64
/// samples or the next it takes, then 128, then what it prefers if that will do. Twice that at 96 kHz
/// and four times at 192, which takes as long.
fn sizes(all: [i32; 4], picked: Option<u16>, rate: u32) -> Result<Vec<i32>, Refused> {
    if let Some(n) = picked {
        return if allows(all, n as i32) { Ok(vec![n as i32]) } else { Err(Never(format!("The interface doesn't take {n} samples at a time."))) };
    }
    let k = if rate > 96000 { 4 } else if rate > 48000 { 2 } else { 1 };
    let preferred = all[2];
    if (1..=128 * k).contains(&preferred) {
        return Ok(vec![preferred]);
    }
    let mut ask: Vec<_> = (64 * k..=256 * k).find(|&n| allows(all, n)).into_iter().chain([128 * k, preferred].into_iter().filter(|&n| n <= 256 * k && allows(all, n))).collect();
    ask.dedup();
    if ask.is_empty() { Err(Never("The interface's buffer is too large to be quick. Set a smaller buffer in its own panel.".into())) } else { Ok(ask) }
}

// ---------------------------------------------------------------------------------------------
// Which driver, which channels

/// Drivers on top of Windows' own sound or of another program, and mixers: no faster, and some take
/// the device away from everything else. Microsoft's own cuts the mic off for a moment when it opens.
const WRAPPERS: &[&str] = &[
    "asio4all", "asiobridge", "asiolink", "audiorouter", "builtin", "directx", "fenderuniversal", "flexasio", "flstudio", "generic", "hificable", "jackrouter", "koordasio", "magix", "microsoft", "multiclient",
    "multimedia", "realtek", "rearoute", "vbaudio", "vbcable", "vbmatrix", "virtual", "voicemeeter", "wasapi", "wavelink", "wineasio",
];

fn wrapper(driver: &str) -> bool {
    let plain = words(driver).concat();
    WRAPPERS.iter().any(|w| plain.contains(w))
}

/// Words in names that don't tell one maker or model from another.
const COMMON: &[&str] = &[
    "air", "analog", "analogue", "and", "asio", "audio", "class", "codec", "control", "dac", "definition", "device", "digital", "driver", "duo", "external", "for", "gen", "headphones", "headset", "high", "input",
    "interface", "line", "live", "mic", "microphone", "mini", "mix", "mixer", "mkii", "mkiii", "music", "one", "output", "plus", "pro", "series", "solo", "sound", "speakers", "stereo", "studio", "the", "thunderbolt",
    "two", "universal", "usb", "wireless",
];

/// Runs of letters and runs of digits, in small letters: "UR22mkII" is ur, 22, mkii. Some makers
/// write themselves RØDE in one place and RODE in another.
fn words(s: &str) -> Vec<String> {
    let mut all: Vec<String> = vec![];
    let mut last = ' ';
    for c in s.to_lowercase().replace('ø', "o").chars() {
        if c.is_alphanumeric() {
            if last.is_alphanumeric() && last.is_ascii_digit() == c.is_ascii_digit() {
                all.last_mut().unwrap().push(c);
            } else {
                all.push(c.into());
            }
        }
        last = c;
    }
    all
}

/// "Line 1/2 (2- Maker Model)" as "Line 1/2" and "2- Maker Model". Either part can have brackets.
fn split(name: &str) -> Option<(&str, &str)> {
    let inner = name.strip_suffix(')')?;
    let mut depth = 1;
    for (i, c) in inner.char_indices().rev() {
        depth += (c == ')') as i32 - (c == '(') as i32;
        if depth == 0 {
            return Some((inner[..i].trim(), &inner[i + 1..]));
        }
    }
    None
}

/// The interface without the number Windows puts before the name of a second one.
fn unit(u: &str) -> &str {
    match u.split_once("- ") {
        Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => u,
    }
}

/// Whether a driver by its name belongs to that interface.
fn fits(unit: &str, driver: &str) -> bool {
    let (ours, theirs) = (words(self::unit(unit)), words(driver));
    let number = |w: &String| w.as_bytes()[0].is_ascii_digit();
    let telling = |w: &String| w.chars().count() > 2 && !number(w) && !COMMON.contains(&w.as_str());
    let says = theirs.join(" ");
    // Two makers whose drivers have names of their own.
    let known = match ours.first().map(String::as_str) {
        Some("ssl") => says.starts_with("solid state logic"),
        Some("studio") => ours.get(1).is_some_and(number) && says.starts_with("studio usb asio"),
        _ => false,
    };
    known || ours.iter().any(|w| telling(w) && theirs.contains(w))
}

/// One of Windows' devices.
struct End {
    name: String,
    /// "Line 1/2 (2- Maker Model)": what's before the brackets, and in them.
    label: String,
    unit: String,
    /// What it's plugged in as, the same for all devices of one interface: some name theirs
    /// differently. The unit where Windows doesn't say.
    thing: String,
    /// What Windows found it on: "USB", "PCI", or a driver's own like "TUSBAUDIO_ENUM".
    bus: String,
    /// Headphones, a headset or S/PDIF as Windows sees it, whose name is in its own language.
    aside: bool,
}

impl End {
    fn new(name: &str, container: &str, bus: &str, form: &str) -> End {
        let (label, unit) = split(name).unwrap_or((name, name));
        // This one is the PC itself, with everything that's built in or only made up.
        let known = !container.is_empty() && !container.to_lowercase().contains("0000-0000-ffff-ffffffffffff");
        End { name: name.into(), label: label.into(), unit: unit.into(), thing: if known { container } else { unit }.into(), bus: bus.to_lowercase(), aside: matches!(form, "3" | "5" | "8") }
    }

    /// Whether that driver is for the same maker's interface on another bus: some install both.
    fn elsewhere(&self, driver: &str) -> bool {
        let other: &[&str] = if self.bus.contains("usb") {
            &["thunderbolt", "pcie"]
        } else if self.bus.contains("pci") {
            &["usb"]
        } else {
            &[]
        };
        words(driver).iter().any(|w| other.contains(&w.as_str()))
    }
}

fn gone(name: &str) -> Refused {
    Busy(format!("{name} isn't connected."))
}

/// The driver (class id and name), and where to find the mic and the headphones among its channels.
/// ins and outs are all devices there are, drivers what's installed.
fn route(mic: &str, channel: Option<u16>, out: &str, ins: &[End], outs: &[End], drivers: &[(String, String)]) -> Result<((String, String), Spot, Spot), Refused> {
    let one = |name: &str, all: &[End]| match all.iter().enumerate().filter(|(_, e)| e.name == name).collect::<Vec<_>>()[..] {
        [(i, _)] => Ok(i),
        [] => Err(gone(name)),
        _ => Err(Never(format!("It isn't certain which device {name} is."))),
    };
    let (m, o) = (&ins[one(mic, ins)?], &outs[one(out, outs)?]);
    let name = unit(&m.unit);
    if m.thing != o.thing && name != unit(&o.unit) {
        return Err(Never("The mic and the headphones aren't on the same audio interface.".into()));
    }
    let mut fit: Vec<_> = drivers.iter().filter(|(_, d)| (fits(&m.unit, d) || fits(&o.unit, d)) && !m.elsewhere(d)).collect();
    fit.sort();
    fit.dedup_by(|a, b| a.0 == b.0);
    let driver = match fit[..] {
        [one] => one,
        [] => return Err(Never(format!("{name} has no ASIO driver of its own here."))),
        _ => return Err(Never(format!("More than one ASIO driver could be the one of {name}."))),
    };
    // The driver could belong to either of two, and its channels don't say which.
    if ins.iter().chain(outs).filter(|e| fits(&e.unit, &driver.1)).chain([m, o]).map(|e| &e.thing).collect::<HashSet<_>>().len() > 1 {
        return Err(Never(format!("More than one interface could belong to {}.", driver.1)));
    }
    let spot = |e: &End, all: &[End], channel| {
        let s = Spot { label: e.label.clone(), channel, only: all.iter().filter(|x| x.thing == e.thing).count() == 1, aside: e.aside };
        // Neither the only one nor numbered: the driver's own names won't tell either.
        if s.only || numbered(&s.label).1 > 0 { Ok(s) } else { Err(s.unsure()) }
    };
    Ok((driver.clone(), spot(m, ins, channel.unwrap_or(0) as usize)?, spot(o, outs, 0)?))
}

/// A channel of one of Windows' devices.
struct Spot {
    /// What Windows calls it, without the interface.
    label: String,
    channel: usize,
    /// The interface has no other device in this direction.
    only: bool,
    aside: bool,
}

impl Spot {
    fn unsure(&self) -> Refused {
        Never(format!("It isn't certain which of the ASIO driver's channels {} is.", self.label))
    }

    /// The driver's channel that this one, or the one so many after it, is. An error when that
    /// isn't certain: the wrong output could be loudspeakers.
    fn find(&self, names: &[(String, i32)], after: usize) -> Result<usize, Refused> {
        let n = self.channel + after;
        let (what, first, last) = numbered(&self.label);
        let mut hits = (0..names.len()).filter(|&i| first > 0 && first + n <= last && numbered(&names[i].0) == (what.clone(), first + n, first + n));
        match (hits.next(), hits.next()) {
            (Some(i), None) => return Ok(i),
            (Some(_), _) => return Err(self.unsure()),
            _ => {}
        }
        // The only device there is starts at the driver's first channel. Unless it's named for
        // later or for fewer ones, or it's a headphone or digital output beside others.
        let aside = (self.aside || self.label.to_lowercase().contains("phones")) && names.len() > 2;
        if self.only && first < 2 && (last <= first || n < last) && !aside && n < names.len() { Ok(n) } else { Err(self.unsure()) }
    }
}

/// What a channel or a pair is and its numbers, the same however it's written: "Loop-back 1/2" is
/// loopback 1 to 2, "Loop-back 2 (R)" loopback 2 to 2, "Coax-1/Optical-1" coaxoptical 1 to 1. Left and
/// right are 1 and 2 when there are no numbers. 0 to 0 when there's nothing clear.
fn numbered(name: &str) -> (String, usize, usize) {
    let (mut what, mut numbers, mut sides) = (String::new(), vec![], vec![]);
    for w in words(name) {
        match (w.parse::<u16>(), w.as_str()) {
            (Ok(n), _) => numbers.push(n as usize),
            (_, "l" | "left") => sides.push(1),
            (_, "r" | "right") => sides.push(2),
            (_, "in" | "inputs") => what += "input",
            (_, "out" | "outputs") => what += "output",
            (_, "analog") => what += "analogue",
            _ => what += &w,
        }
    }
    match if numbers.is_empty() { sides } else { numbers }[..] {
        [a, b] if a < b => (what, a, b),
        [a, ref rest @ ..] if rest.iter().all(|b| *b == a) => (what, a, a),
        _ => (what, 0, 0),
    }
}

/// The ASIO drivers installed here that belong to a device: class id and name.
pub fn drivers() -> Vec<(String, String)> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW};
    let text = |w: &[u16]| String::from_utf16_lossy(w.split(|&c| c == 0).next().unwrap_or_default());
    let (mut all, mut key) = (vec![], null_mut());
    // SAFETY: names that end in a zero, and buffers as long as each call is told. The key is open
    // from the first call to the last.
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\ASIO"), 0, KEY_READ, &mut key) != 0 {
            return all;
        }
        for i in 0.. {
            let (mut name, mut len) = ([0u16; 256], 256);
            if RegEnumKeyExW(key, i, name.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut()) != 0 {
                break;
            }
            let (mut id, mut size) = ([0u16; 64], 128);
            if RegGetValueW(key, name.as_ptr(), w!("CLSID"), RRF_RT_REG_SZ, null_mut(), id.as_mut_ptr().cast(), &mut size) == 0 {
                all.push((text(&id), text(&name)));
            }
        }
        RegCloseKey(key);
    }
    all.retain(|(_, name)| !wrapper(name));
    all
}

/// Windows' devices in one direction with their names. The ones switched off or without a plug
/// count too: the driver has their channels all the same.
fn devices(flow: EDataFlow) -> Result<Vec<(String, IMMDevice)>, Refused> {
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    let list = || -> Result<Vec<(String, IMMDevice)>, wasapi::WasapiError> {
        let states = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0 | DEVICE_STATE_UNPLUGGED.0);
        // SAFETY: COM runs on this thread, and each index is below the count.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let all = all.EnumAudioEndpoints(flow, states)?;
            (0..all.GetCount()?).map(|i| all.Item(i).map_err(Into::into).and_then(|d| Ok((wasapi::Device::from_immdevice(d.clone())?.get_friendlyname()?, d)))).collect()
        }
    };
    list().map_err(|e| Busy(format!("Windows didn't list its audio devices ({e}).")))
}

fn ends(all: &[(String, IMMDevice)]) -> Vec<End> {
    use windows::Win32::System::Com::{STGM_READ, StructuredStorage::PropVariantToString};
    let text = |d: &IMMDevice, key: &PROPERTYKEY| {
        let mut s = [0; 128];
        // SAFETY: a live device; the text is cut to the length of s and ends in a zero.
        let _ = unsafe { d.OpenPropertyStore(STGM_READ).and_then(|p| p.GetValue(key)).and_then(|v| PropVariantToString(&v, &mut s)) };
        String::from_utf16_lossy(s.split(|&c| c == 0).next().unwrap_or_default())
    };
    all.iter().map(|(name, d)| End::new(name, &text(d, &PKEY_Device_ContainerId), &text(d, &PKEY_Device_EnumeratorName), &text(d, &PKEY_AudioEndpoint_FormFactor))).collect()
}

const NO_VOLUME: &str = "Windows doesn't say how loud the headphones are.";

/// How loud the output is turned up in Windows, 0 when muted. Its mixer isn't in the way here, so
/// without this the mic would come out at full level however far down the slider is.
fn windows_volume(device: &IMMDevice) -> Option<Box<dyn Fn() -> Option<f32>>> {
    // SAFETY: a live device, and the volume stays on this thread, as in the calls below.
    let v: IAudioEndpointVolume = unsafe { device.Activate(windows::Win32::System::Com::CLSCTX_ALL, None) }.ok()?;
    Some(Box::new(move || {
        // SAFETY: as above; both only read.
        let (muted, db) = unsafe { (v.GetMute().ok()?.as_bool(), v.GetMasterVolumeLevel().ok()?) };
        Some(if muted { 0.0 } else { 10f32.powf(db.min(0.0) / 20.0) })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dfn::tests::ALLOCATED;
    use std::sync::atomic::{AtomicI32, AtomicPtr, AtomicUsize};
    use std::sync::{Mutex, MutexGuard};

    fn named(all: &[&str]) -> Vec<(String, String)> {
        all.iter().filter(|d| !wrapper(d)).map(|d| (format!("{{{d}}}"), d.to_string())).collect()
    }

    /// The driver whose name goes with that interface on that bus, if just one does.
    fn picked(unit: &str, bus: &str, drivers: &[&str]) -> Option<String> {
        let (mic, out) = (format!("Mic ({unit})"), format!("Speakers ({unit})"));
        let end = |name| [End::new(name, "", bus, "")];
        Some(route(&mic, None, &out, &end(&mic), &end(&out), &named(drivers)).ok()?.0.1)
    }

    #[test]
    fn a_driver_is_picked_by_its_name() {
        // As they are all on one PC: none may answer for another's interface.
        let drivers = [
            "ASIO Fireface USB", "ASIO4ALL v2", "Audient USB Audio ASIO Driver", "AudioBox ASIO Driver", "BEHRINGER USB AUDIO", "FL Studio ASIO", "FlexASIO", "Focusrite Thunderbolt ASIO", "Focusrite USB ASIO",
            "Generic Low Latency ASIO Driver", "GoXLR ASIO Driver", "GT-1", "KATANA", "Komplete Audio ASIO Driver", "M-Audio M-Track Solo and Duo ASIO", "Mackie ASIO Driver", "MiniFuse ASIO Driver", "MOTU M Series",
            "Realtek ASIO", "RODE AI-1 ASIO Driver", "RODECaster ASIO Driver", "Solid State Logic ASIO Driver", "Steinberg built-in ASIO Driver", "Studio USB ASIO Driver", "UMC ASIO Driver",
            "Universal Audio Apollo Twin USB", "Voicemeeter Virtual ASIO", "Yamaha Steinberg Thunderbolt", "Yamaha Steinberg USB ASIO", "ZOOM U-22 ASIO Driver", "iConnectivity USB Audio",
        ];
        for (unit, driver) in [
            ("Focusrite USB Audio", "Focusrite USB ASIO"),
            ("2- Focusrite USB Audio", "Focusrite USB ASIO"),
            ("Steinberg UR22mkII ", "Yamaha Steinberg USB ASIO"),
            ("Yamaha AG03MK2", "Yamaha Steinberg USB ASIO"),
            ("RME Fireface UCX", "ASIO Fireface USB"),
            ("MOTU M Series", "MOTU M Series"),
            ("AudioBox 22VSL", "AudioBox ASIO Driver"),
            ("3- Studio 24c", "Studio USB ASIO Driver"),
            ("2- Komplete Audio 6 MK2", "Komplete Audio ASIO Driver"),
            ("BEHRINGER USB AUDIO", "BEHRINGER USB AUDIO"),
            ("UMC204HD 192k", "UMC ASIO Driver"),
            ("SSL 2+", "Solid State Logic ASIO Driver"),
            ("Audient iD24", "Audient USB Audio ASIO Driver"),
            ("2- MiniFuse 2", "MiniFuse ASIO Driver"),
            ("TC-Helicon GoXLR", "GoXLR ASIO Driver"),
            ("RODECaster Duo Main Multitrack", "RODECaster ASIO Driver"),
            ("RØDECaster Pro II", "RODECaster ASIO Driver"),
            ("KATANA", "KATANA"),
            // Only words every maker uses, or only a model's word on another maker's driver.
            ("Scarlett Solo USB", ""),
            ("USB Audio Device", ""),
            ("USB Audio CODEC", ""),
            ("High Definition Audio Device", ""),
            ("Thunderbolt Audio", ""),
            ("Studio Display", ""),
            // No driver of their own, whatever is installed around them.
            ("Elgato Wave:3", ""),
            ("Shure MV7", ""),
            ("Realtek(R) Audio", ""),
            ("VB-Audio Voicemeeter VAIO", ""),
            ("VB-Audio Virtual Cable", ""),
            ("FL Studio", ""),
            ("Blue Snowball", ""),
            ("NVIDIA High Definition Audio", ""),
            ("", ""),
        ] {
            assert_eq!(picked(unit, "USB", &drivers).unwrap_or_default(), driver, "{unit}");
        }
        // The same maker on another bus, and a bus that only the maker's driver knows.
        for (unit, bus, driver) in [
            ("Focusrite USB Audio", "TUSBAUDIO_ENUM", Some("Focusrite USB ASIO")),
            ("Focusrite Audio", "PCI", Some("Focusrite Thunderbolt ASIO")),
            ("Focusrite Audio", "SOMETHING", None),
            ("Steinberg Audio", "PCI", Some("Yamaha Steinberg Thunderbolt")),
            ("Universal Audio Thunderbolt WDM", "PCI", None),
        ] {
            assert_eq!(picked(unit, bus, &drivers).as_deref(), driver, "{unit} on {bus}");
        }
        assert_eq!(picked("MOTU M Series", "USB", &["MOTU M Series", "MOTU Pro Audio"]), None, "two that fit");
        for d in ["Microsoft USB ASIO", "ReaRoute ASIO (x64)", "Fender Universal ASIO", "MAGIX Low Latency 2016", "JackRouter", "VB-Matrix VASIO-8", "Wave Link ASIO"] {
            assert!(wrapper(d), "{d}");
        }
    }

    #[test]
    fn an_unclear_route_is_refused() {
        let drivers = [("{1}".to_string(), "Maker USB ASIO".to_string()), ("{1}".to_string(), "Maker ASIO".to_string())];
        // A name, and which thing it's on.
        type Names<'a> = &'a [(&'a str, &'a str)];
        let to = |mic: &str, out: &str, ins: Names, outs: Names| {
            let ends = |all: Names| all.iter().map(|(name, thing)| End::new(name, thing, "USB", "")).collect::<Vec<_>>();
            route(mic, Some(1), out, &ends(ins), &ends(outs), &drivers).map(|(d, m, o)| (d.0, m.channel, m.only, o.channel, o.only))
        };
        let on = |ins: Names, outs: Names| to(ins[0].0, outs[0].0, ins, outs);
        let (mic, out) = (("Mic (Maker X)", ""), ("Out (Maker X)", ""));
        // The same driver under two names is one driver.
        assert_eq!(on(&[("Line 1/2 (Maker X)", ""), ("Line 3/4 (Maker X)", ""), ("Mic (Other)", "")], &[out, ("Out (Other)", "")]), Ok(("{1}".into(), 1, false, 0, true)));
        // One thing whose devices are named differently, and what's built in is no such thing.
        assert_eq!(on(&[("Mic (Maker X Main)", "{5}")], &[("Out (Maker X Chat)", "{5}")]), Ok(("{1}".into(), 1, true, 0, true)));
        let pc = "{00000000-0000-0000-FFFF-FFFFFFFFFFFF}";
        for (ins, outs, why) in [
            (&[mic][..], &[("Out (Other)", "")][..], "same audio interface"),
            (&[("Mic (Maker X)", pc)], &[("Out (Other)", pc)], "same audio interface"),
            (&[("Mic", "")], &[("Out", "")], "same audio interface"),
            (&[("Mic (Other)", "")], &[("Out (Other)", "")], "no ASIO driver"),
            (&[mic, mic], &[out], "isn't certain which device"),
            // Two of one maker, whose driver doesn't say whose channels it lists.
            (&[mic, ("Mic (2- Maker X)", "")], &[out], "More than one interface"),
            (&[mic], &[out, ("Out (Maker Y)", "")], "More than one interface"),
            (&[("Mic (Maker X)", "{5}")], &[("Out (2- Maker X)", "{6}")], "More than one interface"),
            // Neither the only one nor numbered.
            (&[mic, ("Line (Maker X)", "")], &[out], "channels Mic is"),
        ] {
            let Err(Never(e)) = on(ins, outs) else { panic!("{why}") };
            assert!(e.contains(why), "{e} / {why}");
        }
        assert_eq!(to("Mic (Maker X)", "Out (Maker X)", &[], &[out]), Err(Busy("Mic (Maker X) isn't connected.".into())));
        // Brackets in either part.
        assert_eq!(split("Analog (1+2) (Maker(R) X)"), Some(("Analog (1+2)", "Maker(R) X")));
        assert_eq!((split("Mic"), split("Mic)"), unit("2- Maker"), unit("A- Maker")), (None, None, "Maker", "A- Maker"));
    }

    #[test]
    fn a_device_finds_its_channels() {
        let desk = ["Analogue 1", "Analogue 2", "Analogue 3", "Analogue 4", "Coax-1/Optical-1", "Coax-2/Optical-2", "Optical-3", "Optical-4", "Loop-back 1 (L)", "Loop-back 2 (R)"];
        let plain = ["Input 1", "Input 2", "Input 3", "Input 4"];
        let main = ["Main L", "Main R", "Phones L", "Phones R"];
        for (label, channel, only, names, at) in [
            ("Analogue 1/2", 0, false, &desk[..], Some(0)),
            ("Analogue 3/4", 1, false, &desk, Some(3)),
            ("Analog (3+4)", 1, false, &desk, Some(3)),
            ("ANALOG 3-4", 0, false, &desk, Some(2)),
            ("Coax/Optical 1/2", 1, false, &desk, Some(5)),
            ("Optical 3/4", 0, false, &desk, Some(6)),
            ("Loop-back 1/2", 0, false, &desk, Some(8)),
            ("Loopback 1 + 2", 1, false, &desk, Some(9)),
            ("Analogue 1/2", 2, false, &desk, None), // it has two
            ("Analogue 1/2", 2, true, &desk, None),
            ("Analogue 5/6", 0, true, &desk, None), // there are none, and it isn't the first
            ("Optical 1/2", 0, false, &desk, None),
            ("Microphone", 0, false, &desk, None),
            ("In 3/4", 1, false, &plain, Some(3)),
            ("Inputs 1-4", 2, false, &plain, Some(2)),
            ("Input 2", 0, false, &plain, Some(1)),
            ("Main L/R", 1, false, &main, Some(1)),
            ("Main", 0, false, &main, None),
            ("Phones Left/Right", 0, false, &main, Some(2)),
            // By place, only for the only device.
            ("Speakers", 1, true, &main, Some(1)),
            ("Line", 1, false, &plain, None),
            ("Line", 1, true, &plain, Some(1)),
            ("Line 1/2", 1, true, &plain, Some(1)),
            ("Microphone", 4, true, &plain, None),
            ("Headphones", 0, true, &main, None),
            ("Headphones", 1, true, &["Out 1", "Out 2"], Some(1)),
            ("Line 1/2", 0, true, &["Line 1", "Line 1", "Line 2"], None), // which of the two
            ("Line 18446744073709551615", 1, false, &["Line"], None),
        ] {
            let names: Vec<_> = names.iter().map(|n| (n.to_string(), 18)).collect();
            assert_eq!(Spot { label: label.into(), channel, only, aside: false }.find(&names, 0).ok(), at, "{label} {channel}");
        }
        // Headphones in another language, and a digital output: Windows says what they are.
        let names: Vec<_> = main.iter().map(|n| (n.to_string(), 18)).collect();
        for (label, form, at) in [("Lautsprecher", "1", Some(0)), ("Kopfhörer", "3", None), ("SPDIF", "8", None)] {
            let (mic, out) = ("Mic (Maker X)", format!("{label} (Maker X)"));
            let end = |name, form| [End::new(name, "", "USB", form)];
            let (_, _, spot) = route(mic, None, &out, &end(mic, "4"), &end(&out, form), &named(&["Maker ASIO"])).unwrap();
            assert_eq!(spot.find(&names, 0).ok(), at, "{label}");
        }
        assert_eq!((text(b"Entr\xe9e 1"), text("Entrée 1".as_bytes())), ("Entrée 1".into(), "Entrée 1".into()));
    }

    #[test]
    fn the_buffer_is_the_drivers_own_when_that_is_quick() {
        for (driver, rate, ask) in [
            ([32, 2048, 128, -1], 48000, vec![128]),
            ([16, 2048, 32, -1], 48000, vec![32]),
            ([8, 2048, 2048, -1], 48000, vec![64, 128]),
            ([64, 2048, 256, -1], 48000, vec![64, 128, 256]),
            ([64, 2048, 256, -1], 44100, vec![64, 128, 256]),
            ([48, 1536, 192, -1], 48000, vec![96, 192]),
            ([4, 1024, 144, 10], 48000, vec![64, 144]),
            ([128, 1024, 256, 64], 48000, vec![128, 256]),
            ([32, 1024, 192, 0], 48000, vec![192]),
            ([32, 1024, 256, i32::MAX], 48000, vec![256]),
            ([0, 2048, 128, -1], 48000, vec![128]),
            ([512, 2048, 512, -1], 48000, vec![]),
            ([0, 0, 0, 0], 48000, vec![]),
            ([-5, -5, -5, -5], 48000, vec![]),
            // The same time at the higher rates.
            ([64, 2048, 256, -1], 96000, vec![256]),
            ([64, 2048, 512, -1], 88200, vec![128, 256, 512]),
            ([64, 2048, 512, -1], 192000, vec![512]),
            ([64, 4096, 2048, -1], 176400, vec![256, 512]),
            ([2048, 4096, 2048, -1], 192000, vec![]),
        ] {
            assert_eq!(sizes(driver, None, rate).unwrap_or_default(), ask, "{driver:?} at {rate}");
        }
        assert_eq!(sizes([32, 2048, 128, -1], Some(32), 192000), Ok(vec![32]));
        for n in [0, 16, 96, 4096] {
            assert!(matches!(sizes([32, 2048, 128, -1], Some(n), 48000), Err(Never(_))), "{n}");
        }
    }

    // -----------------------------------------------------------------------------------------
    // A driver that is only memory
    // SAFETY, for all of it: every object is a Fake its test holds on to, its buffers live as long,
    // and nobody but the one calling back uses them meanwhile.

    #[repr(C)]
    struct Fake {
        object: Object,
        init: bool,
        starts: bool,
        /// It calls back once from start(), as real ones do before that returns.
        calls: bool,
        /// A thread of its own goes on calling at the speed of a real one.
        thread: bool,
        rate: f64,
        /// The input and the two outputs it should be asked for.
        picks: [i32; 3],
        kind: i32,
        sizes: [i32; 4],
        takes: fn(i32) -> bool,
        gives: bool,
        /// What it says its delay is, in samples.
        delay: AtomicI32,
        /// Its stop doesn't come back while this is set.
        hangs: AtomicBool,
        /// What the mic hears on that thread.
        input: Vec<u8>,
        log: Mutex<Vec<String>>,
        memory: Mutex<Vec<Vec<u8>>>,
        halves: [AtomicPtr<u8>; 6],
        bytes: AtomicUsize,
        callbacks: AtomicPtr<Callbacks>,
        ticks: AtomicUsize,
        allocated: AtomicUsize,
        posted: AtomicUsize,
        played: Mutex<Vec<u8>>,
        ticking: AtomicBool,
        ticker: Mutex<Option<std::thread::JoinHandle<()>>>,
    }

    // SAFETY: its one pointer is to FAKE, which is static and never changes.
    unsafe impl Send for Fake {}
    unsafe impl Sync for Fake {}

    /// Bytes behind every buffer that nobody may touch.
    const GUARD: usize = 16;

    static FAKE: Vtbl = Vtbl {
        _query: 0,
        _add_ref: 0,
        release,
        init,
        _name: 0,
        _version: 0,
        _error: 0,
        start: fake_start,
        stop,
        channels,
        latencies,
        sizes: fake_sizes,
        _can_rate: 0,
        rate,
        _set_rate: 0,
        _clocks: 0,
        _set_clock: 0,
        _position: 0,
        channel,
        create,
        dispose,
        _panel: 0,
        _future: 0,
        output_ready,
    };

    unsafe fn me<'a>(o: *mut Object) -> &'a Fake {
        unsafe { &*(o as *const Fake) }
    }

    unsafe extern "system" fn release(o: *mut Object) -> u32 {
        unsafe {
            me(o).note("release");
            drop(Arc::from_raw(o as *const Fake));
        }
        0
    }
    unsafe extern "system" fn init(o: *mut Object, window: *mut c_void) -> i32 {
        assert!(!window.is_null());
        unsafe { me(o) }.note("init");
        unsafe { me(o) }.init as i32
    }
    unsafe extern "system" fn fake_start(o: *mut Object) -> i32 {
        let f = unsafe { me(o) };
        f.note("start");
        if !f.starts {
            return -1000;
        }
        // Some tell of a new delay on every start.
        assert_eq!((f.callbacks().message)(6, 0, null_mut(), null_mut()), 1);
        if f.calls {
            f.tick(&f.input);
        }
        if f.thread {
            f.ticking.store(true, Relaxed);
            let run = move || {
                let (since, mut done) = (Instant::now(), 0.0);
                while f.ticking.load(Relaxed) {
                    while since.elapsed().as_secs_f32() > done {
                        f.tick(&f.input);
                        done += (f.bytes.load(Relaxed) / 4) as f32 / f.rate as f32;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            };
            *f.ticker.lock().unwrap() = Some(std::thread::spawn(run));
        }
        0
    }
    unsafe extern "system" fn stop(o: *mut Object) -> i32 {
        let f = unsafe { me(o) };
        f.ticking.store(false, Relaxed);
        if let Some(t) = f.ticker.lock().unwrap().take() {
            t.join().unwrap();
        }
        f.note("stop");
        while f.hangs.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        0
    }
    unsafe extern "system" fn channels(_: *mut Object, i: *mut i32, o: *mut i32) -> i32 {
        unsafe { (*i, *o) = (2, 4) };
        0
    }
    unsafe extern "system" fn latencies(o: *mut Object, i: *mut i32, out: *mut i32) -> i32 {
        unsafe { (*i, *out) = (0, me(o).delay.load(Relaxed)) };
        0
    }
    unsafe extern "system" fn fake_sizes(o: *mut Object, a: *mut i32, b: *mut i32, c: *mut i32, d: *mut i32) -> i32 {
        unsafe { [*a, *b, *c, *d] = me(o).sizes };
        0
    }
    unsafe extern "system" fn rate(o: *mut Object, hz: *mut f64) -> i32 {
        unsafe { *hz = me(o).rate };
        0
    }
    unsafe extern "system" fn channel(o: *mut Object, c: *mut Channel) -> i32 {
        let c = unsafe { &mut *c };
        let name = format!("{} {}", if c.input == 1 { "Line" } else { "Out" }, c.index + 1);
        c.name[..name.len()].copy_from_slice(name.as_bytes());
        c.kind = unsafe { me(o) }.kind;
        0
    }
    unsafe extern "system" fn create(o: *mut Object, buffers: *mut Buffer, n: i32, size: i32, callbacks: *const Callbacks) -> i32 {
        let f = unsafe { me(o) };
        f.note(&format!("create {size}"));
        if !(f.takes)(size) {
            return -997;
        }
        let buffers = unsafe { std::slice::from_raw_parts_mut(buffers, n as usize) };
        assert_eq!(buffers.iter().map(|b| (b.input, b.channel)).collect::<Vec<_>>(), [(1, f.picks[0]), (0, f.picks[1]), (0, f.picks[2])]);
        let bytes = size as usize * Kind::of(f.kind).unwrap().width();
        f.bytes.store(bytes, Relaxed);
        f.callbacks.store(callbacks as *mut _, Relaxed);
        if !f.gives {
            return 0;
        }
        let mut memory = f.memory.lock().unwrap();
        for half in 0..6 {
            memory.push([vec![0x55; bytes], vec![0xAA; GUARD]].concat());
            let p = memory[half].as_mut_ptr();
            buffers[half / 2].halves[half % 2] = p;
            f.halves[half].store(p, Relaxed);
        }
        0
    }
    unsafe extern "system" fn dispose(o: *mut Object) -> i32 {
        let f = unsafe { me(o) };
        f.note("dispose");
        let memory = f.memory.lock().unwrap();
        // One call too many, after stop: nothing may be written any more, and the outputs are silent.
        (f.callbacks().switch)(0, 1);
        for m in memory.iter().skip(2) {
            assert!(m[..f.bytes.load(Relaxed)].iter().all(|b| *b == 0), "outputs left with sound in them");
        }
        assert!(memory.iter().all(|m| m[f.bytes.load(Relaxed)..] == [0xAA; GUARD]), "written past the end");
        0
    }
    unsafe extern "system" fn output_ready(o: *mut Object) -> i32 {
        unsafe { me(o) }.posted.fetch_add(1, Relaxed);
        0
    }

    impl Fake {
        fn new(change: impl FnOnce(&mut Fake)) -> Arc<Fake> {
            let mut f = Fake {
                object: Object { vtbl: &FAKE },
                init: true,
                starts: true,
                calls: true,
                thread: true,
                rate: 48000.0,
                picks: [1, 2, 3],
                kind: 19,
                sizes: [32, 2048, 128, -1],
                takes: |_| true,
                gives: true,
                delay: 240.into(),
                hangs: false.into(),
                input: 0.5f32.to_le_bytes().to_vec(),
                log: Mutex::default(),
                memory: Mutex::default(),
                halves: Default::default(),
                bytes: AtomicUsize::new(0),
                callbacks: AtomicPtr::default(),
                ticks: AtomicUsize::new(0),
                allocated: AtomicUsize::new(0),
                posted: AtomicUsize::new(0),
                played: Mutex::default(),
                ticking: AtomicBool::new(false),
                ticker: Mutex::default(),
            };
            change(&mut f);
            Arc::new(f)
        }

        fn note(&self, s: &str) {
            self.log.lock().unwrap().push(s.into());
        }

        fn log(&self) -> String {
            self.log.lock().unwrap().join(", ")
        }

        fn callbacks(&self) -> &Callbacks {
            // SAFETY: set in create, which comes first, to something static.
            unsafe { &*self.callbacks.load(Relaxed) }
        }

        /// One block: the mic hears samples over and over, and what comes out is kept.
        fn tick(&self, samples: &[u8]) -> Vec<u8> {
            let (n, bytes) = (self.ticks.fetch_add(1, Relaxed), self.bytes.load(Relaxed));
            let half = |i: usize| self.halves[2 * i + n % 2].load(Relaxed);
            unsafe { std::slice::from_raw_parts_mut(half(0), bytes) }.iter_mut().zip(samples.iter().cycle()).for_each(|(to, b)| *to = *b);
            let before = ALLOCATED.get();
            // Either of the two ways a driver may call.
            if n % 3 == 0 {
                assert!((self.callbacks().switch_time)(null_mut(), n as i32 % 2, 1).is_null());
            } else {
                (self.callbacks().switch)(n as i32 % 2, 1);
            }
            self.allocated.fetch_add(ALLOCATED.get() - before, Relaxed);
            let [l, r] = [1, 2].map(|i| unsafe { std::slice::from_raw_parts(half(i), bytes) });
            assert!(l == r);
            self.played.lock().unwrap().extend_from_slice(l);
            l.to_vec()
        }

        fn played(&self) -> Vec<f32> {
            self.played.lock().unwrap().chunks(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect()
        }

        /// The driver in it, which releases it.
        fn driver(self: &Arc<Self>) -> Driver {
            Driver(Arc::into_raw(self.clone()) as *mut Object)
        }

        fn open<P: FnMut(&mut [f32]) + Send + 'static>(self: &Arc<Self>, volume: &Arc<AtomicU32>, to: Where, size: Option<u16>, process: impl FnOnce(u32) -> P + Send + 'static) -> Result<Stream, Refused> {
            let (me, volume) = (self.clone(), volume.clone());
            let plan = move || Ok(Plan { driver: me.driver(), to, size, volume: Box::new(move || Some(f32::from_bits(volume.load(Relaxed)))) });
            start(plan, process)
        }

        fn listen(self: &Arc<Self>, volume: &Arc<AtomicU32>, process: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Stream, Refused> {
            let spot = |label: &str, channel| Spot { label: label.into(), channel, only: false, aside: false };
            self.open(volume, Where::Named(spot("Line 1/2", 1), spot("Out 3/4", 0)), None, |_| process)
        }
    }

    fn at(volume: f32) -> Arc<AtomicU32> {
        Arc::new(AtomicU32::new(volume.to_bits()))
    }

    /// There's one stream in a process, so these tests take turns.
    fn turn() -> MutexGuard<'static, ()> {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        // On a busy PC the last one's thread can outlast the wait in Stream's drop.
        soon("the last stream never closed", || STATE.load(Relaxed) == FREE);
        turn
    }

    fn soon(what: &str, f: impl Fn() -> bool) {
        let since = Instant::now();
        while !f() {
            assert!(since.elapsed() < Duration::from_secs(5), "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    const WHOLE: &str = "init, create 128, start, stop, dispose, release";

    #[test]
    fn every_sample_type_comes_through_whole() {
        let _turn = turn();
        // Half, the lowest there is, and the smallest step that fits an f32. Also in sizes that are
        // no power of two and no multiple of anything here.
        let tiny = 2f32.powi(-23);
        let (even, fixed, stepped) = (([32, 2048, 256, -1], 64), ([97, 97, 97, 0], 97), ([7, 1000, 250, 11], 73));
        for (kind, bytes, values, (sizes, size)) in [
            (16, vec![0, 0x40, 0, 0x80, 1, 0], [0.5, -1.0, 2f32.powi(-15)], fixed),
            (17, vec![0, 0, 0x40, 0, 0, 0x80, 1, 0, 0], [0.5, -1.0, tiny], stepped),
            (18, vec![0, 0, 0, 0x40, 0, 0, 0, 0x80, 0, 1, 0, 0], [0.5, -1.0, tiny], even),
            (19, [0.5f32, -1.0, tiny].iter().flat_map(|x| x.to_le_bytes()).collect(), [0.5, -1.0, tiny], fixed),
            (20, [0.5f64, -1.0, tiny as f64].iter().flat_map(|x| x.to_le_bytes()).collect(), [0.5, -1.0, tiny], stepped),
        ] {
            let fake = Fake::new(|f| (f.kind, f.sizes, f.thread) = (kind, sizes, false));
            let heard = Arc::new(Mutex::new((0, [0.0f32; 3])));
            let to = heard.clone();
            let stream = fake.listen(&at(1.0), move |b| *to.lock().unwrap() = (b.len(), [b[0], b[1], b[2]])).unwrap();
            let out = (0..20).map(|_| fake.tick(&bytes)).last().unwrap();
            assert_eq!(*heard.lock().unwrap(), (size, values), "type {kind}");
            assert!(out.iter().zip(bytes.iter().cycle()).all(|(a, b)| a == b), "type {kind}");
            assert_eq!(stream.delay_ms(), 5.0);
            assert!(stream.running());
            drop(stream);
            assert_eq!(fake.log(), WHOLE.replace("128", &size.to_string()));
            // One to ask if it wants to know, then one per block.
            assert_eq!(fake.posted.load(Relaxed), 22);
            assert_eq!(fake.allocated.load(Relaxed), 0);
        }
    }

    #[test]
    fn nothing_too_loud_or_broken_gets_out() {
        let _turn = turn();
        let fake = Fake::new(|f| f.thread = false);
        let stream = fake.listen(&at(1.0), |b| [b[0], b[1], b[2], b[3]] = [f32::NAN, f32::INFINITY, 7.0, -7.0]).unwrap();
        let out = (0..20).map(|_| fake.tick(&0.25f32.to_le_bytes())).last().unwrap();
        let out: Vec<_> = out.chunks(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        assert_eq!(out[..5], [0.0, 0.0, 1.0, -1.0, 0.25]);
        drop(stream);
    }

    #[test]
    fn a_refusal_says_why_and_closes_everything() {
        let _turn = turn();
        type Change = fn(&mut Fake);
        // What may work next time, and what can't as it is.
        let busy: [(Change, &str, &str); 7] = [
            (|f| f.init = false, "didn't start", "init, release"),
            (|f| f.rate = 32000.0, "runs at 32000 Hz", "init, release"),
            (|f| f.rate = 0.0, "doesn't say its sample rate", "init, release"),
            (|f| f.takes = |_| false, "refused its buffers", "init, create 128, release"),
            (|f| (f.takes, f.sizes) = (|_| false, [64, 2048, 512, -1]), "refused its buffers", "init, create 64, create 128, release"),
            (|f| f.starts = false, "didn't start", WHOLE),
            (|f| (f.calls, f.thread) = (false, false), "no sound comes", WHOLE),
        ];
        let never: [(Change, &str, &str); 3] = [
            (|f| f.kind = 2, "sample type", "init, release"),
            (|f| f.sizes = [512, 2048, 512, -1], "Set a smaller buffer in its own panel", "init, release"),
            (|f| f.gives = false, "gave no buffers", "init, create 128, dispose, release"),
        ];
        for (next_time, (change, why, log)) in busy.into_iter().map(|c| (true, c)).chain(never.into_iter().map(|c| (false, c))) {
            let fake = Fake::new(change);
            let error = fake.listen(&at(1.0), |_| {}).map(drop).unwrap_err();
            assert_eq!(matches!(error, Busy(_)), next_time, "{why}");
            assert!(String::from(error).contains(why), "{why}");
            assert_eq!(fake.log(), log, "{why}");
            assert_eq!(Arc::strong_count(&fake), 1);
        }
        // The next size when the first is refused.
        let fake = Fake::new(|f| (f.takes, f.sizes) = (|n| n == 128, [64, 2048, 256, -1]));
        assert_eq!(fake.listen(&at(1.0), |_| {}).unwrap().size(), 128);
        assert_eq!(fake.log(), WHOLE.replace("init", "init, create 64"));
        // Not in the registry, so nothing is loaded.
        let none = open("Mic", None, "Out", "{no such id}", None, None, |_| |_: &mut [f32]| {}).map(drop);
        assert!(matches!(none, Err(Never(why)) if why.contains("isn't installed")));
    }

    #[test]
    fn it_runs_at_the_interfaces_own_rate() {
        let _turn = turn();
        for (hz, rate, size) in [(44099.9, 44100, 64), (48000.0, 48000, 64), (96000.0, 96000, 128), (192000.0, 192000, 512)] {
            let fake = Fake::new(|f| (f.rate, f.sizes) = (hz, [64, 2048, 512, -1]));
            let told = Arc::new(AtomicU32::new(0));
            let to = told.clone();
            let make = move |rate| {
                to.store(rate, Relaxed);
                |_: &mut [f32]| {}
            };
            let stream = fake.open(&at(1.0), Where::Picked([1, 2, 3]), None, make).unwrap();
            assert_eq!((stream.rate(), stream.size(), told.load(Relaxed)), (rate, size, rate));
            assert!((stream.delay_ms() - 240000.0 / rate as f32).abs() < 1e-3);
            // The volume takes 10 ms at any rate.
            soon("never at full level", || fake.played().last() == Some(&0.5));
            let up = fake.played().iter().position(|x| *x == 0.5).unwrap() as f32 / rate as f32;
            assert!((0.0099..0.0102).contains(&up), "{up} s at {rate}");
            (fake.callbacks().rate_changed)(hz);
            std::thread::sleep(Duration::from_millis(120));
            assert!(stream.running());
            (fake.callbacks().rate_changed)(if rate == 48000 { 44100.0 } else { 48000.0 });
            soon("still running", || !stream.running());
        }
    }

    #[test]
    fn channels_and_size_can_be_picked() {
        let _turn = turn();
        let fake = Fake::new(|f| f.picks = [0, 3, 0]);
        let stream = fake.open(&at(1.0), Where::Picked([0, 3, 0]), Some(32), |_| |_: &mut [f32]| {}).unwrap();
        assert_eq!(stream.size(), 32);
        drop(stream);
        assert_eq!(fake.log(), WHOLE.replace("128", "32"));
        for (picks, size, why) in [
            ([2, 0, 1], None, "doesn't have the channels"),
            ([0, 4, 1], None, "doesn't have the channels"),
            ([0, 1, 4], None, "doesn't have the channels"),
            ([0, 1, 1], None, "two different outputs"),
            ([0, 0, 1], Some(16), "doesn't take 16 samples"),
        ] {
            let fake = Fake::new(|_| {});
            let error = fake.open(&at(1.0), Where::Picked(picks), size, |_| |_: &mut [f32]| {}).map(drop);
            assert!(matches!(&error, Err(Never(e)) if e.contains(why)), "{error:?} / {why}");
            assert_eq!(fake.log(), "init, release");
        }
    }

    #[test]
    fn it_lists_what_there_is_to_pick() {
        let room = Room::enter();
        let fake = Fake::new(|_| {});
        let all = list(&fake.driver(), &room).unwrap();
        assert_eq!((all.ins.join(", "), all.outs.join(", "), all.sizes), ("Line 1, Line 2".into(), "Out 1, Out 2, Out 3, Out 4".into(), vec![32, 64, 128, 256]));
        assert_eq!(fake.log(), "init, release");
        assert_eq!(list(&Fake::new(|f| f.init = false).driver(), &room).map(drop), Err(Busy(NO_START.into())));
    }

    #[test]
    fn the_driver_can_ask_for_a_new_start() {
        let _turn = turn();
        type Ask = fn(&Callbacks);
        let asks: [Ask; 4] = [
            |c| assert_eq!((c.message)(3, 0, null_mut(), null_mut()), 1),
            |c| assert_eq!((c.message)(4, 128, null_mut(), null_mut()), 1),
            |c| assert_eq!((c.message)(6, 0, null_mut(), null_mut()), 1),
            |c| (c.rate_changed)(44100.0),
        ];
        let mut kept = vec![];
        for ask in asks {
            let fake = Fake::new(|_| {});
            let stream = fake.listen(&at(1.0), |_| {}).unwrap();
            // What changes nothing doesn't end it.
            let c = fake.callbacks();
            (c.rate_changed)(48000.0);
            (c.message)(6, 0, null_mut(), null_mut());
            let answers = [(1, 3), (1, 4), (1, 6), (1, 7), (1, 99), (2, 0), (5, 0), (7, 0), (99, 0)].map(|(what, v)| (c.message)(what, v, null_mut(), null_mut()));
            assert_eq!(answers, [1, 1, 1, 0, 0, 2, 0, 0, 0]);
            std::thread::sleep(Duration::from_millis(120));
            assert!(stream.running());
            fake.delay.store(300, Relaxed);
            ask(c);
            soon("still running", || !stream.running());
            soon("never closed", || fake.log() == WHOLE);
            kept.push(stream); // and the next one opens all the same
        }
    }

    #[test]
    fn dropped_while_it_runs_it_fades_and_closes() {
        let _turn = turn();
        let fake = Fake::new(|_| {});
        let count = Arc::new(AtomicUsize::new(0));
        let n = count.clone();
        let stream = fake.listen(&at(1.0), move |_| _ = n.fetch_add(1, Relaxed)).unwrap();
        soon("never at full level", || fake.played().last() == Some(&0.5));
        drop(stream);
        assert_eq!((fake.log().as_str(), Arc::strong_count(&fake), Arc::strong_count(&count)), (WHOLE, 1, 1));
        let played = fake.played();
        assert!(played[0] < 0.01 && *played.last().unwrap() == 0.0);
        let step = played.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(step < 0.5 * super::step(48000) * 1.01, "a click of {step}");
        assert_eq!(fake.allocated.load(Relaxed), 0);
        // A driver that calls again long after touches nothing.
        let before = count.load(Relaxed);
        (fake.callbacks().switch)(1, 1);
        assert_eq!(count.load(Relaxed), before);
    }

    #[test]
    fn a_driver_gone_quiet_ends_it() {
        let _turn = turn();
        let fake = Fake::new(|f| f.thread = false);
        let stream = fake.listen(&at(1.0), |_| {}).unwrap();
        assert!(stream.running());
        soon("still running", || !stream.running());
        soon("never closed", || fake.log() == WHOLE);
    }

    #[test]
    fn it_plays_as_loud_as_windows_says() {
        let _turn = turn();
        let (fake, volume) = (Fake::new(|_| {}), at(0.25));
        let stream = fake.listen(&volume, |_| {}).unwrap();
        for v in [0.25f32, 0.0, 1.0] {
            volume.store(v.to_bits(), Relaxed);
            soon("another level", || fake.played().last() == Some(&(0.5 * v)));
        }
        assert!(fake.played().iter().all(|x| (0.0..=0.5).contains(x)));
        drop(stream);
    }

    #[test]
    fn a_second_one_leaves_the_first_alone() {
        let _turn = turn();
        let (one, two) = (Fake::new(|_| {}), Fake::new(|_| {}));
        let stream = one.listen(&at(0.25), |_| {}).unwrap();
        assert!(matches!(two.listen(&at(1.0), |_| {}), Err(Busy(e)) if e.contains("open already")));
        assert_eq!(two.log(), "init, release");
        let ticks = one.ticks.load(Relaxed);
        soon("the first stopped", || one.ticks.load(Relaxed) > ticks + 20);
        assert!(one.played().iter().all(|x| *x <= 0.125), "the second's volume on the first");
        assert!(stream.running());
        drop(stream);
        drop(two.listen(&at(1.0), |_| {}).unwrap());
    }

    #[test]
    fn a_driver_that_hangs_holds_nobody_up() {
        let _turn = turn();
        let fake = Fake::new(|f| f.hangs = true.into());
        let stream = fake.listen(&at(1.0), |_| {}).unwrap();
        let since = Instant::now();
        let free = fake.clone();
        let free = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            free.hangs.store(false, Relaxed);
        });
        drop(stream);
        assert!(since.elapsed() < Duration::from_secs(3), "waited {:?}", since.elapsed());
        free.join().unwrap();
        soon("never closed", || Arc::strong_count(&fake) == 1);
        assert_eq!(fake.log(), WHOLE);
    }

    /// Nor does one that hangs after it asked for a new start: it's over all the same.
    #[test]
    fn a_driver_that_hangs_by_itself_is_noticed() {
        let _turn = turn();
        let fake = Fake::new(|f| f.hangs = true.into());
        let stream = fake.listen(&at(1.0), |_| {}).unwrap();
        (fake.callbacks().message)(3, 0, null_mut(), null_mut());
        soon("still running", || !stream.running());
        fake.hangs.store(false, Relaxed);
        drop(stream);
        assert_eq!(fake.log(), WHOLE);
    }

    #[test]
    fn a_wait_of_our_own_isnt_the_drivers_silence() {
        let _turn = turn();
        let fake = Fake::new(|_| {});
        let (me, asked) = (fake.clone(), AtomicUsize::new(0));
        let slow = move || {
            if asked.fetch_add(1, Relaxed) == 2 {
                std::thread::sleep(QUIET + Duration::from_millis(200));
            }
            Some(1.0)
        };
        let plan = move || Ok(Plan { driver: me.driver(), to: Where::Picked([1, 2, 3]), size: None, volume: Box::new(slow) });
        let stream = start(plan, |_| |_: &mut [f32]| {}).unwrap();
        std::thread::sleep(QUIET * 2);
        assert!(stream.running());
    }

    #[test]
    fn nothing_starts_once_nobody_waits() {
        let _turn = turn();
        let (fake, shared, room) = (Fake::new(|_| {}), Arc::new(Shared::default()), Room::enter());
        let plan = Plan { driver: fake.driver(), to: Where::Picked([1, 2, 3]), size: None, volume: Box::new(|| Some(1.0)) };
        let gone = shared.clone();
        let make = move |_| -> Process {
            gone.stop.store(true, Relaxed);
            Box::new(|_| {})
        };
        assert_eq!(run(plan, make, &room, &shared, &std::sync::mpsc::sync_channel(1).0), Ok(()));
        assert!(!fake.log().contains("start"), "{}", fake.log());
    }

    #[test]
    fn a_delay_it_doesnt_know_isnt_shown_as_none() {
        let _turn = turn();
        for samples in [0, -48] {
            let fake = Fake::new(|f| f.delay = samples.into());
            assert_eq!(fake.listen(&at(1.0), |_| {}).unwrap().delay_ms(), 256.0 / 48.0);
        }
    }
}
