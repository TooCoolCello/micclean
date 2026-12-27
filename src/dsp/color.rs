//! The harmonics Tone and Tame loud parts can add by themselves (their `Character`).

use super::params::Character;

/// One effect's running state.
#[derive(Default)]
pub struct ColorState {}

impl ColorState {
    /// Clean leaves the sound untouched.
    pub fn run(&mut self, _c: Character, _x: &mut [f32]) {}
}
