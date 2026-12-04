import React, { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isTauriRuntime } from "../api/tauriBridge";
import type { PreflightReport } from "../types/izumi";

interface MicCalibrationModalProps {
  initialTailscaleHost: string;
  onRunMicTest: () => Promise<string>;
  onClose: () => void;
}

export const MicCalibrationModal: React.FC<MicCalibrationModalProps> = ({
  initialTailscaleHost,
  onRunMicTest,
  onClose,
}) => {
  const [host, setHost] = useState(initialTailscaleHost);
  const [apiKey, setApiKey] = useState("");
  const [tailscaleReport, setTailscaleReport] = useState<PreflightReport | null>(
    null
  );
  const [tailscaleErr, setTailscaleErr] = useState<string | null>(null);
  const [pinging, setPinging] = useState(false);

  const [testingMic, setTestingMic] = useState(false);
  const [micTranscript, setMicTranscript] = useState<string | null>(null);
  const [micErr, setMicErr] = useState<string | null>(null);

  const handleProbeTailscale = async () => {
    const trimmedHost = host.trim();
    if (!trimmedHost) {
      setTailscaleErr("Vui lòng nhập IP Tailscale (100.x.y.z) hoặc tên miền .ts.net");
      return;
    }
    setPinging(true);
    setTailscaleErr(null);
    try {
      if (!isTauriRuntime()) {
        setTailscaleReport({
          llm: { status: "healthy", latency_ms: 48 },
          whisper: { status: "healthy", latency_ms: 35 },
          aivis: { status: "healthy", latency_ms: 29 },
          gpu_conflicts: [],
          ready: true,
        });
      } else {
        const cleanedKey = apiKey.trim();
        const res = await invoke<PreflightReport>("probe_tailscale_endpoints", {
          tailscaleHost: trimmedHost,
          llmApiKey: cleanedKey.length > 0 ? cleanedKey : null,
        });
        setTailscaleReport(res);
      }
    } catch (err) {
      setTailscaleErr(
        err instanceof Error ? err.message : "Không thể kiểm tra Tailscale"
      );
      setTailscaleReport(null);
    } finally {
      setPinging(false);
    }
  };

  const handleTestMic = async () => {
    setTestingMic(true);
    setMicErr(null);
    try {
      const text = await onRunMicTest();
      setMicTranscript(text || "(Không nhận được tiếng nói — kiểm tra lại Mic Windows)");
    } catch (err) {
      setMicErr(
        err instanceof Error ? err.message : "Lỗi khi thu thử từ Micro vật lý"
      );
    } finally {
      setTestingMic(false);
    }
  };

  const fmtProbe = (p: PreflightReport["llm"]) =>
    p.status === "healthy" ? `OK (${p.latency_ms} ms)` : `Lỗi: ${p.reason}`;

  return (
    <div className="modal-overlay" role="dialog" aria-modal="true">
      <div className="modal-card">
        <div className="modal-header">
          <h2>Kiểm tra Micro Vật lý & Kết nối Lớp học (Tailscale)</h2>
          <button type="button" className="modal-close" onClick={onClose}>
            ✕
          </button>
        </div>

        <div className="summary-section">
          <h3>1. Kiểm thử Micro WASAPI → Whisper CUDA (:8090)</h3>
          <p className="coach-note">
            Gắn micro vật lý, bấm nút bên dưới và nói 1 câu tiếng Nhật ngắn (ví dụ:
            「お弁当をください」) để xác minh nhận diện âm thanh thật.
          </p>
          <button
            type="button"
            className="primary-btn"
            disabled={testingMic}
            onClick={() => void handleTestMic()}
          >
            {testingMic ? "Đang thu & gửi Whisper..." : "🎙 Chạy bài test Micro 2 giây"}
          </button>
          {micTranscript ? (
            <p className="import-status">Whisper nhận diện: {micTranscript}</p>
          ) : null}
          {micErr ? <p className="mistake-old">{micErr}</p> : null}
        </div>

        <div className="hermes-import-box">
          <h3>2. Đo độ trễ cụm GPU ở nhà qua Tailscale (100.x.y.z / .ts.net)</h3>
          <div className="import-actions">
            <input
              type="text"
              value={host}
              onChange={(e) => setHost(e.target.value)}
              placeholder="100.x.y.z hoặc may-nha.tailnet.ts.net"
              style={{ flex: 1, padding: "7px 10px", borderRadius: 8 }}
            />
            <input
              type="password"
              value={apiKey}
              onChange={(e) => setApiKey(e.target.value)}
              placeholder="LLM API key (nếu có)"
              style={{ width: 170, padding: "7px 10px", borderRadius: 8 }}
            />
            <button
              type="button"
              className="secondary-btn"
              disabled={pinging}
              onClick={() => void handleProbeTailscale()}
            >
              {pinging ? "Đang đo..." : "Đo Ping Tailscale"}
            </button>
          </div>
          {tailscaleErr ? <p className="mistake-old">{tailscaleErr}</p> : null}
          {tailscaleReport ? (
            <div className="mistake-row">
              <div>Bonsai 2.5 (:8080): {fmtProbe(tailscaleReport.llm)}</div>
              <div>Whisper CUDA (:8090): {fmtProbe(tailscaleReport.whisper)}</div>
              <div>AivisSpeech (:10101): {fmtProbe(tailscaleReport.aivis)}</div>
              <div className="mistake-new">
                Trạng thái tổng:{" "}
                {tailscaleReport.ready
                  ? "Sẵn sàng giảng dạy từ xa"
                  : "Chưa sẵn sàng — kiểm tra lại dịch vụ máy nhà"}
              </div>
            </div>
          ) : null}
        </div>

        <div className="modal-footer">
          <button type="button" className="secondary-btn" onClick={onClose}>
            Đóng
          </button>
        </div>
      </div>
    </div>
  );
};
