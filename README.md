# IZUMI_TALK_RUST — Tauri v2 + React Visual Novel Shell (`v0.8.0`)

Ứng dụng luyện giao tiếp tiếng Nhật cục bộ **Izumi Talk** (Windows 11 — RTX 5060 Ti 16 GB VRAM — 16 GB RAM DDR4), kết hợp lõi **Rust 2024 (`izumi-talk-core`)**, vỏ desktop **Tauri v2 (`src-tauri/`)** và giao diện **React Visual Novel (`ui/`)**, hỗ trợ chuyển nhanh 2 profile kết nối **Local (`127.0.0.1`)** và **Remote Tailscale (`100.64.0.0/10` / `.ts.net`)**.

## Chạy nhanh giao diện & kiểm chứng cục bộ

```powershell
# 1) Kiểm chứng lõi Rust 2024 (11 CI Quality Gates)
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo nextest run --all-features
cargo deny check
cargo audit
cargo machete

# 2) Xem trước nhanh UI Visual Novel trên trình duyệt (có mock fallback)
npm --prefix ui install
npm --prefix ui run build
npm --prefix ui run dev

# 3) Kiểm tra vỏ Desktop Tauri v2 nối thẳng lõi Rust
cargo check --manifest-path src-tauri/Cargo.toml
```

## Vận hành cụm GPU On-Demand (Windows 11)

```powershell
# Chế độ ở nhà (Local 127.0.0.1)
.\scripts\start-izumi-talk-stack.ps1 -Mode Local

# Chế độ lên lớp (bind chặt IP Tailscale 100.x.y.z, cấm 0.0.0.0)
.\scripts\start-izumi-talk-stack.ps1 -Mode Tailscale

# Tắt sạch trả 16 GB VRAM trước khi chạy ComfyUI / Blender / 4_build.py
.\scripts\stop-izumi-talk-stack.ps1 -IncludeAivis
```

> Ghi chú: các mục changelog cũ nhắc "7/8 gate" là số gate tại thời điểm đó; hiện CI chạy đủ 11 gate. Phiên bản thống nhất `0.8.0` ở `Cargo.toml`, `src-tauri/Cargo.toml`, `tauri.conf.json`, `ui/package.json`.

## Lịch sử thay đổi
- `2026-12-05` — Vệ sinh repo: thống nhất phiên bản `0.8.0` ở mọi manifest, bỏ `Cargo.lock` khỏi `.gitignore` và commit `Cargo.lock` (lõi + `src-tauri`) để build lặp lại được.
- `2026-12-05` — Áp dụng `v0.8.0 async-coach-opt-pack`: tách Async Coach (`CoachClient::analyze_turn`) sang tác vụ nền (`spawn_async_coach_task`) sau khi nhả khóa `session`, trả `StopPttResult` ngay lập tức cho React UI để không chặn lượt Barge-In kế tiếp; `ActiveSession` giữ `Arc<CoachClient>` dùng chung (tái sử dụng `reqwest::Client` Keep-Alive pool) + `Arc<StdMutex<CoachSessionNotes>>` + `CancellationToken` để hủy Coach nền khi đổi bài học/kết thúc phiên; pre-warm AivisSpeech bằng `AivisClient::health_check()` (`GET /version`) khi mở bài học để giảm độ trễ Lượt 1. Chạy đủ 8 gate kiểm chứng PASS (0 warning, 0 fail).
- `2026-12-05` — Áp dụng `v0.7.2 aoi-polish-pack` (theo 6 góp ý QC của Aoi): thêm `[dev-dependencies] tokio = { features = ["macros", "rt"] }` cho `src-tauri` (độc lập feature unification), `DiagnosticsState` trả `AppResult` (bỏ `std::io::Error::other`), hủy Watchdog + event emitter sạch khi `RunEvent::Exit`, `ResourceHud` lắng nghe event `resource:snapshot` thay cho polling 2s, cache 10s cho `probe_tailscale_endpoints` và tách hằng số `MIC_TEST_DURATION_MS` trong `ui/src/App.tsx`. Chạy đủ 8 gate kiểm chứng PASS (0 warning, 0 fail).
- `2026-12-04` — Ghép `v0.7.1 classroom-readiness-pack`: thêm `src-tauri/src/diagnostics.rs` (watchdog GPU/RAM + IPC `get_resource_snapshot`, `probe_tailscale_endpoints`), khởi động qua `DiagnosticsState::start_in_tauri_setup()` trong Tauri `.setup(...)`; kết nối `ResourceHud` (VRAM/RAM realtime) và `MicCalibrationModal` (preflight Tailscale + test micro 2s) vào `ui/src/App.tsx` + `vn.css`. Cả 7 CI Quality Gates PASS (0 warning, 0 fail).
- `2026-12-04` — Kiểm chứng & dọn dẹp trước phát hành: chạy lại đủ 7 CI Quality Gates (`cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --all-features`, `cargo nextest run --all-features`, `src-tauri` test + clippy, `npm --prefix ui run build`) — tất cả PASS với **0 warning, 0 fail**; bổ sung script khởi động on-demand cho Aoi (`scripts/start-aoi-stack.ps1`, profile `1A`/`1B` cho Bonsai 2.5 27B @ 128K/256K trên RTX 5060 Ti) và thêm `secret.json` vào `.gitignore` để không lộ OAuth credentials.
- `2026-12-04` — Kiểm thử thực chiến & tinh chỉnh `v0.6.1` trên RTX 5060 Ti 16 GB: bổ sung `ConversationEngine::process_text_turn` + ô **"Gõ thoại thử (không cần Mic)"** trong React UI; sửa `reasoning_effort` (`"low"`) + `ttft_timeout_ms = 8000` + `--reasoning off` trong `start-izumi-talk-stack.ps1` cho Bonsai 2.5 27B. Kết quả đo thực tế bài `N5 Konbini`: **TTFA = `2,411 ms`** (Lượt 1) và **`1,497 ms`** (Lượt 2 có KV cache, LLM TTFT `373 ms`), **Barge-In `rodio` = `12 µs`**, **Luật cứng #15 = `100%` tiếng Nhật** khi nhập tiếng Việt, **VRAM đỉnh = `8,907 MiB / 16,311 MiB` (~8.70 GB < 14 GB)**, **RAM hệ thống = `14.57 / 15.9 GB`** (+~3.8 GB cho stack AI).
- `2026-12-04` — Tích hợp & nối dây End-to-End `v0.6.1` (Windows 11): auto-seed 3 bài học mẫu (`n5_konbini`, `n3_clinic`, `business_meeting`), nối dây `MicCaptureHandle` (`cpal` WASAPI) + `AudioPlaybackHandle` (`rodio` barge-in) + Dual-Lane `ConversationEngine` + SQLite `sessions_repo` + `summary.rs` trong `src-tauri/`, lắng nghe `vn:clause` & `vn:coach` trong `ui/src/App.tsx`, chép 10 sprite `E01.png`–`E10.png` vào `ui/public/sprites/izumi/`, bổ sung `AppError::Internal` + `sqlx/macros` + `segmenter.rs` soft-split (52 unit tests + 41 doctests + `src-tauri` clippy + `ui` build PASS).
- `2026-12-04` — Bản vá QC `@con-do` (`v0.6.1`): bổ sung bộ icon thật `src-tauri/icons/{32x32.png,128x128.png,icon.ico}` cho Windows resource build, xóa dependency thừa `serde_json` khỏi `src-tauri/Cargo.toml`, siết CSP `connect-src 'self'`, ghi log cảnh báo khi `prune_old_backups` lỗi; vá reset `spriteMissing` khi đổi nhân vật & chống kẹt nút thu âm (`onMouseLeave`) trong `VisualNovelStage.tsx`, render `<ruby>` furigana cho ghi chú Coach trong `CoachPanel.tsx`, quản lý toast timer bằng `useRef` trong `App.tsx` và chặn payload `> 2 MB` ở chế độ Browser Preview trong `tauriBridge.ts`.
- `2026-12-04` — Khung Desktop Tauri v2 + React Visual Novel (`v0.6.0`): bổ sung `src-tauri/` (8 lệnh IPC nối `izumi-talk-core`, `AppState`, CSP chặt & capability tối thiểu) và `ui/` (React 19 + TypeScript + Vite 6: sân khấu Visual Novel với 10 biểu cảm `E01–E10`, render `<ruby>` furigana an toàn, Push-to-Talk `Space` + Barge-In, bảng Async Coach, thư viện bài học + import JSON Hermes, màn hình tổng kết Markdown và chuyển nhanh Local ⇄ Tailscale).
- `2026-12-04` — Bản vá QC `@con-do` (`v0.5.1`): gỡ let-chain MSRV 1.85 trong `src/db/backup.rs`, bọc `fs` bằng `spawn_blocking`, ghi `VACUUM INTO` qua tệp tạm, dọn sidecar `-wal`/`-shm`; siết `validate_safe_asset_name`/`validate_safe_identifier`, thêm `import_hermes_lesson_from_file`.
- `2026-12-04` — Phase 3 & 4 Core (`v0.5.0`): bổ sung `src/bridge/hermes_ingress.rs`, `src/db/backup.rs` và 3 bài học mẫu (`assets/sample_lessons/{n5_konbini,n3_clinic,business_meeting}.json`).
- `2026-12-04` — Phase 2 & 3 Core (`v0.4.0`): bổ sung `src/conversation/coach.rs`, `src/conversation/summary.rs`, `src/db/lessons_repo.rs` và `src/db/sessions_repo.rs`.
- `2026-12-04` — Phase 1 Complete (`v0.3.0`): hoàn thiện `src/audio/{capture,playback}.rs`, `src/conversation/{state_machine,engine}.rs`, `src/llm/{segmenter,sanitizer,bonsai_client}.rs`, `src/tts/aivis_client.rs`, `src/stt/whisper_client.rs` và `src/resilience.rs`.
- `2026-12-04` — Phase 0 Foundation (`v2.5`): hoàn thiện `config.rs`, `error.rs`, `logging.rs`, `db/pool.rs`, `gpu/{watchdog,lifecycle}.rs`, `migrations/0001_init.sql`, 11 CI Quality Gates và script PowerShell on-demand.
