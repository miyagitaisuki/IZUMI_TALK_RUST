//! Tiếp nhận và xác thực gói JSON bài học từ Hermes Agent.
//!
//! Security Guardrails:
//! - Giới hạn kích thước payload <= 2 MB (`MAX_IMPORT_BYTES`) ngay cả khi đọc từ đĩa (chống OOM/TOCTOU).
//! - Khóa chặt schema bằng `#[serde(deny_unknown_fields)]`.
//! - Chặn tuyệt đối path traversal, symlink thoát thư mục gốc, ký tự điều khiển và tên thiết bị Windows.

use std::borrow::Cow;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tracing::info;

use crate::db::lessons_repo::{LessonRecord, upsert_lesson};
use crate::error::{AppError, AppResult};

/// Giới hạn kích thước tối đa cho 1 payload import từ Hermes Agent (2 MiB).
pub const MAX_IMPORT_BYTES: usize = 2 * 1024 * 1024;

const WINDOWS_RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Schema JSON nghiêm ngặt nhận từ Hermes Agent (cấm trường lạ).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HermesLessonImport {
    /// Mã định danh duy nhất của bài học.
    pub id: String,
    /// Tiêu đề bài học.
    pub title: String,
    /// Cấp độ (`N5`, `N4`, `N3`, `N2`, `N1`, `Business`).
    pub level: String,
    /// Bối cảnh và vai diễn NPC (<= 2,000 ký tự).
    pub scenario_prompt: String,
    /// Mã nhân vật Visual Novel (chỉ chữ ASCII, số, `-`, `_`).
    pub character_id: String,
    /// Style ID giọng nói AivisSpeech (`:10101`, >= 0).
    pub aivis_speaker_id: i64,
    /// Tên tệp cảnh nền an toàn (ví dụ `"bg_konbini.png"`).
    pub background_asset: String,
    /// Danh sách mẫu ngữ pháp mục tiêu (<= 10 mục).
    pub target_grammar: Vec<String>,
    /// Danh sách từ vựng mồi cho Whisper (<= 50 mục).
    pub target_vocab: Vec<String>,
    /// Danh sách 3–5 chặng hội thoại (Milestones, <= 10 mục).
    pub milestones: Vec<String>,
    /// Số lượt hội thoại mục tiêu (4..=40).
    pub max_turns: i64,
}

/// Kiểm tra mã định danh an toàn (ví dụ `character_id`): chỉ ASCII chữ, số, `-`, `_` (1..=64 ký tự).
pub fn validate_safe_identifier(field: &'static str, value: &str) -> AppResult<()> {
    let trimmed = value.trim();
    let is_valid = !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !is_valid || is_windows_reserved_name(trimmed) {
        return Err(AppError::invalid_input(
            Cow::Borrowed(field),
            format!("Mã định danh không hợp lệ: '{value}'"),
            "Chỉ dùng chữ ASCII, số, dấu '-' hoặc '_' (tối đa 64 ký tự, không trùng tên thiết bị Windows).",
        ));
    }
    Ok(())
}

/// Kiểm tra tên tệp asset phẳng an toàn (chống path traversal, ký tự cấm và tên thiết bị Windows).
///
/// # Examples
/// ```
/// use izumi_talk_core::bridge::hermes_ingress::validate_safe_asset_name;
///
/// assert!(validate_safe_asset_name("bg_konbini.png").is_ok());
/// assert!(validate_safe_asset_name("../../Windows/win.ini").is_err());
/// assert!(validate_safe_asset_name(".").is_err());
/// assert!(validate_safe_asset_name("CON.png").is_err());
/// ```
pub fn validate_safe_asset_name(name: &str) -> AppResult<()> {
    let trimmed = name.trim();
    let has_forbidden_char = trimmed.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*' | '\0'
            )
    });
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed == "."
        || trimmed.contains("..")
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || has_forbidden_char
        || is_windows_reserved_name(trimmed)
    {
        return Err(AppError::invalid_input(
            "hermes_import.asset_path",
            format!("Tên tệp asset không an toàn hoặc chứa path traversal: '{name}'"),
            "Chỉ truyền tên tệp tương đối phẳng như 'bg_konbini.png' (không chứa .., /, \\, :, ký tự cấm Windows).",
        ));
    }
    Ok(())
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    WINDOWS_RESERVED_STEMS.contains(&upper.as_str())
}

/// Phân tích và xác thực payload JSON từ Hermes Agent thành `LessonRecord` sẵn sàng lưu SQLite.
///
/// # Examples
/// ```
/// use izumi_talk_core::bridge::hermes_ingress::parse_hermes_lesson_json;
///
/// let bad = parse_hermes_lesson_json(b"{}");
/// assert!(bad.is_err());
/// ```
pub fn parse_hermes_lesson_json(raw_bytes: &[u8]) -> AppResult<LessonRecord> {
    if raw_bytes.is_empty() {
        return Err(AppError::invalid_input(
            "hermes_import.payload",
            "Payload JSON từ Hermes bị rỗng",
            "Gửi tệp JSON bài học hợp lệ theo schema HermesLessonImport.",
        ));
    }
    if raw_bytes.len() > MAX_IMPORT_BYTES {
        return Err(AppError::invalid_input(
            "hermes_import.payload",
            format!("Payload vượt giới hạn 2 MB ({} bytes)", raw_bytes.len()),
            "Rút gọn nội dung hoặc tách thành nhiều bài học nhỏ <= 2 MB.",
        ));
    }

    let parsed: HermesLessonImport = serde_json::from_slice(raw_bytes).map_err(|err| {
        AppError::InvalidInput {
            context: Cow::Borrowed("hermes_import.schema"),
            detail: format!("JSON sai định dạng hoặc chứa trường lạ: {err}"),
            recovery_hint: "Đối chiếu đúng các trường trong schema HermesLessonImport (không thêm khóa ngoài danh mục).",
        }
    })?;

    if parsed.id.chars().any(char::is_control) {
        return Err(AppError::invalid_input(
            "hermes_import.id",
            "Mã bài học chứa ký tự điều khiển không hợp lệ",
            "Dùng chuỗi ASCII/UTF-8 sạch không chứa ký tự xuống dòng hoặc ký tự điều khiển.",
        ));
    }
    if parsed.aivis_speaker_id < 0 {
        return Err(AppError::invalid_input(
            "hermes_import.aivis_speaker_id",
            format!("aivis_speaker_id={} không được âm", parsed.aivis_speaker_id),
            "Truyền Style ID nguyên không âm từ AivisSpeech Engine (:10101).",
        ));
    }

    validate_safe_identifier("hermes_import.character_id", &parsed.character_id)?;
    validate_safe_asset_name(&parsed.background_asset)?;

    let target_grammar_json = serde_json::to_string(&parsed.target_grammar).map_err(|err| {
        AppError::invalid_input(
            "hermes_import.target_grammar",
            err.to_string(),
            "Kiểm tra danh sách target_grammar hợp lệ UTF-8.",
        )
    })?;
    let target_vocab_json = serde_json::to_string(&parsed.target_vocab).map_err(|err| {
        AppError::invalid_input(
            "hermes_import.target_vocab",
            err.to_string(),
            "Kiểm tra danh sách target_vocab hợp lệ UTF-8.",
        )
    })?;
    let milestones_json = serde_json::to_string(&parsed.milestones).map_err(|err| {
        AppError::invalid_input(
            "hermes_import.milestones",
            err.to_string(),
            "Kiểm tra danh sách milestones hợp lệ UTF-8.",
        )
    })?;

    let record = LessonRecord {
        id: parsed.id.trim().to_owned(),
        title: parsed.title.trim().to_owned(),
        level: parsed.level.trim().to_owned(),
        scenario_prompt: parsed.scenario_prompt.trim().to_owned(),
        character_id: parsed.character_id.trim().to_owned(),
        aivis_speaker_id: parsed.aivis_speaker_id,
        background_asset: parsed.background_asset.trim().to_owned(),
        target_grammar_json,
        target_vocab_json,
        milestones_json,
        max_turns: parsed.max_turns,
    };
    record.validate()?;
    Ok(record)
}

/// Xác thực và nhập thẳng 1 bài học JSON từ Hermes vào SQLite.
pub async fn import_hermes_lesson(pool: &SqlitePool, raw_bytes: &[u8]) -> AppResult<String> {
    let record = parse_hermes_lesson_json(raw_bytes)?;
    upsert_lesson(pool, &record).await?;
    info!(lesson_id = %record.id, level = %record.level, "Nhập bài học từ Hermes Agent thành công");
    Ok(record.id)
}

/// Đọc an toàn 1 tệp JSON từ thư mục `allowed_dir` (chặn path traversal/symlink & giới hạn <= 2 MB trước khi đọc hết RAM) rồi nhập vào SQLite.
pub async fn import_hermes_lesson_from_file(
    pool: &SqlitePool,
    allowed_dir: &Path,
    candidate_path: &Path,
) -> AppResult<String> {
    let dir_owned = allowed_dir.to_path_buf();
    let cand_owned = candidate_path.to_path_buf();

    let raw_bytes = tokio::task::spawn_blocking(move || -> AppResult<Vec<u8>> {
        let canonical_dir = std::fs::canonicalize(&dir_owned).map_err(|source| AppError::Io {
            context: Cow::Borrowed("canonicalize hermes allowed_dir"),
            source,
            recovery_hint: "Kiểm tra thư mục nhận dữ liệu Hermes có tồn tại không.",
        })?;

        let joined = if cand_owned.is_absolute() {
            cand_owned
        } else {
            canonical_dir.join(cand_owned)
        };
        let canonical_file = std::fs::canonicalize(&joined).map_err(|source| AppError::Io {
            context: Cow::Borrowed("canonicalize hermes import file"),
            source,
            recovery_hint: "Kiểm tra tệp bài học JSON có tồn tại trong thư mục cho phép không.",
        })?;

        if !canonical_file.starts_with(&canonical_dir) {
            return Err(AppError::invalid_input(
                "hermes_import.file_path",
                "Đường dẫn tệp vượt ra ngoài thư mục import cho phép (chặn path traversal/symlink)",
                "Chỉ đặt và nhập tệp JSON nằm trực tiếp bên trong thư mục hermes_inbox.",
            ));
        }

        let meta = std::fs::metadata(&canonical_file).map_err(|source| AppError::Io {
            context: Cow::Borrowed("stat hermes import file"),
            source,
            recovery_hint: "Kiểm tra quyền đọc tệp JSON bài học.",
        })?;
        if !meta.is_file() {
            return Err(AppError::invalid_input(
                "hermes_import.file_path",
                "Đường dẫn import không phải tệp tin thông thường",
                "Truyền đường dẫn tới tệp .json bài học hợp lệ.",
            ));
        }
        if meta.len() > MAX_IMPORT_BYTES as u64 {
            return Err(AppError::invalid_input(
                "hermes_import.payload",
                format!("Tệp import vượt giới hạn 2 MB ({} bytes)", meta.len()),
                "Rút gọn tệp JSON xuống <= 2 MB trước khi nhập.",
            ));
        }

        // Dùng Read::take(MAX_IMPORT_BYTES + 1) để chống TOCTOU và không bao giờ cấp phát tràn RAM.
        let file = File::open(&canonical_file).map_err(|source| AppError::Io {
            context: Cow::Borrowed("open hermes import file"),
            source,
            recovery_hint: "Kiểm tra quyền đọc tệp JSON bài học.",
        })?;
        let mut buf = Vec::with_capacity(meta.len().min(MAX_IMPORT_BYTES as u64) as usize);
        file.take((MAX_IMPORT_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|source| AppError::Io {
                context: Cow::Borrowed("read hermes import file"),
                source,
                recovery_hint: "Kiểm tra ổ đĩa và quyền đọc tệp JSON bài học.",
            })?;
        if buf.len() > MAX_IMPORT_BYTES {
            return Err(AppError::invalid_input(
                "hermes_import.payload",
                "Tệp import phình vượt giới hạn 2 MB trong lúc đọc",
                "Đảm bảo tệp JSON ổn định và <= 2 MB.",
            ));
        }
        Ok(buf)
    })
    .await
    .map_err(|err| AppError::Internal {
        context: Cow::Borrowed("spawn_blocking read hermes file"),
        detail: err.to_string(),
        recovery_hint: "Thử nhập lại tệp bài học từ Hermes.",
    })??;

    import_hermes_lesson(pool, &raw_bytes).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::{DbPoolConfig, init_sqlite_pool};
    use std::path::PathBuf;
    use tempfile::tempdir;

    #[test]
    fn rejects_unknown_fields_oversized_reserved_and_path_traversal() {
        // Trường lạ bị chặn bởi deny_unknown_fields
        let unknown = br#"{"id":"x","title":"T","level":"N5","scenario_prompt":"S","character_id":"izumi","aivis_speaker_id":1,"background_asset":"bg.png","target_grammar":[],"target_vocab":[],"milestones":[],"max_turns":12,"evil":true}"#;
        assert!(parse_hermes_lesson_json(unknown).is_err());

        // Speaker ID âm bị chặn
        let neg_speaker = br#"{"id":"x","title":"T","level":"N5","scenario_prompt":"S","character_id":"izumi","aivis_speaker_id":-1,"background_asset":"bg.png","target_grammar":[],"target_vocab":[],"milestones":[],"max_turns":12}"#;
        assert!(parse_hermes_lesson_json(neg_speaker).is_err());

        // Vượt 2 MB
        let huge = vec![b' '; MAX_IMPORT_BYTES + 1];
        assert!(parse_hermes_lesson_json(&huge).is_err());

        // Path traversal, dấu chấm đơn & tên thiết bị Windows
        assert!(validate_safe_asset_name("../secret.db").is_err());
        assert!(validate_safe_asset_name(".").is_err());
        assert!(validate_safe_asset_name("CON.png").is_err());
        assert!(validate_safe_asset_name("C:\\Windows\\win.ini").is_err());
        assert!(validate_safe_asset_name("sub/bg.png").is_err());
        assert!(validate_safe_asset_name("bg_konbini.png").is_ok());

        // character_id không cho phép dấu chấm hoặc tên thiết bị
        assert!(validate_safe_identifier("character_id", "izumi.png").is_err());
        assert!(validate_safe_identifier("character_id", "NUL").is_err());
        assert!(validate_safe_identifier("character_id", "izumi_01").is_ok());
    }

    #[tokio::test]
    async fn imports_bundled_sample_lessons_into_sqlite() -> Result<(), Box<dyn std::error::Error>>
    {
        let pool = init_sqlite_pool(Path::new(":memory:"), DbPoolConfig::default()).await?;
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let sample_dir = manifest_dir.join("assets/sample_lessons");
        for file_name in ["n5_konbini.json", "n3_clinic.json", "business_meeting.json"] {
            let id =
                import_hermes_lesson_from_file(&pool, &sample_dir, Path::new(file_name)).await?;
            assert!(!id.is_empty());
        }
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM lessons;")
            .fetch_one(&pool)
            .await?;
        assert_eq!(count, 3);
        pool.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn file_import_blocks_directory_escape_and_oversized_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempdir()?;
        let inbox = root.path().join("inbox");
        std::fs::create_dir_all(&inbox)?;

        let outside = root.path().join("secret.json");
        std::fs::write(&outside, b"{}")?;

        let oversized = inbox.join("too_big.json");
        std::fs::write(&oversized, vec![b' '; MAX_IMPORT_BYTES + 16])?;

        let pool = init_sqlite_pool(Path::new(":memory:"), DbPoolConfig::default()).await?;
        assert!(
            import_hermes_lesson_from_file(&pool, &inbox, Path::new("../secret.json"))
                .await
                .is_err()
        );
        assert!(
            import_hermes_lesson_from_file(&pool, &inbox, Path::new("too_big.json"))
                .await
                .is_err()
        );
        pool.close().await;
        Ok(())
    }
}
