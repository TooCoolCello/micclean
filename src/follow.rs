//! Follows someone reading Smart setup's text aloud: which word they are at. It only listens for
//! that; nothing is kept or sent anywhere.

/// One reading of [crate::PASSAGE], from its first word.
#[derive(Default)]
pub struct Follow {}

impl Follow {
    pub fn new() -> Self {
        Self {}
    }

    /// The mic as it comes in: mono, 48 kHz, any length, any level.
    pub fn feed(&mut self, _audio: &[f32]) {}

    /// How many words of the text (split at whitespace) have been read so far. Never goes back.
    pub fn word(&self) -> usize {
        0
    }

    /// The last word has been read to its end.
    pub fn done(&self) -> bool {
        self.word() >= crate::PASSAGE.split_whitespace().count()
    }
}
