//! Chẩn đoán tài nguyên (VRAM/RAM Watchdog) và đo độ trễ kết nối Tailscale cho màn hình lớp học.
//!
//! Module độc lập (additive): chỉ cần gọi `tauri::async_runtime::block_on(async { DiagnosticsState::start() })`
//! trong `.setup(...)` (hoặc `DiagnosticsState::start_in_tauri_setup()`), `.manage(...)`,
//! và thêm 2 lệnh IPC vào `tauri::generate_handler![]` trong `src-tauri/src/lib.rs`.

use izumi_talk_core::config::{ConnectionProfileKind, EndpointConfig};
use izumi_talk_core::gpu::lifecycle::{PreflightReport, run_preflight_check};
use izumi_talk_core::gpu::watchdog::{ResourceSnapshot, WatchdogHandle, WatchdogThresholds};
use tauri::State;
use tracing::info;

/// Trạng thái giám sát tài nguyên VRAM/RAM chạy nền an toàn (có owner & cancellation).
pub struct DiagnosticsState {
    watchdog: WatchdogHandle,
}

impl DiagnosticsState {
    /// Khởi chạy `WatchdogHandle` (bắt buộc gọi bên trong Tokio runtime đang hoạt động).
    ///
    /// Nếu gọi từ `tauri::Builder::setup(...)` (đồng bộ), hãy dùng [`Self::start_in_tauri_setup`].
    pub fn start() -> Result<Self, String> {
        let watchdog =
            WatchdogHandle::spawn(WatchdogThresholds::default()).map_err(|e| e.to_string())?;
        Ok(Self { watchdog })
    }

    /// Khởi chạy an toàn từ hàm đồng bộ `tauri::Builder::setup(...)` thông qua `tauri::async_runtime::block_on`.
    pub fn start_in_tauri_setup() -> Result<Self, String> {
        tauri::async_runtime::block_on(async { Self::start() })
    }

    /// Trả về ảnh chụp VRAM/RAM mới nhất (không block, không cấp phát heap).
    #[must_use]
    pub fn latest_snapshot(&self) -> ResourceSnapshot {
        self.watchdog.latest()
    }
}

/// Lấy ảnh chụp VRAM (RTX 5060 Ti 16 GB) & RAM hệ thống (16 GB) theo thời gian thực cho Resource HUD.
#[tauri::command]
pub fn get_resource_snapshot(state: State<'_, DiagnosticsState>) -> ResourceSnapshot {
    state.latest_snapshot()
}

/// Đo độ trễ & xác thực 3 dịch vụ AI (`:8080`, `:8090`, `:10101`) qua địa chỉ Tailscale (`100.x.y.z` hoặc `.ts.net`).
#[tauri::command]
pub async fn probe_tailscale_endpoints(
    tailscale_host: String,
    llm_api_key: Option<String>,
) -> Result<PreflightReport, String> {
    let host = tailscale_host.trim();
    if host.is_empty() {
        return Err("Vui lòng nhập IP Tailscale (100.x.y.z) hoặc tên miền .ts.net".to_owned());
    }
    let cleaned_key = llm_api_key
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty());
    let endpoints = EndpointConfig::for_tailscale_host(host, cleaned_key);
    endpoints
        .validate_for(ConnectionProfileKind::RemoteTailscale)
        .map_err(|e| e.to_string())?;

    let report = run_preflight_check(ConnectionProfileKind::RemoteTailscale, &endpoints, 2_500)
        .await
        .map_err(|e| e.to_string())?;

    info!(host = %host, ready = report.ready, "Hoàn tất đo kiểm Preflight qua Tailscale");
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn probe_rejects_empty_and_non_tailscale_hosts() {
        assert!(probe_tailscale_endpoints("   ".to_owned(), None).await.is_err());
        assert!(probe_tailscale_endpoints("0.0.0.0".to_owned(), None).await.is_err());
        assert!(probe_tailscale_endpoints("8.8.8.8".to_owned(), None).await.is_err());
    }
}
