//! Izumi Talk Core — Phase 1 Complete (Rust 2024 Edition).
//!
//! Bao gồm nền tảng Phase 0 (`config`, `error`, `logging`, `db`, `gpu`),
//! chống lỗi (`resilience`), lõi AI (`llm`, `stt`, `tts`), điều phối Dual-Lane (`conversation`)
//! và lớp Audio WASAPI (`audio`).

pub mod audio;
pub mod config;
pub mod conversation;
pub mod db;
pub mod error;
pub mod gpu;
pub mod llm;
pub mod logging;
pub mod resilience;
pub mod stt;
pub mod tts;
