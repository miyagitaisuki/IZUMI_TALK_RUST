//! Preflight Health-Check 3 dịch vụ AI cục bộ & Phát hiện xung đột GPU (Single GPU Owner).
//!
//! Trước khi bắt đầu phiên gọi thoại, xác minh:
//! 1. `llama-server` (Bonsai 2.5), `whisper-server` CUDA và `AivisSpeech (:10101)` đang phản hồi.
//! 2. Không có tiến trình GPU xung đột (`ComfyUI`, `Blender`, `4_build.py`, `izumi build`).

use std::borrow::Cow;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysinfo::{ProcessesToUpdate, System};
use tracing::{info, warn};

use crate::config::{ConnectionProfileKind, EndpointConfig};
use crate::error::{AppError, AppResult};

/// Danh sách chữ ký tiến trình GPU bị cấm chạy song song với Izumi Talk.
const CONFLICT_SIGNATURES: &[(&str, &str)] = &[
    ("comfyui", "ComfyUI"),
    ("blender", "Blender"),
    ("4_build.py", "Izumi Studio 4_build.py"),
    ("izumi.exe build", "Izumi Rust build pipeline"),
];

/// Trạng thái kiểm tra sức khỏe của từng dịch vụ HTTP cục bộ/Tailscale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ServiceProbeStatus {
    /// Dịch vụ phản hồi HTTP 2xx trong ngưỡng timeout.
    Healthy {
        /// Độ trễ phản hồi tính theo mili-giây.
        latency_ms: u64,
    },
    /// Dịch vụ không kết nối được hoặc trả mã lỗi.
    Unhealthy {
        /// Lý do lỗi chi tiết.
        reason: String,
    },
}

impl ServiceProbeStatus {
    /// Trả về `true` nếu dịch vụ phản hồi HTTP 2xx trong ngưỡng timeout.
    #[must_use]
    pub fn is_healthy(&self) -> bool {
        matches!(self, Self::Healthy { .. })
    }
}

/// Báo cáo tổng hợp Preflight trước khi mở nút Mic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    /// Trạng thái máy chủ `llama-server` (Bonsai 2.5).
    pub llm: ServiceProbeStatus,
    /// Trạng thái máy chủ Whisper CUDA.
    pub whisper: ServiceProbeStatus,
    /// Trạng thái AivisSpeech Engine (`:10101`).
    pub aivis: ServiceProbeStatus,
    /// Danh sách tiến trình GPU xung đột phát hiện trên máy cục bộ.
    pub gpu_conflicts: Vec<String>,
    /// `true` khi cả 3 dịch vụ khỏe mạnh và không có xung đột GPU.
    pub ready: bool,
}

/// Ghép URL health-check an toàn (tự động bỏ hậu tố `/v1` của OpenAI-compatible `llama-server`).
///
/// # Examples
/// ```
/// use izumi_talk_core::gpu::lifecycle::build_health_url;
///
/// assert_eq!(build_health_url("http://127.0.0.1:8080/v1", "/health"), "http://127.0.0.1:8080/health");
/// assert_eq!(build_health_url("http://100.100.10.5:10101/", "/version"), "http://100.100.10.5:10101/version");
/// ```
#[must_use]
pub fn build_health_url(base_url: &str, suffix: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let root = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
    format!("{root}{suffix}")
}

/// Phát hiện các tiến trình GPU xung đột từ danh sách chuỗi tên/command-line tiến trình.
///
/// Hàm thuần (pure function) để unit test deterministically không phụ thuộc OS.
///
/// # Examples
/// ```
/// use izumi_talk_core::gpu::lifecycle::detect_gpu_conflicts;
///
/// let found = detect_gpu_conflicts(&["python.exe main.py --comfyui", "chrome.exe"]);
/// assert_eq!(found, vec!["ComfyUI".to_owned()]);
/// ```
#[must_use]
pub fn detect_gpu_conflicts(process_lines: &[&str]) -> Vec<String> {
    let mut detected = Vec::new();
    for line in process_lines {
        let lower = line.to_ascii_lowercase();
        for &(needle, label) in CONFLICT_SIGNATURES {
            if lower.contains(needle) && !detected.iter().any(|existing| existing == label) {
                detected.push(label.to_owned());
            }
        }
    }
    detected
}

/// Quét tiến trình đang chạy trên máy cục bộ để tìm workload GPU xung đột.
#[must_use]
pub fn scan_local_gpu_conflicts() -> Vec<String> {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);

    let mut lines: Vec<String> = Vec::with_capacity(sys.processes().len());
    for proc_info in sys.processes().values() {
        let name = proc_info.name().to_string_lossy();
        let cmd_joined = proc_info
            .cmd()
            .iter()
            .map(|part| part.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        if cmd_joined.is_empty() {
            lines.push(name.into_owned());
        } else {
            lines.push(format!("{name} {cmd_joined}"));
        }
    }

    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    detect_gpu_conflicts(&refs)
}

/// Chạy kiểm tra Preflight đồng thời cho cả 3 dịch vụ (LLM, Whisper, AivisSpeech)
/// và quét xung đột GPU cục bộ (chỉ quét khi `profile == ConnectionProfileKind::Local`,
/// chạy trong `spawn_blocking` để không chặn Tokio async worker).
///
/// # Examples
/// ```no_run
/// use izumi_talk_core::config::{ConnectionProfileKind, EndpointConfig};
/// use izumi_talk_core::gpu::lifecycle::run_preflight_check;
///
/// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
/// let report = run_preflight_check(
///     ConnectionProfileKind::Local,
///     &EndpointConfig::local_default(),
///     1_500,
/// ).await?;
/// assert!(report.ready || !report.ready);
/// # Ok(())
/// # }
/// ```
pub async fn run_preflight_check(
    profile: ConnectionProfileKind,
    endpoints: &EndpointConfig,
    timeout_ms: u64,
) -> AppResult<PreflightReport> {
    if !(200..=10_000).contains(&timeout_ms) {
        return Err(AppError::invalid_input(
            "lifecycle.timeout_ms",
            format!("timeout_ms={timeout_ms} nằm ngoài phạm vi 200..=10000"),
            "Đặt timeout_ms từ 200ms đến 10000ms (mặc định 1500ms).",
        ));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
        .map_err(|err| AppError::ResourceMonitor {
            context: Cow::Borrowed("build preflight http client"),
            detail: err.to_string(),
            recovery_hint: "Kiểm tra cấu hình mạng cục bộ và TLS runtime.",
        })?;

    let llm_url = build_health_url(&endpoints.llm_base_url, "/health");
    let whisper_url = build_health_url(&endpoints.whisper_base_url, "/health");
    let aivis_url = build_health_url(&endpoints.aivis_base_url, "/version");

    let (llm, whisper, aivis) = tokio::join!(
        probe_http(&client, &llm_url, endpoints.llm_api_key.as_deref()),
        probe_http(&client, &whisper_url, None),
        probe_http(&client, &aivis_url, None),
    );

    let gpu_conflicts = if profile == ConnectionProfileKind::Local {
        tokio::task::spawn_blocking(scan_local_gpu_conflicts)
            .await
            .map_err(|err| AppError::ResourceMonitor {
                context: Cow::Borrowed("spawn_blocking scan_local_gpu_conflicts"),
                detail: err.to_string(),
                recovery_hint: "Thử chạy lại Preflight hoặc kiểm tra quyền đọc tiến trình Windows.",
            })?
    } else {
        Vec::new()
    };
    let ready =
        llm.is_healthy() && whisper.is_healthy() && aivis.is_healthy() && gpu_conflicts.is_empty();

    if ready {
        info!(llm_url = %llm_url, whisper_url = %whisper_url, aivis_url = %aivis_url, "Preflight PASSED: 3 dịch vụ sẵn sàng, 0 xung đột GPU");
    } else {
        warn!(
            llm_ok = llm.is_healthy(),
            whisper_ok = whisper.is_healthy(),
            aivis_ok = aivis.is_healthy(),
            conflicts = ?gpu_conflicts,
            "Preflight BLOCKED: thiếu dịch vụ hoặc phát hiện xung đột GPU"
        );
    }

    Ok(PreflightReport {
        llm,
        whisper,
        aivis,
        gpu_conflicts,
        ready,
    })
}

async fn probe_http(
    client: &reqwest::Client,
    url: &str,
    bearer_token: Option<&str>,
) -> ServiceProbeStatus {
    let started = Instant::now();
    let mut req = client.get(url);
    if let Some(token) = bearer_token {
        req = req.bearer_auth(token);
    }

    match req.send().await {
        Ok(resp) if resp.status().is_success() => ServiceProbeStatus::Healthy {
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        },
        Ok(resp) => ServiceProbeStatus::Unhealthy {
            reason: format!("HTTP {} tại {url}", resp.status().as_u16()),
        },
        Err(err) => ServiceProbeStatus::Unhealthy {
            reason: format!("Không kết nối được {url}: {err}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_health_url_strips_v1_and_trailing_slash() {
        assert_eq!(
            build_health_url("http://127.0.0.1:8080/v1", "/health"),
            "http://127.0.0.1:8080/health"
        );
        assert_eq!(
            build_health_url("http://100.100.10.5:8080/v1/", "/health"),
            "http://100.100.10.5:8080/health"
        );
        assert_eq!(
            build_health_url("http://127.0.0.1:10101/", "/version"),
            "http://127.0.0.1:10101/version"
        );
    }

    #[test]
    fn detect_gpu_conflicts_handles_empty_single_large_and_dedup() {
        // Rỗng
        assert!(detect_gpu_conflicts(&[]).is_empty());

        // Đơn lẻ + trùng lặp không lặp nhãn
        let found = detect_gpu_conflicts(&[
            "python.exe D:\\AI\\ComfyUI\\main.py",
            "python.exe comfyui_worker.py",
            "blender.exe --background",
            "python.exe apps\\opencut\\pipeline\\4_build.py",
        ]);
        assert_eq!(
            found,
            vec![
                "ComfyUI".to_owned(),
                "Blender".to_owned(),
                "Izumi Studio 4_build.py".to_owned()
            ]
        );

        // Đầu vào lớn 1000 tiến trình sạch
        let clean: Vec<&str> = vec!["svchost.exe"; 1_000];
        assert!(detect_gpu_conflicts(&clean).is_empty());
    }

    #[tokio::test]
    async fn run_preflight_rejects_invalid_timeout() {
        let res = run_preflight_check(
            ConnectionProfileKind::Local,
            &EndpointConfig::local_default(),
            50,
        )
        .await;
        assert!(matches!(res, Err(AppError::InvalidInput { .. })));
    }
}
