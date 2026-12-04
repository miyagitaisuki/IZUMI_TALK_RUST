//! Sao lưu trực tuyến SQLite (`VACUUM INTO`), dọn bản cũ và khôi phục khi hỏng DB.
//!
//! `VACUUM INTO ?1` tạo bản sao nhất quán ngay cả khi SQLite WAL đang có giao dịch đọc/ghi,
//! ghi qua tệp tạm để bảo toàn bản backup cũ nếu lỗi giữa chừng, và dọn sạch sidecar
//! `-wal`/`-shm` khi khôi phục để SQLite không replay frame hỏng lên bản backup sạch.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::SqlitePool;
use tracing::{info, warn};

use crate::error::{AppError, AppResult};

/// Tạo bản sao lưu trực tuyến SQLite bằng `VACUUM INTO` (không chặn đọc/ghi trên WAL).
///
/// Ghi vào tệp tạm cùng thư mục rồi đổi tên thay thế đích sau khi `VACUUM INTO` thành công
/// để không làm mất bản backup cũ nếu gặp lỗi đĩa giữa chừng.
///
/// # Examples
/// ```no_run
/// use std::path::Path;
/// use izumi_talk_core::db::backup::create_online_backup;
/// use izumi_talk_core::db::pool::{DbPoolConfig, init_sqlite_pool};
///
/// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
/// let pool = init_sqlite_pool(Path::new("izumi_talk.db"), DbPoolConfig::default()).await?;
/// create_online_backup(&pool, Path::new("backups/izumi_talk_20261204.db")).await?;
/// # Ok(())
/// # }
/// ```
pub async fn create_online_backup(pool: &SqlitePool, backup_path: &Path) -> AppResult<()> {
    let path_str = backup_path.to_str().ok_or_else(|| {
        AppError::invalid_input(
            "backup.backup_path",
            "Đường dẫn backup không hợp lệ UTF-8",
            "Đặt tệp backup trong thư mục UTF-8 hợp lệ.",
        )
    })?;
    if path_str.trim().is_empty() {
        return Err(AppError::invalid_input(
            "backup.backup_path",
            "Đường dẫn backup bị rỗng",
            "Cung cấp đường dẫn tệp .db đích cho bản sao lưu.",
        ));
    }

    let tmp_path = build_temp_backup_path(backup_path)?;
    let tmp_str = tmp_path.to_str().ok_or_else(|| {
        AppError::invalid_input(
            "backup.temp_path",
            "Đường dẫn tệp backup tạm không hợp lệ UTF-8",
            "Đặt tệp backup trong thư mục UTF-8 hợp lệ.",
        )
    })?;

    // Bọc thao tác filesystem trong spawn_blocking để không chặn Tokio worker thread.
    let target_for_prep = backup_path.to_path_buf();
    let tmp_for_prep = tmp_path.to_path_buf();
    tokio::task::spawn_blocking(move || -> AppResult<()> {
        if let Some(parent) = target_for_prep.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| AppError::Io {
                    context: Cow::Borrowed("create backup directory"),
                    source,
                    recovery_hint: "Kiểm tra quyền ghi thư mục backups.",
                })?;
            }
        }
        if tmp_for_prep.exists() {
            fs::remove_file(&tmp_for_prep).map_err(|source| AppError::Io {
                context: Cow::Borrowed("remove stale temp backup"),
                source,
                recovery_hint: "Kiểm tra quyền ghi/xóa trong thư mục backups.",
            })?;
        }
        Ok(())
    })
    .await
    .map_err(|err| AppError::Internal {
        context: Cow::Borrowed("spawn_blocking prepare backup directory"),
        detail: err.to_string(),
        recovery_hint: "Thử chạy lại tác vụ sao lưu cơ sở dữ liệu.",
    })??;

    let vacuum_res = sqlx::query("VACUUM INTO ?1")
        .bind(tmp_str)
        .execute(pool)
        .await;

    if let Err(source) = vacuum_res {
        let cleanup_path = tmp_path.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = fs::remove_file(cleanup_path);
        })
        .await;
        return Err(AppError::Database {
            context: Cow::Borrowed("VACUUM INTO online backup"),
            source,
            recovery_hint: "Kiểm tra dung lượng ổ đĩa trống và quyền ghi thư mục backups.",
        });
    }

    let final_target = backup_path.to_path_buf();
    let final_tmp = tmp_path.to_path_buf();
    tokio::task::spawn_blocking(move || -> AppResult<()> {
        // Trên Windows, fs::rename lỗi nếu tệp đích đã tồn tại -> chỉ xóa đích khi bản mới đã hoàn tất.
        if final_target.exists() {
            fs::remove_file(&final_target).map_err(|source| AppError::Io {
                context: Cow::Borrowed("replace existing backup target"),
                source,
                recovery_hint: "Kiểm tra tệp backup đích có đang bị tiến trình khác khóa không.",
            })?;
        }
        fs::rename(&final_tmp, &final_target).map_err(|source| AppError::Io {
            context: Cow::Borrowed("finalize online backup rename"),
            source,
            recovery_hint: "Kiểm tra quyền ghi/đổi tên tệp trong thư mục backups.",
        })?;
        Ok(())
    })
    .await
    .map_err(|err| AppError::Internal {
        context: Cow::Borrowed("spawn_blocking finalize backup"),
        detail: err.to_string(),
        recovery_hint: "Thử chạy lại tác vụ sao lưu cơ sở dữ liệu.",
    })??;

    info!(backup_path = %path_str, "Sao lưu trực tuyến SQLite (VACUUM INTO) thành công");
    Ok(())
}

/// Dọn bớt các bản backup `.db` cũ, chỉ giữ lại `keep_latest` bản mới nhất theo tên tệp.
pub fn prune_old_backups(backup_dir: &Path, keep_latest: usize) -> AppResult<usize> {
    if !backup_dir.exists() {
        return Ok(0);
    }
    let mut files = list_backup_db_files(backup_dir)?;
    if files.len() <= keep_latest {
        return Ok(0);
    }

    // Sắp xếp tăng dần theo tên (YYYYMMDD_HHMM) -> xóa phần đầu cũ nhất.
    files.sort();
    let to_remove = files.len() - keep_latest;
    let mut removed = 0usize;
    for path in files.into_iter().take(to_remove) {
        fs::remove_file(&path).map_err(|source| AppError::Io {
            context: Cow::Borrowed("prune old backup"),
            source,
            recovery_hint: "Kiểm tra quyền xóa tệp trong thư mục backups.",
        })?;
        removed += 1;
    }
    Ok(removed)
}

/// Cách ly tệp DB hỏng (cùng sidecar `-wal`/`-shm` nếu có) và khôi phục bản backup `.db` mới nhất.
pub fn restore_from_latest_backup(db_path: &Path, backup_dir: &Path) -> AppResult<PathBuf> {
    let mut backups = list_backup_db_files(backup_dir)?;
    backups.sort();

    // Bỏ qua các tệp backup rỗng 0 byte (nếu bị cắt ngang trước đó).
    let mut selected: Option<PathBuf> = None;
    while let Some(candidate) = backups.pop() {
        let len = fs::metadata(&candidate).map(|m| m.len()).unwrap_or(0);
        if len > 0 {
            selected = Some(candidate);
            break;
        }
    }

    let latest = selected.ok_or_else(|| AppError::DatabaseCorrupted {
        context: Cow::Borrowed("restore_from_latest_backup"),
        detail: "Không tìm thấy bản backup .db hợp lệ (> 0 byte) trong thư mục backups".to_owned(),
        recovery_hint: "Tạo mới cơ sở dữ liệu sạch hoặc nhập lại bài học từ thư mục JSON.",
    })?;

    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| AppError::Io {
                context: Cow::Borrowed("create db parent directory before restore"),
                source,
                recovery_hint: "Kiểm tra quyền ghi thư mục dữ liệu ứng dụng.",
            })?;
        }
    }

    let epoch = current_epoch_secs();
    if db_path.exists() {
        let corrupt_path = append_os_suffix(db_path, &format!(".corrupt.{epoch}"));
        fs::rename(db_path, &corrupt_path).map_err(|source| AppError::Io {
            context: Cow::Borrowed("quarantine corrupted db"),
            source,
            recovery_hint: "Đóng mọi tiến trình đang mở tệp DB trước khi khôi phục.",
        })?;
        warn!(quarantined = %corrupt_path.display(), "Đã cách ly tệp SQLite bị hỏng");
    }

    // Dọn sạch file sidecar WAL/SHM cũ để SQLite không replay frame hỏng lên bản backup sạch.
    for sidecar in ["-wal", "-shm"] {
        let sidecar_path = append_os_suffix(db_path, sidecar);
        if sidecar_path.exists() {
            fs::remove_file(&sidecar_path).map_err(|source| AppError::Io {
                context: Cow::Borrowed("remove stale WAL/SHM sidecar"),
                source,
                recovery_hint: "Đóng hoàn toàn các kết nối SQLite trước khi khôi phục.",
            })?;
            warn!(sidecar = %sidecar_path.display(), "Đã xóa tệp sidecar WAL/SHM cũ trước khi khôi phục");
        }
    }

    fs::copy(&latest, db_path).map_err(|source| AppError::Io {
        context: Cow::Borrowed("copy backup to db_path"),
        source,
        recovery_hint: "Kiểm tra quyền ghi và dung lượng ổ đĩa đích.",
    })?;

    info!(restored_from = %latest.display(), "Đã khôi phục SQLite từ bản backup mới nhất");
    Ok(latest)
}

fn build_temp_backup_path(backup_path: &Path) -> AppResult<PathBuf> {
    let file_name = backup_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            AppError::invalid_input(
                "backup.backup_path",
                "Đường dẫn backup không chứa tên tệp hợp lệ",
                "Cung cấp đường dẫn kết thúc bằng tên tệp .db.",
            )
        })?;
    let epoch = current_epoch_secs();
    let tmp_name = format!(".{file_name}.tmp.{epoch}");
    let tmp_path = match backup_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };
    Ok(tmp_path)
}

fn append_os_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = OsString::from(path.as_os_str());
    os.push(suffix);
    PathBuf::from(os)
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn list_backup_db_files(backup_dir: &Path) -> AppResult<Vec<PathBuf>> {
    let entries = fs::read_dir(backup_dir).map_err(|source| AppError::Io {
        context: Cow::Borrowed("read backup_dir"),
        source,
        recovery_hint: "Kiểm tra thư mục backups có tồn tại và đọc được không.",
    })?;

    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| AppError::Io {
            context: Cow::Borrowed("iterate backup_dir"),
            source,
            recovery_hint: "Kiểm tra quyền đọc thư mục backups.",
        })?;
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("db") {
            out.push(path);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::{DbPoolConfig, init_sqlite_pool};
    use tempfile::tempdir;

    #[tokio::test]
    async fn online_backup_prune_and_restore_cleans_wal_sidecars()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        let db_path = dir.path().join("izumi_talk.db");
        let backup_dir = dir.path().join("backups");

        let pool = init_sqlite_pool(&db_path, DbPoolConfig::default()).await?;
        let b1 = backup_dir.join("izumi_talk_20261201.db");
        let b2 = backup_dir.join("izumi_talk_20261202.db");
        let b3 = backup_dir.join("izumi_talk_20261203.db");

        create_online_backup(&pool, &b1).await?;
        create_online_backup(&pool, &b2).await?;
        create_online_backup(&pool, &b3).await?;
        // Ghi đè lại b3 để kiểm chứng luồng thay thế qua tệp tạm.
        create_online_backup(&pool, &b3).await?;
        pool.close().await;
        drop(pool);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let pruned = prune_old_backups(&backup_dir, 2)?;
        assert_eq!(pruned, 1);
        assert!(!b1.exists());
        assert!(b3.exists());

        // Tạo thêm 1 tệp backup 0 byte mới hơn về tên -> phải bị bỏ qua.
        let empty_newer = backup_dir.join("izumi_talk_20261299.db");
        fs::write(&empty_newer, b"")?;

        // Giả lập hỏng DB kèm sidecar -wal và -shm rác.
        let wal_path = append_os_suffix(&db_path, "-wal");
        let shm_path = append_os_suffix(&db_path, "-shm");
        fs::write(&db_path, b"corrupted-bytes")?;
        fs::write(&wal_path, b"stale-corrupted-wal-frames")?;
        fs::write(&shm_path, b"stale-shm")?;

        let restored = restore_from_latest_backup(&db_path, &backup_dir)?;
        assert_eq!(restored, b3);
        assert!(!wal_path.exists());
        assert!(!shm_path.exists());

        let restored_pool = init_sqlite_pool(&db_path, DbPoolConfig::default()).await?;
        restored_pool.close().await;
        Ok(())
    }
}
