import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isTauriRuntime } from "../api/tauriBridge";

export type DegradationLevel = "Normal" | "Warning" | "Degraded";

export interface ResourceSnapshot {
  vram_used_mb: number;
  vram_total_mb: number;
  vram_pct: number;
  vram_probe_ok: boolean;
  ram_used_mb: number;
  ram_total_mb: number;
  ram_pct: number;
  level: DegradationLevel;
}

const PREVIEW_SNAPSHOT: ResourceSnapshot = {
  vram_used_mb: 8907,
  vram_total_mb: 16311,
  vram_pct: 54.6,
  vram_probe_ok: true,
  ram_used_mb: 11200,
  ram_total_mb: 16280,
  ram_pct: 68.8,
  level: "Normal",
};

const LOADING_SNAPSHOT: ResourceSnapshot = {
  vram_used_mb: 0,
  vram_total_mb: 0,
  vram_pct: 0,
  vram_probe_ok: false,
  ram_used_mb: 0,
  ram_total_mb: 0,
  ram_pct: 0,
  level: "Normal",
};

interface ResourceHudProps {
  pollMs?: number;
}

export const ResourceHud: React.FC<ResourceHudProps> = ({ pollMs = 2000 }) => {
  const inTauri = isTauriRuntime();
  const [snap, setSnap] = useState<ResourceSnapshot>(() =>
    inTauri ? LOADING_SNAPSHOT : PREVIEW_SNAPSHOT
  );

  useEffect(() => {
    if (!inTauri) {
      return;
    }
    let active = true;
    const poll = async () => {
      try {
        const next = await invoke<ResourceSnapshot>("get_resource_snapshot");
        if (active) {
          setSnap(next);
        }
      } catch {
        // Giữ nguyên ảnh chụp gần nhất nếu IPC tạm bận
      }
    };
    void poll();
    const timer = window.setInterval(() => {
      void poll();
    }, pollMs);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [inTauri, pollMs]);

  const hasVram = snap.vram_probe_ok && snap.vram_total_mb > 0;
  const hasRam = snap.ram_total_mb > 0;
  const vramText = hasVram
    ? `${(snap.vram_used_mb / 1024).toFixed(1)}/${(snap.vram_total_mb / 1024).toFixed(0)}G`
    : "Đang đo...";
  const ramText = hasRam
    ? `${(snap.ram_used_mb / 1024).toFixed(1)}/${(snap.ram_total_mb / 1024).toFixed(0)}G (${snap.ram_pct.toFixed(0)}%)`
    : "Đang đo...";

  const badgeClass =
    snap.level === "Degraded"
      ? "err"
      : snap.level === "Warning"
      ? "warn"
      : "ok";

  return (
    <div
      className="resource-hud"
      title={
        snap.level === "Normal"
          ? "VRAM & RAM trong ngưỡng an toàn"
          : "Cảnh báo: RAM/VRAM cao — nên đóng bớt tab trình duyệt hoặc ứng dụng nền trước khi gọi thoại"
      }
    >
      <span className={`dot-pill ${hasVram ? badgeClass : ""}`}>
        VRAM {vramText}
      </span>
      <span className={`dot-pill ${hasRam ? badgeClass : ""}`}>
        RAM {ramText}
      </span>
    </div>
  );
};
