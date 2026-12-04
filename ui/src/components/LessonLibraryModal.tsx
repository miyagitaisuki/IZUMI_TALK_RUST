import React, { useState } from "react";
import type { LessonRecord } from "../types/izumi";

interface LessonLibraryModalProps {
  lessons: LessonRecord[];
  activeLessonId: string;
  onSelectLesson: (lesson: LessonRecord) => void;
  onImportJson: (rawJson: string) => Promise<void>;
  onClose: () => void;
}

export const LessonLibraryModal: React.FC<LessonLibraryModalProps> = ({
  lessons,
  activeLessonId,
  onSelectLesson,
  onImportJson,
  onClose,
}) => {
  const [rawJson, setRawJson] = useState("");
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const handleImport = async () => {
    if (!rawJson.trim()) {
      setStatusMsg("Vui lòng dán nội dung JSON bài học từ Hermes Agent.");
      return;
    }
    setBusy(true);
    setStatusMsg(null);
    try {
      await onImportJson(rawJson);
      setRawJson("");
      setStatusMsg("Đã nhập bài học hợp lệ vào thư viện SQLite.");
    } catch (err) {
      setStatusMsg(
        err instanceof Error ? err.message : "Không thể nhập JSON bài học."
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-overlay" role="dialog" aria-modal="true">
      <div className="modal-card">
        <div className="modal-header">
          <h2>Thư viện bài học & Nhập ngữ liệu Hermes</h2>
          <button type="button" className="modal-close" onClick={onClose}>
            ✕
          </button>
        </div>

        <div className="lesson-grid">
          {lessons.map((lesson) => (
            <button
              key={lesson.id}
              type="button"
              className={`lesson-card ${
                lesson.id === activeLessonId ? "selected" : ""
              }`}
              onClick={() => {
                onSelectLesson(lesson);
                onClose();
              }}
            >
              <span className="vn-badge vn-badge-level">{lesson.level}</span>
              <strong>{lesson.title}</strong>
              <p>{lesson.scenario_prompt}</p>
              <span className="lesson-meta">
                Nhân vật: {lesson.character_id} · Tối đa {lesson.max_turns} lượt
              </span>
            </button>
          ))}
        </div>

        <div className="hermes-import-box">
          <h3>Nhập JSON bài học từ Hermes Agent (≤ 2 MB, chặn trường lạ)</h3>
          <textarea
            rows={4}
            placeholder='{"id":"n4-cafe-01","title":"...","level":"N4",...}'
            value={rawJson}
            onChange={(e) => setRawJson(e.target.value)}
          />
          <div className="import-actions">
            <button
              type="button"
              className="primary-btn"
              disabled={busy}
              onClick={() => void handleImport()}
            >
              {busy ? "Đang xác thực..." : "Xác thực & Nhập bài học"}
            </button>
            {statusMsg ? <span className="import-status">{statusMsg}</span> : null}
          </div>
        </div>
      </div>
    </div>
  );
};
