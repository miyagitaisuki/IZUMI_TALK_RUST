//! Client gọi Whisper CUDA server (`lang=auto`, `initial_prompt`, lọc noise `[音楽]`/`(笑い)`).
//!
//! - Timeout mặc định 2,500ms, retry 1 lần (backoff 200ms), Circuit Breaker (3 lỗi -> mở 15s).
//! - Failed Request Policy: trả lỗi `AppError::Asr` kèm gợi ý yêu cầu người học nói lại.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use tokio::sync::RwLock;
use tracing::{info, warn};

use crate::error::{AppError, AppResult};
use crate::resilience::CircuitBreaker;

/// Cấu hình kết nối tới máy chủ Whisper CUDA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperConfig {
    /// Base URL của `whisper-server` (ví dụ `http://127.0.0.1:8090`).
    pub base_url: String,
    /// Timeout cho mỗi lần gọi ASR tính theo mili-giây (mặc định 2,500ms).
    pub timeout_ms: u64,
    /// Số lần thử lại tối đa khi lỗi mạng tạm thời (mặc định 1).
    pub max_retries: u32,
}

impl Default for WhisperConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8090".to_owned(),
            timeout_ms: 2_500,
            max_retries: 1,
        }
    }
}

impl WhisperConfig {
    /// Xác thực tham số cấu hình Whisper.
    pub fn validate(&self) -> AppResult<()> {
        if self.base_url.trim().is_empty() {
            return Err(AppError::invalid_input(
                "whisper_config.base_url",
                "base_url Whisper bị rỗng",
                "Đặt base_url là http://127.0.0.1:8090 hoặc IP Tailscale hợp lệ.",
            ));
        }
        if !(500..=10_000).contains(&self.timeout_ms) {
            return Err(AppError::invalid_input(
                "whisper_config.timeout_ms",
                format!("timeout_ms={} nằm ngoài 500..=10000", self.timeout_ms),
                "Đặt timeout_ms từ 500ms đến 10000ms (mặc định 2500ms).",
            ));
        }
        if self.max_retries > 2 {
            return Err(AppError::invalid_input(
                "whisper_config.max_retries",
                format!("max_retries={} quá lớn cho độ trễ < 3s", self.max_retries),
                "Đặt max_retries <= 2 (khuyến nghị 1).",
            ));
        }
        Ok(())
    }
}

/// Kết quả nhận diện giọng nói sau khi đã làm sạch noise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptResult {
    /// Văn bản nhận diện đã lọc bỏ `[音楽]`, `(笑い)`...
    pub text: String,
    /// Mã ngôn ngữ Whisper phát hiện (ví dụ `"ja"`, `"vi"`, `"en"`).
    pub detected_lang: String,
    /// Độ trễ ASR tính theo mili-giây.
    pub latency_ms: u64,
}

#[derive(Debug, Deserialize)]
struct WhisperApiResponse {
    text: String,
    #[serde(default)]
    language: Option<String>,
}

/// Tạo `initial_prompt` từ tối đa 50 từ vựng mồi của bài học, cắt an toàn theo ranh giới ký tự.
///
/// # Examples
/// ```
/// use izumi_talk_core::stt::whisper_client::build_initial_prompt;
///
/// let prompt = build_initial_prompt(&["コンビニ", "お弁当", "温めますか"], 100);
/// assert_eq!(prompt, "コンビニ、お弁当、温めますか");
/// ```
#[must_use]
pub fn build_initial_prompt(lesson_vocab: &[&str], max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut count_chars = 0usize;

    for raw in lesson_vocab.iter().take(50) {
        let word = raw.trim();
        if word.is_empty() {
            continue;
        }
        let sep_len = usize::from(!out.is_empty());
        let word_chars = word.chars().count();
        if count_chars + sep_len + word_chars > max_chars {
            break;
        }
        if !out.is_empty() {
            out.push('、');
            count_chars += 1;
        }
        out.push_str(word);
        count_chars += word_chars;
    }
    out
}

/// Xóa các nhãn phi ngôn ngữ của Whisper như `[音楽]`, `(笑い)`, `【拍手】`, `（咳）`.
///
/// # Examples
/// ```
/// use izumi_talk_core::stt::whisper_client::strip_whisper_noise;
///
/// assert_eq!(strip_whisper_noise("[音楽] すみません、(笑い) これください。"), "すみません、 これください。");
/// ```
#[must_use]
pub fn strip_whisper_noise(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth: u32 = 0;

    for ch in raw.chars() {
        match ch {
            '[' | '(' | '（' | '【' => {
                depth = depth.saturating_add(1);
            }
            ']' | ')' | '）' | '】' if depth > 0 => {
                depth -= 1;
            }
            _ if depth > 0 => {}
            c => out.push(c),
        }
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Client HTTP cho Whisper CUDA kèm retry và Circuit Breaker.
#[derive(Debug)]
pub struct WhisperClient {
    config: WhisperConfig,
    http: reqwest::Client,
    breaker: RwLock<CircuitBreaker>,
}

impl WhisperClient {
    /// Khởi tạo `WhisperClient`.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::stt::whisper_client::{WhisperClient, WhisperConfig};
    ///
    /// assert!(WhisperClient::new(WhisperConfig::default()).is_ok());
    /// ```
    pub fn new(config: WhisperConfig) -> AppResult<Self> {
        config.validate()?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_millis(config.timeout_ms))
            .build()
            .map_err(|err| AppError::Asr {
                context: Cow::Borrowed("build whisper http client"),
                detail: err.to_string(),
                recovery_hint: "Kiểm tra cấu hình mạng cục bộ.",
            })?;

        Ok(Self {
            config,
            http,
            breaker: RwLock::new(CircuitBreaker::new(3, Duration::from_secs(15))),
        })
    }

    /// Gửi WAV 16kHz mono sang Whisper CUDA ở chế độ `language=auto` kèm `initial_prompt`.
    pub async fn transcribe_wav(
        &self,
        wav_bytes: &[u8],
        lesson_vocab: &[&str],
    ) -> AppResult<TranscriptResult> {
        if wav_bytes.is_empty() {
            return Err(AppError::invalid_input(
                "whisper.wav_bytes",
                "Dữ liệu âm thanh WAV bị rỗng",
                "Chưa nghe rõ, bạn vui lòng bấm giữ mic và nói lại nhé.",
            ));
        }

        let allowed = {
            let guard = self.breaker.read().await;
            guard.allow_request(Instant::now())
        };
        if !allowed {
            return Err(AppError::Asr {
                context: Cow::Borrowed("whisper circuit breaker open"),
                detail: "Whisper CUDA tạm ngắt mạch do lỗi liên tiếp".to_owned(),
                recovery_hint: "Chờ vài giây rồi bấm nói lại hoặc kiểm tra tiến trình whisper-server.",
            });
        }

        let initial_prompt = build_initial_prompt(lesson_vocab, 220);
        let mut last_err = String::new();

        for attempt in 0..=self.config.max_retries {
            match self.send_once(wav_bytes, &initial_prompt).await {
                Ok(res) => {
                    {
                        let mut guard = self.breaker.write().await;
                        guard.record_success();
                    }
                    info!(
                        latency_ms = res.latency_ms,
                        detected_lang = %res.detected_lang,
                        "Whisper CUDA nhận diện thành công"
                    );
                    return Ok(res);
                }
                Err(err_msg) => {
                    last_err = err_msg;
                    warn!(attempt, error = %last_err, "Whisper CUDA gọi thất bại");
                    if attempt < self.config.max_retries {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        }

        {
            let mut guard = self.breaker.write().await;
            guard.record_failure(Instant::now());
        }

        Err(AppError::Asr {
            context: Cow::Borrowed("whisper transcribe_wav"),
            detail: last_err,
            recovery_hint: "Chưa nghe rõ, bạn vui lòng nói lại nhé.",
        })
    }

    async fn send_once(
        &self,
        wav_bytes: &[u8],
        initial_prompt: &str,
    ) -> Result<TranscriptResult, String> {
        let started = Instant::now();
        let root = self.config.base_url.trim_end_matches('/');

        let file_part = Part::bytes(wav_bytes.to_vec())
            .file_name("utterance.wav")
            .mime_str("audio/wav")
            .map_err(|err| format!("tạo multipart audio/wav lỗi: {err}"))?;

        let mut form = Form::new()
            .part("file", file_part)
            .text("language", "auto")
            .text("response_format", "verbose_json");

        if !initial_prompt.is_empty() {
            form = form.text("prompt", initial_prompt.to_owned());
        }

        let resp = self
            .http
            .post(format!("{root}/inference"))
            .multipart(form)
            .send()
            .await
            .map_err(|err| format!("gửi yêu cầu Whisper lỗi: {err}"))?;

        if !resp.status().is_success() {
            return Err(format!("Whisper trả HTTP {}", resp.status().as_u16()));
        }

        let parsed: WhisperApiResponse = resp
            .json()
            .await
            .map_err(|err| format!("JSON phản hồi Whisper không hợp lệ: {err}"))?;

        let cleaned = strip_whisper_noise(&parsed.text);
        let detected_lang = parsed
            .language
            .filter(|lang| !lang.trim().is_empty())
            .unwrap_or_else(|| "unknown".to_owned());
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

        Ok(TranscriptResult {
            text: cleaned,
            detected_lang,
            latency_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_initial_prompt_handles_empty_single_and_large_vocab() {
        assert_eq!(build_initial_prompt(&[], 100), "");
        assert_eq!(build_initial_prompt(&["  おはよう  "], 100), "おはよう");

        let large: Vec<&str> = vec!["ありがとうございます"; 100];
        let prompt = build_initial_prompt(&large, 30);
        assert!(prompt.chars().count() <= 30);
    }

    #[test]
    fn strip_whisper_noise_removes_jp_and_ascii_brackets() {
        assert_eq!(strip_whisper_noise(""), "");
        assert_eq!(
            strip_whisper_noise("[音楽] こんにちは（拍手）(笑い)【雑音】"),
            "こんにちは"
        );
    }

    #[tokio::test]
    async fn transcribe_rejects_empty_audio() -> Result<(), Box<dyn std::error::Error>> {
        let client = WhisperClient::new(WhisperConfig::default())?;
        let res = client.transcribe_wav(&[], &["こんにちは"]).await;
        assert!(matches!(res, Err(AppError::InvalidInput { .. })));
        Ok(())
    }
}
