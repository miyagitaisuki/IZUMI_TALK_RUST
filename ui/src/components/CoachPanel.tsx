import React from "react";
import type { CoachTip, DialogueTurn, LessonRecord } from "../types/izumi";
import { parseStringArrayJson, renderFuriganaNodes } from "../utils/furigana";

interface CoachPanelProps {
  lesson: LessonRecord;
  completedMilestones: number;
  coachTip: CoachTip;
  history: DialogueTurn[];
  showFurigana: boolean;
  onUseSuggestedReply: (jpText: string) => void;
}

export const CoachPanel: React.FC<CoachPanelProps> = ({
  lesson,
  completedMilestones,
  coachTip,
  history,
  showFurigana,
  onUseSuggestedReply,
}) => {
  const milestones = parseStringArrayJson(lesson.milestones_json);
  const grammars = parseStringArrayJson(lesson.target_grammar_json);
  const vocabs = parseStringArrayJson(lesson.target_vocab_json);

  return (
    <aside className="coach-panel" aria-label="Bảng hướng dẫn luyện nói Async Coach">
      <div className="coach-card">
        <h2 className="coach-title">Chặng hội thoại (Milestones)</h2>
        <ol className="coach-milestones">
          {milestones.map((item, idx) => {
            const done = idx < completedMilestones;
            const current = idx === completedMilestones;
            return (
              <li
                key={item}
                className={done ? "done" : current ? "current" : "pending"}
              >
                <span className="ms-dot">{done ? "✓" : idx + 1}</span>
                <span>{item}</span>
              </li>
            );
          })}
        </ol>
      </div>

      <div className="coach-card">
        <h2 className="coach-title">Gợi ý từ Coach (Async Lane)</h2>
        <p className="coach-note">
          {renderFuriganaNodes(coachTip.naturalnessNoteVi, showFurigana)}
        </p>
        <div className="coach-suggestion-box">
          <div className="coach-suggestion-jp">
            {renderFuriganaNodes(coachTip.suggestedReplyJp, showFurigana)}
          </div>
          <div className="coach-suggestion-vi">{coachTip.suggestedReplyVi}</div>
          <button
            type="button"
            className="coach-use-btn"
            onClick={() => onUseSuggestedReply(coachTip.suggestedReplyJp)}
          >
            Thử nói câu gợi ý này
          </button>
        </div>
      </div>

      <div className="coach-card">
        <h2 className="coach-title">Ngữ pháp & Từ vựng mồi</h2>
        <div className="chip-list">
          {grammars.map((g) => (
            <span
              key={g}
              className={`grammar-chip ${
                coachTip.matchedGrammar.includes(g) ? "matched" : ""
              }`}
            >
              {g}
            </span>
          ))}
        </div>
        <div className="chip-list vocab-list">
          {vocabs.slice(0, 10).map((v) => (
            <span key={v} className="vocab-chip">
              {v}
            </span>
          ))}
        </div>
      </div>

      <div className="coach-card coach-history-card">
        <h2 className="coach-title">Nhật ký lượt nói ({history.length})</h2>
        <div className="history-scroll">
          {history.map((turn) => (
            <div key={turn.id} className={`history-item ${turn.speaker}`}>
              <div className="history-meta">
                <strong>{turn.speakerName}</strong>
                <span>{turn.timestamp}</span>
              </div>
              <div className="history-text">
                {renderFuriganaNodes(turn.textJp, showFurigana)}
              </div>
            </div>
          ))}
        </div>
      </div>
    </aside>
  );
};
