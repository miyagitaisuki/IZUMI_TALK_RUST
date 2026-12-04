# 00 — Tổng hợp Học hỏi Mã nguồn mở cho Izumi Talk (`IZUMI_TALK_RUST`)

- **Repo đích:** `https://github.com/miyagitaisuki/IZUMI_TALK_RUST`  
- **Thư mục Drive:** `RUST_izumi Talk` / `00_THAM-KHAO_OSS`  
- **Nguyên tắc:** **Không fork trực tiếp** bất kỳ repo nào; chỉ rút tinh hoa kiến trúc, thuật toán và prompt sư phạm để viết lại sạch bằng **Rust 2024 \+ Tauri v2** tuân thủ 10 Rust Guardrails (zero `unwrap`/`expect`/`panic!`, zero `unsafe`, ≤ 500 LOC/module) trên máy **Windows 11 — RTX 5060 Ti 16 GB VRAM — 16 GB RAM**.

## Bảng ánh xạ bài học từ 4 Repo sang các Module của Izumi Talk

| Nguồn tham khảo | Tệp gốc đã phân tích | Bài học rút ra (Pattern cốt lõi) | Module đích trong `IZUMI_TALK_RUST` |
| :---- | :---- | :---- | :---- |
| [**yeshsanchez/Kaiwa**](https://github.com/yeshsanchez/Kaiwa) | `server/prompts.py`, `scenarios.py`, `jp.py`, `tts.py`, `stt.py` | Phân tầng `LEVEL_GUIDE` N5–N1, kỹ thuật **Recasting** (không giảng đạo), **STAY IN THE SCENE**, chống chào lặp/reaction giả tạo, regex lọc `[音楽]` từ Whisper, `_clean()` xóa markdown/emoji trước TTS AivisSpeech `:10101`. | `conversation/engine.rs`, `conversation/coach.rs`, `stt/whisper_client.rs`, `tts/aivis_client.rs` |
| [**animede/Realtime\_Narration\_Video**](https://github.com/animede/Realtime_Narration_Video) | `app/chunker.py`, `app/tts.py`, `app/llm.py` | Cắt mệnh đề tiếng Nhật chỉ tại `。！？!?` và dấu phẩy `、，,；;：:` khi `> 48` ký tự (**không cắt ngang từ**); gọi 2 bước `/audio_query` → chỉnh `speedScale` → `/synthesis` trên AivisSpeech `:10101`. | `llm/segmenter.rs`, `tts/aivis_client.rs` |
| [**blocksdevpro/boris-assistant**](https://github.com/blocksdevpro/boris-assistant) | `crates/boris-audio/src/{service,input,output,devices,resampler}.rs` | Nguyên tắc **Never block inside cpal callbacks** (`f32 convert + try_send` only); worker thread lo `rubato` resample 16 kHz \+ `sonora` AEC3 (lấy TTS làm far-end chống vang); control channel `pause`/`resume`/`Flush` bounded. | `audio/capture.rs`, `audio/playback.rs` |
| [**juninmd/mika**](https://github.com/juninmd/mika) | `modules/voice/auto_speak/stream_sentences.rs`, `expression_sync.rs`, `barge_in_recorder.rs` | `strip_reasoning_spans` loại sạch `<think>...</think>` trước khi gửi TTS; `PureExpressionSync` tách State Machine thuần \+ **debounce 800ms về `idle`** chống nhấp nháy sprite; `BargeInRecorder` giữ **pre-roll 300ms** `VecDeque<i16>` truyền đồng bộ không qua `broadcast`. | `llm/segmenter.rs`, `conversation/state_machine.rs`, `audio/capture.rs` |

## Lưu ý chuyển thể sang Rust Guardrails (Bắt buộc)

1. Trong `mika/stream_sentences.rs` bản gốc có dùng `.expect(...)` trên `LazyLock<Regex>` và `captures.get(0)`. Khi viết cho `IZUMI_TALK_RUST`, **cấm dùng `.expect()` trong business logic** (Rule 1): khởi tạo regex ở startup fail-fast hoặc trả `Result`, và xử lý `Option` bằng `if let Some(...)` / `let ... else`.  
2. Trên máy **16 GB RAM**, không nhúng thêm mô hình nặng thừa (như video diffusion LTX của `Realtime_Narration_Video` hay Live2D của `Open-LLM-VTuber`). Giữ tổng RAM app Izumi Talk \+ WebView2 **≤ 550 MB**.