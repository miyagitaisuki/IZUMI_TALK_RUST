//! Bộ tách mệnh đề tiếng Nhật an toàn UTF-8 cho streaming LLM → AivisSpeech.
//!
//! Kết hợp 3 mẫu thiết kế đã kiểm chứng:
//! 1. Lọc khối `<think>...</think>` / `<thinking>...</thinking>` / `<reasoning>...</reasoning>` giữa stream (từ `mika`).
//! 2. Bóc thẻ biểu cảm `[E01]`–`[E10]` ở đầu lượt (fallback `E01`) và xóa markdown/emoji trước TTS (từ `Kaiwa`).
//! 3. Chỉ cắt tại dấu kết câu (`。！？!?`) hoặc dấu phẩy (`、，,；;：:`) khi dài > `max_chars` — không cắt ngang từ (từ `Realtime_Narration_Video`).

use serde::{Deserialize, Serialize};

/// 10 mã biểu cảm chuẩn đồng bộ với bộ sprite Izumi Studio (`E01`–`E10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExpressionTag {
    /// Trung tính / mặc định.
    E01,
    /// Vui vẻ / chào đón.
    E02,
    /// Ngạc nhiên.
    E03,
    /// Bối rối / ngập ngừng.
    E04,
    /// Xin lỗi / lo lắng.
    E05,
    /// Khích lệ / hào hứng.
    E06,
    /// Suy nghĩ.
    E07,
    /// Tự tin / gật gù.
    E08,
    /// Nghiêm túc / lịch sự.
    E09,
    /// Cười rạng rỡ / chúc mừng.
    E10,
}

impl ExpressionTag {
    /// Chuyển chuỗi mã như `"E02"` sang `ExpressionTag`.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::llm::segmenter::ExpressionTag;
    ///
    /// assert_eq!(ExpressionTag::from_code("E02"), Some(ExpressionTag::E02));
    /// assert_eq!(ExpressionTag::from_code("E99"), None);
    /// ```
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim() {
            "E01" => Some(Self::E01),
            "E02" => Some(Self::E02),
            "E03" => Some(Self::E03),
            "E04" => Some(Self::E04),
            "E05" => Some(Self::E05),
            "E06" => Some(Self::E06),
            "E07" => Some(Self::E07),
            "E08" => Some(Self::E08),
            "E09" => Some(Self::E09),
            "E10" => Some(Self::E10),
            _ => None,
        }
    }

    /// Mã chuỗi 3 ký tự (`"E01"`..`"E10"`).
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::E01 => "E01",
            Self::E02 => "E02",
            Self::E03 => "E03",
            Self::E04 => "E04",
            Self::E05 => "E05",
            Self::E06 => "E06",
            Self::E07 => "E07",
            Self::E08 => "E08",
            Self::E09 => "E09",
            Self::E10 => "E10",
        }
    }
}

/// Sự kiện phát sinh trong lúc stream token từ Bonsai 2.5.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentEvent {
    /// Đã xác định biểu cảm nhân vật cho lượt hiện tại (phát 1 lần ở đầu lượt).
    Expression(ExpressionTag),
    /// Một mệnh đề tiếng Nhật sạch sẵn sàng đẩy ngay sang AivisSpeech `:10101`.
    Clause(String),
}

/// Cấu hình ngưỡng cắt mệnh đề tiếng Nhật.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmenterConfig {
    /// Độ dài tối đa trước khi xét cắt phụ tại dấu phẩy (mặc định 48 ký tự).
    pub max_chars: usize,
    /// Số mệnh đề tối đa trong 1 lượt thoại nhanh (chống Bonsai sinh quá dài).
    pub max_clauses: usize,
}

impl Default for SegmenterConfig {
    fn default() -> Self {
        Self {
            max_chars: 48,
            max_clauses: 3,
        }
    }
}

/// Bộ tách mệnh đề tiếng Nhật có trạng thái cho từng lượt SSE stream.
#[derive(Debug)]
pub struct JapaneseStreamSegmenter {
    config: SegmenterConfig,
    raw_pending: String,
    in_reasoning_tag: Option<&'static str>,
    visible_buffer: String,
    expression_emitted: bool,
    emitted_clauses: usize,
}

impl JapaneseStreamSegmenter {
    /// Khởi tạo bộ tách mệnh đề cho một lượt thoại mới.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::llm::segmenter::{
    ///     ExpressionTag, JapaneseStreamSegmenter, SegmentEvent, SegmenterConfig,
    /// };
    ///
    /// let mut seg = JapaneseStreamSegmenter::new(SegmenterConfig::default());
    /// let events = seg.push_chunk("[E02] こんにちは！今日はいい天気ですね。");
    /// assert!(events.contains(&SegmentEvent::Expression(ExpressionTag::E02)));
    /// ```
    #[must_use]
    pub fn new(config: SegmenterConfig) -> Self {
        Self {
            config,
            raw_pending: String::new(),
            in_reasoning_tag: None,
            visible_buffer: String::new(),
            expression_emitted: false,
            emitted_clauses: 0,
        }
    }

    /// Trả về `true` nếu lượt hiện tại đã đạt trần `max_clauses` (có thể ngắt SSE sớm).
    #[must_use]
    pub const fn reached_clause_limit(&self) -> bool {
        self.emitted_clauses >= self.config.max_clauses
    }

    /// Nạp thêm một mảnh token từ SSE stream và thu về các `SegmentEvent` sẵn sàng.
    pub fn push_chunk(&mut self, chunk: &str) -> Vec<SegmentEvent> {
        if self.reached_clause_limit() || chunk.is_empty() {
            return Vec::new();
        }
        self.raw_pending.push_str(chunk);
        self.drain_reasoning_filter();

        let mut events = Vec::new();
        self.try_extract_expression(&mut events, false);
        self.extract_ready_clauses(&mut events);
        events
    }

    /// Xả phần văn bản còn lại khi SSE stream kết thúc.
    pub fn finish(&mut self) -> Vec<SegmentEvent> {
        let mut events = Vec::new();
        if self.in_reasoning_tag.is_none() && !self.raw_pending.is_empty() {
            self.visible_buffer.push_str(&self.raw_pending);
            self.raw_pending.clear();
        }
        self.try_extract_expression(&mut events, true);
        self.extract_ready_clauses(&mut events);

        if !self.reached_clause_limit() {
            let tail = clean_for_tts(&self.visible_buffer);
            self.visible_buffer.clear();
            if !tail.is_empty() {
                self.emitted_clauses += 1;
                events.push(SegmentEvent::Clause(tail));
            }
        }
        events
    }

    fn drain_reasoning_filter(&mut self) {
        const OPEN_TAGS: &[(&str, &str)] = &[
            ("<think>", "</think>"),
            ("<thinking>", "</thinking>"),
            ("<reasoning>", "</reasoning>"),
        ];

        loop {
            if let Some(close_tag) = self.in_reasoning_tag {
                let lower = self.raw_pending.to_ascii_lowercase();
                if let Some(pos) = lower.find(close_tag) {
                    let after = pos + close_tag.len();
                    let remainder = self.raw_pending.get(after..).unwrap_or_default().to_owned();
                    self.raw_pending = remainder;
                    self.in_reasoning_tag = None;
                    continue;
                }
                // Giữ lại tối đa 16 byte cuối để không cắt mất thẻ đóng bị tách giữa 2 chunk.
                trim_keep_tail_chars(&mut self.raw_pending, 16);
                break;
            }

            let lower = self.raw_pending.to_ascii_lowercase();
            let earliest = OPEN_TAGS
                .iter()
                .filter_map(|&(open, close)| lower.find(open).map(|pos| (pos, open.len(), close)))
                .min_by_key(|&(pos, _, _)| pos);

            if let Some((pos, open_len, close_tag)) = earliest {
                if let Some(before) = self.raw_pending.get(..pos) {
                    self.visible_buffer.push_str(before);
                }
                let after = pos + open_len;
                let remainder = self.raw_pending.get(after..).unwrap_or_default().to_owned();
                self.raw_pending = remainder;
                self.in_reasoning_tag = Some(close_tag);
                continue;
            }

            // Nếu có dấu '<' gần cuối chunk, giữ lại từ '<' phòng thẻ `<think>` đang tới nửa chừng.
            if let Some(lt_pos) = self.raw_pending.rfind('<') {
                let suffix = self.raw_pending.get(lt_pos..).unwrap_or_default();
                if suffix.len() <= 12 {
                    if let Some(safe) = self.raw_pending.get(..lt_pos) {
                        self.visible_buffer.push_str(safe);
                    }
                    self.raw_pending = suffix.to_owned();
                    break;
                }
            }

            self.visible_buffer.push_str(&self.raw_pending);
            self.raw_pending.clear();
            break;
        }
    }

    fn try_extract_expression(&mut self, events: &mut Vec<SegmentEvent>, is_eof: bool) {
        if self.expression_emitted {
            return;
        }
        let trimmed = self.visible_buffer.trim_start();
        if trimmed.is_empty() {
            if is_eof {
                self.expression_emitted = true;
                events.push(SegmentEvent::Expression(ExpressionTag::E01));
            }
            return;
        }

        if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some(close_idx) = rest.find(']') {
                let code = rest.get(..close_idx).unwrap_or_default();
                let tag = ExpressionTag::from_code(code).unwrap_or(ExpressionTag::E01);
                let after = rest
                    .get(close_idx + 1..)
                    .unwrap_or_default()
                    .trim_start()
                    .to_owned();
                self.visible_buffer = after;
                self.expression_emitted = true;
                events.push(SegmentEvent::Expression(tag));
                return;
            }
            // Đợi đủ `]` trừ khi quá dài (> 8 ký tự) hoặc EOF.
            if !is_eof && rest.chars().count() < 8 {
                return;
            }
        }

        // Không có thẻ `[E0x]` hợp lệ ở đầu -> fallback E01.
        self.expression_emitted = true;
        events.push(SegmentEvent::Expression(ExpressionTag::E01));
    }

    fn extract_ready_clauses(&mut self, events: &mut Vec<SegmentEvent>) {
        if !self.expression_emitted {
            return;
        }

        while !self.reached_clause_limit() {
            let Some(cut) = next_clause_cut(&self.visible_buffer, self.config.max_chars) else {
                break;
            };
            let head = split_buffer_at(&mut self.visible_buffer, cut);
            let cleaned = clean_for_tts(&head);
            if !cleaned.is_empty() {
                self.emitted_clauses += 1;
                events.push(SegmentEvent::Clause(cleaned));
            }
        }
    }
}

fn next_clause_cut(buf: &str, max_chars: usize) -> Option<usize> {
    let sentence_cut = find_sentence_cut(buf);
    let soft_cut = find_soft_comma_cut(buf, max_chars);
    match (sentence_cut, soft_cut) {
        (Some(s), Some(c))
            if c < s
                && buf
                    .get(..s)
                    .is_some_and(|sub| sub.chars().count() > max_chars) =>
        {
            Some(c)
        }
        (Some(s), _) => Some(s),
        (None, c) => c,
    }
}

fn split_buffer_at(buf: &mut String, cut: usize) -> String {
    let head = buf.get(..cut).unwrap_or_default().to_owned();
    *buf = buf.get(cut..).unwrap_or_default().trim_start().to_owned();
    head
}

/// Làm sạch markdown, thẻ `[...]` còn sót và emoji để AivisSpeech đọc tự nhiên.
///
/// # Examples
/// ```
/// use izumi_talk_core::llm::segmenter::clean_for_tts;
///
/// assert_eq!(clean_for_tts("**こんにちは！** [E02] 😊"), "こんにちは！");
/// ```
#[must_use]
pub fn clean_for_tts(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_bracket = false;

    for ch in raw.chars() {
        match ch {
            '[' => {
                in_bracket = true;
            }
            ']' if in_bracket => {
                in_bracket = false;
            }
            _ if in_bracket => {}
            '*' | '_' | '#' | '`' | '~' | '>' | '|' => {}
            c if is_emoji_char(c) => {}
            c => out.push(c),
        }
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

const TRAILING_PUNCT_CHARS: &[char] = &[
    '。', '！', '？', '!', '?', '」', '』', '）', '”', '’', '"', '\'', ')', ']',
];

fn find_sentence_cut(text: &str) -> Option<usize> {
    let mut iter = text.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if matches!(ch, '。' | '！' | '？' | '!' | '?' | '\n') {
            let mut end = idx + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = iter.peek() {
                if TRAILING_PUNCT_CHARS.contains(&next_ch) {
                    end = next_idx + next_ch.len_utf8();
                    let _ = iter.next();
                } else {
                    break;
                }
            }
            return Some(end);
        }
    }
    None
}

fn find_soft_comma_cut(text: &str, max_chars: usize) -> Option<usize> {
    if text.chars().count() <= max_chars {
        return None;
    }
    let mut last_comma_end = None;
    for (char_pos, (byte_idx, ch)) in text.char_indices().enumerate() {
        if char_pos > max_chars {
            break;
        }
        if matches!(ch, '、' | '，' | ',' | '；' | ';' | '：' | ':') {
            last_comma_end = Some(byte_idx + ch.len_utf8());
        }
    }
    last_comma_end
}

fn trim_keep_tail_chars(buf: &mut String, keep_chars: usize) {
    let total = buf.chars().count();
    if total <= keep_chars {
        return;
    }
    let skip = total - keep_chars;
    if let Some((byte_idx, _)) = buf.char_indices().nth(skip) {
        let kept = buf.get(byte_idx..).unwrap_or_default().to_owned();
        *buf = kept;
    }
}

fn is_emoji_char(ch: char) -> bool {
    let code = u32::from(ch);
    (0x1F300..=0x1FAFF).contains(&code) || (0x2600..=0x27BF).contains(&code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_split_think_tags_and_extracts_expression_and_clauses() {
        let mut seg = JapaneseStreamSegmenter::new(SegmenterConfig::default());
        let mut all = Vec::new();
        for chunk in [
            "<thi",
            "nk>Người học nói sai trợ từ, đáp ngắn gọn.</th",
            "ink>[E",
            "06] いいですよ！",
            "コーヒーにしますか？",
        ] {
            all.extend(seg.push_chunk(chunk));
        }
        all.extend(seg.finish());

        assert_eq!(
            all,
            vec![
                SegmentEvent::Expression(ExpressionTag::E06),
                SegmentEvent::Clause("いいですよ！".to_owned()),
                SegmentEvent::Clause("コーヒーにしますか？".to_owned()),
            ]
        );
    }

    #[test]
    fn falls_back_to_e01_and_caps_clauses_on_long_output() {
        let mut seg = JapaneseStreamSegmenter::new(SegmenterConfig {
            max_chars: 48,
            max_clauses: 2,
        });
        let mut all = seg.push_chunk("一文目です。二文目です。三文目です。四文目です。");
        all.extend(seg.finish());

        assert!(seg.reached_clause_limit());
        assert_eq!(
            all,
            vec![
                SegmentEvent::Expression(ExpressionTag::E01),
                SegmentEvent::Clause("一文目です。".to_owned()),
                SegmentEvent::Clause("二文目です。".to_owned()),
            ]
        );
    }

    #[test]
    fn soft_splits_at_japanese_comma_never_mid_word() {
        let mut seg = JapaneseStreamSegmenter::new(SegmenterConfig {
            max_chars: 20,
            max_clauses: 3,
        });
        let mut all =
            seg.push_chunk("[E02] 今日はとてもいい天気なので、公園へ散歩に行きましょうか。");
        all.extend(seg.finish());

        assert_eq!(
            all,
            vec![
                SegmentEvent::Expression(ExpressionTag::E02),
                SegmentEvent::Clause("今日はとてもいい天気なので、".to_owned()),
                SegmentEvent::Clause("公園へ散歩に行きましょうか。".to_owned()),
            ]
        );
    }

    #[test]
    fn handles_empty_and_closing_quotes_safely() {
        let mut empty_seg = JapaneseStreamSegmenter::new(SegmenterConfig::default());
        assert_eq!(
            empty_seg.finish(),
            vec![SegmentEvent::Expression(ExpressionTag::E01)]
        );

        let mut quote_seg = JapaneseStreamSegmenter::new(SegmenterConfig::default());
        let mut out = quote_seg.push_chunk("[E03] 「本当ですか！？」すごいですね。");
        out.extend(quote_seg.finish());
        assert_eq!(
            out,
            vec![
                SegmentEvent::Expression(ExpressionTag::E03),
                SegmentEvent::Clause("「本当ですか！？」".to_owned()),
                SegmentEvent::Clause("すごいですね。".to_owned()),
            ]
        );
    }
}
