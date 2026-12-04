//! Tổng kết cuối buổi học (Session Summary Report) và xuất báo cáo Markdown.

use serde::{Deserialize, Serialize};

/// Một lỗi diễn đạt tiêu biểu cần người học xem lại (có thể bấm nghe lại qua AivisSpeech).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MistakeItem {
    /// Câu gốc người học đã nói.
    pub user_said: String,
    /// Câu tiếng Nhật sửa chuẩn bản xứ.
    pub corrected_jp: String,
    /// Giải thích ngắn gọn bằng tiếng Việt.
    pub explanation_vi: String,
}

/// Báo cáo tổng kết cuối phiên 12–20 lượt lưu vào cột `sessions.summary_json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSummaryReport {
    /// Điểm hoàn thành mẫu ngữ pháp mục tiêu (0.0..=100.0).
    pub grammar_score: f32,
    /// Các mẫu ngữ pháp người học đã dùng đạt.
    pub completed_grammar: Vec<String>,
    /// Các mẫu ngữ pháp mục tiêu chưa dùng được.
    pub missing_grammar: Vec<String>,
    /// Điểm mạnh nổi bật trong buổi luyện nói.
    pub strengths_vi: Vec<String>,
    /// Danh sách lỗi cần khắc phục kèm bản sửa chuẩn.
    pub mistakes: Vec<MistakeItem>,
    /// Gợi ý luyện tập cho buổi sau.
    pub next_step_vi: String,
}

/// Tính điểm hoàn thành ngữ pháp mục tiêu trong khoảng `0.0..=100.0`.
///
/// # Examples
/// ```
/// use izumi_talk_core::conversation::summary::compute_grammar_score;
///
/// let score = compute_grammar_score(
///     &["〜てもいいですか".to_owned(), "〜なければなりません".to_owned()],
///     &["〜てもいいですか".to_owned()],
/// );
/// assert!((score - 50.0).abs() < 0.01);
/// ```
#[must_use]
pub fn compute_grammar_score(target_grammar: &[String], completed_grammar: &[String]) -> f32 {
    if target_grammar.is_empty() {
        return 100.0;
    }
    let matched = target_grammar
        .iter()
        .filter(|target| completed_grammar.iter().any(|done| done == *target))
        .count();
    ((matched as f64 / target_grammar.len() as f64) * 100.0) as f32
}

/// Tìm danh sách mẫu ngữ pháp mục tiêu còn thiếu chưa được dùng trong buổi học.
#[must_use]
pub fn find_missing_grammar(
    target_grammar: &[String],
    completed_grammar: &[String],
) -> Vec<String> {
    target_grammar
        .iter()
        .filter(|target| !completed_grammar.iter().any(|done| done == *target))
        .cloned()
        .collect()
}

/// Xuất báo cáo tổng kết cuối buổi sang định dạng Markdown sạch cho giáo viên/sinh viên lưu trữ.
#[must_use]
pub fn render_summary_markdown(lesson_title: &str, report: &SessionSummaryReport) -> String {
    let mut out = format!(
        "# Tổng kết buổi luyện nói: {lesson_title}\n\n\
         - **Điểm ngữ pháp mục tiêu:** {:.1}%\n\
         - **Đã vận dụng ({}):** {}\n\
         - **Cần luyện thêm ({}):** {}\n\n",
        report.grammar_score,
        report.completed_grammar.len(),
        if report.completed_grammar.is_empty() {
            "(chưa có)".to_owned()
        } else {
            report.completed_grammar.join(", ")
        },
        report.missing_grammar.len(),
        if report.missing_grammar.is_empty() {
            "(hoàn thành đủ)".to_owned()
        } else {
            report.missing_grammar.join(", ")
        },
    );

    if !report.mistakes.is_empty() {
        out.push_str("## Các câu cần sửa & mẫu chuẩn bản xứ\n\n");
        for m in &report.mistakes {
            out.push_str(&format!(
                "- Bạn nói: `{}` → Chuẩn hơn: **{}** ({})\n",
                m.user_said, m.corrected_jp, m.explanation_vi
            ));
        }
        out.push('\n');
    }

    if !report.next_step_vi.trim().is_empty() {
        out.push_str(&format!(
            "## Gợi ý buổi tới\n\n{}\n",
            report.next_step_vi.trim()
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_and_markdown_render_handle_empty_and_partial_completion() {
        assert!((compute_grammar_score(&[], &[]) - 100.0).abs() < 0.01);

        let target = vec![
            "A".to_owned(),
            "B".to_owned(),
            "C".to_owned(),
            "D".to_owned(),
        ];
        let done = vec!["A".to_owned(), "C".to_owned()];
        let score = compute_grammar_score(&target, &done);
        assert!((score - 50.0).abs() < 0.01);

        let missing = find_missing_grammar(&target, &done);
        assert_eq!(missing, vec!["B".to_owned(), "D".to_owned()]);

        let report = SessionSummaryReport {
            grammar_score: score,
            completed_grammar: done,
            missing_grammar: missing,
            strengths_vi: vec!["Phản xạ nhanh".to_owned()],
            mistakes: vec![MistakeItem {
                user_said: "コーヒー ほしい".to_owned(),
                corrected_jp: "コーヒーをお願いします。".to_owned(),
                explanation_vi: "Lịch sự hơn khi gọi món.".to_owned(),
            }],
            next_step_vi: "Luyện thêm mẫu B và D.".to_owned(),
        };
        let md = render_summary_markdown("Konbini N5", &report);
        assert!(md.contains("50.0%"));
        assert!(md.contains("コーヒーをお願いします。"));
    }
}
