//! Cấu hình ứng dụng & 2 Profile kết nối (Local 127.0.0.1 và Remote Tailscale 100.x.y.z).
//!
//! Security Guardrail: Cấm tuyệt đối `0.0.0.0` hoặc IP Internet công cộng;
//! Remote profile chỉ chấp nhận dải Tailscale CGNAT (`100.64.0.0/10`) hoặc MagicDNS (`.ts.net`).

use std::borrow::Cow;
use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::db::pool::DbPoolConfig;
use crate::error::{AppError, AppResult};
use crate::gpu::watchdog::WatchdogThresholds;

/// Chế độ kết nối giữa ứng dụng Izumi Talk và cụm dịch vụ GPU AI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionProfileKind {
    /// Chạy tất cả trên cùng một máy trạm Windows (`127.0.0.1`).
    Local,
    /// Chạy UI + Mic/Loa trên laptop tại trường, gọi cụm GPU máy nhà qua Tailscale (`100.64.0.0/10`).
    RemoteTailscale,
}

/// Tập 3 endpoint cục bộ cho Whisper CUDA, Bonsai 2.5 (`llama-server`) và AivisSpeech.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointConfig {
    /// Base URL OpenAI-compatible của `llama-server` (Bonsai 2.5).
    pub llm_base_url: String,
    /// Base URL của máy chủ Whisper CUDA cục bộ/Tailscale.
    pub whisper_base_url: String,
    /// Base URL của AivisSpeech Engine (`:10101`).
    pub aivis_base_url: String,
    /// API key tùy chọn (`Authorization: Bearer <token>`) khi chạy qua Tailscale.
    pub llm_api_key: Option<String>,
}

impl EndpointConfig {
    /// Tạo bộ endpoint chuẩn chạy cục bộ trên `127.0.0.1`.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::config::EndpointConfig;
    ///
    /// let ep = EndpointConfig::local_default();
    /// assert_eq!(ep.aivis_base_url, "http://127.0.0.1:10101");
    /// ```
    #[must_use]
    pub fn local_default() -> Self {
        Self {
            llm_base_url: "http://127.0.0.1:8080/v1".to_owned(),
            whisper_base_url: "http://127.0.0.1:8090".to_owned(),
            aivis_base_url: "http://127.0.0.1:10101".to_owned(),
            llm_api_key: None,
        }
    }

    /// Tạo nhanh bộ endpoint trỏ vào máy trạm ở nhà qua IP/MagicDNS Tailscale.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::config::EndpointConfig;
    ///
    /// let ep = EndpointConfig::for_tailscale_host("100.100.10.5", Some("secret-token".to_owned()));
    /// assert_eq!(ep.llm_base_url, "http://100.100.10.5:8080/v1");
    /// ```
    #[must_use]
    pub fn for_tailscale_host(host: &str, llm_api_key: Option<String>) -> Self {
        let h = host.trim();
        Self {
            llm_base_url: format!("http://{h}:8080/v1"),
            whisper_base_url: format!("http://{h}:8090"),
            aivis_base_url: format!("http://{h}:10101"),
            llm_api_key,
        }
    }

    /// Kiểm tra hợp lệ toàn bộ 3 URL theo đúng ràng buộc bảo mật của `kind`.
    pub fn validate_for(&self, kind: ConnectionProfileKind) -> AppResult<()> {
        validate_endpoint_url("llm_base_url", &self.llm_base_url, kind)?;
        validate_endpoint_url("whisper_base_url", &self.whisper_base_url, kind)?;
        validate_endpoint_url("aivis_base_url", &self.aivis_base_url, kind)?;
        if self
            .llm_api_key
            .as_deref()
            .is_some_and(|key| key.trim().is_empty())
        {
            return Err(AppError::invalid_input(
                "config.llm_api_key",
                "llm_api_key được khai báo nhưng chỉ chứa khoảng trắng",
                "Đặt llm_api_key = None nếu không dùng xác thực, hoặc nhập chuỗi token hợp lệ.",
            ));
        }
        Ok(())
    }
}

/// Cấu hình tổng thể của lõi Izumi Talk (hỗ trợ chuyển nhanh Local ⇄ Remote Tailscale).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Profile kết nối đang kích hoạt.
    pub active_profile: ConnectionProfileKind,
    /// Bộ endpoint chạy cục bộ trên `127.0.0.1`.
    pub local: EndpointConfig,
    /// Bộ endpoint kết nối về máy trạm ở nhà qua Tailscale (`100.64.0.0/10`).
    pub remote_tailscale: Option<EndpointConfig>,
    /// Cấu hình pool SQLite cục bộ.
    #[serde(skip)]
    pub db: DbPoolConfig,
    /// Cấu hình ngưỡng cảnh báo VRAM/RAM.
    #[serde(skip)]
    pub watchdog: WatchdogThresholds,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_profile: ConnectionProfileKind::Local,
            local: EndpointConfig::local_default(),
            remote_tailscale: None,
            db: DbPoolConfig::default(),
            watchdog: WatchdogThresholds::default(),
        }
    }
}

impl AppConfig {
    /// Trả về bộ endpoint đang kích hoạt theo `active_profile`.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::config::AppConfig;
    ///
    /// let cfg = AppConfig::default();
    /// let active = cfg.active_endpoints().ok();
    /// assert!(active.is_some());
    /// ```
    pub fn active_endpoints(&self) -> AppResult<&EndpointConfig> {
        match self.active_profile {
            ConnectionProfileKind::Local => Ok(&self.local),
            ConnectionProfileKind::RemoteTailscale => self.remote_tailscale.as_ref().ok_or_else(|| {
                AppError::invalid_input(
                    "config.remote_tailscale",
                    "Đang chọn profile RemoteTailscale nhưng chưa khai báo remote_tailscale",
                    "Nhập IP Tailscale (100.x.y.z) của máy trạm ở nhà hoặc chuyển về profile Local.",
                )
            }),
        }
    }

    /// Xác thực toàn bộ cấu hình (endpoints, SQLite pool, watchdog thresholds).
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::config::AppConfig;
    ///
    /// assert!(AppConfig::default().validate().is_ok());
    /// ```
    pub fn validate(&self) -> AppResult<()> {
        self.local.validate_for(ConnectionProfileKind::Local)?;
        if let Some(remote) = &self.remote_tailscale {
            remote.validate_for(ConnectionProfileKind::RemoteTailscale)?;
        }
        let _ = self.active_endpoints()?;
        self.db.validate()?;
        self.watchdog.validate()?;
        Ok(())
    }
}

/// Kiểm tra một host có thuộc mạng riêng Tailscale (`100.64.0.0/10` hoặc `.ts.net`) hay không.
///
/// # Examples
/// ```
/// use izumi_talk_core::config::is_allowed_tailscale_host;
///
/// assert!(is_allowed_tailscale_host("100.100.10.5"));
/// assert!(is_allowed_tailscale_host("home-pc.tail9a1b.ts.net"));
/// assert!(!is_allowed_tailscale_host("0.0.0.0"));
/// assert!(!is_allowed_tailscale_host("8.8.8.8"));
/// ```
#[must_use]
pub fn is_allowed_tailscale_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() || trimmed == "0.0.0.0" {
        return false;
    }
    if let Ok(ip) = trimmed.parse::<Ipv4Addr>() {
        let [first, second, _, _] = ip.octets();
        // RFC 6598 CGNAT range dùng bởi Tailscale: 100.64.0.0/10 (100.64.0.0 - 100.127.255.255)
        return first == 100 && (64..=127).contains(&second);
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.ends_with(".ts.net") && lower.len() > ".ts.net".len() && !lower.contains(' ')
}

fn validate_endpoint_url(
    field: &'static str,
    raw_url: &str,
    kind: ConnectionProfileKind,
) -> AppResult<()> {
    let trimmed = raw_url.trim();
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or_else(|| {
            AppError::invalid_input(
                Cow::Borrowed(field),
                format!("URL '{trimmed}' phải bắt đầu bằng http:// hoặc https://"),
                "Sửa lại URL đúng dạng http://127.0.0.1:8080/v1 hoặc http://100.x.y.z:8080/v1.",
            )
        })?;

    let authority = without_scheme.split('/').next().unwrap_or_default();
    let (host, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h.trim(), Some(p.trim())),
        None => (authority.trim(), None),
    };
    if let Some(port_str) = port_opt {
        let port = port_str.parse::<u16>().map_err(|_| {
            AppError::invalid_input(
                Cow::Borrowed(field),
                format!("Cổng mạng không hợp lệ ('{port_str}') trong '{trimmed}'"),
                "Đặt số cổng hợp lệ trong khoảng 1..=65535 (ví dụ 8080, 8090, 10101).",
            )
        })?;
        if port == 0 {
            return Err(AppError::invalid_input(
                Cow::Borrowed(field),
                "Cổng mạng không được bằng 0",
                "Đặt số cổng hợp lệ trong khoảng 1..=65535.",
            ));
        }
    }

    if host.is_empty() || host == "0.0.0.0" {
        return Err(AppError::invalid_input(
            Cow::Borrowed(field),
            format!("Host không hợp lệ hoặc bị cấm ('{host}')"),
            "Cấm bind/gọi 0.0.0.0; chỉ dùng 127.0.0.1 (Local) hoặc IP Tailscale 100.x.y.z.",
        ));
    }

    match kind {
        ConnectionProfileKind::Local => {
            if host != "127.0.0.1" && !host.eq_ignore_ascii_case("localhost") {
                return Err(AppError::invalid_input(
                    Cow::Borrowed(field),
                    format!("Profile Local chỉ cho phép 127.0.0.1/localhost, nhận '{host}'"),
                    "Đổi host về 127.0.0.1 hoặc chuyển sang profile RemoteTailscale.",
                ));
            }
        }
        ConnectionProfileKind::RemoteTailscale => {
            if !is_allowed_tailscale_host(host) {
                return Err(AppError::invalid_input(
                    Cow::Borrowed(field),
                    format!("Host '{host}' không thuộc dải Tailscale 100.64.0.0/10 hoặc .ts.net"),
                    "Dùng IP Tailscale của máy nhà (100.64.x.x - 100.127.x.x) hoặc tên MagicDNS .ts.net.",
                ));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_local_config_is_valid() {
        let cfg = AppConfig::default();
        assert!(cfg.validate().is_ok());
        assert!(cfg.active_endpoints().is_ok());
    }

    #[test]
    fn remote_tailscale_valid_ip_and_magic_dns() {
        let cfg_ip = AppConfig {
            active_profile: ConnectionProfileKind::RemoteTailscale,
            remote_tailscale: Some(EndpointConfig::for_tailscale_host(
                "100.100.10.5",
                Some("izumi-local-key".to_owned()),
            )),
            ..AppConfig::default()
        };
        assert!(cfg_ip.validate().is_ok());

        let cfg_dns = AppConfig {
            active_profile: ConnectionProfileKind::RemoteTailscale,
            remote_tailscale: Some(EndpointConfig::for_tailscale_host(
                "home-workstation.tail1234.ts.net",
                None,
            )),
            ..AppConfig::default()
        };
        assert!(cfg_dns.validate().is_ok());
    }

    #[test]
    fn rejects_empty_public_ip_zero_addr_and_missing_remote() {
        // Thiếu remote_tailscale khi active_profile = RemoteTailscale
        let missing_remote = AppConfig {
            active_profile: ConnectionProfileKind::RemoteTailscale,
            remote_tailscale: None,
            ..AppConfig::default()
        };
        assert!(missing_remote.validate().is_err());

        // Cấm 0.0.0.0 và IP công cộng
        assert!(!is_allowed_tailscale_host(""));
        assert!(!is_allowed_tailscale_host("0.0.0.0"));
        assert!(!is_allowed_tailscale_host("8.8.8.8"));
        assert!(!is_allowed_tailscale_host("100.63.255.255"));
        assert!(!is_allowed_tailscale_host("100.128.0.1"));
        assert!(!is_allowed_tailscale_host(".ts.net"));

        let bad_remote = AppConfig {
            active_profile: ConnectionProfileKind::RemoteTailscale,
            remote_tailscale: Some(EndpointConfig::for_tailscale_host("8.8.8.8", None)),
            ..AppConfig::default()
        };
        assert!(bad_remote.validate().is_err());

        // Cổng sai định dạng hoặc vượt u16
        let bad_port = AppConfig {
            local: EndpointConfig {
                llm_base_url: "http://127.0.0.1:99999/v1".to_owned(),
                ..EndpointConfig::local_default()
            },
            ..AppConfig::default()
        };
        assert!(bad_port.validate().is_err());

        // Đầu vào lớn không hợp lệ
        let huge_host = "a".repeat(5_000);
        assert!(!is_allowed_tailscale_host(&huge_host));
    }
}
