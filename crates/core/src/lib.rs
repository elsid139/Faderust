//! Faderust without a window: the configuration, the audio thread that
//! drives the engine, the Stream Deck remote, the USB cable and the commands
//! a front end offers. The front end (the app crate) implements [`Host`].

pub mod audio;
pub mod cable;
pub mod config;
pub mod log;
pub mod names;
pub mod proc;
pub mod remote;
pub mod selftest;
pub mod state;
pub mod update;

pub use faderust_engine::apps;
pub use faderust_engine::lang;
pub use faderust_engine::net;
pub use faderust_engine::soundboard;
pub use state::*;

/// What the audio thread needs from the window around it.
pub trait Host: Send + Sync + 'static {
    /// A fresh snapshot of the mixer, about 20 times a second while visible.
    fn state(&self, state: audio::UiState);
    /// A message for the user.
    fn notice(&self, notice: audio::Notice);
    /// Whether the window is on screen; hidden windows get no snapshots.
    fn visible(&self) -> bool;
    /// A short on-screen note for a change made by a remote control: the
    /// name of the strip or output and its new level (or mute state);
    /// `level` (dB) draws a bar under the text.
    fn osd(&self, _label: &str, _text: &str, _level: Option<f32>) {}
}
