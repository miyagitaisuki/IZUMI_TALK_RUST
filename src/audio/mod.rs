//! Tầng thu âm (`cpal` WASAPI), bộ đệm Pre-roll/RMS (`vad_guard`) và phát âm thanh (`rodio`).

pub mod capture;
pub mod playback;
pub mod vad_guard;
