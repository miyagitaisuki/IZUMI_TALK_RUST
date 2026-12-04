import React from "react";
import type { SessionSummaryReport } from "../types/izumi";

interface SessionSummaryModalProps {
  lessonTitle: string;
  report: SessionSummaryReport;
  onClose: () => void;
}

export const SessionSummaryModal: React.FC<SessionSummaryModalProps> = ({
  lessonTitle,
  report,
  onClose,
}) => {
  const handleCopyMarkdown = () => {
    const md = [
      `# Tổng kết buổi luyện nói: ${lessonTitle}`,
      `- Điểm ngữ pháp mục tiêu: ${report.grammar_score.toFixed(1)}%`,
      `- Đã vận dụng: ${report.completed_grammar.join(", ") || "(chưa có)"}`,
      `- Cần luyện thêm: ${report.missing_grammar.join(", ") || "(hoàn thành đủ)"}`,
      "",
      "## Các câu cần sửa",
      ...report.mistakes.map(
        (m) => `- ${m.user_said} → **${m.corrected_jp}** (${m.explanation_vi})`
      ),
    ].join("\n");
    void navigator.clipboard?.writeText(md);
  };

  return (
    <div className="modal-overlay" role="dialog" aria-modal="true">
      <div className="modal-card">
        <div className="modal-header">
          <h2>Tổng kết buổi học: {lessonTitle}</h2>
          <button type="button" className="modal-close" onClick={onClose}>
            ✕
          </button>
        </div>

        <div className="summary-score-row">
          <div className="score-circle">{report.grammar_score.toFixed(0)}%</div>
          <div>
            <strong>Điểm vận dụng mẫu ngữ pháp mục tiêu</strong>
            <p>{report.next_step_vi}</p>
          </div>
        </div>

        <div className="summary-section">
          <h3>Câu cần sửa & mẫu chuẩn bản xứ</h3>
          {report.mistakes.map((item) => (
            <div key={item.user_said} className="mistake-row">
              <div className="mistake-old">Bạn nói: {item.user_said}</div>
              <div className="mistake-new">Chuẩn hơn: {item.corrected_jp}</div>
              <div className="mistake-vi">{item.explanation_vi}</div>
            </div>
          ))}
        </div>

        <div className="modal-footer">
          <button
            type="button"
            className="secondary-btn"
            onClick={handleCopyMarkdown}
          >
            Sao chép báo cáo Markdown
          </button>
          <button type="button" className="primary-btn" onClick={onClose}>
            Đóng & Luyện tiếp
          </button>
        </div>
      </div>
    </div>
  );
};
