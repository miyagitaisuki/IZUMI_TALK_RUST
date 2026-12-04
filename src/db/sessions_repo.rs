//! Kho phiên học & lượt thoại (`sessions`, `turns`) — Keyset Pagination & Crash Recovery.
//!
//! Dùng keyset pagination (`WHERE id < ? LIMIT ?`) qua index `idx_turns_session_keyset`
//! để bảo đảm tốc độ < 20ms ngay cả khi lịch sử vượt > 10,000 lượt.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

use crate::error::{AppError, AppResult};

/// Bản ghi 1 phiên học phục vụ hiển thị lịch sử & Crash Recovery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow)]
pub struct SessionRecord {
    /// Mã định danh phiên học.
    pub id: String,
    /// Mã bài học liên kết.
    pub lesson_id: String,
    /// Trạng thái (`active`, `completed`, `aborted`).
    pub status: String,
    /// Tổng số lượt đã ghi.
    pub total_turns: i64,
    /// Điểm ngữ pháp tổng kết (nếu đã hoàn tất).
    pub grammar_score: Option<f64>,
    /// Thời điểm bắt đầu (RFC3339).
    pub started_at: String,
}

/// Dữ liệu đầu vào khi ghi 1 lượt thoại mới vào bảng `turns`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTurn<'a> {
    /// Mã phiên học.
    pub session_id: &'a str,
    /// Số thứ tự lượt.
    pub turn_index: i64,
    /// Người nói (`"user"` hoặc `"npc"`).
    pub speaker: &'a str,
    /// Văn bản gốc.
    pub raw_text: &'a str,
    /// Mã ngôn ngữ phát hiện.
    pub detected_lang: &'a str,
    /// Thẻ biểu cảm sprite (`"E01"`..`"E10"`).
    pub expression_tag: &'a str,
    /// Độ trễ ASR (ms).
    pub asr_ms: Option<i64>,
    /// Độ trễ TTFT của Bonsai (ms).
    pub llm_ttft_ms: Option<i64>,
    /// Độ trễ TTS AivisSpeech (ms).
    pub tts_ms: Option<i64>,
}

/// Bản ghi 1 lượt thoại đọc ra từ SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct TurnRecord {
    /// Khóa tự tăng (dùng làm con trỏ keyset pagination).
    pub id: i64,
    /// Mã phiên học.
    pub session_id: String,
    /// Số thứ tự lượt.
    pub turn_index: i64,
    /// Người nói (`user` | `npc`).
    pub speaker: String,
    /// Văn bản gốc.
    pub raw_text: String,
    /// Mã ngôn ngữ phát hiện.
    pub detected_lang: String,
    /// Mã biểu cảm sprite.
    pub expression_tag: String,
}

/// Tạo mới 1 phiên học ở trạng thái `active`.
pub async fn create_session(pool: &SqlitePool, session_id: &str, lesson_id: &str) -> AppResult<()> {
    sqlx::query("INSERT INTO sessions (id, lesson_id, status) VALUES (?1, ?2, 'active')")
        .bind(session_id)
        .bind(lesson_id)
        .execute(pool)
        .await
        .map_err(|source| AppError::Database {
            context: Cow::Borrowed("create_session"),
            source,
            recovery_hint: "Đảm bảo lesson_id tồn tại trong bảng lessons trước khi tạo phiên.",
        })?;
    Ok(())
}

/// Ghi nguyên tử (atomic transaction) 1 lượt thoại vào `turns` và tăng `sessions.total_turns`.
pub async fn append_turn(pool: &SqlitePool, turn: &NewTurn<'_>) -> AppResult<i64> {
    let mut tx = pool.begin().await.map_err(|source| AppError::Database {
        context: Cow::Borrowed("begin append_turn tx"),
        source,
        recovery_hint: "Thử lại thao tác ghi lượt thoại.",
    })?;

    let inserted = sqlx::query(
        "INSERT INTO turns (session_id, turn_index, speaker, raw_text, detected_lang, expression_tag, asr_ms, llm_ttft_ms, tts_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(turn.session_id)
    .bind(turn.turn_index)
    .bind(turn.speaker)
    .bind(turn.raw_text)
    .bind(turn.detected_lang)
    .bind(turn.expression_tag)
    .bind(turn.asr_ms)
    .bind(turn.llm_ttft_ms)
    .bind(turn.tts_ms)
    .execute(&mut *tx)
    .await
    .map_err(|source| AppError::Database {
        context: Cow::Borrowed("insert turn"),
        source,
        recovery_hint: "Kiểm tra session_id và turn_index không bị trùng.",
    })?;

    sqlx::query("UPDATE sessions SET total_turns = total_turns + 1 WHERE id = ?1")
        .bind(turn.session_id)
        .execute(&mut *tx)
        .await
        .map_err(|source| AppError::Database {
            context: Cow::Borrowed("increment session total_turns"),
            source,
            recovery_hint: "Kiểm tra trạng thái phiên học trong SQLite.",
        })?;

    tx.commit().await.map_err(|source| AppError::Database {
        context: Cow::Borrowed("commit append_turn tx"),
        source,
        recovery_hint: "Kiểm tra khóa SQLite WAL và dung lượng ổ đĩa.",
    })?;

    Ok(inserted.last_insert_rowid())
}

/// Đóng phiên học và lưu điểm tổng kết + JSON báo cáo.
pub async fn complete_session(
    pool: &SqlitePool,
    session_id: &str,
    grammar_score: f64,
    summary_json: &str,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE sessions
         SET status = 'completed',
             grammar_score = ?2,
             summary_json = ?3,
             ended_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE id = ?1",
    )
    .bind(session_id)
    .bind(grammar_score)
    .bind(summary_json)
    .execute(pool)
    .await
    .map_err(|source| AppError::Database {
        context: Cow::Borrowed("complete_session"),
        source,
        recovery_hint: "Thử lưu lại báo cáo tổng kết.",
    })?;
    Ok(())
}

/// Tìm các phiên `active` chưa đóng (phục vụ Crash Recovery khi mất điện giữa session).
pub async fn find_unclosed_sessions(pool: &SqlitePool) -> AppResult<Vec<SessionRecord>> {
    sqlx::query_as::<_, SessionRecord>(
        "SELECT id, lesson_id, status, total_turns, grammar_score, started_at
         FROM sessions WHERE status = 'active' ORDER BY started_at DESC LIMIT 10",
    )
    .fetch_all(pool)
    .await
    .map_err(|source| AppError::Database {
        context: Cow::Borrowed("find_unclosed_sessions"),
        source,
        recovery_hint: "Kiểm tra tính toàn vẹn cơ sở dữ liệu SQLite.",
    })
}

/// Đọc lịch sử lượt thoại theo **Keyset Pagination** (an toàn và nhanh trên > 10,000 lượt).
pub async fn list_turns_keyset(
    pool: &SqlitePool,
    session_id: &str,
    before_id: Option<i64>,
    limit: i64,
) -> AppResult<Vec<TurnRecord>> {
    let safe_limit = limit.clamp(1, 100);
    sqlx::query_as::<_, TurnRecord>(
        "SELECT id, session_id, turn_index, speaker, raw_text, detected_lang, expression_tag
         FROM turns
         WHERE session_id = ?1 AND (?2 IS NULL OR id < ?2)
         ORDER BY id DESC
         LIMIT ?3",
    )
    .bind(session_id)
    .bind(before_id)
    .bind(safe_limit)
    .fetch_all(pool)
    .await
    .map_err(|source| AppError::Database {
        context: Cow::Borrowed("list_turns_keyset"),
        source,
        recovery_hint: "Thử tải lại lịch sử hội thoại.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::lessons_repo::{LessonRecord, upsert_lesson};
    use crate::db::pool::{DbPoolConfig, init_sqlite_pool};
    use std::path::Path;

    #[tokio::test]
    async fn keyset_pagination_and_crash_recovery_work_cleanly()
    -> Result<(), Box<dyn std::error::Error>> {
        let pool = init_sqlite_pool(Path::new(":memory:"), DbPoolConfig::default()).await?;
        let lesson = LessonRecord {
            id: "l1".to_owned(),
            title: "Test".to_owned(),
            level: "N5".to_owned(),
            scenario_prompt: "Test scenario".to_owned(),
            character_id: "izumi".to_owned(),
            aivis_speaker_id: 1,
            background_asset: "bg.png".to_owned(),
            target_grammar_json: "[]".to_owned(),
            target_vocab_json: "[]".to_owned(),
            milestones_json: "[]".to_owned(),
            max_turns: 16,
        };
        upsert_lesson(&pool, &lesson).await?;
        create_session(&pool, "sess-1", "l1").await?;

        // Crash recovery phát hiện 1 phiên active chưa đóng
        let unclosed = find_unclosed_sessions(&pool).await?;
        assert_eq!(unclosed.len(), 1);

        for i in 1..=5 {
            let _ = append_turn(
                &pool,
                &NewTurn {
                    session_id: "sess-1",
                    turn_index: i,
                    speaker: "user",
                    raw_text: "こんにちは",
                    detected_lang: "ja",
                    expression_tag: "E01",
                    asr_ms: Some(320),
                    llm_ttft_ms: Some(700),
                    tts_ms: Some(500),
                },
            )
            .await?;
        }

        let page1 = list_turns_keyset(&pool, "sess-1", None, 2).await?;
        assert_eq!(page1.len(), 2);
        let cursor = page1.last().map(|t| t.id);
        let page2 = list_turns_keyset(&pool, "sess-1", cursor, 2).await?;
        assert_eq!(page2.len(), 2);

        complete_session(&pool, "sess-1", 85.0, "{}").await?;
        assert!(find_unclosed_sessions(&pool).await?.is_empty());

        pool.close().await;
        Ok(())
    }
}
