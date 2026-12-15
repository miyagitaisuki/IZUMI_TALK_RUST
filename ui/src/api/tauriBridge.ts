import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AvatarModelInfo,
  CallState,
  ConnectionProfileDto,
  ConnectionProfileKind,
  LessonRecord,
  PreflightReport,
  SessionSummaryReport,
  StopPttResult,
  TalkFramePacket,
} from "../types/izumi";

const MAX_IMPORT_BYTES = 2 * 1024 * 1024;

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

export const FALLBACK_SAMPLE_LESSONS: LessonRecord[] = [
  {
    id: "minna-n5-konbini-01",
    title: "N5 — Mua đồ tại cửa hàng tiện lợi (Konbini)",
    level: "N5",
    scenario_prompt:
      "Nhân viên cửa hàng tiện lợi tại Tokyo hỏi hâm nóng cơm hộp, lấy túi và thanh toán.",
    character_id: "izumi",
    aivis_speaker_id: 888753760,
    background_asset: "bg_konbini.png",
    target_grammar_json: JSON.stringify([
      "〜をください",
      "〜をお願いします",
      "〜てもいいですか",
    ]),
    target_vocab_json: JSON.stringify([
      "お弁当",
      "コーヒー",
      "温めますか",
      "レジ袋",
      "カード",
      "お会計",
    ]),
    milestones_json: JSON.stringify([
      "Chào hỏi và gọi món (cơm hộp / cà phê)",
      "Trả lời câu hỏi hâm nóng và lấy túi",
      "Hỏi phương thức thanh toán bằng 〜てもいいですか",
      "Cảm ơn và kết thúc giao dịch",
    ]),
    max_turns: 14,
  },
  {
    id: "n3-clinic-visit-01",
    title: "N3 — Khám bệnh & mô tả triệu chứng tại phòng khám",
    level: "N3",
    scenario_prompt:
      "Bác sĩ phòng khám nội khoa hỏi triệu chứng, dị ứng thuốc và dặn cách uống thuốc.",
    character_id: "hana",
    aivis_speaker_id: 888753760,
    background_asset: "bg_clinic.png",
    target_grammar_json: JSON.stringify([
      "〜てしまいました",
      "〜たほうがいいです",
      "〜ようにしてください",
    ]),
    target_vocab_json: JSON.stringify([
      "熱",
      "のど",
      "咳",
      "アレルギー",
      "薬",
      "食後",
      "処方箋",
    ]),
    milestones_json: JSON.stringify([
      "Mô tả triệu chứng và thời điểm bắt đầu",
      "Trả lời về tiền sử dị ứng thuốc",
      "Xác nhận hướng dẫn uống thuốc sau ăn",
      "Cảm ơn bác sĩ và hẹn tái khám nếu chưa đỡ",
    ]),
    max_turns: 16,
  },
  {
    id: "business-meeting-schedule-01",
    title: "Thương mại — Xác nhận lịch họp & đề xuất phương án",
    level: "Business",
    scenario_prompt:
      "Trưởng phòng công ty Sakura Tech trao đổi qua điện thoại về tiến độ và dời lịch họp.",
    character_id: "fumi",
    aivis_speaker_id: 888753760,
    background_asset: "bg_office_meeting.png",
    target_grammar_json: JSON.stringify([
      "〜ております",
      "〜いただけますでしょうか",
      "〜の件でご連絡いたしました",
    ]),
    target_vocab_json: JSON.stringify([
      "お世話になっております",
      "進捗",
      "日程調整",
      "ご都合",
      "打ち合わせ",
    ]),
    milestones_json: JSON.stringify([
      "Chào hỏi mở đầu chuẩn điện thoại doanh nghiệp Nhật",
      "Báo cáo ngắn gọn tiến độ hiện tại bằng 〜ております",
      "Xin dời lịch họp lịch sự bằng 〜いただけますでしょうか",
      "Chốt lịch gửi tài liệu và chào kết thúc chuẩn mực",
    ]),
    max_turns: 18,
  },
];

let previewLessons: LessonRecord[] = [...FALLBACK_SAMPLE_LESSONS];
let previewProfile: ConnectionProfileDto = {
  active_profile: "local",
  endpoints: {
    llm_base_url: "http://127.0.0.1:8080/v1",
    whisper_base_url: "http://127.0.0.1:8090",
    aivis_base_url: "http://127.0.0.1:10101",
    llm_api_key: null,
  },
};

export async function getConnectionProfile(): Promise<ConnectionProfileDto> {
  if (!isTauriRuntime()) {
    return previewProfile;
  }
  return invoke<ConnectionProfileDto>("get_connection_profile");
}

export async function setConnectionProfile(
  profile: ConnectionProfileKind,
  tailscaleHost?: string,
  llmApiKey?: string
): Promise<ConnectionProfileDto> {
  if (!isTauriRuntime()) {
    const host = (tailscaleHost ?? "").trim();
    previewProfile =
      profile === "local"
        ? {
            active_profile: "local",
            endpoints: {
              llm_base_url: "http://127.0.0.1:8080/v1",
              whisper_base_url: "http://127.0.0.1:8090",
              aivis_base_url: "http://127.0.0.1:10101",
              llm_api_key: null,
            },
          }
        : {
            active_profile: "remote_tailscale",
            endpoints: {
              llm_base_url: `http://${host || "100.100.10.5"}:8080/v1`,
              whisper_base_url: `http://${host || "100.100.10.5"}:8090`,
              aivis_base_url: `http://${host || "100.100.10.5"}:10101`,
              llm_api_key: llmApiKey ?? null,
            },
          };
    return previewProfile;
  }
  return invoke<ConnectionProfileDto>("set_connection_profile", {
    profile,
    tailscaleHost: tailscaleHost ?? null,
    llmApiKey: llmApiKey ?? null,
  });
}

export async function runPreflight(): Promise<PreflightReport> {
  if (!isTauriRuntime()) {
    return {
      llm: { status: "healthy", latency_ms: 42 },
      whisper: { status: "healthy", latency_ms: 28 },
      aivis: { status: "healthy", latency_ms: 19 },
      gpu_conflicts: [],
      ready: true,
    };
  }
  return invoke<PreflightReport>("run_preflight");
}

export async function listLessons(): Promise<LessonRecord[]> {
  if (!isTauriRuntime()) {
    return previewLessons;
  }
  const rows = await invoke<LessonRecord[]>("list_lessons_cmd", {
    limit: 50,
    offset: 0,
  });
  return rows.length > 0 ? rows : FALLBACK_SAMPLE_LESSONS;
}

export async function importLessonJson(rawJson: string): Promise<string> {
  if (new TextEncoder().encode(rawJson).length > MAX_IMPORT_BYTES) {
    throw new Error("Payload JSON vượt quá giới hạn 2 MB.");
  }
  if (!isTauriRuntime()) {
    const parsed = JSON.parse(rawJson) as {
      id: string;
      title: string;
      level: string;
      scenario_prompt: string;
      character_id: string;
      aivis_speaker_id: number;
      background_asset: string;
      target_grammar: string[];
      target_vocab: string[];
      milestones: string[];
      max_turns: number;
    };
    const nextRecord: LessonRecord = {
      id: parsed.id,
      title: parsed.title,
      level: parsed.level,
      scenario_prompt: parsed.scenario_prompt,
      character_id: parsed.character_id,
      aivis_speaker_id: parsed.aivis_speaker_id,
      background_asset: parsed.background_asset,
      target_grammar_json: JSON.stringify(parsed.target_grammar ?? []),
      target_vocab_json: JSON.stringify(parsed.target_vocab ?? []),
      milestones_json: JSON.stringify(parsed.milestones ?? []),
      max_turns: parsed.max_turns,
    };
    previewLessons = [
      nextRecord,
      ...previewLessons.filter((item) => item.id !== nextRecord.id),
    ];
    return nextRecord.id;
  }
  return invoke<string>("import_lesson_json_cmd", { rawJson });
}

export async function startRoleplaySession(lessonId?: string): Promise<CallState> {
  if (!isTauriRuntime()) {
    return "waiting_user";
  }
  return invoke<CallState>("start_roleplay_session", {
    lessonId: lessonId ?? null,
  });
}

export async function triggerBargeIn(): Promise<CallState> {
  if (!isTauriRuntime()) {
    return "recording";
  }
  return invoke<CallState>("trigger_barge_in");
}

export async function startPttRecording(): Promise<CallState> {
  if (!isTauriRuntime()) {
    return "recording";
  }
  return invoke<CallState>("start_ptt_recording");
}

export async function stopPttAndReply(): Promise<StopPttResult> {
  if (!isTauriRuntime()) {
    return {
      empty_audio: true,
      user_text: "",
      npc_text: "",
      expression: "E01",
      next_state: "waiting_user",
      reached_end: false,
    };
  }
  return invoke<StopPttResult>("stop_ptt_and_reply");
}

export async function submitTextTurn(text: string): Promise<StopPttResult> {
  if (!isTauriRuntime()) {
    return {
      empty_audio: false,
      user_text: text,
      npc_text: "はい、わかりました。",
      expression: "E02",
      next_state: "waiting_user",
      reached_end: false,
    };
  }
  return invoke<StopPttResult>("submit_text_turn", { text });
}

export async function finishSessionSummary(): Promise<SessionSummaryReport | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<SessionSummaryReport>("finish_session_summary");
}

export async function createBackup(): Promise<string> {
  if (!isTauriRuntime()) {
    return "backups/izumi_talk_preview.db";
  }
  return invoke<string>("create_backup_cmd");
}

export async function startAvatarStream(
  onPacket: (packet: TalkFramePacket) => void,
  characterId?: string
): Promise<AvatarModelInfo | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const channel = new Channel<TalkFramePacket>();
  channel.onmessage = onPacket;
  return invoke<AvatarModelInfo | null>("start_avatar_stream", {
    channel,
    characterId: characterId ?? null,
  });
}

export async function switchAvatarCharacter(
  characterId: string
): Promise<AvatarModelInfo | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<AvatarModelInfo>("switch_avatar_character", { characterId });
}

export async function setAvatarExpression(code: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("set_avatar_expression", { code });
}

export async function notifyWebglContextState(
  lost: boolean
): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<string | null>("notify_webgl_context_state", { lost });
}

export async function getAvatarFrameRgba(
  width = 512,
  height = 512
): Promise<Uint8Array | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const buf = await invoke<ArrayBuffer>("get_avatar_frame", { width, height });
  return new Uint8Array(buf);
}
