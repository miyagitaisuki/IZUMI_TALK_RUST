//! Circuit Breaker thuần (không lock nội bộ, không phụ thuộc I/O) cho voice pipeline.
//!
//! Dùng chung cho ASR (Whisper), LLM (Bonsai 2.5) và TTS (AivisSpeech) theo Voice Pipeline Guardrails.

use std::time::{Duration, Instant};

/// Trạng thái hiện tại của Circuit Breaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    /// Mạch đóng — cho phép gửi request bình thường.
    Closed,
    /// Mạch mở — tạm chặn request trong `open_duration` để tránh treo pipeline.
    Open,
    /// Mạch bán mở — cho phép 1 lượt thử sau khi hết thời gian nghỉ.
    HalfOpen,
}

/// Bộ ngắt mạch gọn nhẹ chống chuỗi timeout liên tiếp.
#[derive(Debug, Clone)]
pub struct CircuitBreaker {
    failure_threshold: u32,
    open_duration: Duration,
    consecutive_failures: u32,
    opened_at: Option<Instant>,
}

impl CircuitBreaker {
    /// Khởi tạo Circuit Breaker với ngưỡng lỗi liên tiếp tối thiểu 1 và thời gian mở mạch.
    ///
    /// # Examples
    /// ```
    /// use std::time::{Duration, Instant};
    /// use izumi_talk_core::resilience::CircuitBreaker;
    ///
    /// let mut cb = CircuitBreaker::new(3, Duration::from_secs(15));
    /// assert!(cb.allow_request(Instant::now()));
    /// ```
    #[must_use]
    pub fn new(failure_threshold: u32, open_duration: Duration) -> Self {
        Self {
            failure_threshold: failure_threshold.max(1),
            open_duration,
            consecutive_failures: 0,
            opened_at: None,
        }
    }

    /// Trả về trạng thái mạch tại thời điểm `now`.
    #[must_use]
    pub fn state(&self, now: Instant) -> CircuitState {
        match self.opened_at {
            None => CircuitState::Closed,
            Some(since) => {
                if now.saturating_duration_since(since) >= self.open_duration {
                    CircuitState::HalfOpen
                } else {
                    CircuitState::Open
                }
            }
        }
    }

    /// Trả về `true` nếu được phép gửi request tại thời điểm `now`.
    #[must_use]
    pub fn allow_request(&self, now: Instant) -> bool {
        !matches!(self.state(now), CircuitState::Open)
    }

    /// Ghi nhận 1 request thành công và đóng lại mạch.
    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.opened_at = None;
    }

    /// Ghi nhận 1 lỗi; mở mạch ngay khi chạm `failure_threshold`.
    pub fn record_failure(&mut self, now: Instant) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= self.failure_threshold {
            self.opened_at = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_after_threshold_and_recovers_after_cooldown() {
        let mut cb = CircuitBreaker::new(3, Duration::from_secs(15));
        let t0 = Instant::now();

        assert_eq!(cb.state(t0), CircuitState::Closed);
        cb.record_failure(t0);
        cb.record_failure(t0);
        assert!(cb.allow_request(t0));

        cb.record_failure(t0);
        assert_eq!(cb.state(t0), CircuitState::Open);
        assert!(!cb.allow_request(t0));

        let after_cooldown = t0 + Duration::from_secs(16);
        assert_eq!(cb.state(after_cooldown), CircuitState::HalfOpen);
        assert!(cb.allow_request(after_cooldown));

        cb.record_success();
        assert_eq!(cb.state(after_cooldown), CircuitState::Closed);
    }
}
