//! Điểm vào chính của ứng dụng desktop Izumi Talk trên Windows 11.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(err) = izumi_talk_app_lib::run() {
        eprintln!("Izumi Talk dừng đột ngột: {err}");
        std::process::exit(1);
    }
}
