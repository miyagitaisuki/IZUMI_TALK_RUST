//! Bộ nối dây Pipeline Audio WASAPI + Dual-Lane (`Whisper -> Bonsai SSE || AivisSpeech`).
//!
//! Tối ưu `v0.8.0`:
//! - Tách `CoachClient::analyze_turn` sang tác vụ nền (`spawn_async_coach_task`) sau khi nhả khóa `session`.
//! - Trả `StopPttResult` ngay lập tức về React UI và không chặn lượt Barge-In kế tiếp.

use std::sync::{Arc, Mutex as StdMutex};

use izumi_talk_core::audio::vad_guard::CaptureOutcome;
use izumi_talk_core::conversation::coach::{CoachClient, CoachFeedback};
use izumi_talk_core::conversation::engine::{LessonContext, TurnOutcome, UiTurnEvent};
use izumi_talk_core::conversation::state_machine::{CallEvent, CallState, transition};
use izumi_talk_core::conversation::summary::MistakeItem;
use izumi_talk_core::db::sessions_repo::{NewTurn, append_turn};
use izumi_talk_core::tts::aivis_client::TtsOutcome;
use serde::Serialize;
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::session_setup::init_session_for_lesson;
use crate::state::{AppState, CoachSessionNotes};

/// Sự kiện đẩy theo thời gian thực qua kênh `"vn:clause"` lên React Visual Novel UI.
#[derive(Debug, Clone, Serialize)]
pub struct VnClauseEvent {
    /// Loại sự kiện: `"state"`, `"user_transcript"`, `"expression"`, `"npc_clause"`, `"metrics"`.
    pub kind: &'static str,
    /// Trạng thái cuộc gọi mới (khi `kind == "state"`).
    pub call_state: Option<CallState>,
    /// Văn bản câu nói (người học hoặc mệnh đề NPC).
    pub text: Option<String>,
    /// Mã biểu cảm `"E01"`..`"E10"` (khi `kind == "expression"`).
    pub expression: Option<&'static str>,
    /// Ngôn ngữ phát hiện từ Whisper (khi `kind == "user_transcript"`).
    pub detected_lang: Option<String>,
    /// Độ trễ Whisper CUDA (ms).
    pub asr_ms: Option<u64>,
    /// Độ trễ token đầu Bonsai 2.5 (ms).
    pub llm_ttft_ms: Option<u64>,
    /// Độ trễ tổng hợp câu đầu AivisSpeech (ms).
    pub first_tts_ms: Option<u64>,
    /// Tổng thời gian từ lúc thả Mic đến câu âm thanh đầu (ms).
    pub total_ttfa_ms: Option<u64>,
    /// Có dùng câu dự phòng hay không.
    pub used_fallback: Option<bool>,
}

/// Kết quả trả về cho lệnh IPC `stop_ptt_and_reply`.
#[derive(Debug, Clone, Serialize)]
pub struct StopPttResult {
    /// `true` nếu đoạn thu quá ngắn hoặc im lặng (bỏ qua không gọi AI).
    pub empty_audio: bool,
    /// Văn bản người học đã nói.
    pub user_text: String,
    /// Toàn bộ câu trả lời của NPC.
    pub npc_text: String,
    /// Mã biểu cảm cuối cùng (`E01`..`E10`).
    pub expression: &'static str,
    /// Trạng thái máy trạng thái sau lượt.
    pub next_state: CallState,
    /// Đã chạm mốc kết thúc phiên hay chưa.
    pub reached_end: bool,
}

/// Bắt đầu thu âm Push-to-Talk: kích hoạt barge-in ngắt loa tức thì và mở stream mic.
pub fn start_ptt(state: &AppState) -> Result<CallState, String> {
    state.trigger_instant_barge_in();

    let mic = state
        .mic
        .as_ref()
        .ok_or_else(|| "Không tìm thấy thiết bị Micro WASAPI mặc định".to_owned())?;
    mic.start_recording().map_err(|e| e.to_string())?;

    let mut guard = state
        .call_state
        .write()
        .map_err(|_| "Không thể khóa CallState".to_owned())?;
    let next = match *guard {
        CallState::Recording => CallState::Recording,
        other => transition(other, CallEvent::MicPressed).unwrap_or(CallState::Recording),
    };
    *guard = next;
    Ok(next)
}

enum TurnInput {
    Audio(Vec<u8>),
    Text(String),
}

/// Dừng thu âm, chạy Dual-Lane (`Whisper -> Bonsai SSE || AivisSpeech`), phát loa và đẩy sự kiện UI.
pub async fn stop_ptt_and_run_turn(
    app: &AppHandle,
    state: &AppState,
) -> Result<StopPttResult, String> {
    let mic = state
        .mic
        .as_ref()
        .ok_or_else(|| "Không tìm thấy thiết bị Micro WASAPI mặc định".to_owned())?;
    let wav_bytes = match mic.stop_and_take_wav().map_err(|e| e.to_string())? {
        CaptureOutcome::ValidWav { wav_bytes, .. } => wav_bytes,
        CaptureOutcome::TooShortOrSilent { .. } => {
            let mut guard = state
                .call_state
                .write()
                .map_err(|_| "Không thể khóa CallState".to_owned())?;
            let next =
                transition(*guard, CallEvent::MicReleasedEmpty).unwrap_or(CallState::WaitingUser);
            *guard = next;
            return Ok(StopPttResult {
                empty_audio: true,
                user_text: String::new(),
                npc_text: String::new(),
                expression: "E01",
                next_state: next,
                reached_end: false,
            });
        }
    };

    Box::pin(run_turn_with_input(app, state, TurnInput::Audio(wav_bytes))).await
}

/// Gửi câu nhập tay trực tiếp vào Dual-Lane (`Bonsai SSE || AivisSpeech -> loa`) khi không có Mic.
pub async fn submit_text_turn_and_run(
    app: &AppHandle,
    state: &AppState,
    text: String,
) -> Result<StopPttResult, String> {
    state.trigger_instant_barge_in();
    if text.trim().is_empty() {
        return Err("Hãy nhập nội dung tiếng Nhật hoặc tiếng Việt trước khi gửi.".to_owned());
    }
    Box::pin(run_turn_with_input(app, state, TurnInput::Text(text))).await
}

async fn run_turn_with_input(
    app: &AppHandle,
    state: &AppState,
    input: TurnInput,
) -> Result<StopPttResult, String> {
    let cancel = CancellationToken::new();
    {
        let mut cancel_guard = state
            .active_cancel
            .write()
            .map_err(|_| "Không thể ghi active_cancel".to_owned())?;
        *cancel_guard = Some(
            // CLONE_REASON: Giữ CancellationToken trong AppState để barge-in có thể hủy từ lệnh khác.
            cancel.clone(),
        );
    }

    let (outcome, coach_ctx) = {
        let mut sess_guard = state.session.lock().await;
        if sess_guard.is_none() {
            drop(sess_guard);
            let _ = init_session_for_lesson(state, None).await?;
            sess_guard = state.session.lock().await;
        }

        let active = sess_guard
            .as_mut()
            .ok_or_else(|| "Phiên hội thoại chưa được khởi tạo".to_owned())?;

        let (ui_tx, mut ui_rx) = mpsc::channel::<UiTurnEvent>(32);
        // CLONE_REASON: Tách LessonContext bất biến để truyền vào future chạy song song với ui_rx.
        let lesson_ctx = active.lesson_ctx.clone();
        let engine_fut = Box::pin(async {
            let res = match &input {
                TurnInput::Audio(wav_bytes) => {
                    active
                        .engine
                        .process_voice_turn(&lesson_ctx, wav_bytes, &ui_tx, &cancel)
                        .await
                }
                TurnInput::Text(text) => {
                    active
                        .engine
                        .process_text_turn(&lesson_ctx, text, "auto", &ui_tx, &cancel)
                        .await
                }
            };
            drop(ui_tx);
            res
        });

        let ui_fut = async {
            let mut last_asr_ms: Option<i64> = None;
            let mut last_ttft_ms: Option<i64> = None;
            let mut last_tts_ms: Option<i64> = None;
            while let Some(ev) = ui_rx.recv().await {
                handle_ui_turn_event(
                    app,
                    state,
                    ev,
                    &mut last_asr_ms,
                    &mut last_ttft_ms,
                    &mut last_tts_ms,
                );
            }
            (last_asr_ms, last_ttft_ms, last_tts_ms)
        };

        let (turn_res, (asr_ms, ttft_ms, tts_ms)) = tokio::join!(engine_fut, ui_fut);
        let outcome: TurnOutcome = turn_res.map_err(|e| e.to_string())?;

        persist_turn_pair(
            &state.pool,
            &active.session_id,
            &mut active.next_turn_index,
            &outcome,
            asr_ms,
            ttft_ms,
            tts_ms,
        )
        .await;

        let coach_ctx = (
            // CLONE_REASON: Tách Arc<CoachClient> dùng chung cho tác vụ Coach nền sau khi nhả khóa session.
            Arc::clone(&active.coach_client),
            // CLONE_REASON: Tách Arc<StdMutex<CoachSessionNotes>> cho tác vụ Coach nền.
            Arc::clone(&active.coach_notes),
            // CLONE_REASON: Tách LessonContext cho tác vụ Coach nền.
            active.lesson_ctx.clone(),
            // CLONE_REASON: Tách CancellationToken hủy Coach nền nếu user đổi bài học.
            active.coach_cancel.clone(),
        );
        (outcome, coach_ctx)
    };

    // Khóa `state.session` đã được nhả hoàn toàn -> chạy Async Coach ở nền không chặn UI / Barge-In.
    spawn_async_coach_task(
        // CLONE_REASON: AppHandle::clone (Arc nội bộ) để phát sự kiện vn:coach từ tác vụ nền.
        app.clone(),
        coach_ctx.0,
        coach_ctx.1,
        coach_ctx.2,
        coach_ctx.3,
        // CLONE_REASON: Bản sao ngắn câu nói người học cho Async Coach phân tích ở nền.
        outcome.user_text.clone(),
        // CLONE_REASON: Bản sao ngắn câu đáp NPC cho Async Coach phân tích ở nền.
        outcome.npc_text.clone(),
    );

    Ok(StopPttResult {
        empty_audio: false,
        user_text: outcome.user_text,
        npc_text: outcome.npc_text,
        expression: outcome.npc_expression.as_code(),
        next_state: outcome.next_state,
        reached_end: outcome.reached_end,
    })
}

fn spawn_async_coach_task(
    app: AppHandle,
    coach_client: Arc<CoachClient>,
    coach_notes: Arc<StdMutex<CoachSessionNotes>>,
    lesson_ctx: LessonContext,
    coach_cancel: CancellationToken,
    user_text: String,
    npc_text: String,
) {
    // Lý do dùng spawn: Async Coach Lane chạy tách biệt hoàn toàn khỏi đường găng độ trễ thoại & Barge-In.
    std::mem::drop(tauri::async_runtime::spawn(async move {
        let fb = tokio::select! {
            () = coach_cancel.cancelled() => return,
            res = coach_client.analyze_turn(&lesson_ctx, &user_text, &npc_text) => res,
        };
        if coach_cancel.is_cancelled() {
            return;
        }
        record_coach_feedback(&coach_notes, &user_text, &fb);
        if let Err(err) = app.emit("vn:coach", &fb) {
            warn!(error = %err, "Gửi sự kiện vn:coach từ tác vụ nền thất bại");
        }
    }));
}

fn handle_ui_turn_event(
    app: &AppHandle,
    state: &AppState,
    ev: UiTurnEvent,
    last_asr_ms: &mut Option<i64>,
    last_ttft_ms: &mut Option<i64>,
    last_tts_ms: &mut Option<i64>,
) {
    match ev {
        UiTurnEvent::StateChanged(st) => {
            if let Ok(mut guard) = state.call_state.write() {
                *guard = st;
            }
            emit_clause_event(
                app,
                VnClauseEvent {
                    kind: "state",
                    call_state: Some(st),
                    text: None,
                    expression: None,
                    detected_lang: None,
                    asr_ms: None,
                    llm_ttft_ms: None,
                    first_tts_ms: None,
                    total_ttfa_ms: None,
                    used_fallback: None,
                },
            );
        }
        UiTurnEvent::UserTranscript {
            text,
            detected_lang,
            asr_ms,
        } => {
            *last_asr_ms = i64::try_from(asr_ms).ok();
            emit_clause_event(
                app,
                VnClauseEvent {
                    kind: "user_transcript",
                    call_state: None,
                    text: Some(text),
                    expression: None,
                    detected_lang: Some(detected_lang),
                    asr_ms: Some(asr_ms),
                    llm_ttft_ms: None,
                    first_tts_ms: None,
                    total_ttfa_ms: None,
                    used_fallback: None,
                },
            );
        }
        UiTurnEvent::NpcExpression(tag) => {
            if let Some(av) = &state.avatar {
                av.submit_cue(izumi_avatar_core::director::DirectorCue::ExplicitScript {
                    text: format!("[{}]", tag.as_code()),
                    utterance_duration_secs: 0.6,
                });
            }
            emit_clause_event(
                app,
                VnClauseEvent {
                    kind: "expression",
                    call_state: None,
                    text: None,
                    expression: Some(tag.as_code()),
                    detected_lang: None,
                    asr_ms: None,
                    llm_ttft_ms: None,
                    first_tts_ms: None,
                    total_ttfa_ms: None,
                    used_fallback: None,
                },
            );
        }
        UiTurnEvent::NpcClauseText(clause) => {
            if let Some(av) = &state.avatar {
                av.submit_cue(izumi_avatar_core::director::DirectorCue::ExplicitScript {
                    // CLONE_REASON: Gửi bản sao câu nói tới PerformanceDirector song song với sự kiện UI.
                    text: clause.clone(),
                    utterance_duration_secs: 1.5,
                });
            }
            emit_clause_event(
                app,
                VnClauseEvent {
                    kind: "npc_clause",
                    call_state: None,
                    text: Some(clause),
                    expression: None,
                    detected_lang: None,
                    asr_ms: None,
                    llm_ttft_ms: None,
                    first_tts_ms: None,
                    total_ttfa_ms: None,
                    used_fallback: None,
                },
            );
        }
        UiTurnEvent::NpcAudioReady { outcome, .. } => {
            if let TtsOutcome::Audio {
                wav_bytes,
                latency_ms,
            } = outcome
            {
                if last_tts_ms.is_none() {
                    *last_tts_ms = i64::try_from(latency_ms).ok();
                }
                if let Some(pb) = &state.playback
                    && let Err(err) = pb.enqueue_wav(wav_bytes)
                {
                    warn!(error = %err, "Không thể đưa WAV vào hàng đợi loa rodio");
                }
            }
        }
        UiTurnEvent::TurnMetrics {
            asr_ms,
            llm_ttft_ms,
            first_tts_ms,
            total_ttfa_ms,
            used_fallback,
        } => {
            *last_ttft_ms = i64::try_from(llm_ttft_ms).ok();
            emit_clause_event(
                app,
                VnClauseEvent {
                    kind: "metrics",
                    call_state: None,
                    text: None,
                    expression: None,
                    detected_lang: None,
                    asr_ms: Some(asr_ms),
                    llm_ttft_ms: Some(llm_ttft_ms),
                    first_tts_ms,
                    total_ttfa_ms: Some(total_ttfa_ms),
                    used_fallback: Some(used_fallback),
                },
            );
        }
    }
}

fn emit_clause_event(app: &AppHandle, payload: VnClauseEvent) {
    if let Err(err) = app.emit("vn:clause", &payload) {
        warn!(error = %err, "Gửi sự kiện vn:clause lên UI thất bại");
    }
}

async fn persist_turn_pair(
    pool: &SqlitePool,
    session_id: &str,
    next_turn_index: &mut i64,
    outcome: &TurnOutcome,
    asr_ms: Option<i64>,
    ttft_ms: Option<i64>,
    tts_ms: Option<i64>,
) {
    let user_turn = NewTurn {
        session_id,
        turn_index: *next_turn_index,
        speaker: "user",
        raw_text: &outcome.user_text,
        detected_lang: &outcome.detected_lang,
        expression_tag: "E01",
        asr_ms,
        llm_ttft_ms: None,
        tts_ms: None,
    };
    if let Err(err) = append_turn(pool, &user_turn).await {
        warn!(error = %err, "Lưu lượt user vào SQLite thất bại");
    } else {
        *next_turn_index += 1;
    }

    let npc_turn = NewTurn {
        session_id,
        turn_index: *next_turn_index,
        speaker: "npc",
        raw_text: &outcome.npc_text,
        detected_lang: "ja",
        expression_tag: outcome.npc_expression.as_code(),
        asr_ms: None,
        llm_ttft_ms: ttft_ms,
        tts_ms,
    };
    if let Err(err) = append_turn(pool, &npc_turn).await {
        warn!(error = %err, "Lưu lượt npc vào SQLite thất bại");
    } else {
        *next_turn_index += 1;
    }
}

fn record_coach_feedback(
    coach_notes: &Arc<StdMutex<CoachSessionNotes>>,
    user_text: &str,
    fb: &CoachFeedback,
) {
    let Ok(mut notes) = coach_notes.lock() else {
        warn!("Không thể khóa CoachSessionNotes để ghi phản hồi Coach");
        return;
    };
    for hit in &fb.grammar_hits {
        if !notes.completed_grammar.iter().any(|g| g == hit) {
            // CLONE_REASON: Lưu tích lũy mẫu ngữ pháp đạt được cho báo cáo cuối buổi.
            notes.completed_grammar.push(hit.clone());
        }
    }
    if let (Some(corrected), Some(expl)) = (&fb.correction_jp, &fb.explanation_vi)
        && !corrected.trim().is_empty()
    {
        notes.mistakes.push(MistakeItem {
            user_said: user_text.to_owned(),
            // CLONE_REASON: Lưu bản sửa lỗi vào danh sách MistakeItem của phiên.
            corrected_jp: corrected.clone(),
            // CLONE_REASON: Lưu giải thích lỗi vào danh sách MistakeItem của phiên.
            explanation_vi: expl.clone(),
        });
    }
}
