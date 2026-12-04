//! Bộ giám sát VRAM 16 GB & RAM 16 GB theo thời gian thực (GPU & Memory Guardrails).
//!
//! - Cảnh báo khi VRAM > 85%, RAM > 85%, hoặc `nvidia-smi` lỗi liên tiếp >= 3 chu kỳ.
//! - Kích hoạt `Degraded` khi VRAM > 90% (> 14.4 GB) hoặc RAM > 92% (> 14.7 GB).
//! - Trên Windows dùng cờ `CREATE_NO_WINDOW` (0x0800_0000) để không nhấp nháy cửa sổ console.

use std::borrow::Cow;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysinfo::System;
use tokio::process::Command;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::error::{AppError, AppResult};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Ngưỡng cảnh báo và suy giảm cho RTX 5060 Ti 16 GB + 16 GB RAM DDR4.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WatchdogThresholds {
    /// Ngưỡng % VRAM kích hoạt cảnh báo (mặc định 85%).
    pub vram_warn_pct: f32,
    /// Ngưỡng % VRAM kích hoạt Degradation Mode (mặc định 90%).
    pub vram_degrade_pct: f32,
    /// Ngưỡng % RAM hệ thống kích hoạt cảnh báo (mặc định 85%).
    pub ram_warn_pct: f32,
    /// Ngưỡng % RAM hệ thống kích hoạt Degradation Mode (mặc định 92%).
    pub ram_degrade_pct: f32,
    /// Chu kỳ lấy mẫu tài nguyên theo mili-giây (>= 250ms).
    pub poll_interval_ms: u64,
}

impl Default for WatchdogThresholds {
    fn default() -> Self {
        Self {
            vram_warn_pct: 85.0,
            vram_degrade_pct: 90.0,
            ram_warn_pct: 85.0,
            ram_degrade_pct: 92.0,
            poll_interval_ms: 1_000,
        }
    }
}

impl WatchdogThresholds {
    /// Xác thực toàn bộ ngưỡng % và chu kỳ polling (chống NaN hoặc ngưỡng đảo ngược).
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::gpu::watchdog::WatchdogThresholds;
    ///
    /// assert!(WatchdogThresholds::default().validate().is_ok());
    /// ```
    pub fn validate(&self) -> AppResult<()> {
        if self.poll_interval_ms < 250 {
            return Err(AppError::invalid_input(
                "watchdog.poll_interval_ms",
                format!("poll_interval_ms={} quá ngắn", self.poll_interval_ms),
                "Đặt poll_interval_ms >= 250ms (mặc định 1000ms) để tránh tốn CPU gọi nvidia-smi.",
            ));
        }
        validate_pct_pair("vram", self.vram_warn_pct, self.vram_degrade_pct)?;
        validate_pct_pair("ram", self.ram_warn_pct, self.ram_degrade_pct)?;
        Ok(())
    }
}

fn validate_pct_pair(name: &'static str, warn_pct: f32, degrade_pct: f32) -> AppResult<()> {
    let valid = warn_pct.is_finite()
        && degrade_pct.is_finite()
        && warn_pct > 0.0
        && warn_pct < degrade_pct
        && degrade_pct <= 100.0;
    if !valid {
        return Err(AppError::invalid_input(
            format!("watchdog.{name}_thresholds"),
            format!("Ngưỡng {name} không hợp lệ: warn={warn_pct}, degrade={degrade_pct}"),
            "Đảm bảo 0.0 < warn_pct < degrade_pct <= 100.0 và không chứa NaN/Inf.",
        ));
    }
    Ok(())
}

/// Mức độ vận hành hiện tại của hệ thống dựa trên VRAM và RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DegradationLevel {
    /// Tài nguyên trong ngưỡng an toàn.
    Normal,
    /// Vượt ngưỡng cảnh báo (85%) hoặc mất tín hiệu GPU >= 3 chu kỳ.
    Warning,
    /// Vượt ngưỡng nguy hiểm (VRAM > 90% hoặc RAM > 92%), giảm tải tính năng phụ.
    Degraded,
}

/// Ảnh chụp tài nguyên tại một thời điểm (Copy nhỏ gọn, không cấp phát heap).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ResourceSnapshot {
    /// Dung lượng VRAM đang sử dụng (MiB).
    pub vram_used_mb: u64,
    /// Tổng dung lượng VRAM khả dụng (MiB).
    pub vram_total_mb: u64,
    /// Tỷ lệ phần trăm VRAM đang sử dụng.
    pub vram_pct: f32,
    /// Trạng thái đọc `nvidia-smi` ở chu kỳ gần nhất.
    pub vram_probe_ok: bool,
    /// Dung lượng RAM hệ thống đang sử dụng (MiB).
    pub ram_used_mb: u64,
    /// Tổng dung lượng RAM hệ thống (MiB).
    pub ram_total_mb: u64,
    /// Tỷ lệ phần trăm RAM hệ thống đang sử dụng.
    pub ram_pct: f32,
    /// Mức suy giảm vận hành hiện tại.
    pub level: DegradationLevel,
}

impl Default for ResourceSnapshot {
    fn default() -> Self {
        Self {
            vram_used_mb: 0,
            vram_total_mb: 0,
            vram_pct: 0.0,
            vram_probe_ok: true,
            ram_used_mb: 0,
            ram_total_mb: 0,
            ram_pct: 0.0,
            level: DegradationLevel::Normal,
        }
    }
}

/// Tính phần trăm sử dụng an toàn và phân loại `DegradationLevel`.
///
/// Nếu `vram_probe_ok == false` và `consecutive_vram_errors >= 3`, nâng tối thiểu lên `Warning`
/// để UI không báo xanh giả khi `nvidia-smi` mất phản hồi.
///
/// # Examples
/// ```
/// use izumi_talk_core::gpu::watchdog::{evaluate_resources, DegradationLevel, WatchdogThresholds};
///
/// let snap = evaluate_resources(14_800, 16_384, true, 0, 9_000, 16_384, WatchdogThresholds::default());
/// assert_eq!(snap.level, DegradationLevel::Degraded);
/// ```
#[must_use]
pub fn evaluate_resources(
    vram_used_mb: u64,
    vram_total_mb: u64,
    vram_probe_ok: bool,
    consecutive_vram_errors: u32,
    ram_used_mb: u64,
    ram_total_mb: u64,
    thresholds: WatchdogThresholds,
) -> ResourceSnapshot {
    let vram_pct = calc_pct(vram_used_mb, vram_total_mb);
    let ram_pct = calc_pct(ram_used_mb, ram_total_mb);

    let level = if vram_pct > thresholds.vram_degrade_pct || ram_pct > thresholds.ram_degrade_pct {
        DegradationLevel::Degraded
    } else if vram_pct > thresholds.vram_warn_pct
        || ram_pct > thresholds.ram_warn_pct
        || (!vram_probe_ok && consecutive_vram_errors >= 3)
    {
        DegradationLevel::Warning
    } else {
        DegradationLevel::Normal
    };

    ResourceSnapshot {
        vram_used_mb,
        vram_total_mb,
        vram_pct,
        vram_probe_ok,
        ram_used_mb,
        ram_total_mb,
        ram_pct,
        level,
    }
}

/// Phân tích đầu ra CSV của `nvidia-smi --query-gpu=memory.used,memory.total --format=csv,noheader,nounits`.
///
/// # Examples
/// ```
/// use izumi_talk_core::gpu::watchdog::parse_nvidia_smi_csv;
///
/// let parsed = parse_nvidia_smi_csv("12288, 16384\n").ok();
/// assert_eq!(parsed, Some((12_288, 16_384)));
/// ```
pub fn parse_nvidia_smi_csv(stdout: &str) -> AppResult<(u64, u64)> {
    let first_line = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| AppError::ResourceMonitor {
            context: Cow::Borrowed("parse_nvidia_smi_csv"),
            detail: "Đầu ra nvidia-smi rỗng".to_owned(),
            recovery_hint: "Kiểm tra driver NVIDIA Blackwell (RTX 5060 Ti) và lệnh nvidia-smi trên PATH.",
        })?;

    let mut parts = first_line.split(',').map(str::trim);
    let used_str = parts.next().ok_or_else(|| AppError::ResourceMonitor {
        context: Cow::Borrowed("parse_nvidia_smi_csv.used"),
        detail: format!("Thiếu cột memory.used trong dòng: {first_line}"),
        recovery_hint: "Đảm bảo phiên bản nvidia-smi hỗ trợ cờ --query-gpu=memory.used,memory.total.",
    })?;
    let total_str = parts.next().ok_or_else(|| AppError::ResourceMonitor {
        context: Cow::Borrowed("parse_nvidia_smi_csv.total"),
        detail: format!("Thiếu cột memory.total trong dòng: {first_line}"),
        recovery_hint: "Đảm bảo phiên bản nvidia-smi hỗ trợ cờ --query-gpu=memory.used,memory.total.",
    })?;

    let used = used_str
        .parse::<u64>()
        .map_err(|_| AppError::ResourceMonitor {
            context: Cow::Borrowed("parse_nvidia_smi_csv.used"),
            detail: format!("Không phân tích được memory.used='{used_str}'"),
            recovery_hint: "Kiểm tra trạng thái GPU NVIDIA; có thể driver đang reset sau Sleep.",
        })?;
    let total = total_str
        .parse::<u64>()
        .map_err(|_| AppError::ResourceMonitor {
            context: Cow::Borrowed("parse_nvidia_smi_csv.total"),
            detail: format!("Không phân tích được memory.total='{total_str}'"),
            recovery_hint: "Kiểm tra trạng thái GPU NVIDIA; có thể driver đang reset sau Sleep.",
        })?;

    if total == 0 {
        return Err(AppError::ResourceMonitor {
            context: Cow::Borrowed("parse_nvidia_smi_csv.total"),
            detail: "memory.total bằng 0".to_owned(),
            recovery_hint: "Khởi động lại driver GPU hoặc kiểm tra thiết bị RTX 5060 Ti trong Device Manager.",
        });
    }

    Ok((used, total))
}

/// Owner của background watchdog task (Rule 4: có owner, cancel path và shutdown path).
pub struct WatchdogHandle {
    cancel: CancellationToken,
    rx: watch::Receiver<ResourceSnapshot>,
    task: JoinHandle<()>,
}

impl WatchdogHandle {
    /// Khởi chạy tác vụ giám sát VRAM + RAM định kỳ (async, không chặn UI thread).
    ///
    /// Lý do dùng `tokio::spawn`: Polling tài nguyên GPU/RAM cần chạy độc lập theo chu kỳ
    /// `poll_interval_ms` mà không chặn Tauri IPC hay audio pipeline.
    ///
    /// # Examples
    /// ```no_run
    /// use izumi_talk_core::gpu::watchdog::{WatchdogHandle, WatchdogThresholds};
    ///
    /// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
    /// let handle = WatchdogHandle::spawn(WatchdogThresholds::default())?;
    /// let _latest = handle.latest();
    /// handle.shutdown().await;
    /// # Ok(())
    /// # }
    /// ```
    pub fn spawn(thresholds: WatchdogThresholds) -> AppResult<Self> {
        thresholds.validate()?;

        let cancel = CancellationToken::new();
        // CLONE_REASON: Cần 1 bản handle CancellationToken để move vào background watchdog task.
        let child_cancel = cancel.clone();
        let (tx, rx) = watch::channel(ResourceSnapshot::default());

        let task = tokio::spawn(async move {
            let mut sys = System::new();
            let mut ticker =
                tokio::time::interval(Duration::from_millis(thresholds.poll_interval_ms));
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut consecutive_vram_errors: u32 = 0;
            info!(
                poll_ms = thresholds.poll_interval_ms,
                "VRAM/RAM Watchdog đã khởi động"
            );

            loop {
                tokio::select! {
                    () = child_cancel.cancelled() => {
                        info!("VRAM/RAM Watchdog nhận tín hiệu dừng và kết thúc sạch");
                        break;
                    }
                    _ = ticker.tick() => {
                        sys.refresh_memory();
                        let ram_used_mb = sys.used_memory() / (1024 * 1024);
                        let ram_total_mb = sys.total_memory() / (1024 * 1024);

                        let (vram_used_mb, vram_total_mb, vram_probe_ok) = match query_nvidia_smi().await {
                            Ok((u, t)) => {
                                consecutive_vram_errors = 0;
                                (u, t, true)
                            }
                            Err(err) => {
                                consecutive_vram_errors = consecutive_vram_errors.saturating_add(1);
                                warn!(
                                    error = %err,
                                    hint = err.recovery_hint(),
                                    consecutive_vram_errors,
                                    "Đọc nvidia-smi thất bại trong chu kỳ này"
                                );
                                (0, 0, false)
                            }
                        };

                        let snapshot = evaluate_resources(
                            vram_used_mb,
                            vram_total_mb,
                            vram_probe_ok,
                            consecutive_vram_errors,
                            ram_used_mb,
                            ram_total_mb,
                            thresholds,
                        );

                        match snapshot.level {
                            DegradationLevel::Normal => {}
                            DegradationLevel::Warning => {
                                warn!(
                                    vram_pct = snapshot.vram_pct,
                                    vram_probe_ok = snapshot.vram_probe_ok,
                                    ram_pct = snapshot.ram_pct,
                                    "Cảnh báo tài nguyên vượt 85% hoặc mất tín hiệu nvidia-smi"
                                );
                            }
                            DegradationLevel::Degraded => {
                                error!(
                                    vram_used_mb = snapshot.vram_used_mb,
                                    vram_pct = snapshot.vram_pct,
                                    ram_used_mb = snapshot.ram_used_mb,
                                    ram_pct = snapshot.ram_pct,
                                    "Kích hoạt Degradation Mode: vượt ngưỡng VRAM > 90% hoặc RAM > 92%"
                                );
                            }
                        }

                        let _ = tx.send(snapshot);
                    }
                }
            }
        });

        Ok(Self { cancel, rx, task })
    }

    /// Lấy bản chụp tài nguyên mới nhất (lock-free read từ `watch::Receiver`).
    #[must_use]
    pub fn latest(&self) -> ResourceSnapshot {
        *self.rx.borrow()
    }

    /// Trả về receiver mới để UI hoặc subsystem khác theo dõi thay đổi trạng thái.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<ResourceSnapshot> {
        // CLONE_REASON: watch::Receiver::clone là thao tác nhẹ (Arc refcount) để nhiều subsystem cùng đọc lock-free.
        self.rx.clone()
    }

    /// Hủy và chờ tác vụ watchdog dừng sạch trước khi thoát ứng dụng.
    pub async fn shutdown(self) {
        self.cancel.cancel();
        let _ = self.task.await;
    }
}

async fn query_nvidia_smi() -> AppResult<(u64, u64)> {
    let mut cmd = Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=memory.used,memory.total",
        "--format=csv,noheader,nounits",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = tokio::time::timeout(Duration::from_millis(800), cmd.output())
        .await
        .map_err(|_| AppError::ResourceMonitor {
            context: Cow::Borrowed("nvidia-smi timeout"),
            detail: "Lệnh nvidia-smi vượt quá 800ms".to_owned(),
            recovery_hint: "GPU đang bận nặng; kiểm tra tiến trình ComfyUI/Blender đang chạy song song.",
        })?
        .map_err(|source| AppError::Io {
            context: Cow::Borrowed("spawn nvidia-smi"),
            source,
            recovery_hint: "Đảm bảo NVIDIA driver đã cài đặt và nvidia-smi nằm trong PATH.",
        })?;

    if !output.status.success() {
        return Err(AppError::ResourceMonitor {
            context: Cow::Borrowed("nvidia-smi exit status"),
            detail: format!("nvidia-smi thoát với mã {:?}", output.status.code()),
            recovery_hint: "Kiểm tra trạng thái driver RTX 5060 Ti.",
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_nvidia_smi_csv(stdout.as_ref())
}

fn calc_pct(used: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    ((used as f64 / total as f64) * 100.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_validate_rejects_invalid_and_nan() {
        assert!(WatchdogThresholds::default().validate().is_ok());
        assert!(
            WatchdogThresholds {
                vram_warn_pct: 95.0,
                vram_degrade_pct: 90.0,
                ..WatchdogThresholds::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            WatchdogThresholds {
                ram_warn_pct: f32::NAN,
                ..WatchdogThresholds::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            WatchdogThresholds {
                poll_interval_ms: 100,
                ..WatchdogThresholds::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn parse_csv_empty_and_invalid_inputs() {
        assert!(parse_nvidia_smi_csv("").is_err());
        assert!(parse_nvidia_smi_csv("   \n\t  ").is_err());
        assert!(parse_nvidia_smi_csv("abc, 16384").is_err());
        assert!(parse_nvidia_smi_csv("1000, 0").is_err());
        assert!(parse_nvidia_smi_csv("only_one_column").is_err());
    }

    #[test]
    fn parse_csv_single_and_multi_gpu_large_input() {
        let single = parse_nvidia_smi_csv("12400, 16384\n");
        assert!(matches!(single, Ok((12_400, 16_384))));

        let mut large = String::from("10240, 16384\n");
        for _ in 0..500 {
            large.push_str("1024, 16384\n");
        }
        assert!(matches!(parse_nvidia_smi_csv(&large), Ok((10_240, 16_384))));
    }

    #[test]
    fn evaluate_resources_transitions_and_stale_probe() {
        let t = WatchdogThresholds::default();

        let normal = evaluate_resources(12_400, 16_384, true, 0, 9_500, 16_384, t);
        assert_eq!(normal.level, DegradationLevel::Normal);

        let warn_ram = evaluate_resources(10_000, 16_384, true, 0, 14_200, 16_384, t);
        assert_eq!(warn_ram.level, DegradationLevel::Warning);

        let stale_probe = evaluate_resources(0, 0, false, 3, 8_000, 16_384, t);
        assert_eq!(stale_probe.level, DegradationLevel::Warning);
        assert!(!stale_probe.vram_probe_ok);

        let deg_vram = evaluate_resources(15_000, 16_384, true, 0, 8_000, 16_384, t);
        assert_eq!(deg_vram.level, DegradationLevel::Degraded);

        let deg_ram = evaluate_resources(8_000, 16_384, true, 0, 15_200, 16_384, t);
        assert_eq!(deg_ram.level, DegradationLevel::Degraded);
    }

    #[tokio::test]
    async fn watchdog_spawn_and_clean_shutdown() -> Result<(), Box<dyn std::error::Error>> {
        let handle = WatchdogHandle::spawn(WatchdogThresholds::default())?;
        let _rx = handle.subscribe();
        handle.shutdown().await;
        Ok(())
    }
}
