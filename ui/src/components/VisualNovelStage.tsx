import React, { useEffect, useState } from "react";
import {
  EXPRESSION_META,
  type CallState,
  type DialogueTurn,
  type ExpressionCode,
  type LessonRecord,
} from "../types/izumi";
import { renderFuriganaNodes } from "../utils/furigana";

interface VisualNovelStageProps {
  lesson: LessonRecord;
  callState: CallState;
  expression: ExpressionCode;
  activeTurn: DialogueTurn | null;
  turnCount: number;
  showFurigana: boolean;
  showTranslation: boolean;
  onToggleFurigana: () => void;
  onToggleTranslation: () => void;
  onPressMic: () => void;
  onReleaseMic: () => void;
  onSubmitTextTurn: (text: string) => void;
  onSelectExpression: (code: ExpressionCode) => void;
}

const CALL_STATE_LABEL: Record<CallState, string> = {
  preflight_check: "Đang kiểm tra 3 dịch vụ AI...",
  ready: "Sẵn sàng bắt đầu",
  waiting_user: "Đến lượt bạn nói (Giữ Space hoặc nút Mic)",
  recording: "Đang thu âm WASAPI...",
  transcribing: "Whisper CUDA đang nhận diện...",
  streaming_reply: "Bonsai 2.5 đang suy nghĩ & tách mệnh đề...",
  speaking: "AivisSpeech đang nói (Bấm Mic để ngắt lời)",
  generating_summary: "Đang tổng kết buổi học...",
  completed: "Đã hoàn thành buổi luyện nói",
};

const ALL_EXPRESSIONS: ExpressionCode[] = [
  "E01",
  "E02",
  "E03",
  "E04",
  "E05",
  "E06",
  "E07",
  "E08",
  "E09",
  "E10",
];

export const VisualNovelStage: React.FC<VisualNovelStageProps> = ({
  lesson,
  callState,
  expression,
  activeTurn,
  turnCount,
  showFurigana,
  showTranslation,
  onToggleFurigana,
  onToggleTranslation,
  onPressMic,
  onReleaseMic,
  onSubmitTextTurn,
  onSelectExpression,
}) => {
  const [spriteMissing, setSpriteMissing] = useState(false);
  const [draftText, setDraftText] = useState("");
  const exprMeta = EXPRESSION_META[expression];
  const spriteSrc = `/sprites/${lesson.character_id}/${expression}.png`;
  const isRecording = callState === "recording";
  const isSpeaking = callState === "speaking";

  // Reset trạng thái thiếu ảnh mỗi khi đổi nhân vật hoặc đổi biểu cảm
  useEffect(() => {
    setSpriteMissing(false);
  }, [spriteSrc]);

  return (
    <section className="vn-stage" aria-label="Sân khấu hội thoại Visual Novel">
      <div className="vn-backdrop">
        <div className="vn-stage-topbar">
          <span className="vn-badge vn-badge-level">{lesson.level}</span>
          <span className="vn-lesson-title">{lesson.title}</span>
          <span className="vn-turn-pill">
            Lượt {turnCount}/{lesson.max_turns}
          </span>
        </div>

        <div className="vn-character-zone">
          {!spriteMissing ? (
            <img
              key={spriteSrc}
              src={spriteSrc}
              alt={`${lesson.character_id} ${expression}`}
              className={`vn-sprite ${isSpeaking ? "is-speaking" : ""}`}
              onError={() => setSpriteMissing(true)}
            />
          ) : (
            <div
              className={`vn-sprite-placeholder ${isSpeaking ? "is-speaking" : ""}`}
              style={{ borderColor: exprMeta.accent }}
            >
              <div className="vn-sprite-emoji" aria-hidden="true">
                {exprMeta.emojiFallback}
              </div>
              <div className="vn-sprite-name">
                {lesson.character_id.toUpperCase()}
              </div>
              <div className="vn-sprite-tag" style={{ color: exprMeta.accent }}>
                {expression} · {exprMeta.labelVi}
              </div>
              <p className="vn-sprite-hint">
                Đặt PNG vào <code>ui/public/sprites/{lesson.character_id}/{expression}.png</code>
              </p>
            </div>
          )}

          <div className="vn-expression-bar" aria-label="Thử biểu cảm E01 đến E10">
            {ALL_EXPRESSIONS.map((code) => (
              <button
                key={code}
                type="button"
                className={`vn-expr-chip ${code === expression ? "active" : ""}`}
                onClick={() => onSelectExpression(code)}
                title={`${code} — ${EXPRESSION_META[code].labelVi}`}
              >
                {code}
              </button>
            ))}
          </div>
        </div>

        <div className="vn-dialogue-box">
          <div className="vn-dialogue-header">
            <span className="vn-speaker-plate">
              {activeTurn?.speakerName ?? lesson.character_id.toUpperCase()}
            </span>
            <div className="vn-dialogue-toggles">
              <button
                type="button"
                className={`vn-mini-btn ${showFurigana ? "active" : ""}`}
                onClick={onToggleFurigana}
              >
                ふりがな {showFurigana ? "Bật" : "Tắt"}
              </button>
              <button
                type="button"
                className={`vn-mini-btn ${showTranslation ? "active" : ""}`}
                onClick={onToggleTranslation}
              >
                Dịch Việt {showTranslation ? "Bật" : "Tắt"}
              </button>
            </div>
          </div>

          <p className="vn-dialogue-jp">
            {activeTurn
              ? renderFuriganaNodes(activeTurn.textJp, showFurigana)
              : renderFuriganaNodes(
                  "いらっしゃいませ！今日{きょう}も日本語{にほんご}で話{はな}しましょう。",
                  showFurigana
                )}
          </p>

          {showTranslation && activeTurn?.translationVi ? (
            <p className="vn-dialogue-vi">{activeTurn.translationVi}</p>
          ) : null}

          <div className="vn-controls-row">
            <span className="vn-status-text">{CALL_STATE_LABEL[callState]}</span>
            <div className="vn-ptt-group">
              <button
                type="button"
                className={`vn-ptt-btn ${isRecording ? "recording" : ""} ${
                  isSpeaking ? "barge-in" : ""
                }`}
                onMouseDown={onPressMic}
                onMouseUp={onReleaseMic}
                onMouseLeave={() => {
                  if (isRecording) {
                    onReleaseMic();
                  }
                }}
                onTouchStart={onPressMic}
                onTouchEnd={onReleaseMic}
              >
                {isRecording
                  ? "● Đang thu âm (Thả để gửi)"
                  : isSpeaking
                  ? "⚡ Ngắt lời & Nói (Barge-In)"
                  : "🎙 Nhấn giữ để nói (Space)"}
              </button>
            </div>
          </div>

          <form
            className="vn-text-fallback"
            style={{ display: "flex", gap: "8px", marginTop: "8px" }}
            onSubmit={(e) => {
              e.preventDefault();
              const trimmed = draftText.trim();
              if (!trimmed) {
                return;
              }
              onSubmitTextTurn(trimmed);
              setDraftText("");
            }}
          >
            <input
              type="text"
              value={draftText}
              onChange={(e) => setDraftText(e.target.value)}
              placeholder="Gõ câu tiếng Nhật / tiếng Việt để thử (không cần Mic)..."
              style={{
                flex: 1,
                padding: "8px 12px",
                borderRadius: "8px",
                border: "1px solid rgba(148, 163, 184, 0.3)",
                background: "rgba(15, 23, 42, 0.75)",
                color: "#f8fafc",
              }}
            />
            <button type="submit" className="secondary-btn">
              Gửi thử
            </button>
          </form>
        </div>
      </div>
    </section>
  );
};
