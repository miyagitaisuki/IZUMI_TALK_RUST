//! Khởi tạo structured JSON logging theo Observability Guardrails.

use std::borrow::Cow;

use tracing_subscriber::EnvFilter;

use crate::error::{AppError, AppResult};

/// Khởi tạo bộ ghi log JSON toàn cục cho Izumi Talk (`tracing` + `tracing-subscriber`).
///
/// An toàn khi gọi lặp lại trong test nhờ `try_init()`.
///
/// # Examples
/// ```
/// use izumi_talk_core::logging::init_json_tracing;
///
/// let _ = init_json_tracing("info");
/// ```
pub fn init_json_tracing(default_filter: &str) -> AppResult<()> {
    let trimmed = default_filter.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input(
            "logging.default_filter",
            "Chuỗi mức log mặc định bị rỗng",
            "Truyền mức log hợp lệ như 'info', 'debug' hoặc 'izumi_talk_core=debug,warn'.",
        ));
    }

    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(trimmed))
        .map_err(|err| AppError::InvalidInput {
            context: Cow::Borrowed("logging.env_filter"),
            detail: format!("Bộ lọc log '{trimmed}' không hợp lệ: {err}"),
            recovery_hint: "Dùng cú pháp RUST_LOG chuẩn như 'info' hoặc 'izumi_talk_core=info'.",
        })?;

    let _ = tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .with_target(true)
        .with_current_span(true)
        .try_init();

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_filter() {
        assert!(init_json_tracing("   ").is_err());
    }

    #[test]
    fn accepts_valid_filter_idempotently() {
        assert!(init_json_tracing("info").is_ok());
        assert!(init_json_tracing("izumi_talk_core=debug,warn").is_ok());
    }
}
