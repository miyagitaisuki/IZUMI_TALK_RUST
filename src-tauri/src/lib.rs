//! Thư viện khởi chạy ứng dụng Tauri v2 cho Izumi Talk.

pub mod avatar_runtime;
pub mod commands;
pub mod diagnostics;
pub mod session_setup;
pub mod state;
pub mod voice_pipeline;

use std::path::PathBuf;

use izumi_talk_core::config::AppConfig;
use izumi_talk_core::db::pool::{DbPoolConfig, init_sqlite_pool};
use izumi_talk_core::logging::init_json_tracing;
use tauri::{Manager, RunEvent};
use tracing::{error, info};

use crate::state::AppState;

/// Khởi động ứng dụng desktop Tauri v2, mở SQLite WAL, bật Watchdog và đăng ký lệnh IPC.
///
/// # Errors
/// Trả về lỗi nếu không khởi tạo được thư mục dữ liệu, SQLite pool hoặc cửa sổ Tauri.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let _ = init_json_tracing("info");

    let app = tauri::Builder::default()
        .setup(|app| {
            let data_dir = std::env::var_os("IZUMI_TALK_DATA_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    app.path()
                        .app_data_dir()
                        .unwrap_or_else(|_| PathBuf::from("."))
                });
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
            app.manage(AppState::new(
                pool,
                AppConfig::default(),
                backup_dir,
                res_dir,
            ));

            let diag = diagnostics::DiagnosticsState::start_in_tauri_setup()
                .map_err(|err| Box::new(err) as Box<dyn std::error::Error>)?;
            diag.spawn_event_emitter(app.handle().clone()); // CLONE_REASON: AppHandle::clone (Arc nội bộ) để tác vụ nền phát sự kiện resource:snapshot.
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
            commands::start_avatar_stream,
            commands::switch_avatar_character,
            commands::set_avatar_expression,
            commands::notify_webgl_context_state,
            commands::get_avatar_frame,
            diagnostics::get_resource_snapshot,
            diagnostics::probe_tailscale_endpoints,
        ])
        .build(tauri::generate_context!())?;

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(app_state) = app_handle.try_state::<AppState>()
                && let Some(av) = &app_state.avatar
            {
                tauri::async_runtime::block_on(av.shutdown());
            }
            if let Some(diag) = app_handle.try_state::<diagnostics::DiagnosticsState>() {
                tauri::async_runtime::block_on(diag.shutdown());
            }
        }
    });

    Ok(())
}
