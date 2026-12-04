//! Khởi tạo và quản lý SQLite connection pool theo Database Guardrails.
//!
//! Bắt buộc: `WAL` mode, `foreign_keys = ON`, `busy_timeout`, pool giới hạn,
//! `PRAGMA quick_check` khi khởi động và versioned migrations.

use std::borrow::Cow;
use std::path::Path;
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use tracing::{error, info, warn};

use crate::error::{AppError, AppResult};

/// Cấu hình kết nối SQLite an toàn cho máy đơn Windows 11 (16 GB RAM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbPoolConfig {
    /// Số kết nối tối đa trong pool (khuyến nghị 4, hợp lệ 1..=8).
    pub max_connections: u32,
    /// Thời gian chờ khi gặp `SQLITE_BUSY` tính theo mili-giây.
    pub busy_timeout_ms: u64,
    /// Thời gian chờ mượn kết nối từ pool tính theo mili-giây.
    pub acquire_timeout_ms: u64,
}

impl Default for DbPoolConfig {
    fn default() -> Self {
        Self {
            max_connections: 4,
            busy_timeout_ms: 5_000,
            acquire_timeout_ms: 5_000,
        }
    }
}

impl DbPoolConfig {
    /// Xác thực cấu hình trước khi mở pool.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::db::pool::DbPoolConfig;
    ///
    /// let cfg = DbPoolConfig::default();
    /// assert!(cfg.validate().is_ok());
    /// ```
    pub fn validate(&self) -> AppResult<()> {
        if !(1..=8).contains(&self.max_connections) {
            return Err(AppError::invalid_input(
                "db_pool_config.max_connections",
                format!(
                    "max_connections={} nằm ngoài phạm vi 1..=8",
                    self.max_connections
                ),
                "Đặt max_connections từ 1 đến 8 (mặc định 4) để tránh khóa SQLite và tiết kiệm RAM.",
            ));
        }
        if self.busy_timeout_ms < 500 {
            return Err(AppError::invalid_input(
                "db_pool_config.busy_timeout_ms",
                format!("busy_timeout_ms={} quá nhỏ", self.busy_timeout_ms),
                "Đặt busy_timeout_ms >= 500ms (mặc định 5000ms) để chống lỗi SQLITE_BUSY.",
            ));
        }
        if self.acquire_timeout_ms < 500 {
            return Err(AppError::invalid_input(
                "db_pool_config.acquire_timeout_ms",
                format!("acquire_timeout_ms={} quá nhỏ", self.acquire_timeout_ms),
                "Đặt acquire_timeout_ms >= 500ms.",
            ));
        }
        Ok(())
    }
}

/// Khởi tạo `SqlitePool` tại `db_path` (an toàn tuyệt đối với đường dẫn Windows `C:\...`),
/// kiểm tra tính toàn vẹn và chạy migrations.
///
/// # Examples
/// ```no_run
/// use std::path::Path;
/// use izumi_talk_core::db::pool::{init_sqlite_pool, DbPoolConfig};
///
/// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
/// let pool = init_sqlite_pool(Path::new("izumi_talk.db"), DbPoolConfig::default()).await?;
/// pool.close().await;
/// # Ok(())
/// # }
/// ```
pub async fn init_sqlite_pool(db_path: &Path, config: DbPoolConfig) -> AppResult<SqlitePool> {
    config.validate()?;

    let path_str = db_path.to_str().ok_or_else(|| {
        AppError::invalid_input(
            "init_sqlite_pool.db_path",
            "Đường dẫn SQLite chứa ký tự không hợp lệ UTF-8",
            "Đặt tệp cơ sở dữ liệu trong thư mục UTF-8 hợp lệ (ví dụ %APPDATA%\\IzumiTalk\\data).",
        )
    })?;

    if path_str.trim().is_empty() {
        return Err(AppError::invalid_input(
            "init_sqlite_pool.db_path",
            "Đường dẫn cơ sở dữ liệu bị rỗng",
            "Cung cấp đường dẫn tệp .db hợp lệ hoặc ':memory:' cho kiểm thử.",
        ));
    }

    let is_memory = path_str == ":memory:";
    let base_opts = if is_memory {
        SqliteConnectOptions::new().in_memory(true)
    } else {
        SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
    };

    let connect_opts = base_opts
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_millis(config.busy_timeout_ms));

    // SQLite :memory: tạo DB riêng cho từng connection nên bắt buộc khóa về 1 connection.
    let effective_max_conns = if is_memory { 1 } else { config.max_connections };

    let pool = SqlitePoolOptions::new()
        .max_connections(effective_max_conns)
        .acquire_timeout(Duration::from_millis(config.acquire_timeout_ms))
        .connect_with(connect_opts)
        .await
        .map_err(|source| {
            error!(db_path = %path_str, error = %source, "Không thể mở SQLite pool");
            AppError::Database {
                context: Cow::Borrowed("connect sqlite pool"),
                source,
                recovery_hint: "Kiểm tra quyền ghi thư mục dữ liệu và đảm bảo không có tiến trình khác khóa độc quyền tệp DB.",
            }
        })?;

    verify_integrity(&pool).await?;

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .map_err(|source| {
            error!(db_path = %path_str, error = %source, "Chạy SQLite migration thất bại");
            AppError::Migration {
                context: Cow::Borrowed("run versioned sqlite migrations"),
                source,
                recovery_hint: "Khôi phục bản backup gần nhất trước khi nâng cấp và kiểm tra lại lịch sử migration.",
            }
        })?;

    info!(
        db_path = %path_str,
        max_connections = config.max_connections,
        busy_timeout_ms = config.busy_timeout_ms,
        "SQLite pool đã sẵn sàng (WAL + FK=ON + migrations OK)"
    );

    Ok(pool)
}

/// Kiểm tra nhanh tính toàn vẹn SQLite bằng `PRAGMA quick_check`.
///
/// # Examples
/// ```no_run
/// use std::path::Path;
/// use izumi_talk_core::db::pool::{init_sqlite_pool, verify_integrity, DbPoolConfig};
///
/// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
/// let pool = init_sqlite_pool(Path::new(":memory:"), DbPoolConfig::default()).await?;
/// verify_integrity(&pool).await?;
/// # Ok(())
/// # }
/// ```
pub async fn verify_integrity(pool: &SqlitePool) -> AppResult<()> {
    let result: String = sqlx::query_scalar("PRAGMA quick_check;")
        .fetch_one(pool)
        .await
        .map_err(|source| AppError::Database {
            context: Cow::Borrowed("PRAGMA quick_check"),
            source,
            recovery_hint: "Kiểm tra ổ đĩa hoặc khôi phục từ bản backup SQLite gần nhất.",
        })?;

    if result.eq_ignore_ascii_case("ok") {
        Ok(())
    } else {
        warn!(quick_check = %result, "Phát hiện lỗi toàn vẹn cơ sở dữ liệu SQLite");
        Err(AppError::DatabaseCorrupted {
            context: Cow::Borrowed("PRAGMA quick_check"),
            detail: result,
            recovery_hint: "Đổi tên tệp DB hỏng sang .corrupt và tự động khôi phục từ thư mục backups.",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn config_rejects_invalid_values() {
        let zero_pool = DbPoolConfig {
            max_connections: 0,
            ..DbPoolConfig::default()
        };
        assert!(zero_pool.validate().is_err());

        let huge_pool = DbPoolConfig {
            max_connections: 32,
            ..DbPoolConfig::default()
        };
        assert!(huge_pool.validate().is_err());

        let tiny_timeout = DbPoolConfig {
            busy_timeout_ms: 100,
            ..DbPoolConfig::default()
        };
        assert!(tiny_timeout.validate().is_err());
    }

    #[tokio::test]
    async fn init_pool_rejects_empty_path() {
        let res = init_sqlite_pool(Path::new("   "), DbPoolConfig::default()).await;
        assert!(matches!(res, Err(AppError::InvalidInput { .. })));
    }

    #[tokio::test]
    async fn init_pool_enables_wal_fk_and_runs_migrations() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempdir()?;
        let db_file = dir.path().join("izumi_talk_test.db");

        let pool = init_sqlite_pool(&db_file, DbPoolConfig::default()).await?;

        let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode;")
            .fetch_one(&pool)
            .await?;
        assert_eq!(journal_mode.to_lowercase(), "wal");

        let fk_enabled: i64 = sqlx::query_scalar("PRAGMA foreign_keys;")
            .fetch_one(&pool)
            .await?;
        assert_eq!(fk_enabled, 1);

        sqlx::query(
            "INSERT INTO lessons (id, title, level, scenario_prompt, character_id, aivis_speaker_id, background_asset, target_grammar_json, target_vocab_json, milestones_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind("lesson-n5-01")
        .bind("Konbini N5")
        .bind("N5")
        .bind("Mua đồ tại cửa hàng tiện lợi")
        .bind("izumi")
        .bind(888_753_760_i64)
        .bind("bg_konbini.png")
        .bind("[]")
        .bind("[]")
        .bind("[]")
        .execute(&pool)
        .await?;

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM lessons;")
            .fetch_one(&pool)
            .await?;
        assert_eq!(count, 1);

        let fk_violation = sqlx::query(
            "INSERT INTO sessions (id, lesson_id, status) VALUES ('s1', 'missing-lesson', 'active')",
        )
        .execute(&pool)
        .await;
        assert!(fk_violation.is_err());

        pool.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn init_pool_in_memory_keeps_single_migrated_db() -> Result<(), Box<dyn std::error::Error>>
    {
        let pool = init_sqlite_pool(Path::new(":memory:"), DbPoolConfig::default()).await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM lessons;")
            .fetch_one(&pool)
            .await?;
        assert_eq!(count, 0);
        pool.close().await;
        Ok(())
    }
}
