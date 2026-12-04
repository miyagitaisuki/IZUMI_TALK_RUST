//! Thư viện khởi chạy ứng dụng Tauri v2 cho Izumi Talk.

pub mod commands;
pub mod diagnostics;
pub mod session_setup;
pub mod state;
pub mod voice_pipeline;

use std::path::PathBuf;

use izumi_talk_core::config::AppConfig;
use izumi_talk_core::db::pool::{DbPoolConfig, init_sqlite_pool};
use izumi_talk_core::logging::init_json_tracing;
use tauri::Manager;
use tracing::{error, info};

use crate::state::AppState;

/// Khởi động ứng dụng desktop Tauri v2, mở SQLite WAL và đăng ký toàn bộ lệnh IPC.
///
/// # Errors
/// Trả về lỗi nếu không khởi tạo được thư mục dữ liệu, SQLite pool hoặc cửa sổ Tauri.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let _ = init_json_tracing("info");

    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| PathBuf::from("."));
            if !data_dir.exists() {
                std::fs::create_dir_all(&data_dir)?;
            }
            let db_path = data_dir.join("izumi_talk.db");
            let backup_dir = data_dir.join("backups");

            let pool =
                tauri::async_runtime::block_on(init_sqlite_pool(&db_path, DbPoolConfig::default()))
                    .map_err(|err| {
                        error!(error = %err, "Khởi tạo SQLite pool khi bật app thất bại");
                        Box::new(err) as Box<dyn std::error::Error>
                    })?;

            let res_dir = app.path().resource_dir().ok();
            tauri::async_runtime::block_on(session_setup::seed_sample_lessons_if_empty(
                &pool,
                res_dir.as_deref(),
            ));

            info!(db = %db_path.display(), "Khởi động Izumi Talk Desktop Shell thành công");
            app.manage(AppState::new(pool, AppConfig::default(), backup_dir));

            // v0.7.1: khởi động watchdog GPU/RAM trong setup (không cần Tokio runtime).
            let diag = diagnostics::DiagnosticsState::start_in_tauri_setup()
                .map_err(|e| Box::new(std::io::Error::other(e)) as Box<dyn std::error::Error>)?;
            app.manage(diag);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_connection_profile,
            commands::set_connection_profile,
            commands::run_preflight,
            commands::list_lessons_cmd,
            commands::import_lesson_json_cmd,
            commands::start_roleplay_session,
            commands::trigger_barge_in,
            commands::start_ptt_recording,
            commands::stop_ptt_and_reply,
            commands::submit_text_turn,
            commands::finish_session_summary,
            commands::create_backup_cmd,
            diagnostics::get_resource_snapshot,
            diagnostics::probe_tailscale_endpoints,
        ])
        .run(tauri::generate_context!())?;

    Ok(())
}
