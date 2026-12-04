//! Izumi Talk Core — Phase 0 Foundation (Rust 2024 Edition).
//!
//! Cung cấp lớp cấu hình 2 Profile (`config`), lớp lỗi chuẩn (`error`),
//! cấu hình JSON logging (`logging`), kết nối SQLite an toàn (`db`),
//! và bộ giám sát tài nguyên 16 GB VRAM / 16 GB RAM (`gpu`).

pub mod config;
pub mod db;
pub mod error;
pub mod gpu;
pub mod logging;
