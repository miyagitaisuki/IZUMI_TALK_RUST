# IZUMI_TALK_RUST — Phase 0 (Foundation v2.5 — 11 CI Gates Hardened)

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
- `2026-12-04` — Bản `v2.5`: siết thêm 4 lint chống lỗi AI (`missing_docs`, `indexing_slicing`, `await_holding_lock`, `large_futures`), bổ sung kiểm tra `<= 500 LOC` + cấm `std::thread::sleep` trong Gate 10, thêm Gate 11 `gitleaks` (`.gitleaks.toml`) và hoàn thiện doc comments 100% public API.
- `2026-12-04` — Bản `v2.3` (Chốt 100% Phase 0): thêm `src/gpu/lifecycle.rs` (Preflight health-check đồng thời 3 dịch vụ + quét xung đột GPU `ComfyUI`/`Blender`/`4_build.py`) và cặp script `scripts/start-izumi-talk-stack.ps1` + `scripts/stop-izumi-talk-stack.ps1` hỗ trợ cả Local và Tailscale.
- `2026-12-04` — Bản `v2.2`: thêm `src/config.rs` hỗ trợ 2 profile kết nối (`Local` và `RemoteTailscale`).
- `2026-12-04` — Bản `v2.1`: khóa `effective_max_conns = 1` cho SQLite `:memory:` theo QC Vòng 2 `@con-do`.
