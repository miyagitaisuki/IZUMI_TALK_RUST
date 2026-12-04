//! Chẩn đoán tài nguyên (VRAM/RAM Watchdog) và đo độ trễ kết nối Tailscale cho màn hình lớp học.
//!
//! Cải tiến `v0.7.2` theo góp ý QC của Aoi:
//! - Trả trực tiếp `AppResult<Self>` (không bọc qua `std::io::Error::other`).
//! - Hỗ trợ `shutdown()` sạch sẽ khi đóng ứng dụng (`RunEvent::Exit`).
//! - Đẩy sự kiện `resource:snapshot` sang Frontend qua `tauri::Emitter` thay cho polling 2s.
//! - Cache/debounce 10 giây cho `probe_tailscale_endpoints` để tránh spam HTTP khi bấm liên tiếp.

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use izumi_talk_core::config::{ConnectionProfileKind, EndpointConfig};
use izumi_talk_core::error::AppResult;
use izumi_talk_core::gpu::lifecycle::{PreflightReport, run_preflight_check};
use izumi_talk_core::gpu::watchdog::{ResourceSnapshot, WatchdogHandle, WatchdogThresholds};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::watch;
use tracing::{info, warn};

const TAILSCALE_PROBE_CACHE_TTL: Duration = Duration::from_secs(10);

static TAILSCALE_PROBE_CACHE: LazyLock<
    tokio::sync::Mutex<Option<(String, Instant, PreflightReport)>>,
> = LazyLock::new(|| tokio::sync::Mutex::new(None));

/// Trạng thái giám sát tài nguyên VRAM/RAM chạy nền an toàn (có owner, event push và shutdown).
pub struct DiagnosticsState {
    latest_rx: watch::Receiver<ResourceSnapshot>,
    watchdog: Mutex<Option<WatchdogHandle>>,
    emitter_task: Mutex<Option<JoinHandle<()>>>,
}

impl DiagnosticsState {
    /// Khởi chạy `WatchdogHandle` (bắt buộc gọi bên trong Tokio runtime đang hoạt động).
    ///
    /// Nếu gọi từ `tauri::Builder::setup(...)` (đồng bộ), hãy dùng [`Self::start_in_tauri_setup`].
    pub fn start() -> AppResult<Self> {
        let watchdog = WatchdogHandle::spawn(WatchdogThresholds::default())?;
        let latest_rx = watchdog.subscribe();
        Ok(Self {
            latest_rx,
            watchdog: Mutex::new(Some(watchdog)),
            emitter_task: Mutex::new(None),
        })
    }

    /// Khởi chạy an toàn từ hàm đồng bộ `tauri::Builder::setup(...)` thông qua `tauri::async_runtime::block_on`.
    pub fn start_in_tauri_setup() -> AppResult<Self> {
        tauri::async_runtime::block_on(async { Self::start() })
    }

    /// Trả về ảnh chụp VRAM/RAM mới nhất (lock-free, không cấp phát heap).
    #[must_use]
    pub fn latest_snapshot(&self) -> ResourceSnapshot {
        *self.latest_rx.borrow()
    }

    /// Khởi chạy tác vụ đẩy sự kiện `resource:snapshot` lên UI mỗi khi Watchdog có ảnh chụp mới.
    pub fn spawn_event_emitter(&self, app: AppHandle) {
        let mut rx = self.latest_rx.clone(); // CLONE_REASON: watch::Receiver::clone (Arc nhẹ) để lắng nghe thay đổi lock-free.
        let handle = tauri::async_runtime::spawn(async move {
            while rx.changed().await.is_ok() {
                let snap = *rx.borrow_and_update();
                if let Err(err) = app.emit("resource:snapshot", snap) {
                    warn!(error = %err, "Không thể phát sự kiện resource:snapshot tới UI");
                    break;
                }
            }
        });
        if let Ok(mut guard) = self.emitter_task.lock() {
            if let Some(prev) = guard.replace(handle) {
                prev.abort();
            }
        }
    }

    /// Dừng sạch Watchdog và tác vụ phát sự kiện khi thoát ứng dụng.
    pub async fn shutdown(&self) {
        let emitter_opt = self.emitter_task.lock().ok().and_then(|mut g| g.take());
        if let Some(emitter) = emitter_opt {
            emitter.abort();
        }
        let wd_opt = self.watchdog.lock().ok().and_then(|mut g| g.take());
        if let Some(wd) = wd_opt {
            wd.shutdown().await;
        }
    }
}

/// Lấy ảnh chụp VRAM (RTX 5060 Ti 16 GB) & RAM hệ thống (16 GB) gần nhất (dùng khi mới mở UI).
#[tauri::command]
pub fn get_resource_snapshot(state: State<'_, DiagnosticsState>) -> ResourceSnapshot {
    state.latest_snapshot()
}

/// Đo độ trễ & xác thực 3 dịch vụ AI (`:8080`, `:8090`, `:10101`) qua Tailscale (có cache 10 giây).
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

    let cache_key = format!("{host}:{}", endpoints.llm_api_key.is_some());
    {
        let cache = TAILSCALE_PROBE_CACHE.lock().await;
        if let Some((cached_key, cached_at, cached_report)) = cache.as_ref() {
            if cached_key == &cache_key && cached_at.elapsed() < TAILSCALE_PROBE_CACHE_TTL {
                return Ok(
                    // CLONE_REASON: Trả bản sao PreflightReport từ cache TTL 10s sau khi nhả khóa.
                    cached_report.clone(),
                );
            }
        }
    }

    let report = run_preflight_check(ConnectionProfileKind::RemoteTailscale, &endpoints, 2_500)
        .await
        .map_err(|e| e.to_string())?;

    {
        let mut cache = TAILSCALE_PROBE_CACHE.lock().await;
        *cache = Some((
            cache_key,
            Instant::now(),
            // CLONE_REASON: Lưu bản sao PreflightReport vào cache TTL 10s.
            report.clone(),
        ));
    }

    info!(host = %host, ready = report.ready, "Hoàn tất đo kiểm Preflight qua Tailscale");
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn probe_rejects_empty_and_non_tailscale_hosts() {
        assert!(
            probe_tailscale_endpoints("   ".to_owned(), None)
                .await
                .is_err()
        );
        assert!(
            probe_tailscale_endpoints("0.0.0.0".to_owned(), None)
                .await
                .is_err()
        );
        assert!(
            probe_tailscale_endpoints("8.8.8.8".to_owned(), None)
                .await
                .is_err()
        );
    }
}
