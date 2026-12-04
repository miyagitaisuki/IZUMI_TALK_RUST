# IZUMI_TALK_RUST — Phase 1 Complete (Audio + Dual-Lane MVP Core)

Lõi Rust 2024 cho ứng dụng luyện giao tiếp tiếng Nhật cục bộ **Izumi Talk** (Windows 11 — RTX 5060 Ti 16 GB VRAM — 16 GB RAM DDR4), hỗ trợ chuyển nhanh 2 profile kết nối **Local (`127.0.0.1`)** và **Remote Tailscale (`100.64.0.0/10` / `.ts.net`)**.

## Kiểm chứng cục bộ (11 CI Quality Gates)

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo nextest run --all-features
cargo deny check
cargo audit
cargo machete
```

## Vận hành On-Demand (Windows 11)

```powershell
# Chế độ ở nhà (Local 127.0.0.1)
.\scripts\start-izumi-talk-stack.ps1 -Mode Local

# Chế độ lên lớp (bind chặt IP Tailscale 100.x.y.z, cấm 0.0.0.0)
.\scripts\start-izumi-talk-stack.ps1 -Mode Tailscale

# Tắt sạch trả 16 GB VRAM trước khi chạy ComfyUI / Blender / 4_build.py
.\scripts\stop-izumi-talk-stack.ps1 -IncludeAivis
```

## Lịch sử thay đổi
- `2026-12-04` — Tích hợp & kiểm chứng Phase 1 Complete trên Windows 11: đồng bộ `Cargo.lock`, sửa từ khóa Rust 2024 `gen` trong `src/audio/playback.rs`, bổ sung feature `macros` cho `sqlx`, sửa logic soft-split trong `src/llm/segmenter.rs`, giữ bản vá `deny.toml` / `.github/workflows/ci.yml`, rút gọn `bonsai_client.rs` & `segmenter.rs` <= 500 LOC (43 unit tests + 41 doctests PASS).
- `2026-12-04` — Phase 1 Complete (`v0.3.0`): hoàn thiện lớp Audio Rust gồm `src/audio/capture.rs` (`cpal 0.15` WASAPI non-blocking RT callback, pre-roll 300ms, RMS silence gate, cap 60s ~1.92 MB, WAV in-memory) và `src/audio/playback.rs` (`rodio 0.20` WAV-only, luồng OS riêng cho WASAPI `!Send`, barge-in < 20ms bằng `AtomicU64` generation + `sink.clear()`).
- `2026-12-04` — Phase 1 Đợt 2: thêm `src/conversation/state_machine.rs` (máy trạng thái thuần mục tiêu >= 95% coverage) và `src/conversation/engine.rs` (điều phối Dual-Lane `Whisper -> Bonsai SSE || AivisSpeech` không cần `tokio::spawn` mồ côi, cửa sổ trượt 8 lượt cho context 8K).
- `2026-12-04` — Phase 1 Đợt 1.1: bổ sung `src/llm/sanitizer.rs` (phòng thủ prompt injection JP/VI/EN + hậu kiểm Luật cứng #15 đạt >= 70% tiếng Nhật) và `src/llm/bonsai_client.rs` (SSE streaming ctx 8K, hủy tức thì bằng `CancellationToken`, Circuit Breaker và fallback tiếng Nhật tự nhiên).
- `2026-12-04` — Phase 1 Đợt 1 (`v0.2.0`): thêm `src/resilience.rs` (Circuit Breaker), `src/llm/segmenter.rs` (cắt mệnh đề tiếng Nhật an toàn UTF-8, lọc `<think>`, bóc `[E01-E10]`, xóa markdown/emoji), `src/tts/aivis_client.rs` (`:10101` 2 bước + fallback Text-Only), `src/stt/whisper_client.rs` (`lang=auto`, `initial_prompt`, lọc noise Whisper) và đồng bộ bản vá `--db` cho `cargo audit` trong `ci.yml`.
- `2026-12-04` — Bản `v2.5`: siết thêm 4 lint chống lỗi AI (`missing_docs`, `indexing_slicing`, `await_holding_lock`, `large_futures`), bổ sung kiểm tra `<= 500 LOC` + cấm `std::thread::sleep` trong Gate 10, thêm Gate 11 `gitleaks` (`.gitleaks.toml`) và hoàn thiện doc comments 100% public API.
- `2026-12-04` — Bản `v2.3` (Chốt 100% Phase 0): thêm `src/gpu/lifecycle.rs` (Preflight health-check đồng thời 3 dịch vụ + quét xung đột GPU `ComfyUI`/`Blender`/`4_build.py`) và cặp script `scripts/start-izumi-talk-stack.ps1` + `scripts/stop-izumi-talk-stack.ps1` hỗ trợ cả Local và Tailscale.
- `2026-12-04` — Bản `v2.2`: thêm `src/config.rs` hỗ trợ 2 profile kết nối (`Local` và `RemoteTailscale`).
- `2026-12-04` — Bản `v2.1`: khóa `effective_max_conns = 1` cho SQLite `:memory:` theo QC Vòng 2 `@con-do`.
