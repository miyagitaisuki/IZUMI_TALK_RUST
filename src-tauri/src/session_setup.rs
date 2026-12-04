//! Khởi tạo bài học mẫu (auto-seed), phiên hội thoại Dual-Lane và báo cáo tổng kết.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{SystemTime, UNIX_EPOCH};

use izumi_talk_core::bridge::hermes_ingress::import_hermes_lesson_from_file;
use izumi_talk_core::config::{ConnectionProfileKind, EndpointConfig};
use izumi_talk_core::conversation::coach::CoachClient;
use izumi_talk_core::conversation::engine::{ConversationEngine, LessonContext};
use izumi_talk_core::conversation::state_machine::{CallEvent, CallState, transition};
use izumi_talk_core::conversation::summary::{
    SessionSummaryReport, compute_grammar_score, find_missing_grammar,
};
use izumi_talk_core::db::lessons_repo::{LessonRecord, get_lesson_by_id, list_lessons};
use izumi_talk_core::db::sessions_repo::{complete_session, create_session};
use izumi_talk_core::llm::bonsai_client::{BonsaiClient, BonsaiConfig};
use izumi_talk_core::stt::whisper_client::{WhisperClient, WhisperConfig};
use izumi_talk_core::tts::aivis_client::{AivisClient, AivisConfig};
use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::state::{ActiveSession, AppState, CoachSessionNotes};

/// Tự động nạp 3 bài học mẫu nếu bảng `lessons` trong SQLite đang rỗng.
pub async fn seed_sample_lessons_if_empty(pool: &SqlitePool, resource_dir: Option<&Path>) {
    let existing = match list_lessons(pool, 1, 0).await {
        Ok(rows) => rows,
        Err(err) => {
            warn!(error = %err, "Không thể kiểm tra danh sách bài học khi auto-seed");
            return;
        }
    };
    if !existing.is_empty() {
        return;
    }

    let Some(sample_dir) = locate_sample_lessons_dir(resource_dir) else {
        warn!("Không tìm thấy thư mục assets/sample_lessons để auto-seed");
        return;
    };

    for file_name in ["n5_konbini.json", "n3_clinic.json", "business_meeting.json"] {
        match import_hermes_lesson_from_file(pool, &sample_dir, Path::new(file_name)).await {
            Ok(lesson_id) => info!(lesson_id = %lesson_id, file_name, "Auto-seed bài học mẫu OK"),
            Err(err) => warn!(file_name, error = %err, "Auto-seed bài học mẫu thất bại"),
        }
    }
}

fn locate_sample_lessons_dir(resource_dir: Option<&Path>) -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("assets/sample_lessons"),
        PathBuf::from("../assets/sample_lessons"),
    ];
    if let Some(res) = resource_dir {
        candidates.push(res.join("assets/sample_lessons"));
    }
    candidates
        .into_iter()
        .find(|p| p.join("n5_konbini.json").is_file())
}

/// Đọc `EndpointConfig` đang kích hoạt từ `AppState` trong phạm vi khóa ngắn.
pub fn snapshot_active_endpoints(state: &AppState) -> Result<EndpointConfig, String> {
    let guard = state
        .config
        .read()
        .map_err(|_| "Không thể đọc khóa cấu hình".to_owned())?;
    let ep = match guard.active_profile {
        ConnectionProfileKind::Local => {
            // CLONE_REASON: Tách EndpointConfig trước khi nhả khóa và khởi tạo HTTP clients.
            guard.local.clone()
        }
        ConnectionProfileKind::RemoteTailscale => guard
            .remote_tailscale
            // CLONE_REASON: Tách EndpointConfig trước khi nhả khóa và khởi tạo HTTP clients.
            .clone()
            .unwrap_or_else(EndpointConfig::local_default),
    };
    Ok(ep)
}

/// Dựng `BonsaiConfig` theo endpoint profile đang kích hoạt.
#[must_use]
pub fn build_bonsai_config(endpoints: &EndpointConfig) -> BonsaiConfig {
    BonsaiConfig {
        // CLONE_REASON: Cấu hình BonsaiClient theo endpoint profile đang chọn.
        base_url: endpoints.llm_base_url.clone(),
        // CLONE_REASON: Truyền Bearer token nếu dùng Remote Tailscale.
        api_key: endpoints.llm_api_key.clone(),
        ..BonsaiConfig::default()
    }
}

/// Khởi tạo phiên mới trong SQLite và nạp `ConversationEngine` + `CoachClient` dùng chung.
pub async fn init_session_for_lesson(
    state: &AppState,
    lesson_id: Option<&str>,
) -> Result<CallState, String> {
    let record = resolve_lesson(&state.pool, lesson_id).await?;
    let endpoints = snapshot_active_endpoints(state)?;
    let lesson_ctx = lesson_context_from_record(&record);
    let milestones_count = parse_string_vec(&record.milestones_json).len().max(1);
    let (engine, aivis_warm_client) =
        build_engine_and_tts(&endpoints, &record, lesson_ctx.max_turns, milestones_count)?;
    let coach_client =
        Arc::new(CoachClient::new(build_bonsai_config(&endpoints)).map_err(|e| e.to_string())?);

    // Làm nóng kết nối HTTP/TTS AivisSpeech ngay khi mở bài học để giảm độ trễ Lượt 1.
    std::mem::drop(tauri::async_runtime::spawn(async move {
        let _ = aivis_warm_client.health_check().await;
    }));

    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let session_id = format!("sess-{epoch}");
    create_session(&state.pool, &session_id, &record.id)
        .await
        .map_err(|e| e.to_string())?;

    {
        let mut sess_guard = state.session.lock().await;
        if let Some(prev) = sess_guard.take() {
            prev.coach_cancel.cancel();
        }
        *sess_guard = Some(ActiveSession {
            session_id,
            lesson_ctx,
            next_turn_index: 1,
            engine,
            coach_client,
            coach_notes: Arc::new(StdMutex::new(CoachSessionNotes::default())),
            coach_cancel: CancellationToken::new(),
        });
    }

    let mut call_guard = state
        .call_state
        .write()
        .map_err(|_| "Không thể khóa CallState".to_owned())?;
    let next = match *call_guard {
        CallState::PreflightCheck => {
            let ready =
                transition(*call_guard, CallEvent::PreflightPassed).map_err(|e| e.to_string())?;
            transition(ready, CallEvent::StartSession).map_err(|e| e.to_string())?
        }
        CallState::Ready => {
            transition(*call_guard, CallEvent::StartSession).map_err(|e| e.to_string())?
        }
        CallState::Completed => CallState::WaitingUser,
        other => other,
    };
    *call_guard = next;
    Ok(next)
}

/// Tạo báo cáo tổng kết cuối buổi thật từ dữ liệu phiên và lưu vào `sessions.summary_json`.
pub async fn finish_session_and_summarize(
    state: &AppState,
) -> Result<SessionSummaryReport, String> {
    let mut sess_guard = state.session.lock().await;
    let active = sess_guard
        .as_mut()
        .ok_or_else(|| "Chưa có phiên hội thoại nào để tổng kết".to_owned())?;
    active.coach_cancel.cancel();

    let (completed_grammar, mistakes) = {
        let notes = active
            .coach_notes
            .lock()
            .map_err(|_| "Không thể đọc ghi chú Coach của phiên".to_owned())?;
        (
            // CLONE_REASON: Xuất danh sách ngữ pháp đã đạt vào báo cáo trả cho React UI.
            notes.completed_grammar.clone(),
            // CLONE_REASON: Xuất danh sách lỗi tiêu biểu vào báo cáo trả cho React UI.
            notes.mistakes.clone(),
        )
    };

    let grammar_score =
        compute_grammar_score(&active.lesson_ctx.target_grammar, &completed_grammar);
    let missing_grammar =
        find_missing_grammar(&active.lesson_ctx.target_grammar, &completed_grammar);

    let strengths_vi = if completed_grammar.is_empty() {
        vec!["Đã hoàn thành lượt thực hành phản xạ nghe nói trực tiếp với NPC.".to_owned()]
    } else {
        vec![format!(
            "Đã vận dụng được {} mẫu ngữ pháp mục tiêu trong ngữ cảnh thực tế.",
            completed_grammar.len()
        )]
    };

    let next_step_vi = if let Some(first_missing) = missing_grammar.first() {
        format!("Buổi tới hãy chủ động luyện thêm mẫu 「{first_missing}」.")
    } else {
        "Bạn đã dùng đủ toàn bộ ngữ pháp mục tiêu, hãy tăng tốc độ phản xạ ở lượt tiếp theo!"
            .to_owned()
    };

    let report = SessionSummaryReport {
        grammar_score,
        completed_grammar,
        missing_grammar,
        strengths_vi,
        mistakes,
        next_step_vi,
    };

    let summary_json = serde_json::to_string(&report).map_err(|e| e.to_string())?;
    complete_session(
        &state.pool,
        &active.session_id,
        f64::from(report.grammar_score),
        &summary_json,
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(report)
}

async fn resolve_lesson(
    pool: &SqlitePool,
    lesson_id: Option<&str>,
) -> Result<LessonRecord, String> {
    if let Some(id) = lesson_id
        && let Some(found) = get_lesson_by_id(pool, id)
            .await
            .map_err(|e| e.to_string())?
    {
        return Ok(found);
    }
    let rows = list_lessons(pool, 1, 0).await.map_err(|e| e.to_string())?;
    rows.into_iter()
        .next()
        .ok_or_else(|| "Chưa có bài học nào trong SQLite".to_owned())
}

fn lesson_context_from_record(rec: &LessonRecord) -> LessonContext {
    LessonContext {
        // CLONE_REASON: Dựng LessonContext độc lập từ LessonRecord trong SQLite.
        title: rec.title.clone(),
        // CLONE_REASON: Dựng LessonContext độc lập từ LessonRecord trong SQLite.
        level: rec.level.clone(),
        // CLONE_REASON: Dựng LessonContext độc lập từ LessonRecord trong SQLite.
        scenario_prompt: rec.scenario_prompt.clone(),
        target_vocab: parse_string_vec(&rec.target_vocab_json),
        target_grammar: parse_string_vec(&rec.target_grammar_json),
        max_turns: u32::try_from(rec.max_turns.max(1)).unwrap_or(16),
    }
}

fn parse_string_vec(raw_json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw_json).unwrap_or_default()
}

fn build_engine_and_tts(
    endpoints: &EndpointConfig,
    record: &LessonRecord,
    max_turns: u32,
    milestones_count: usize,
) -> Result<(ConversationEngine, AivisClient), String> {
    let whisper = WhisperClient::new(WhisperConfig {
        // CLONE_REASON: Cấu hình WhisperClient theo endpoint profile đang chọn.
        base_url: endpoints.whisper_base_url.clone(),
        ..WhisperConfig::default()
    })
    .map_err(|e| e.to_string())?;

    let bonsai = BonsaiClient::new(build_bonsai_config(endpoints)).map_err(|e| e.to_string())?;

    let speaker_id = u32::try_from(record.aivis_speaker_id.max(0)).unwrap_or(888_753_760);
    let mut aivis_cfg = AivisConfig::local_default(speaker_id);
    // CLONE_REASON: Cấu hình AivisClient theo endpoint profile đang chọn.
    aivis_cfg.base_url = endpoints.aivis_base_url.clone();
    if record.level == "N5" {
        aivis_cfg.speed_scale = 0.92;
    }
    let warm_tts = AivisClient::new(
        // CLONE_REASON: Tạo client phụ nhẹ để làm nóng kết nối AivisSpeech khi mở bài học.
        aivis_cfg.clone(),
    )
    .map_err(|e| e.to_string())?;
    let aivis = AivisClient::new(aivis_cfg).map_err(|e| e.to_string())?;

    let engine = ConversationEngine::new(whisper, bonsai, aivis, max_turns, milestones_count);
    Ok((engine, warm_tts))
}
