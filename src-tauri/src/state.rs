//! Trạng thái chia sẻ của ứng dụng Tauri v2 (`AppState`).
//!
//! Mọi khóa (`std::sync::RwLock` / `std::sync::Mutex`) chỉ giữ trong phạm vi đọc/ghi bộ nhớ ngắn,
//! tuyệt đối không giữ khóa qua điểm `.await` (`clippy::await_holding_lock = "deny"`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, RwLock};

use izumi_talk_bridge::audio_tap::create_audio_tap_pair;
use izumi_talk_core::audio::capture::MicCaptureHandle;
use izumi_talk_core::audio::playback::AudioPlaybackHandle;
use izumi_talk_core::audio::vad_guard::CaptureConfig;
use izumi_talk_core::config::AppConfig;
use izumi_talk_core::conversation::coach::CoachClient;
use izumi_talk_core::conversation::engine::{ConversationEngine, LessonContext};
use izumi_talk_core::conversation::state_machine::CallState;
use izumi_talk_core::conversation::summary::MistakeItem;
use sqlx::SqlitePool;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::avatar_runtime::{AVATAR_TAP_RING_CAPACITY, AVATAR_TAP_SAMPLE_RATE, AvatarRuntime};

/// Dữ liệu tích lũy từ Async Coach cho phiên hiện tại (khóa ngắn không giữ qua `.await`).
#[derive(Debug, Default)]
pub struct CoachSessionNotes {
    /// Các mẫu ngữ pháp mục tiêu người học đã dùng đạt trong phiên.
    pub completed_grammar: Vec<String>,
    /// Danh sách lỗi tiêu biểu để tổng kết cuối buổi.
    pub mistakes: Vec<MistakeItem>,
}

/// Trạng thái phiên luyện nói đang hoạt động (được bảo vệ bởi `tokio::sync::Mutex`).
pub struct ActiveSession {
    /// Mã định danh phiên hiện tại trong bảng `sessions`.
    pub session_id: String,
    /// Ngữ cảnh bài học đang đóng vai.
    pub lesson_ctx: LessonContext,
    /// Chỉ số lượt kế tiếp khi ghi vào bảng `turns`.
    pub next_turn_index: i64,
    /// Bộ điều phối Dual-Lane cho phiên hiện tại.
    pub engine: ConversationEngine,
    /// Client Coach dùng chung (tái sử dụng `reqwest::Client` Keep-Alive pool).
    pub coach_client: Arc<CoachClient>,
    /// Kho tích lũy ngữ pháp/lỗi dùng chung cho tác vụ nền Async Coach.
    pub coach_notes: Arc<StdMutex<CoachSessionNotes>>,
    /// Token hủy tác vụ Coach nền khi đổi bài học hoặc kết thúc phiên.
    pub coach_cancel: CancellationToken,
}

/// Trạng thái toàn cục được Tauri quản lý qua `.manage(AppState)`.
pub struct AppState {
    /// Pool kết nối SQLite cục bộ (WAL + FK=ON).
    pub pool: SqlitePool,
    /// Cấu hình 2 profile kết nối (Local 127.0.0.1 / Remote Tailscale).
    pub config: RwLock<AppConfig>,
    /// Trạng thái máy trạng thái cuộc gọi hiện tại.
    pub call_state: RwLock<CallState>,
    /// Thư mục lưu bản sao lưu SQLite (`backups/`).
    pub backup_dir: PathBuf,
    /// Luồng thu âm phần cứng `cpal` WASAPI (có thể `None` nếu máy không có micro).
    pub mic: Option<MicCaptureHandle>,
    /// Luồng phát âm thanh `rodio` WASAPI hỗ trợ barge-in < 20ms.
    pub playback: Option<AudioPlaybackHandle>,
    /// Bộ điều phối avatar `.p2lrt` v2.0 (30 Hz IPC + lip-sync + 1-model slot).
    pub avatar: Option<AvatarRuntime>,
    /// Token hủy lượt streaming hiện tại khi người học barge-in.
    pub active_cancel: RwLock<Option<CancellationToken>>,
    /// Phiên luyện nói hiện hành (dùng `tokio::sync::Mutex` an toàn qua `.await`).
    pub session: AsyncMutex<Option<ActiveSession>>,
}

impl AppState {
    /// Khởi tạo `AppState` mới từ `SqlitePool`, cấu hình mặc định, thư mục backup và thư mục tài nguyên.
    #[must_use]
    pub fn new(
        pool: SqlitePool,
        config: AppConfig,
        backup_dir: PathBuf,
        resource_dir: Option<PathBuf>,
    ) -> Self {
        let mic = match MicCaptureHandle::start_default(CaptureConfig::default()) {
            Ok(handle) => Some(handle),
            Err(err) => {
                warn!(error = %err, "Không thể mở Micro WASAPI mặc định khi khởi động");
                None
            }
        };
        let (audio_tx, audio_rx, telemetry) =
            create_audio_tap_pair(AVATAR_TAP_SAMPLE_RATE, AVATAR_TAP_RING_CAPACITY);
        // CLONE_REASON: Chia sẻ LockFreeAudioTelemetry (các Atomic bên trong Arc) cho luồng phát rodio.
        let playback_telemetry = telemetry.clone();
        let playback =
            match AudioPlaybackHandle::start_default_with_tap(audio_tx, playback_telemetry) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    warn!(error = %err, "Không thể mở Loa WASAPI mặc định khi khởi động");
                    None
                }
            };
        let avatar = match AvatarRuntime::new(audio_rx, telemetry, resource_dir) {
            Ok(rt) => Some(rt),
            Err(err) => {
                warn!(error = %err, "Không thể khởi tạo AvatarRuntime (.p2lrt v2.0)");
                None
            }
        };

        Self {
            pool,
            config: RwLock::new(config),
            call_state: RwLock::new(CallState::PreflightCheck),
            backup_dir,
            mic,
            playback,
            avatar,
            active_cancel: RwLock::new(None),
            session: AsyncMutex::new(None),
        }
    }

    /// Hủy lượt streaming đang chạy (nếu có) và ngắt phát loa tức thì (< 20ms).
    pub fn trigger_instant_barge_in(&self) {
        if let Some(av) = &self.avatar {
            av.trigger_barge_in();
        }
        if let Some(pb) = &self.playback {
            pb.barge_in_stop();
        }
        if let Ok(mut guard) = self.active_cancel.write()
            && let Some(token) = guard.take()
        {
            token.cancel();
        }
    }
}
