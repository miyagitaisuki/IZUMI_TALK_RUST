//! SSE Streaming Client cho `llama-server` PrismML (Ternary Bonsai 2.5 27B, ctx 8K).
//!
//! - Dùng `reqwest::Response::chunk()` chuẩn để đọc SSE không cần thêm crate ngoài.
//! - Hỗ trợ hủy tức thì (`CancellationToken` khi user barge-in), TTFT & inter-token timeout,
//!   Circuit Breaker (3 lỗi -> mở 15s) và hậu kiểm Luật cứng #15 (100% tiếng Nhật).

use std::borrow::Cow;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, mpsc};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::error::{AppError, AppResult};
use crate::llm::sanitizer::{
    JAPANESE_FALLBACK_REPLY, JAPANESE_STAY_IN_SCENE_REPLY, enforce_japanese_clause,
};
use crate::llm::segmenter::{
    ExpressionTag, JapaneseStreamSegmenter, SegmentEvent, SegmenterConfig,
};
use crate::resilience::CircuitBreaker;

/// Cấu hình kết nối tới `llama-server` (Bonsai 2.5 27B chế độ 8K realtime).
#[derive(Debug, Clone, PartialEq)]
pub struct BonsaiConfig {
    /// Base URL OpenAI-compatible (ví dụ `http://127.0.0.1:8080/v1`).
    pub base_url: String,
    /// Alias model đã khai báo bằng `--alias` khi chạy `llama-server`.
    pub model_alias: String,
    /// Bearer token tùy chọn khi gọi qua Tailscale.
    pub api_key: Option<String>,
    /// Ngưỡng cảnh báo TTFT theo Performance Gate (mặc định 1,500ms).
    pub ttft_warn_ms: u64,
    /// Ngưỡng hủy cứng chờ token đầu tiên (mặc định 4,000ms).
    pub ttft_timeout_ms: u64,
    /// Ngưỡng hủy cứng giữa 2 chunk SSE (mặc định 2,000ms).
    pub inter_token_timeout_ms: u64,
    /// Số token tối đa cho Lane A thoại nhanh (mặc định 180).
    pub max_tokens: u32,
    /// Nhiệt độ sinh văn bản (mặc định 0.7).
    pub temperature: f32,
}

impl Default for BonsaiConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8080/v1".to_owned(),
            model_alias: "bonsai-2.5-27b".to_owned(),
            api_key: None,
            ttft_warn_ms: 1_500,
            ttft_timeout_ms: 4_000,
            inter_token_timeout_ms: 2_000,
            max_tokens: 180,
            temperature: 0.7,
        }
    }
}

impl BonsaiConfig {
    /// Xác thực cấu hình `BonsaiConfig`.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::llm::bonsai_client::BonsaiConfig;
    ///
    /// assert!(BonsaiConfig::default().validate().is_ok());
    /// ```
    pub fn validate(&self) -> AppResult<()> {
        if self.base_url.trim().is_empty() || self.model_alias.trim().is_empty() {
            return Err(AppError::invalid_input(
                "bonsai_config",
                "base_url hoặc model_alias bị rỗng",
                "Đặt base_url='http://127.0.0.1:8080/v1' và model_alias='bonsai-2.5-27b'.",
            ));
        }
        if !(32..=1024).contains(&self.max_tokens) {
            return Err(AppError::invalid_input(
                "bonsai_config.max_tokens",
                format!("max_tokens={} nằm ngoài 32..=1024", self.max_tokens),
                "Đặt max_tokens từ 32 đến 1024 (mặc định 180 cho Lane A thoại nhanh).",
            ));
        }
        if !self.temperature.is_finite() || !(0.0..=2.0).contains(&self.temperature) {
            return Err(AppError::invalid_input(
                "bonsai_config.temperature",
                format!("temperature={} không hợp lệ", self.temperature),
                "Đặt temperature trong khoảng 0.0..=2.0.",
            ));
        }
        Ok(())
    }
}

/// Tin nhắn chuẩn OpenAI Chat Completions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// Vai trò: `"system"`, `"user"` hoặc `"assistant"`.
    pub role: String,
    /// Nội dung văn bản tin nhắn.
    pub content: String,
}

/// Kết quả tổng hợp sau 1 lượt SSE streaming từ Bonsai 2.5.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamTurnResult {
    /// Biểu cảm cuối cùng được phát cho sprite Visual Novel.
    pub expression: ExpressionTag,
    /// Danh sách mệnh đề tiếng Nhật đã gửi sang Lane B (AivisSpeech).
    pub clauses: Vec<String>,
    /// Thời gian tới token đầu tiên (mili-giây).
    pub ttft_ms: u64,
    /// Tổng thời gian lượt stream (mili-giây).
    pub total_ms: u64,
    /// `true` nếu lượt này phải dùng câu tiếng Nhật dự phòng do lỗi/timeout/luật ngôn ngữ.
    pub used_fallback: bool,
}

/// Khung dữ liệu sau khi phân tích 1 dòng SSE (`data: ...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseFrame {
    /// Mảnh văn bản `delta.content` mới nhận.
    Delta(String),
    /// Tín hiệu kết thúc stream `[DONE]`.
    Done,
    /// Dòng trống, comment hoặc khung không chứa `delta.content`.
    Ignore,
}

#[derive(Debug, Deserialize)]
struct SseChunkPayload {
    #[serde(default)]
    choices: Vec<SseChoice>,
}

#[derive(Debug, Deserialize)]
struct SseChoice {
    #[serde(default)]
    delta: SseDelta,
}

#[derive(Debug, Default, Deserialize)]
struct SseDelta {
    #[serde(default)]
    content: Option<String>,
}

/// Phân tích 1 dòng SSE chuẩn OpenAI (`data: {...}` hoặc `data: [DONE]`).
///
/// # Examples
/// ```
/// use izumi_talk_core::llm::bonsai_client::{parse_sse_data_line, SseFrame};
///
/// assert_eq!(parse_sse_data_line("data: [DONE]"), SseFrame::Done);
/// let d = parse_sse_data_line(r#"data: {"choices":[{"delta":{"content":"はい"}}]}"#);
/// assert_eq!(d, SseFrame::Delta("はい".to_owned()));
/// ```
#[must_use]
pub fn parse_sse_data_line(line: &str) -> SseFrame {
    let trimmed = line.trim();
    let Some(payload) = trimmed.strip_prefix("data:") else {
        return SseFrame::Ignore;
    };
    let data = payload.trim();
    if data.is_empty() {
        return SseFrame::Ignore;
    }
    if data == "[DONE]" {
        return SseFrame::Done;
    }
    let Ok(parsed) = serde_json::from_str::<SseChunkPayload>(data) else {
        return SseFrame::Ignore;
    };
    match parsed
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.delta.content)
    {
        Some(text) if !text.is_empty() => SseFrame::Delta(text),
        _ => SseFrame::Ignore,
    }
}

/// Client SSE streaming cho Ternary Bonsai 2.5 27B.
#[derive(Debug)]
pub struct BonsaiClient {
    config: BonsaiConfig,
    http: reqwest::Client,
    breaker: RwLock<CircuitBreaker>,
}

impl BonsaiClient {
    /// Khởi tạo `BonsaiClient`.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::llm::bonsai_client::{BonsaiClient, BonsaiConfig};
    ///
    /// assert!(BonsaiClient::new(BonsaiConfig::default()).is_ok());
    /// ```
    pub fn new(config: BonsaiConfig) -> AppResult<Self> {
        config.validate()?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_millis(2_000))
            .build()
            .map_err(|err| AppError::ResourceMonitor {
                context: Cow::Borrowed("build bonsai http client"),
                detail: err.to_string(),
                recovery_hint: "Kiểm tra cấu hình mạng cục bộ.",
            })?;

        Ok(Self {
            config,
            http,
            breaker: RwLock::new(CircuitBreaker::new(3, Duration::from_secs(15))),
        })
    }

    /// Thực thi Lane A SSE streaming: tách mệnh đề tiếng Nhật tức thì và đẩy sang `on_event`.
    ///
    /// Tự động áp dụng Failed Request Policy (trả câu tiếng Nhật dự phòng nếu lỗi/timeout/CB mở)
    /// và hậu kiểm Luật cứng #15 (chỉ phát mệnh đề đạt >= 70% ký tự Nhật, không lẫn dấu Việt).
    pub async fn stream_fast_reply(
        &self,
        messages: &[ChatMessage],
        on_event: &mpsc::Sender<SegmentEvent>,
        cancel: &CancellationToken,
    ) -> StreamTurnResult {
        let started = Instant::now();

        let allowed = {
            let guard = self.breaker.read().await;
            guard.allow_request(Instant::now())
        };
        if !allowed {
            warn!("Bonsai Circuit Breaker đang mở -> trả câu fallback tiếng Nhật");
            return emit_fallback(on_event, false, started).await;
        }

        match self
            .run_sse_stream(messages, on_event, cancel, started)
            .await
        {
            Ok(result) => {
                {
                    let mut guard = self.breaker.write().await;
                    guard.record_success();
                }
                if result.clauses.is_empty() && !cancel.is_cancelled() {
                    warn!(
                        "Không có mệnh đề tiếng Nhật hợp lệ sau hậu kiểm -> phát câu nhắc nhập vai"
                    );
                    return emit_fallback(on_event, true, started).await;
                }
                info!(
                    ttft_ms = result.ttft_ms,
                    total_ms = result.total_ms,
                    clause_count = result.clauses.len(),
                    "Bonsai Lane A SSE hoàn tất"
                );
                result
            }
            Err(reason) => {
                {
                    let mut guard = self.breaker.write().await;
                    guard.record_failure(Instant::now());
                }
                warn!(reason = %reason, "Bonsai Lane A lỗi/timeout -> trả câu fallback tiếng Nhật");
                emit_fallback(on_event, false, started).await
            }
        }
    }

    async fn run_sse_stream(
        &self,
        messages: &[ChatMessage],
        on_event: &mpsc::Sender<SegmentEvent>,
        cancel: &CancellationToken,
        started: Instant,
    ) -> Result<StreamTurnResult, String> {
        let url = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let body = serde_json::json!({
            "model": self.config.model_alias,
            "messages": messages,
            "stream": true,
            "max_tokens": self.config.max_tokens,
            "temperature": self.config.temperature,
            "chat_template_kwargs": { "reasoning_effort": "none" }
        });

        let mut req = self.http.post(&url).json(&body);
        if let Some(key) = &self.config.api_key {
            req = req.bearer_auth(key);
        }

        let mut resp = tokio::select! {
            () = cancel.cancelled() => return Ok(cancelled_result(started)),
            res = tokio::time::timeout(Duration::from_millis(self.config.ttft_timeout_ms), req.send()) => {
                let inner = res.map_err(|_| "TTFT timeout khi kết nối llama-server".to_owned())?;
                inner.map_err(|err| format!("Kết nối llama-server thất bại: {err}"))?
            }
        };

        if !resp.status().is_success() {
            return Err(format!("llama-server trả HTTP {}", resp.status().as_u16()));
        }

        let mut seg = JapaneseStreamSegmenter::new(SegmenterConfig::default());
        let mut line_buf = String::new();
        let mut expression = ExpressionTag::E01;
        let mut clauses = Vec::new();
        let mut ttft_ms: Option<u64> = None;

        'stream: loop {
            let timeout_ms = if ttft_ms.is_none() {
                self.config.ttft_timeout_ms
            } else {
                self.config.inter_token_timeout_ms
            };

            let next_chunk = tokio::select! {
                () = cancel.cancelled() => break 'stream,
                res = tokio::time::timeout(Duration::from_millis(timeout_ms), resp.chunk()) => {
                    let inner = res.map_err(|_| "SSE inter-token timeout".to_owned())?;
                    inner.map_err(|err| format!("Đọc SSE chunk lỗi: {err}"))?
                }
            };

            let Some(bytes) = next_chunk else {
                break 'stream;
            };
            line_buf.push_str(&String::from_utf8_lossy(&bytes));

            while let Some(nl_pos) = line_buf.find('\n') {
                let line = line_buf.get(..nl_pos).unwrap_or_default().to_owned();
                let rest = line_buf.get(nl_pos + 1..).unwrap_or_default().to_owned();
                line_buf = rest;

                match parse_sse_data_line(&line) {
                    SseFrame::Done => break 'stream,
                    SseFrame::Ignore => {}
                    SseFrame::Delta(delta) => {
                        if ttft_ms.is_none() {
                            let elapsed = elapsed_ms(started);
                            ttft_ms = Some(elapsed);
                            if elapsed > self.config.ttft_warn_ms {
                                warn!(ttft_ms = elapsed, "Bonsai TTFT vượt ngưỡng cảnh báo 1500ms");
                            }
                        }
                        let events = seg.push_chunk(&delta);
                        dispatch_events(events, on_event, &mut expression, &mut clauses).await;
                        if seg.reached_clause_limit() {
                            break 'stream;
                        }
                    }
                }
            }
        }

        if !cancel.is_cancelled() {
            let tail_events = seg.finish();
            dispatch_events(tail_events, on_event, &mut expression, &mut clauses).await;
        }

        Ok(StreamTurnResult {
            expression,
            clauses,
            ttft_ms: ttft_ms.unwrap_or_else(|| elapsed_ms(started)),
            total_ms: elapsed_ms(started),
            used_fallback: false,
        })
    }
}

async fn dispatch_events(
    events: Vec<SegmentEvent>,
    on_event: &mpsc::Sender<SegmentEvent>,
    expression: &mut ExpressionTag,
    clauses: &mut Vec<String>,
) {
    for ev in events {
        match ev {
            SegmentEvent::Expression(tag) => {
                *expression = tag;
                let _ = on_event.send(SegmentEvent::Expression(tag)).await;
            }
            SegmentEvent::Clause(clause) => {
                if enforce_japanese_clause(&clause, 0.70).is_some() {
                    // CLONE_REASON: Cần giữ bản sao mệnh đề trong StreamTurnResult để lưu SQLite song song với gửi sang TTS channel.
                    clauses.push(clause.clone());
                    let _ = on_event.send(SegmentEvent::Clause(clause)).await;
                } else {
                    warn!(rejected_clause = %clause, "Chặn mệnh đề vi phạm Luật cứng #15 (không đạt >=70% tiếng Nhật)");
                }
            }
        }
    }
}

async fn emit_fallback(
    on_event: &mpsc::Sender<SegmentEvent>,
    stay_in_scene: bool,
    started: Instant,
) -> StreamTurnResult {
    let (tag, reply) = if stay_in_scene {
        (ExpressionTag::E04, JAPANESE_STAY_IN_SCENE_REPLY)
    } else {
        (ExpressionTag::E05, JAPANESE_FALLBACK_REPLY)
    };
    let _ = on_event.send(SegmentEvent::Expression(tag)).await;
    let _ = on_event.send(SegmentEvent::Clause(reply.to_owned())).await;
    StreamTurnResult {
        expression: tag,
        clauses: vec![reply.to_owned()],
        ttft_ms: elapsed_ms(started),
        total_ms: elapsed_ms(started),
        used_fallback: true,
    }
}

fn cancelled_result(started: Instant) -> StreamTurnResult {
    StreamTurnResult {
        expression: ExpressionTag::E01,
        clauses: Vec::new(),
        ttft_ms: elapsed_ms(started),
        total_ms: elapsed_ms(started),
        used_fallback: false,
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_validation_rejects_invalid_values() {
        assert!(BonsaiConfig::default().validate().is_ok());
        assert!(
            BonsaiConfig {
                max_tokens: 10,
                ..BonsaiConfig::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            BonsaiConfig {
                temperature: f32::NAN,
                ..BonsaiConfig::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn parse_sse_data_line_handles_delta_done_empty_and_malformed() {
        assert_eq!(parse_sse_data_line(""), SseFrame::Ignore);
        assert_eq!(parse_sse_data_line(": keep-alive"), SseFrame::Ignore);
        assert_eq!(parse_sse_data_line("data: [DONE]"), SseFrame::Done);
        assert_eq!(parse_sse_data_line("data: {broken_json"), SseFrame::Ignore);
        assert_eq!(
            parse_sse_data_line(r#"data: {"choices":[{"delta":{"content":"こんにちは"}}]}"#),
            SseFrame::Delta("こんにちは".to_owned())
        );
    }

    #[tokio::test]
    async fn dispatch_events_blocks_vietnamese_clauses() {
        let (tx, mut rx) = mpsc::channel(8);
        let (mut expr, mut clauses) = (ExpressionTag::E01, Vec::new());
        let events = vec![
            SegmentEvent::Expression(ExpressionTag::E02),
            SegmentEvent::Clause("Xin chào, bạn khỏe không?".to_owned()),
            SegmentEvent::Clause("元気ですか？".to_owned()),
        ];
        dispatch_events(events, &tx, &mut expr, &mut clauses).await;
        assert_eq!(expr, ExpressionTag::E02);
        assert_eq!(clauses, vec!["元気ですか？".to_owned()]);
        assert_eq!(
            rx.recv().await,
            Some(SegmentEvent::Expression(ExpressionTag::E02))
        );
        assert_eq!(
            rx.recv().await,
            Some(SegmentEvent::Clause("元気ですか？".to_owned()))
        );
    }
}
