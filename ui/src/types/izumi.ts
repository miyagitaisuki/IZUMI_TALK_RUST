export type ConnectionProfileKind = "local" | "remote_tailscale";

export type ExpressionCode =
  | "E01"
  | "E02"
  | "E03"
  | "E04"
  | "E05"
  | "E06"
  | "E07"
  | "E08"
  | "E09"
  | "E10";

export type CallState =
  | "preflight_check"
  | "ready"
  | "waiting_user"
  | "recording"
  | "transcribing"
  | "streaming_reply"
  | "speaking"
  | "generating_summary"
  | "completed";

export interface EndpointConfig {
  llm_base_url: string;
  whisper_base_url: string;
  aivis_base_url: string;
  llm_api_key: string | null;
}

export interface ConnectionProfileDto {
  active_profile: ConnectionProfileKind;
  endpoints: EndpointConfig;
}

export type ServiceProbeStatus =
  | { status: "healthy"; latency_ms: number }
  | { status: "unhealthy"; reason: string };

export interface PreflightReport {
  llm: ServiceProbeStatus;
  whisper: ServiceProbeStatus;
  aivis: ServiceProbeStatus;
  gpu_conflicts: string[];
  ready: boolean;
}

export interface LessonRecord {
  id: string;
  title: string;
  level: string;
  scenario_prompt: string;
  character_id: string;
  aivis_speaker_id: number;
  background_asset: string;
  target_grammar_json: string;
  target_vocab_json: string;
  milestones_json: string;
  max_turns: number;
}

export interface DialogueTurn {
  id: string;
  speaker: "npc" | "user";
  speakerName: string;
  textJp: string;
  translationVi?: string;
  expression?: ExpressionCode;
  timestamp: string;
}

export interface CoachTip {
  naturalnessNoteVi: string;
  suggestedReplyJp: string;
  suggestedReplyVi: string;
  matchedGrammar: string[];
}

export interface MistakeItem {
  user_said: string;
  corrected_jp: string;
  explanation_vi: string;
}

export interface SessionSummaryReport {
  grammar_score: number;
  completed_grammar: string[];
  missing_grammar: string[];
  strengths_vi: string[];
  mistakes: MistakeItem[];
  next_step_vi: string;
}

export interface VnClauseEvent {
  kind: "state" | "user_transcript" | "expression" | "npc_clause" | "metrics";
  call_state?: CallState | null;
  text?: string | null;
  expression?: ExpressionCode | null;
  detected_lang?: string | null;
  asr_ms?: number | null;
  llm_ttft_ms?: number | null;
  first_tts_ms?: number | null;
  total_ttfa_ms?: number | null;
  used_fallback?: boolean | null;
}

export interface SuggestedReplyDto {
  jp: string;
  furigana_html: string;
  vi: string;
}

export interface CoachFeedbackDto {
  grammar_hits: string[];
  correction_jp?: string | null;
  explanation_vi?: string | null;
  natural_expr_jp?: string | null;
  suggested_replies: SuggestedReplyDto[];
}

export interface StopPttResult {
  empty_audio: boolean;
  user_text: string;
  npc_text: string;
  expression: ExpressionCode;
  next_state: CallState;
  reached_end: boolean;
}

export interface ActiveClipState {
  layer: number;
  clip_name: string;
  priority: number;
}

export interface TalkFramePacket {
  timestamp_ms: number;
  mouth_open_y: number;
  mouth_form: number;
  expression: string;
  viseme: string;
  hand_pose: string;
  look_target: string;
  active_clips: ActiveClipState[];
  barge_in_active: boolean;
}

export interface AvatarModelInfo {
  character_id: string;
  model_path: string;
  file_bytes: number;
  canvas_width: number;
  canvas_height: number;
  active_models: number;
  webgl_state: string;
}

export type RigCharacterId = "izumi" | "hana" | "fumi" | "nagi";

export const EXPRESSION_META: Record<
  ExpressionCode,
  { labelVi: string; accent: string; emojiFallback: string }
> = {
  E01: { labelVi: "Tự nhiên", accent: "#60a5fa", emojiFallback: "🙂" },
  E02: { labelVi: "Mỉm cười", accent: "#34d399", emojiFallback: "😊" },
  E03: { labelVi: "Hào hứng", accent: "#fbbf24", emojiFallback: "😄" },
  E04: { labelVi: "Ngạc nhiên", accent: "#f472b6", emojiFallback: "😮" },
  E05: { labelVi: "Suy nghĩ", accent: "#a78bfa", emojiFallback: "🤔" },
  E06: { labelVi: "Bối rối", accent: "#fb923c", emojiFallback: "😅" },
  E07: { labelVi: "Cảm thông", accent: "#38bdf8", emojiFallback: "🥹" },
  E08: { labelVi: "Nghiêm túc", accent: "#94a3b8", emojiFallback: "🧐" },
  E09: { labelVi: "Động viên", accent: "#4ade80", emojiFallback: "✨" },
  E10: { labelVi: "Cúi chào", accent: "#f9a8d4", emojiFallback: "🙇‍♀️" },
};
