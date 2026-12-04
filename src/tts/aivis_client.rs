//! Client gọi AivisSpeech Engine (`:10101`) theo giao thức VOICEVOX 2 bước.
//!
//! - Gọi `POST /audio_query` -> chỉnh `speedScale` -> `POST /synthesis` (không gọi `/streaming_synthesis`).
//! - Timeout mặc định 1,500ms, retry = 0, Circuit Breaker (3 lỗi -> mở 15s).
//! - Failed Request Policy: tự động hạ cấp sang `TtsOutcome::FallbackTextOnly` khi AivisSpeech lỗi.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use tokio::sync::RwLock;
use tracing::{info, warn};

use crate::error::{AppError, AppResult};
use crate::llm::segmenter::clean_for_tts;
use crate::resilience::CircuitBreaker;

/// Cấu hình gọi AivisSpeech Engine.
#[derive(Debug, Clone, PartialEq)]
pub struct AivisConfig {
    /// Base URL của AivisSpeech Engine (ví dụ `http://127.0.0.1:10101`).
    pub base_url: String,
    /// Style ID giọng nhân vật trong AivisSpeech.
    pub speaker_id: u32,
    /// Tốc độ đọc (khuyến nghị `0.90..=1.15`, N5 nên `0.92`).
    pub speed_scale: f32,
    /// Timeout tối đa cho mỗi mệnh đề tính theo mili-giây (mặc định 1,500ms).
    pub timeout_ms: u64,
}

impl AivisConfig {
    /// Tạo cấu hình mặc định trỏ tới `http://127.0.0.1:10101`.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::tts::aivis_client::AivisConfig;
    ///
    /// let cfg = AivisConfig::local_default(888_753_760);
    /// assert!(cfg.validate().is_ok());
    /// ```
    #[must_use]
    pub fn local_default(speaker_id: u32) -> Self {
        Self {
            base_url: "http://127.0.0.1:10101".to_owned(),
            speaker_id,
            speed_scale: 1.0,
            timeout_ms: 1_500,
        }
    }

    /// Kiểm tra hợp lệ `base_url`, `speed_scale` và `timeout_ms`.
    pub fn validate(&self) -> AppResult<()> {
        if self.base_url.trim().is_empty() {
            return Err(AppError::invalid_input(
                "aivis_config.base_url",
                "base_url AivisSpeech bị rỗng",
                "Đặt base_url là http://127.0.0.1:10101 hoặc IP Tailscale hợp lệ.",
            ));
        }
        if !self.speed_scale.is_finite() || !(0.5..=2.0).contains(&self.speed_scale) {
            return Err(AppError::invalid_input(
                "aivis_config.speed_scale",
                format!(
                    "speed_scale={} nằm ngoài khoảng 0.5..=2.0",
                    self.speed_scale
                ),
                "Đặt speed_scale từ 0.5 đến 2.0 (mặc định 1.0).",
            ));
        }
        if !(300..=10_000).contains(&self.timeout_ms) {
            return Err(AppError::invalid_input(
                "aivis_config.timeout_ms",
                format!("timeout_ms={} nằm ngoài 300..=10000", self.timeout_ms),
                "Đặt timeout_ms từ 300ms đến 10000ms (mặc định 1500ms).",
            ));
        }
        Ok(())
    }
}

/// Kết quả tổng hợp giọng nói cho một mệnh đề tiếng Nhật.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtsOutcome {
    /// Tổng hợp thành công, trả về WAV PCM sẵn sàng phát qua `rodio`.
    Audio {
        /// Nội dung tệp WAV trong bộ nhớ.
        wav_bytes: Vec<u8>,
        /// Thời gian tổng hợp tính theo mili-giây.
        latency_ms: u64,
    },
    /// Hạ cấp an toàn sang chỉ hiển thị chữ theo Failed Request Policy.
    FallbackTextOnly {
        /// Văn bản tiếng Nhật sạch để giữ hiển thị trên hộp thoại Visual Novel.
        text: String,
        /// Lý do hạ cấp (timeout / HTTP error / circuit breaker mở).
        reason: String,
    },
}

/// Client HTTP giữ kết nối keep-alive và Circuit Breaker cho AivisSpeech.
#[derive(Debug)]
pub struct AivisClient {
    config: AivisConfig,
    http: reqwest::Client,
    breaker: RwLock<CircuitBreaker>,
}

impl AivisClient {
    /// Khởi tạo `AivisClient` sau khi xác thực cấu hình.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::tts::aivis_client::{AivisClient, AivisConfig};
    ///
    /// let client = AivisClient::new(AivisConfig::local_default(888_753_760));
    /// assert!(client.is_ok());
    /// ```
    pub fn new(config: AivisConfig) -> AppResult<Self> {
        config.validate()?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_millis(config.timeout_ms))
            .build()
            .map_err(|err| AppError::Tts {
                context: Cow::Borrowed("build aivis http client"),
                detail: err.to_string(),
                recovery_hint: "Kiểm tra cấu hình HTTP/TLS cục bộ.",
            })?;

        Ok(Self {
            config,
            http,
            breaker: RwLock::new(CircuitBreaker::new(3, Duration::from_secs(15))),
        })
    }

    /// Kiểm tra nhanh AivisSpeech Engine bằng `GET /version` (dùng cho pre-warm khi mở bài học).
    ///
    /// Không ghi vào Circuit Breaker vì đây chỉ là kiểm tra kết nối, không phải tổng hợp.
    pub async fn health_check(&self) -> Result<(), String> {
        let root = self.config.base_url.trim_end_matches('/');
        let resp = self
            .http
            .get(format!("{root}/version"))
            .send()
            .await
            .map_err(|err| format!("Gọi /version thất bại: {err}"))?;
        if !resp.status().is_success() {
            return Err(format!("AivisSpeech trả HTTP {}", resp.status().as_u16()));
        }
        Ok(())
    }

    /// Tổng hợp một mệnh đề tiếng Nhật; tự động fallback sang `FallbackTextOnly` khi lỗi.
    pub async fn synthesize_clause(&self, raw_text: &str) -> TtsOutcome {
        let text = clean_for_tts(raw_text);
        if text.is_empty() {
            return TtsOutcome::FallbackTextOnly {
                text,
                reason: "Mệnh đề rỗng sau khi làm sạch".to_owned(),
            };
        }

        // Kiểm tra Circuit Breaker và nhả read-lock NGAY trước mọi .await (Rule 3).
        let now = Instant::now();
        let allowed = {
            let guard = self.breaker.read().await;
            guard.allow_request(now)
        };
        if !allowed {
            warn!(base_url = %self.config.base_url, "AivisSpeech Circuit Breaker đang mở -> FallbackTextOnly");
            return TtsOutcome::FallbackTextOnly {
                text,
                reason: "AivisSpeech Circuit Breaker đang mở (tạm hạ cấp hiển thị chữ)".to_owned(),
            };
        }

        match self.execute_two_step_synthesis(&text).await {
            Ok((wav_bytes, latency_ms)) => {
                {
                    let mut guard = self.breaker.write().await;
                    guard.record_success();
                }
                info!(
                    latency_ms,
                    wav_len = wav_bytes.len(),
                    "AivisSpeech tổng hợp mệnh đề thành công"
                );
                TtsOutcome::Audio {
                    wav_bytes,
                    latency_ms,
                }
            }
            Err(reason) => {
                {
                    let mut guard = self.breaker.write().await;
                    guard.record_failure(Instant::now());
                }
                warn!(reason = %reason, "AivisSpeech lỗi -> chuyển sang FallbackTextOnly");
                TtsOutcome::FallbackTextOnly { text, reason }
            }
        }
    }

    async fn execute_two_step_synthesis(&self, text: &str) -> Result<(Vec<u8>, u64), String> {
        let started = Instant::now();
        let root = self.config.base_url.trim_end_matches('/');
        let speaker_str = self.config.speaker_id.to_string();

        let query_resp = self
            .http
            .post(format!("{root}/audio_query"))
            .query(&[("text", text), ("speaker", speaker_str.as_str())])
            .send()
            .await
            .map_err(|err| format!("audio_query thất bại: {err}"))?;

        if !query_resp.status().is_success() {
            return Err(format!(
                "audio_query trả HTTP {}",
                query_resp.status().as_u16()
            ));
        }

        let mut query_json: serde_json::Value = query_resp
            .json()
            .await
            .map_err(|err| format!("audio_query JSON không hợp lệ: {err}"))?;

        if let Some(obj) = query_json.as_object_mut() {
            obj.insert(
                "speedScale".to_owned(),
                serde_json::json!(self.config.speed_scale),
            );
        }

        let synth_resp = self
            .http
            .post(format!("{root}/synthesis"))
            .query(&[("speaker", speaker_str.as_str())])
            .json(&query_json)
            .send()
            .await
            .map_err(|err| format!("synthesis thất bại: {err}"))?;

        if !synth_resp.status().is_success() {
            return Err(format!(
                "synthesis trả HTTP {}",
                synth_resp.status().as_u16()
            ));
        }

        let wav_bytes = synth_resp
            .bytes()
            .await
            .map_err(|err| format!("đọc WAV bytes thất bại: {err}"))?
            .to_vec();

        if wav_bytes.is_empty() {
            return Err("AivisSpeech trả về WAV rỗng".to_owned());
        }

        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok((wav_bytes, latency_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_rejects_invalid_values() {
        assert!(AivisConfig::local_default(1).validate().is_ok());

        let bad_speed = AivisConfig {
            speed_scale: 5.0,
            ..AivisConfig::local_default(1)
        };
        assert!(bad_speed.validate().is_err());

        let nan_speed = AivisConfig {
            speed_scale: f32::NAN,
            ..AivisConfig::local_default(1)
        };
        assert!(nan_speed.validate().is_err());

        let bad_url = AivisConfig {
            base_url: "   ".to_owned(),
            ..AivisConfig::local_default(1)
        };
        assert!(bad_url.validate().is_err());
    }

    #[tokio::test]
    async fn empty_clause_returns_fallback_without_network()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = AivisClient::new(AivisConfig::local_default(1))?;
        let outcome = client.synthesize_clause("*** [E01] 😊").await;
        assert!(matches!(outcome, TtsOutcome::FallbackTextOnly { .. }));
        Ok(())
    }
}
