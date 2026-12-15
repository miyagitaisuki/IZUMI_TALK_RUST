//! Các lệnh Tauri IPC (`#[tauri::command]`) nối giao diện React Visual Novel với lõi `izumi-talk-core`.

use std::time::{SystemTime, UNIX_EPOCH};

use izumi_avatar_core::director::DirectorCue;
use izumi_talk_bridge::ipc_loop::TalkFramePacket;
use izumi_talk_core::bridge::hermes_ingress::import_hermes_lesson;
use izumi_talk_core::config::{AppConfig, ConnectionProfileKind, EndpointConfig};
use izumi_talk_core::conversation::state_machine::{CallEvent, CallState, transition};
use izumi_talk_core::conversation::summary::SessionSummaryReport;
use izumi_talk_core::db::backup::{create_online_backup, prune_old_backups};
use izumi_talk_core::db::lessons_repo::{LessonRecord, list_lessons};
use izumi_talk_core::gpu::lifecycle::{PreflightReport, run_preflight_check};
use serde::{Deserialize, Serialize};
use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, State};
use tracing::{info, warn};

use crate::avatar_runtime::{AvatarModelInfo, DEFAULT_AVATAR_RENDER_PX};
use crate::session_setup::{finish_session_and_summarize, init_session_for_lesson};
use crate::state::AppState;
use crate::voice_pipeline::{
    StopPttResult, start_ptt, stop_ptt_and_run_turn, submit_text_turn_and_run,
};

/// Gói thông tin profile kết nối trả về cho Frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionProfileDto {
    /// Profile đang kích hoạt (`local` hoặc `remote_tailscale`).
    pub active_profile: ConnectionProfileKind,
    /// Bộ endpoint đang dùng cho LLM/Whisper/AivisSpeech.
    pub endpoints: EndpointConfig,
}

/// Lấy cấu hình kết nối hiện tại (Local 127.0.0.1 hoặc Remote Tailscale).
#[tauri::command]
pub fn get_connection_profile(state: State<'_, AppState>) -> Result<ConnectionProfileDto, String> {
    let guard = state
        .config
        .read()
        .map_err(|_| "Không thể đọc khóa cấu hình ứng dụng".to_owned())?;
    let active_profile = guard.active_profile;
    let endpoints = match active_profile {
        ConnectionProfileKind::Local => {
            // CLONE_REASON: Cần tách bản sao độc lập để trả qua IPC sau khi nhả RwLock.
            guard.local.clone()
        }
        ConnectionProfileKind::RemoteTailscale => guard
            .remote_tailscale
            // CLONE_REASON: Cần tách bản sao độc lập để trả qua IPC sau khi nhả RwLock.
            .clone()
            .unwrap_or_else(EndpointConfig::local_default),
    };
    Ok(ConnectionProfileDto {
        active_profile,
        endpoints,
    })
}

/// Chuyển đổi profile kết nối (Local ⇄ Remote Tailscale) có kiểm duyệt chặt địa chỉ Tailscale.
#[tauri::command]
pub fn set_connection_profile(
    state: State<'_, AppState>,
    profile: ConnectionProfileKind,
    tailscale_host: Option<String>,
    llm_api_key: Option<String>,
) -> Result<ConnectionProfileDto, String> {
    let mut guard = state
        .config
        .write()
        .map_err(|_| "Không thể ghi khóa cấu hình ứng dụng".to_owned())?;

    let endpoints = match profile {
        ConnectionProfileKind::Local => {
            guard
                .local
                .validate_for(ConnectionProfileKind::Local)
                .map_err(|e| e.to_string())?;
            guard.active_profile = ConnectionProfileKind::Local;
            // CLONE_REASON: Trả bản sao cấu hình Local ra ngoài phạm vi RwLock.
            guard.local.clone()
        }
        ConnectionProfileKind::RemoteTailscale => {
            let host = tailscale_host
                .as_deref()
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .ok_or_else(|| {
                    "Vui lòng nhập IP Tailscale (100.x.y.z) hoặc tên miền .ts.net".to_owned()
                })?;
            let remote = EndpointConfig::for_tailscale_host(host, llm_api_key);
            remote
                .validate_for(ConnectionProfileKind::RemoteTailscale)
                .map_err(|e| e.to_string())?;
            guard.remote_tailscale = Some(
                // CLONE_REASON: Lưu vào AppConfig đồng thời trả về DTO cho Frontend.
                remote.clone(),
            );
            guard.active_profile = ConnectionProfileKind::RemoteTailscale;
            remote
        }
    };

    info!(profile = ?profile, "Đã cập nhật profile kết nối Izumi Talk");
    Ok(ConnectionProfileDto {
        active_profile: profile,
        endpoints,
    })
}

/// Chạy Preflight Health-Check đồng thời 3 dịch vụ (Bonsai 2.5, Whisper, AivisSpeech) và quét xung đột GPU.
#[tauri::command]
pub async fn run_preflight(state: State<'_, AppState>) -> Result<PreflightReport, String> {
    let (profile, endpoints) = {
        let guard = state
            .config
            .read()
            .map_err(|_| "Không thể đọc khóa cấu hình".to_owned())?;
        let active = guard.active_profile;
        let ep = match active {
            ConnectionProfileKind::Local => {
                // CLONE_REASON: Tách EndpointConfig trước khi nhả khóa và gọi async network probe.
                guard.local.clone()
            }
            ConnectionProfileKind::RemoteTailscale => guard
                .remote_tailscale
                // CLONE_REASON: Tách EndpointConfig trước khi nhả khóa và gọi async network probe.
                .clone()
                .unwrap_or_else(EndpointConfig::local_default),
        };
        (active, ep)
    };

    let report = run_preflight_check(profile, &endpoints, 1_500)
        .await
        .map_err(|e| e.to_string())?;

    if report.ready {
        let mut call_guard = state
            .call_state
            .write()
            .map_err(|_| "Không thể cập nhật trạng thái phiên gọi".to_owned())?;
        if *call_guard == CallState::PreflightCheck {
            *call_guard =
                transition(*call_guard, CallEvent::PreflightPassed).map_err(|e| e.to_string())?;
        }
    }

    Ok(report)
}

/// Liệt kê bài học trong SQLite (phân trang an toàn).
#[tauri::command]
pub async fn list_lessons_cmd(
    state: State<'_, AppState>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<LessonRecord>, String> {
    list_lessons(&state.pool, limit.unwrap_or(50), offset.unwrap_or(0))
        .await
        .map_err(|e| e.to_string())
}

/// Nhập bài học JSON từ Hermes Agent (chặn trường lạ, path traversal và giới hạn <= 2 MB).
#[tauri::command]
pub async fn import_lesson_json_cmd(
    state: State<'_, AppState>,
    raw_json: String,
) -> Result<String, String> {
    import_hermes_lesson(&state.pool, raw_json.as_bytes())
        .await
        .map_err(|e| e.to_string())
}

/// Khởi tạo phiên luyện nói mới trong SQLite + `ConversationEngine` cho bài học được chọn.
#[tauri::command]
pub async fn start_roleplay_session(
    state: State<'_, AppState>,
    lesson_id: Option<String>,
) -> Result<CallState, String> {
    init_session_for_lesson(&state, lesson_id.as_deref()).await
}

/// Kích hoạt Barge-In tức thì (< 20ms ngắt loa + hủy stream cũ) khi nhấn giữ Mic.
#[tauri::command]
pub fn trigger_barge_in(state: State<'_, AppState>) -> Result<CallState, String> {
    state.trigger_instant_barge_in();
    let mut guard = state
        .call_state
        .write()
        .map_err(|_| "Không thể khóa CallState".to_owned())?;
    let next = transition(*guard, CallEvent::MicPressed).map_err(|e| e.to_string())?;
    *guard = next;
    Ok(next)
}

/// Kích hoạt barge-in ngắt loa ngay lập tức và mở luồng thu âm WASAPI Push-to-Talk.
#[tauri::command]
pub fn start_ptt_recording(state: State<'_, AppState>) -> Result<CallState, String> {
    start_ptt(&state)
}

/// Dừng thu âm, chạy Dual-Lane (`Whisper CUDA -> Bonsai SSE || AivisSpeech`) và phát âm thanh.
#[tauri::command]
pub async fn stop_ptt_and_reply(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<StopPttResult, String> {
    Box::pin(stop_ptt_and_run_turn(&app, &state)).await
}

/// Gửi câu nhập tay trực tiếp vào Dual-Lane (`Bonsai SSE || AivisSpeech -> loa`) khi không có Mic.
#[tauri::command]
pub async fn submit_text_turn(
    app: AppHandle,
    state: State<'_, AppState>,
    text: String,
) -> Result<StopPttResult, String> {
    Box::pin(submit_text_turn_and_run(&app, &state, text)).await
}

/// Tạo báo cáo tổng kết thật từ dữ liệu phiên hiện hành và lưu vào SQLite.
#[tauri::command]
pub async fn finish_session_summary(
    state: State<'_, AppState>,
) -> Result<SessionSummaryReport, String> {
    finish_session_and_summarize(&state).await
}

/// Tạo bản sao lưu trực tuyến SQLite (`VACUUM INTO`) và giữ tối đa 7 bản mới nhất.
#[tauri::command]
pub async fn create_backup_cmd(state: State<'_, AppState>) -> Result<String, String> {
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let target = state.backup_dir.join(format!("izumi_talk_{epoch}.db"));
    create_online_backup(&state.pool, &target)
        .await
        .map_err(|e| e.to_string())?;

    // CLONE_REASON: Chuyển PathBuf vào closure spawn_blocking để dọn các bản backup cũ.
    let dir_for_prune = state.backup_dir.clone();
    match tokio::task::spawn_blocking(move || prune_old_backups(&dir_for_prune, 7)).await {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => warn!(error = %err, "Dọn bản backup cũ không thành công"),
        Err(err) => warn!(error = %err, "Tác vụ dọn backup cũ gặp lỗi join"),
    }

    Ok(target.display().to_string())
}

/// Khởi động luồng 30 Hz `Channel<TalkFramePacket>` và nạp model `.p2lrt` v2.0 (nếu truyền `character_id`).
#[tauri::command]
pub fn start_avatar_stream(
    state: State<'_, AppState>,
    channel: Channel<TalkFramePacket>,
    character_id: Option<String>,
) -> Result<Option<AvatarModelInfo>, String> {
    let avatar = state
        .avatar
        .as_ref()
        .ok_or_else(|| "AvatarRuntime chưa được khởi tạo".to_owned())?;
    avatar.attach_channel(channel, character_id.as_deref())
}

/// Hoán đổi nhân vật `.p2lrt` v2.0 theo luật unload-before-load (`RT-08`, tối đa 1 model).
#[tauri::command]
pub async fn switch_avatar_character(
    state: State<'_, AppState>,
    character_id: String,
) -> Result<AvatarModelInfo, String> {
    let avatar = state
        .avatar
        .as_ref()
        .ok_or_else(|| "AvatarRuntime chưa được khởi tạo".to_owned())?;
    avatar.switch_character(&character_id)
}

/// Đặt biểu cảm `E01..E10` cho avatar `.p2lrt` v2.0 qua `PerformanceDirector`.
#[tauri::command]
pub fn set_avatar_expression(state: State<'_, AppState>, code: String) -> Result<(), String> {
    let avatar = state
        .avatar
        .as_ref()
        .ok_or_else(|| "AvatarRuntime chưa được khởi tạo".to_owned())?;
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Err("Mã biểu cảm không được rỗng".to_owned());
    }
    avatar.submit_cue(DirectorCue::ExplicitScript {
        text: format!("[{trimmed}]"),
        utterance_duration_secs: 0.6,
    });
    Ok(())
}

/// Báo cáo trạng thái `webglcontextlost` / `webglcontextrestored` (`EC-11`) cho bộ điều phối.
#[tauri::command]
pub fn notify_webgl_context_state(
    state: State<'_, AppState>,
    lost: bool,
) -> Result<Option<String>, String> {
    let avatar = state
        .avatar
        .as_ref()
        .ok_or_else(|| "AvatarRuntime chưa được khởi tạo".to_owned())?;
    avatar.notify_webgl_context_state(lost)
}

/// Render khung hình `RGBA8` (`<= 1024px`) trực tiếp dưới dạng binary cho WebGL2 `<canvas>`.
#[tauri::command]
pub async fn get_avatar_frame(
    state: State<'_, AppState>,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<Response, String> {
    let avatar = state
        .avatar
        .as_ref()
        .ok_or_else(|| "AvatarRuntime chưa được khởi tạo".to_owned())?;
    let w = width.unwrap_or(DEFAULT_AVATAR_RENDER_PX);
    let h = height.unwrap_or(DEFAULT_AVATAR_RENDER_PX);
    let rgba = avatar.render_frame_rgba(w, h)?;
    Ok(Response::new(rgba))
}

/// Khởi tạo cấu hình mặc định (hàm phụ trợ kiểm thử).
#[must_use]
pub fn default_app_config() -> AppConfig {
    AppConfig::default()
}
