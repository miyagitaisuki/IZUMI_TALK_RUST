//! Async Coach Lane — Gợi ý ngữ pháp, sửa diễn đạt tiếng Việt và nút "Gợi ý câu trả lời".
//!
//! Chạy nối tiếp ngay sau khi Lane A xong token cuối để không tranh slot `-np 1` của `llama-server`.
//! Lỗi hoặc timeout ở Coach Lane KHÔNG BAO GIỜ làm gián đoạn cuộc gọi thoại chính.

use std::borrow::Cow;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::conversation::engine::LessonContext;
use crate::error::{AppError, AppResult};
use crate::llm::bonsai_client::BonsaiConfig;

/// Một phương án trả lời gợi ý sẵn cho nút "Gợi ý câu trả lời" (0 ms chờ khi bấm).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedReply {
    /// Câu tiếng Nhật gợi ý.
    pub jp: String,
    /// Câu tiếng Nhật kèm thẻ `<ruby>` furigana để hiển thị trên React UI.
    #[serde(default)]
    pub furigana_html: String,
    /// Nghĩa tiếng Việt ngắn gọn.
    pub vi: String,
}

/// Dữ liệu phản hồi sư phạm từ Async Coach Lane cho 1 lượt nói.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoachFeedback {
    /// Danh sách mẫu ngữ pháp mục tiêu mà người học vừa vận dụng đúng.
    #[serde(default)]
    pub grammar_hits: Vec<String>,
    /// Câu tiếng Nhật đã sửa lại cho đúng ngữ pháp (nếu có lỗi).
    #[serde(default)]
    pub correction_jp: Option<String>,
    /// Giải thích lỗi ngắn gọn bằng tiếng Việt (1–2 câu).
    #[serde(default)]
    pub explanation_vi: Option<String>,
    /// Cách diễn đạt tự nhiên hơn theo người bản xứ.
    #[serde(default)]
    pub natural_expr_jp: Option<String>,
    /// 2–3 câu gợi ý trả lời cho lượt tiếp theo.
    #[serde(default)]
    pub suggested_replies: Vec<SuggestedReply>,
}

/// Dựng prompt yêu cầu Bonsai 2.5 xuất JSON sư phạm gọn cho Async Coach Lane.
///
/// # Examples
/// ```
/// use izumi_talk_core::conversation::coach::build_coach_prompt;
/// use izumi_talk_core::conversation::engine::LessonContext;
///
/// let lesson = LessonContext {
///     title: "Konbini".to_owned(),
///     level: "N5".to_owned(),
///     scenario_prompt: "Mua cà phê".to_owned(),
///     target_vocab: vec!["コーヒー".to_owned()],
///     target_grammar: vec!["〜をください".to_owned()],
///     max_turns: 16,
/// };
/// let p = build_coach_prompt(&lesson, "コーヒー ほしい", "はい、コーヒーですね。");
/// assert!(p.contains("suggested_replies"));
/// ```
#[must_use]
pub fn build_coach_prompt(lesson: &LessonContext, user_text: &str, npc_text: &str) -> String {
    let grammar = lesson.target_grammar.join(", ");
    format!(
        "Analyze the learner's Japanese turn and return ONLY valid compact JSON with keys:\n\
         {{\"grammar_hits\":[string],\"correction_jp\":string|null,\"explanation_vi\":string|null,\
         \"natural_expr_jp\":string|null,\"suggested_replies\":[{{\"jp\":string,\"furigana_html\":string,\"vi\":string}}]}}\n\
         LEVEL: {level}\n\
         TARGET_GRAMMAR: {grammar}\n\
         LEARNER_SAID: {user_text}\n\
         NPC_REPLIED: {npc_text}\n\
         Keep explanation_vi <= 2 Vietnamese sentences. Provide 2-3 short suggested_replies matching LEVEL.",
        level = lesson.level,
    )
}

/// Phân tích JSON phản hồi từ Coach Lane (tự bóc markdown code fence, fallback rỗng nếu lỗi).
///
/// # Examples
/// ```
/// use izumi_talk_core::conversation::coach::parse_coach_json;
///
/// let fb = parse_coach_json("```json\n{\"grammar_hits\":[\"〜をください\"],\"suggested_replies\":[]}\n```");
/// assert_eq!(fb.grammar_hits, vec!["〜をください".to_owned()]);
/// ```
#[must_use]
pub fn parse_coach_json(raw: &str) -> CoachFeedback {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return CoachFeedback::default();
    }

    let json_slice = match (trimmed.find('{'), trimmed.rfind('}')) {
        (Some(start), Some(end)) if end >= start => trimmed.get(start..=end).unwrap_or(trimmed),
        _ => return CoachFeedback::default(),
    };

    serde_json::from_str::<CoachFeedback>(json_slice).unwrap_or_default()
}

/// Client gọi Async Coach Lane dùng chung endpoint `llama-server` với Lane A.
#[derive(Debug)]
pub struct CoachClient {
    config: BonsaiConfig,
    http: reqwest::Client,
}

impl CoachClient {
    /// Khởi tạo `CoachClient` với timeout độc lập 3,500ms để không treo giao diện.
    pub fn new(config: BonsaiConfig) -> AppResult<Self> {
        config.validate()?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_millis(3_500))
            .build()
            .map_err(|err| AppError::ResourceMonitor {
                context: Cow::Borrowed("build coach http client"),
                detail: err.to_string(),
                recovery_hint: "Kiểm tra cấu hình HTTP cục bộ.",
            })?;
        Ok(Self { config, http })
    }

    /// Phân tích lượt vừa nói; nếu lỗi/timeout trả `CoachFeedback::default()` để không vỡ buổi học.
    pub async fn analyze_turn(
        &self,
        lesson: &LessonContext,
        user_text: &str,
        npc_text: &str,
    ) -> CoachFeedback {
        if user_text.trim().is_empty() {
            return CoachFeedback::default();
        }
        let url = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let prompt = build_coach_prompt(lesson, user_text, npc_text);
        let body = serde_json::json!({
            "model": self.config.model_alias,
            "messages": [
                { "role": "system", "content": "You are a concise Japanese pedagogy JSON analyzer." },
                { "role": "user", "content": prompt }
            ],
            "stream": false,
            "max_tokens": 280,
            "temperature": 0.3,
            "chat_template_kwargs": { "reasoning_effort": "none" }
        });

        let mut req = self.http.post(&url).json(&body);
        if let Some(key) = &self.config.api_key {
            req = req.bearer_auth(key);
        }

        let resp = match req.send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                warn!(
                    status = r.status().as_u16(),
                    "Async Coach Lane nhận HTTP lỗi -> bỏ qua nhẹ"
                );
                return CoachFeedback::default();
            }
            Err(err) => {
                warn!(error = %err, "Async Coach Lane timeout/lỗi mạng -> bỏ qua nhẹ");
                return CoachFeedback::default();
            }
        };

        let val: serde_json::Value = match resp.json().await {
            Ok(v) => v,
            Err(_) => return CoachFeedback::default(),
        };

        let content = val
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();

        let feedback = parse_coach_json(content);
        info!(
            hits = feedback.grammar_hits.len(),
            suggestions = feedback.suggested_replies.len(),
            "Async Coach Lane hoàn tất"
        );
        feedback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_coach_json_handles_fenced_valid_empty_and_broken_inputs() {
        assert_eq!(parse_coach_json(""), CoachFeedback::default());
        assert_eq!(
            parse_coach_json("not json at all"),
            CoachFeedback::default()
        );

        let raw = "```json\n{\"grammar_hits\":[\"〜てもいいですか\"],\"correction_jp\":\"ここを使ってもいいですか？\",\"explanation_vi\":\"Thiếu trợ từ を.\",\"natural_expr_jp\":null,\"suggested_replies\":[{\"jp\":\"はい、どうぞ。\",\"furigana_html\":\"はい、どうぞ。\",\"vi\":\"Vâng, xin mời.\"}]}\n```";
        let parsed = parse_coach_json(raw);
        assert_eq!(parsed.grammar_hits.len(), 1);
        assert_eq!(parsed.suggested_replies.len(), 1);
        assert_eq!(parsed.explanation_vi.as_deref(), Some("Thiếu trợ từ を."));
    }
}
