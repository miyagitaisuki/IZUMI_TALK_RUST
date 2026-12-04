//! Kho bài học SQLite (`lessons` table) — CRUD an toàn + kiểm duyệt kích thước bài học.
//!
//! Chặn bài học quá tải (> 2,000 ký tự kịch bản hoặc > 5,000 dòng) để bảo vệ context 8K của Bonsai 2.5.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

use crate::error::{AppError, AppResult};

const VALID_LEVELS: &[&str] = &["N5", "N4", "N3", "N2", "N1", "Business"];

/// Bản ghi một bài học lưu trong bảng `lessons`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct LessonRecord {
    /// Khóa định danh duy nhất của bài học (ví dụ `"minna-n5-14"`).
    pub id: String,
    /// Tiêu đề hiển thị trong Thư viện bài học.
    pub title: String,
    /// Trình độ (`N5`, `N4`, `N3`, `N2`, `N1`, `Business`).
    pub level: String,
    /// Mô tả bối cảnh và vai diễn NPC (tối đa 2,000 ký tự).
    pub scenario_prompt: String,
    /// Mã nhân vật Visual Novel (ví dụ `"izumi"`, `"hana"`).
    pub character_id: String,
    /// Style ID giọng nói AivisSpeech (`:10101`).
    pub aivis_speaker_id: i64,
    /// Tên/đường dẫn tương đối ảnh cảnh nền.
    pub background_asset: String,
    /// Mảng JSON các mẫu ngữ pháp mục tiêu.
    pub target_grammar_json: String,
    /// Mảng JSON từ vựng mồi cho Whisper (tối đa 50 mục).
    pub target_vocab_json: String,
    /// Mảng JSON các chặng hội thoại (Milestones).
    pub milestones_json: String,
    /// Số lượt tối đa của phiên (4..=40, mặc định 16).
    pub max_turns: i64,
}

impl LessonRecord {
    /// Kiểm tra toàn vẹn cấu trúc, trình độ, kích thước kịch bản và cú pháp JSON trước khi lưu.
    pub fn validate(&self) -> AppResult<()> {
        if self.id.trim().is_empty() || self.title.trim().is_empty() {
            return Err(AppError::invalid_input(
                "lesson.id_or_title",
                "id hoặc title bài học bị rỗng",
                "Nhập đầy đủ mã bài và tiêu đề bài học.",
            ));
        }
        if !VALID_LEVELS.contains(&self.level.as_str()) {
            return Err(AppError::invalid_input(
                "lesson.level",
                format!("Trình độ '{}' không hợp lệ", self.level),
                "Chọn một trong các cấp độ: N5, N4, N3, N2, N1, Business.",
            ));
        }
        if self.scenario_prompt.trim().is_empty() {
            return Err(AppError::invalid_input(
                "lesson.scenario_prompt",
                "Kịch bản tình huống bị rỗng",
                "Nhập mô tả bối cảnh và vai diễn NPC cho bài học.",
            ));
        }
        if self.scenario_prompt.chars().count() > 2_000
            || self.scenario_prompt.lines().count() > 5_000
        {
            return Err(AppError::invalid_input(
                "lesson.scenario_prompt",
                "Kịch bản vượt giới hạn 2,000 ký tự / 5,000 dòng cho context 8K",
                "Tóm tắt kịch bản xuống <= 2,000 ký tự hoặc tách thành nhiều bài học nhỏ.",
            ));
        }
        if !(4..=40).contains(&self.max_turns) {
            return Err(AppError::invalid_input(
                "lesson.max_turns",
                format!("max_turns={} nằm ngoài 4..=40", self.max_turns),
                "Đặt max_turns từ 4 đến 40 lượt (mặc định 16).",
            ));
        }
        validate_json_array("lesson.target_grammar_json", &self.target_grammar_json, 10)?;
        validate_json_array("lesson.target_vocab_json", &self.target_vocab_json, 50)?;
        validate_json_array("lesson.milestones_json", &self.milestones_json, 10)?;
        Ok(())
    }
}

fn validate_json_array(field: &'static str, raw: &str, max_items: usize) -> AppResult<()> {
    let arr: Vec<serde_json::Value> = serde_json::from_str(raw).map_err(|err| {
        AppError::invalid_input(
            Cow::Borrowed(field),
            format!("JSON mảng không hợp lệ: {err}"),
            "Đảm bảo trường là một mảng JSON hợp lệ (ví dụ []).",
        )
    })?;
    if arr.len() > max_items {
        return Err(AppError::invalid_input(
            Cow::Borrowed(field),
            format!("Số phần tử ({}) vượt trần {max_items}", arr.len()),
            "Rút gọn danh sách xuống đúng giới hạn để giữ context 8K gọn nhẹ.",
        ));
    }
    Ok(())
}

/// Tạo mới hoặc cập nhật bài học theo `id`.
pub async fn upsert_lesson(pool: &SqlitePool, lesson: &LessonRecord) -> AppResult<()> {
    lesson.validate()?;
    sqlx::query(
        "INSERT INTO lessons (id, title, level, scenario_prompt, character_id, aivis_speaker_id, background_asset, target_grammar_json, target_vocab_json, milestones_json, max_turns)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET
           title = excluded.title,
           level = excluded.level,
           scenario_prompt = excluded.scenario_prompt,
           character_id = excluded.character_id,
           aivis_speaker_id = excluded.aivis_speaker_id,
           background_asset = excluded.background_asset,
           target_grammar_json = excluded.target_grammar_json,
           target_vocab_json = excluded.target_vocab_json,
           milestones_json = excluded.milestones_json,
           max_turns = excluded.max_turns,
           updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')",
    )
    .bind(&lesson.id)
    .bind(&lesson.title)
    .bind(&lesson.level)
    .bind(&lesson.scenario_prompt)
    .bind(&lesson.character_id)
    .bind(lesson.aivis_speaker_id)
    .bind(&lesson.background_asset)
    .bind(&lesson.target_grammar_json)
    .bind(&lesson.target_vocab_json)
    .bind(&lesson.milestones_json)
    .bind(lesson.max_turns)
    .execute(pool)
    .await
    .map_err(|source| AppError::Database {
        context: Cow::Borrowed("upsert_lesson"),
        source,
        recovery_hint: "Kiểm tra kết nối SQLite và tính hợp lệ của dữ liệu bài học.",
    })?;
    Ok(())
}

/// Lấy chi tiết 1 bài học theo `id`.
pub async fn get_lesson_by_id(pool: &SqlitePool, id: &str) -> AppResult<Option<LessonRecord>> {
    sqlx::query_as::<_, LessonRecord>(
        "SELECT id, title, level, scenario_prompt, character_id, aivis_speaker_id, background_asset, target_grammar_json, target_vocab_json, milestones_json, max_turns
         FROM lessons WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(|source| AppError::Database {
        context: Cow::Borrowed("get_lesson_by_id"),
        source,
        recovery_hint: "Thử tải lại danh sách bài học.",
    })
}

/// Liệt kê bài học có phân trang an toàn (không load tràn RAM).
pub async fn list_lessons(
    pool: &SqlitePool,
    limit: i64,
    offset: i64,
) -> AppResult<Vec<LessonRecord>> {
    let safe_limit = limit.clamp(1, 100);
    let safe_offset = offset.max(0);
    sqlx::query_as::<_, LessonRecord>(
        "SELECT id, title, level, scenario_prompt, character_id, aivis_speaker_id, background_asset, target_grammar_json, target_vocab_json, milestones_json, max_turns
         FROM lessons ORDER BY updated_at DESC LIMIT ?1 OFFSET ?2",
    )
    .bind(safe_limit)
    .bind(safe_offset)
    .fetch_all(pool)
    .await
    .map_err(|source| AppError::Database {
        context: Cow::Borrowed("list_lessons"),
        source,
        recovery_hint: "Kiểm tra trạng thái cơ sở dữ liệu SQLite.",
    })
}

/// Xóa 1 bài học (bị chặn bởi `ON DELETE RESTRICT` nếu đã có lịch sử phiên học).
pub async fn delete_lesson(pool: &SqlitePool, id: &str) -> AppResult<u64> {
    let res = sqlx::query("DELETE FROM lessons WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await
        .map_err(|source| AppError::Database {
            context: Cow::Borrowed("delete_lesson"),
            source,
            recovery_hint: "Không thể xóa bài học đã có lịch sử phiên gọi; hãy chỉnh sửa hoặc lưu trữ thay thế.",
        })?;
    Ok(res.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::{DbPoolConfig, init_sqlite_pool};
    use std::path::Path;

    fn sample_lesson() -> LessonRecord {
        LessonRecord {
            id: "minna-n5-14".to_owned(),
            title: "Nhờ vả lịch sự".to_owned(),
            level: "N5".to_owned(),
            scenario_prompt: "Nhờ bạn cùng lớp chỉ đường ra nhà ga.".to_owned(),
            character_id: "izumi".to_owned(),
            aivis_speaker_id: 888_753_760,
            background_asset: "bg_station.png".to_owned(),
            target_grammar_json: r#"["〜てください"]"#.to_owned(),
            target_vocab_json: r#"["駅","右","左"]"#.to_owned(),
            milestones_json: r#"["Chào hỏi","Hỏi đường","Cảm ơn"]"#.to_owned(),
            max_turns: 16,
        }
    }

    #[test]
    fn rejects_oversized_and_corrupted_lesson_data() {
        let mut huge = sample_lesson();
        huge.scenario_prompt = "あ".repeat(2_500);
        assert!(huge.validate().is_err());

        let mut bad_json = sample_lesson();
        bad_json.milestones_json = "{not_an_array}".to_owned();
        assert!(bad_json.validate().is_err());
    }

    #[tokio::test]
    async fn crud_roundtrip_on_sqlite_memory_pool() -> Result<(), Box<dyn std::error::Error>> {
        let pool = init_sqlite_pool(Path::new(":memory:"), DbPoolConfig::default()).await?;
        let lesson = sample_lesson();
        upsert_lesson(&pool, &lesson).await?;

        let fetched = get_lesson_by_id(&pool, "minna-n5-14").await?;
        assert_eq!(
            fetched.as_ref().map(|l| l.title.as_str()),
            Some("Nhờ vả lịch sự")
        );

        let all = list_lessons(&pool, 20, 0).await?;
        assert_eq!(all.len(), 1);

        let deleted = delete_lesson(&pool, "minna-n5-14").await?;
        assert_eq!(deleted, 1);
        pool.close().await;
        Ok(())
    }
}
