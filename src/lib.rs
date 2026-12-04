//! Izumi Talk Core — Phase 3 & 4 Backend Complete (Rust 2024 Edition).
//!
//! Bao gồm nền tảng Phase 0 (`config`, `error`, `logging`, `db`, `gpu`),
//! chống lỗi (`resilience`), lõi AI (`llm`, `stt`, `tts`), điều phối Dual-Lane (`conversation`),
//! lớp Audio WASAPI (`audio`) và cổng nhập ngữ liệu Hermes (`bridge`).

pub mod audio;
pub mod bridge;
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
