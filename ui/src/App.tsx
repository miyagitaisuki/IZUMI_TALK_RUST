import React, { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  createBackup,
  FALLBACK_SAMPLE_LESSONS,
  finishSessionSummary,
  getConnectionProfile,
  importLessonJson,
  isTauriRuntime,
  listLessons,
  runPreflight,
  setConnectionProfile,
  startPttRecording,
  startRoleplaySession,
  stopPttAndReply,
  submitTextTurn,
  triggerBargeIn,
} from "./api/tauriBridge";
import { CoachPanel } from "./components/CoachPanel";
import { LessonLibraryModal } from "./components/LessonLibraryModal";
import { MicCalibrationModal } from "./components/MicCalibrationModal";
import { ResourceHud } from "./components/ResourceHud";
import { SessionSummaryModal } from "./components/SessionSummaryModal";
import { VisualNovelStage } from "./components/VisualNovelStage";
import type {
  CallState,
  CoachFeedbackDto,
  CoachTip,
  ConnectionProfileDto,
  DialogueTurn,
  ExpressionCode,
  LessonRecord,
  PreflightReport,
  SessionSummaryReport,
  VnClauseEvent,
} from "./types/izumi";

const MIC_TEST_DURATION_MS = 2000;

const DEFAULT_COACH_TIP: CoachTip = {
  naturalnessNoteVi:
    "Khi gọi đồ ở Konbini, dùng 「〜をください」 hoặc 「〜をお願{ねが}いします」 sẽ tự nhiên và lịch sự.",
  suggestedReplyJp: "お弁当{べんとう}とコーヒーを一{ひと}つください。",
  suggestedReplyVi: "Cho tôi một hộp cơm và một ly cà phê.",
  matchedGrammar: ["〜をください"],
};

const SAMPLE_SUMMARY: SessionSummaryReport = {
  grammar_score: 66.7,
  completed_grammar: ["〜をください", "〜をお願いします"],
  missing_grammar: ["〜てもいいですか"],
  strengths_vi: ["Phản xạ chào hỏi nhanh, phát âm rõ từ khóa Konbini."],
  mistakes: [
    {
      user_said: "カードで払ういいですか",
      corrected_jp: "カードで払ってもいいですか",
      explanation_vi: "Cần chia động từ sang thể て (払って) trước もいいですか.",
    },
  ],
  next_step_vi:
    "Lượt sau hãy chủ động dùng mẫu 「〜てもいいですか」 khi hỏi thanh toán bằng thẻ.",
};

function openingTurnFor(lesson: LessonRecord): DialogueTurn {
  if (lesson.level === "N3") {
    return {
      id: "open-n3",
      speaker: "npc",
      speakerName: "HANA (Bác sĩ)",
      textJp:
        "こんにちは。今日{きょう}はどうされましたか？いつから症状{しょうじょう}が出{で}ましたか？",
      translationVi:
        "Xin chào. Hôm nay bạn thấy trong người thế nào? Triệu chứng bắt đầu từ khi nào?",
      expression: "E07",
      timestamp: "00:01",
    };
  }
  if (lesson.level === "Business") {
    return {
      id: "open-biz",
      speaker: "npc",
      speakerName: "FUMI (Trưởng phòng)",
      textJp:
        "お世話{せわ}になっております。サクラテックの文{ふみ}でございます。本日{ほんじつ}はどのようなご用件{ようけん}でしょうか。",
      translationVi:
        "Cảm ơn anh/chị đã luôn hỗ trợ. Tôi là Fumi bên Sakura Tech. Hôm nay anh/chị liên hệ về việc gì ạ?",
      expression: "E08",
      timestamp: "00:01",
    };
  }
  return {
    id: "open-n5",
    speaker: "npc",
    speakerName: "IZUMI (Konbini)",
    textJp:
      "いらっしゃいませ！お弁当{べんとう}は温{あたた}めますか？レジ袋{ぶくろ}はご利用{りよう}ですか？",
    translationVi:
      "Chào mừng quý khách! Bạn có muốn hâm nóng cơm hộp không? Bạn có cần túi ni-lông không?",
    expression: "E02",
    timestamp: "00:01",
  };
}

export const App: React.FC = () => {
  const [lessons, setLessons] = useState<LessonRecord[]>(FALLBACK_SAMPLE_LESSONS);
  const [activeLesson, setActiveLesson] = useState<LessonRecord>(
    FALLBACK_SAMPLE_LESSONS[0]
  );
  const [profile, setProfile] = useState<ConnectionProfileDto | null>(null);
  const [tailscaleHost, setTailscaleHost] = useState("100.100.10.5");
  const [preflight, setPreflight] = useState<PreflightReport | null>(null);
  const [callState, setCallState] = useState<CallState>("waiting_user");
  const [expression, setExpression] = useState<ExpressionCode>("E02");
  const [showFurigana, setShowFurigana] = useState(true);
  const [showTranslation, setShowTranslation] = useState(true);
  const [history, setHistory] = useState<DialogueTurn[]>(() => [
    openingTurnFor(FALLBACK_SAMPLE_LESSONS[0]),
  ]);
  const [coachTip, setCoachTip] = useState<CoachTip>(DEFAULT_COACH_TIP);
  const [summaryReport, setSummaryReport] =
    useState<SessionSummaryReport>(SAMPLE_SUMMARY);
  const [showLibrary, setShowLibrary] = useState(false);
  const [showSummary, setShowSummary] = useState(false);
  const [showMicCalibration, setShowMicCalibration] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const activeLessonRef = useRef<LessonRecord>(activeLesson);
  const expressionRef = useRef<ExpressionCode>(expression);
  const streamingNpcTurnIdRef = useRef<string | null>(null);

  useEffect(() => {
    activeLessonRef.current = activeLesson;
  }, [activeLesson]);

  useEffect(() => {
    expressionRef.current = expression;
  }, [expression]);

  const notify = useCallback((msg: string) => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    setToast(msg);
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 3500);
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    const boot = async () => {
      try {
        const [prof, pf, rows] = await Promise.all([
          getConnectionProfile(),
          runPreflight(),
          listLessons(),
        ]);
        setProfile(prof);
        setPreflight(pf);
        if (rows.length > 0) {
          setLessons(rows);
          setActiveLesson(rows[0]);
          const open = openingTurnFor(rows[0]);
          setHistory([open]);
          setExpression(open.expression ?? "E02");
          const next = await startRoleplaySession(rows[0].id);
          setCallState(next);
        } else {
          const next = await startRoleplaySession();
          setCallState(next);
        }
      } catch (err) {
        notify(err instanceof Error ? err.message : "Lỗi khởi động phiên");
      }
    };
    void boot();
  }, [notify]);

  useEffect(() => {
    if (!isTauriRuntime()) {
      return;
    }
    let unlistenClause: (() => void) | undefined;
    let unlistenCoach: (() => void) | undefined;

    const attach = async () => {
      unlistenClause = await listen<VnClauseEvent>("vn:clause", (event) => {
        const ev = event.payload;
        if (ev.kind === "state" && ev.call_state) {
          setCallState(ev.call_state);
          return;
        }
        if (ev.kind === "expression" && ev.expression) {
          setExpression(ev.expression);
          return;
        }
        if (ev.kind === "user_transcript" && ev.text) {
          streamingNpcTurnIdRef.current = null;
          const userTurn: DialogueTurn = {
            id: `user-${Date.now()}`,
            speaker: "user",
            speakerName: "BẠN",
            textJp: ev.text,
            timestamp: new Date().toLocaleTimeString("vi-VN", {
              hour: "2-digit",
              minute: "2-digit",
            }),
          };
          setHistory((prev) => [...prev, userTurn]);
          return;
        }
        if (ev.kind === "npc_clause" && ev.text) {
          const clauseText = ev.text;
          const currentLesson = activeLessonRef.current;
          const npcLabel =
            currentLesson.character_id === "hana"
              ? "HANA (Bác sĩ)"
              : currentLesson.character_id === "fumi"
                ? "FUMI (Trưởng phòng)"
                : "IZUMI (Konbini)";
          setHistory((prev) => {
            const activeId = streamingNpcTurnIdRef.current;
            if (activeId) {
              return prev.map((turn) =>
                turn.id === activeId
                  ? { ...turn, textJp: `${turn.textJp} ${clauseText}`.trim() }
                  : turn
              );
            }
            const nextId = `npc-${Date.now()}`;
            streamingNpcTurnIdRef.current = nextId;
            return [
              ...prev,
              {
                id: nextId,
                speaker: "npc",
                speakerName: npcLabel,
                textJp: clauseText,
                expression: expressionRef.current,
                timestamp: new Date().toLocaleTimeString("vi-VN", {
                  hour: "2-digit",
                  minute: "2-digit",
                }),
              },
            ];
          });
          return;
        }
        if (ev.kind === "metrics" && ev.total_ttfa_ms !== null && ev.total_ttfa_ms !== undefined) {
          streamingNpcTurnIdRef.current = null;
          notify(
            `TTFA: ${ev.total_ttfa_ms} ms (ASR ${ev.asr_ms ?? 0} ms · LLM ${ev.llm_ttft_ms ?? 0} ms)`
          );
        }
      });

      unlistenCoach = await listen<CoachFeedbackDto>("vn:coach", (event) => {
        const fb = event.payload;
        const firstReply = fb.suggested_replies[0];
        setCoachTip((prev) => ({
          naturalnessNoteVi:
            fb.explanation_vi ||
            fb.natural_expr_jp ||
            prev.naturalnessNoteVi,
          suggestedReplyJp:
            firstReply?.furigana_html || firstReply?.jp || prev.suggestedReplyJp,
          suggestedReplyVi: firstReply?.vi || prev.suggestedReplyVi,
          matchedGrammar:
            fb.grammar_hits.length > 0 ? fb.grammar_hits : prev.matchedGrammar,
        }));
      });
    };

    void attach();
    return () => {
      unlistenClause?.();
      unlistenCoach?.();
    };
  }, [notify]);

  const handlePressMic = useCallback(() => {
    streamingNpcTurnIdRef.current = null;
    if (!isTauriRuntime()) {
      void triggerBargeIn()
        .then((next) => setCallState(next))
        .catch(() => setCallState("recording"));
      return;
    }
    void startPttRecording()
      .then((next) => setCallState(next))
      .catch((err) => {
        notify(err instanceof Error ? err.message : String(err));
      });
  }, [notify]);

  const handleReleaseMic = useCallback(() => {
    if (callState !== "recording") {
      return;
    }
    if (!isTauriRuntime()) {
      setCallState("waiting_user");
      notify("Browser Preview: hãy chạy trong Tauri Desktop để thu âm WASAPI thật.");
      return;
    }
    setCallState("transcribing");
    void stopPttAndReply()
      .then((res) => {
        setCallState(res.next_state);
        if (res.empty_audio) {
          notify("Đoạn thu quá ngắn hoặc im lặng — hãy giữ Space và nói rõ hơn nhé.");
        }
      })
      .catch((err) => {
        setCallState("waiting_user");
        notify(err instanceof Error ? err.message : String(err));
      });
  }, [callState, notify]);

  const handleSubmitTextTurn = useCallback(
    (text: string) => {
      streamingNpcTurnIdRef.current = null;
      setCallState("streaming_reply");
      void submitTextTurn(text)
        .then((res) => {
          setCallState(res.next_state);
        })
        .catch((err) => {
          setCallState("waiting_user");
          notify(err instanceof Error ? err.message : String(err));
        });
    },
    [notify]
  );

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (e.code === "Space" && !e.repeat && tag !== "INPUT" && tag !== "TEXTAREA") {
        e.preventDefault();
        handlePressMic();
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (e.code === "Space" && tag !== "INPUT" && tag !== "TEXTAREA") {
        e.preventDefault();
        handleReleaseMic();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [handlePressMic, handleReleaseMic]);

  const handleSwitchProfile = async (kind: "local" | "remote_tailscale") => {
    try {
      const updated = await setConnectionProfile(
        kind,
        kind === "remote_tailscale" ? tailscaleHost : undefined
      );
      setProfile(updated);
      const pf = await runPreflight();
      setPreflight(pf);
      notify(
        kind === "local"
          ? "Đã chuyển về Local (127.0.0.1)"
          : `Đã chuyển sang Remote Tailscale (${tailscaleHost})`
      );
    } catch (err) {
      notify(err instanceof Error ? err.message : "Không thể đổi profile kết nối");
    }
  };

  const handleSelectLesson = (lesson: LessonRecord) => {
    streamingNpcTurnIdRef.current = null;
    setActiveLesson(lesson);
    const open = openingTurnFor(lesson);
    setHistory([open]);
    setExpression(open.expression ?? "E02");
    setCallState("waiting_user");
    void startRoleplaySession(lesson.id).catch((err) =>
      notify(err instanceof Error ? err.message : String(err))
    );
  };

  const handleOpenSummary = async () => {
    if (isTauriRuntime()) {
      try {
        const realReport = await finishSessionSummary();
        if (realReport) {
          setSummaryReport(realReport);
        }
      } catch (err) {
        notify(err instanceof Error ? err.message : String(err));
      }
    }
    setShowSummary(true);
  };

  const handleUseSuggestedReply = (jpText: string) => {
    const userTurn: DialogueTurn = {
      id: `user-${Date.now()}`,
      speaker: "user",
      speakerName: "BẠN",
      textJp: jpText,
      timestamp: new Date().toLocaleTimeString("vi-VN", {
        hour: "2-digit",
        minute: "2-digit",
      }),
    };
    setHistory((prev) => [...prev, userTurn]);
    setExpression("E03");
    notify("Đã ghi nhận câu mẫu vào nhật ký hội thoại.");
  };

  const handleBackup = async () => {
    try {
      const path = await createBackup();
      notify(`Sao lưu VACUUM INTO thành công: ${path}`);
    } catch (err) {
      notify(err instanceof Error ? err.message : "Sao lưu thất bại");
    }
  };

  const handleRunMicTest = useCallback(async (): Promise<string> => {
    if (!isTauriRuntime()) {
      return "(Browser Preview: không có Micro WASAPI — hãy chạy trong Tauri Desktop)";
    }
    try {
      await startPttRecording();
      await new Promise((resolve) => {
        window.setTimeout(resolve, MIC_TEST_DURATION_MS);
      });
      const res = await stopPttAndReply();
      return res.user_text;
    } catch (err) {
      return err instanceof Error ? err.message : String(err);
    }
  }, []);

  const activeTurn = history[history.length - 1] ?? null;

  return (
    <div className="app-shell">
      <header className="top-nav">
        <div className="brand-group">
          <span className="brand-logo">Izumi Talk</span>
          <span className="runtime-pill">
            {isTauriRuntime() ? "Tauri Desktop" : "Browser Preview"}
          </span>
        </div>

        <div className="preflight-strip">
          <span
            className={`dot-pill ${
              preflight?.llm.status === "healthy" ? "ok" : "err"
            }`}
          >
            Bonsai :8080
          </span>
          <span
            className={`dot-pill ${
              preflight?.whisper.status === "healthy" ? "ok" : "err"
            }`}
          >
            Whisper :8090
          </span>
          <span
            className={`dot-pill ${
              preflight?.aivis.status === "healthy" ? "ok" : "err"
            }`}
          >
            Aivis :10101
          </span>
        </div>

        <ResourceHud />

        <div className="nav-actions">
          <button
            type="button"
            className={`profile-btn ${
              profile?.active_profile === "local" ? "active" : ""
            }`}
            onClick={() => void handleSwitchProfile("local")}
          >
            Local
          </button>
          <div className="tailscale-inline">
            <input
              type="text"
              value={tailscaleHost}
              onChange={(e) => setTailscaleHost(e.target.value)}
              aria-label="Địa chỉ IP hoặc MagicDNS Tailscale"
              placeholder="100.x.y.z"
            />
            <button
              type="button"
              className={`profile-btn ${
                profile?.active_profile === "remote_tailscale" ? "active" : ""
              }`}
              onClick={() => void handleSwitchProfile("remote_tailscale")}
            >
              Tailscale
            </button>
          </div>
          <button
            type="button"
            className="secondary-btn"
            onClick={() => setShowMicCalibration(true)}
          >
            Mic & Tailscale
          </button>
          <button
            type="button"
            className="secondary-btn"
            onClick={() => setShowLibrary(true)}
          >
            Bài học ({lessons.length})
          </button>
          <button
            type="button"
            className="secondary-btn"
            onClick={() => void handleBackup()}
          >
            Backup DB
          </button>
          <button
            type="button"
            className="primary-btn"
            onClick={() => void handleOpenSummary()}
          >
            Tổng kết
          </button>
        </div>
      </header>

      <main className="main-workspace">
        <VisualNovelStage
          lesson={activeLesson}
          callState={callState}
          expression={expression}
          activeTurn={activeTurn}
          turnCount={history.length}
          showFurigana={showFurigana}
          showTranslation={showTranslation}
          onToggleFurigana={() => setShowFurigana((v) => !v)}
          onToggleTranslation={() => setShowTranslation((v) => !v)}
          onPressMic={handlePressMic}
          onReleaseMic={handleReleaseMic}
          onSubmitTextTurn={handleSubmitTextTurn}
          onSelectExpression={setExpression}
        />

        <CoachPanel
          lesson={activeLesson}
          completedMilestones={Math.min(history.length - 1, 3)}
          coachTip={coachTip}
          history={history}
          showFurigana={showFurigana}
          onUseSuggestedReply={handleUseSuggestedReply}
        />
      </main>

      {toast ? <div className="toast-banner">{toast}</div> : null}

      {showLibrary ? (
        <LessonLibraryModal
          lessons={lessons}
          activeLessonId={activeLesson.id}
          onSelectLesson={handleSelectLesson}
          onImportJson={async (raw) => {
            await importLessonJson(raw);
            const updated = await listLessons();
            setLessons(updated);
          }}
          onClose={() => setShowLibrary(false)}
        />
      ) : null}

      {showSummary ? (
        <SessionSummaryModal
          lessonTitle={activeLesson.title}
          report={summaryReport}
          onClose={() => setShowSummary(false)}
        />
      ) : null}

      {showMicCalibration ? (
        <MicCalibrationModal
          initialTailscaleHost={tailscaleHost}
          onRunMicTest={handleRunMicTest}
          onClose={() => setShowMicCalibration(false)}
        />
      ) : null}
    </div>
  );
};
