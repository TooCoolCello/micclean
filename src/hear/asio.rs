//! Hear myself straight through the maker's own ASIO driver. Not in yet: hear/win.rs takes
//! Windows' own way when this says no.

pub struct Stream;

impl Stream {
    pub fn delay_ms(&self) -> f32 {
        0.0
    }

    pub fn running(&self) -> bool {
        false
    }
}

/// `mic`, `out`: Windows' names of the two endpoints; `channel`: which channel of the mic endpoint,
/// None = its first. `process` gets the mono input block in place on the driver's thread; what it
/// leaves there is played on both sides of `out`. Err: one plain sentence why not.
pub fn open(_mic: &str, _channel: Option<u16>, _out: &str, _process: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Stream, String> {
    Err("This version has no ASIO.".into())
}
