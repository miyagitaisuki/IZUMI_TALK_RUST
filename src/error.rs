//! Hệ thống lỗi chuẩn của Izumi Talk (Rule 1 & Rule 9).
//!
//! Mọi lỗi đều mang đủ 3 thành phần: `context`, `source` (nếu có) và `recovery_hint()`.

use std::borrow::Cow;
use thiserror::Error;

/// Kiểu kết quả chuẩn dùng xuyên suốt lõi Izumi Talk.
pub type AppResult<T> = Result<T, AppError>;

/// Lỗi tập trung của các subsystem trong Izumi Talk.
#[derive(Debug, Error)]
pub enum AppError {
    /// Lỗi thao tác cơ sở dữ liệu SQLite (`sqlx`).
    #[error("Database error ({context}): {source}")]
    Database {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Lỗi gốc từ thư viện bên dưới.
        #[source]
        source: sqlx::Error,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Lỗi chạy migration SQLite.
    #[error("Migration error ({context}): {source}")]
    Migration {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Lỗi gốc từ thư viện bên dưới.
        #[source]
        source: sqlx::migrate::MigrateError,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Phát hiện hỏng dữ liệu SQLite qua `PRAGMA quick_check`.
    #[error("Database integrity check failed ({context}): {detail}")]
    DatabaseCorrupted {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Mô tả chi tiết nguyên nhân lỗi.
        detail: String,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Lỗi đọc/phân tích thông số GPU/RAM từ watchdog.
    #[error("Resource monitor error ({context}): {detail}")]
    ResourceMonitor {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Mô tả chi tiết nguyên nhân lỗi.
        detail: String,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Lỗi nhận diện giọng nói (Whisper CUDA).
    #[error("ASR error ({context}): {detail}")]
    Asr {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Mô tả chi tiết nguyên nhân lỗi.
        detail: String,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Lỗi tổng hợp giọng nói (AivisSpeech).
    #[error("TTS error ({context}): {detail}")]
    Tts {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Mô tả chi tiết nguyên nhân lỗi.
        detail: String,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Lỗi thiết bị thu/phát âm thanh (WASAPI / cpal / rodio).
    #[error("Audio error ({context}): {detail}")]
    Audio {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Mô tả chi tiết nguyên nhân lỗi.
        detail: String,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Lỗi I/O cục bộ (đọc/ghi tệp, chạy lệnh hệ thống).
    #[error("I/O error ({context}): {source}")]
    Io {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Lỗi gốc từ thư viện bên dưới.
        #[source]
        source: std::io::Error,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Tham số cấu hình hoặc đầu vào không hợp lệ.
    #[error("Invalid input ({context}): {detail}")]
    InvalidInput {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Mô tả chi tiết nguyên nhân lỗi.
        detail: String,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },

    /// Lỗi nội bộ hệ thống (task runtime, đồng bộ hóa).
    #[error("Internal error ({context}): {detail}")]
    Internal {
        /// Ngữ cảnh thao tác xảy ra lỗi.
        context: Cow<'static, str>,
        /// Mô tả chi tiết nguyên nhân lỗi.
        detail: String,
        /// Hướng dẫn khắc phục hiển thị cho người dùng/log.
        recovery_hint: &'static str,
    },
}

impl AppError {
    /// Trả về hướng dẫn khắc phục cho UI hoặc log vận hành.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::error::AppError;
    ///
    /// let err = AppError::invalid_input("db_path", "đường dẫn rỗng", "Truyền đường dẫn tệp .db hợp lệ.");
    /// assert_eq!(err.recovery_hint(), "Truyền đường dẫn tệp .db hợp lệ.");
    /// ```
    #[must_use]
    pub fn recovery_hint(&self) -> &'static str {
        match self {
            Self::Database { recovery_hint, .. }
            | Self::Migration { recovery_hint, .. }
            | Self::DatabaseCorrupted { recovery_hint, .. }
            | Self::ResourceMonitor { recovery_hint, .. }
            | Self::Asr { recovery_hint, .. }
            | Self::Tts { recovery_hint, .. }
            | Self::Audio { recovery_hint, .. }
            | Self::Io { recovery_hint, .. }
            | Self::InvalidInput { recovery_hint, .. }
            | Self::Internal { recovery_hint, .. } => recovery_hint,
        }
    }

    /// Khởi tạo nhanh lỗi `InvalidInput` có đủ ngữ cảnh và gợi ý phục hồi.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::error::AppError;
    ///
    /// let err = AppError::invalid_input("pool", "max_connections = 0", "Đặt max_connections trong [1..=8].");
    /// assert!(err.to_string().contains("max_connections = 0"));
    /// ```
    #[must_use]
    pub fn invalid_input(
        context: impl Into<Cow<'static, str>>,
        detail: impl Into<String>,
        recovery_hint: &'static str,
    ) -> Self {
        Self::InvalidInput {
            context: context.into(),
            detail: detail.into(),
            recovery_hint,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_hint_returns_expected_message() {
        let err = AppError::invalid_input(
            "config",
            "poll_interval_ms = 0",
            "Đặt poll_interval_ms >= 250.",
        );
        assert_eq!(err.recovery_hint(), "Đặt poll_interval_ms >= 250.");
        assert!(err.to_string().contains("poll_interval_ms = 0"));
    }
}
