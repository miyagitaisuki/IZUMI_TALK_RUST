//! Bộ điều phối avatar `.p2lrt` v2.0 thời gian thực cho `IZUMI_TALK_RUST`.
//!
//! Kết nối `TalkSession` (`izumi-talk-bridge`) + `P2lRigBackend` (`izumi-studio-adapter`)
//! với `AudioTapConsumer` (từ `rodio` playback), kênh 30 Hz `tauri::ipc::Channel<TalkFramePacket>`,
//! và bộ đếm ngân sách RAM/WebGL2 (`LiveModelSlot` + `WebGlContextGuard`, `RT-08`, `EC-11`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use izumi_avatar_core::backend::RigBackend;
use izumi_avatar_core::director::DirectorCue;
use izumi_avatar_core::error::AvatarError;
use izumi_avatar_core::mixer::MixerLayer;
use izumi_studio_adapter::p2l_backend::P2lRigBackend;
use izumi_talk_bridge::audio_tap::{AudioTapConsumer, LockFreeAudioTelemetry};
use izumi_talk_bridge::ipc_loop::{
    DEFAULT_LATENCY_COMPENSATION_MS, TalkChannelSink, TalkFramePacket, TalkSession,
};
use izumi_talk_bridge::live_budget::{MAX_LIVE_ATLAS_PX, WebGlContextGuard, WebGlContextState};
use serde::{Deserialize, Serialize};
use tauri::async_runtime::JoinHandle;
use tauri::ipc::Channel;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Kích thước render mặc định cho khung Visual Novel (`512x512`, <= 1024px).
pub const DEFAULT_AVATAR_RENDER_PX: u32 = 512;
/// Giới hạn chiều rộng/cao tối đa cho khung render live (`1024px`).
pub const MAX_AVATAR_RENDER_PX: u32 = 1024;
/// Tần số lấy mẫu chuẩn từ `AudioTapProducer` của `AivisSpeech`/`rodio`.
pub const AVATAR_TAP_SAMPLE_RATE: u32 = 24_000;
/// Dung lượng ring buffer SPSC `rtrb` cho audio tap (`~170ms` ở 24 kHz).
pub const AVATAR_TAP_RING_CAPACITY: usize = 4096;

/// Thông tin model `.p2lrt` v2.0 đang nạp trên `LiveModelSlot`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvatarModelInfo {
    /// Mã nhân vật chuẩn hóa (`izumi`, `hana`, `fumi`, `nagi`).
    pub character_id: String,
    /// Đường dẫn file `.p2lrt` đã nạp (nếu có).
    pub model_path: String,
    /// Kích thước file `.p2lrt` tính bằng byte.
    pub file_bytes: u64,
    /// Chiều rộng canvas gốc trong `.p2lrt`.
    pub canvas_width: f32,
    /// Chiều cao canvas gốc trong `.p2lrt`.
    pub canvas_height: f32,
    /// Số model đang nạp trong `LiveModelSlot` (luôn <= 1 theo luật `RT-08`).
    pub active_models: usize,
    /// Trạng thái WebGL2 context (`active` hoặc `lost_paused`).
    pub webgl_state: String,
}

/// Backend bọc `Arc<Mutex<Option<P2lRigBackend>>>` để hoán đổi nhân vật không làm đứt `AudioTapConsumer`.
#[derive(Clone)]
struct SwappableP2lBackend {
    inner: Arc<Mutex<Option<P2lRigBackend>>>,
}

impl SwappableP2lBackend {
    fn empty() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
        }
    }

    fn unload(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = None;
        }
    }

    fn load_new(&self, backend: P2lRigBackend) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(backend);
        }
    }

    fn render_rgba8(&self, width: u32, height: u32) -> Result<Vec<u8>, AvatarError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| AvatarError::Backend("Khóa model .p2lrt bị nhiễm độc".to_owned()))?;
        let Some(backend) = &*guard else {
            return Err(AvatarError::Backend(
                "Chưa có model .p2lrt nào được nạp".to_owned(),
            ));
        };
        backend.render_rgba8(width, height)
    }
}

impl RigBackend for SwappableP2lBackend {
    fn set_behaviors(&mut self, flags: u32) -> Result<(), AvatarError> {
        let Ok(mut guard) = self.inner.lock() else {
            return Ok(());
        };
        match &mut *guard {
            Some(b) => b.set_behaviors(flags),
            None => Ok(()),
        }
    }

    fn play_layer(
        &mut self,
        layer: MixerLayer,
        clip_name: &str,
        priority: u8,
    ) -> Result<(), AvatarError> {
        let Ok(mut guard) = self.inner.lock() else {
            return Ok(());
        };
        match &mut *guard {
            Some(b) => b.play_layer(layer, clip_name, priority),
            None => Ok(()),
        }
    }

    fn set_expression(&mut self, code: &str) -> Result<(), AvatarError> {
        let Ok(mut guard) = self.inner.lock() else {
            return Ok(());
        };
        match &mut *guard {
            Some(b) => b.set_expression(code),
            None => Ok(()),
        }
    }

    fn pose_show(&mut self, group: &str, entry: &str) -> Result<(), AvatarError> {
        let Ok(mut guard) = self.inner.lock() else {
            return Ok(());
        };
        match &mut *guard {
            Some(b) => b.pose_show(group, entry),
            None => Ok(()),
        }
    }

    fn set_parameter_override(&mut self, param: &str, value: f32) -> Result<(), AvatarError> {
        let Ok(mut guard) = self.inner.lock() else {
            return Ok(());
        };
        match &mut *guard {
            Some(b) => b.set_parameter_override(param, value),
            None => Ok(()),
        }
    }

    fn update(&mut self, dt_secs: f32) -> Result<(), AvatarError> {
        let Ok(mut guard) = self.inner.lock() else {
            return Ok(());
        };
        match &mut *guard {
            Some(b) => b.update(dt_secs),
            None => Ok(()),
        }
    }

    fn has_clip(&self, clip_name: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|b| b.has_clip(clip_name)))
            .unwrap_or(false)
    }

    fn has_pose(&self, group: &str, entry: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|b| b.has_pose(group, entry)))
            .unwrap_or(false)
    }

    fn has_expression(&self, code: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|b| b.has_expression(code)))
            .unwrap_or(false)
    }
}

struct TauriChannelSink {
    channel: Channel<TalkFramePacket>,
}

impl TalkChannelSink for TauriChannelSink {
    fn send_frame(&mut self, packet: TalkFramePacket) -> Result<(), AvatarError> {
        self.channel
            .send(packet)
            .map_err(|err| AvatarError::Backend(format!("tauri channel send failed: {err}")))
    }
}

struct AvatarEngineInner {
    session: TalkSession<SwappableP2lBackend>,
    backend_handle: SwappableP2lBackend,
    webgl_guard: WebGlContextGuard,
    channel_sink: Option<TauriChannelSink>,
    active_info: Option<AvatarModelInfo>,
    resource_dir: Option<PathBuf>,
}

/// Điều phối vòng đời 1-model-duy-nhất (`.p2lrt` v2.0), nhịp 30 Hz và render RGBA8 cho UI.
pub struct AvatarRuntime {
    inner: Arc<Mutex<AvatarEngineInner>>,
    telemetry: LockFreeAudioTelemetry,
    ticker_started: AtomicBool,
    cancel: CancellationToken,
    ticker_task: Mutex<Option<JoinHandle<()>>>,
}

impl AvatarRuntime {
    /// Khởi tạo `AvatarRuntime` gắn với `AudioTapConsumer` và `LockFreeAudioTelemetry`.
    pub fn new(
        audio_rx: AudioTapConsumer,
        telemetry: LockFreeAudioTelemetry,
        resource_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let backend_handle = SwappableP2lBackend::empty();
        // CLONE_REASON: Chia sẻ Arc<Mutex<Option<P2lRigBackend>>> giữa TalkSession và AvatarRuntime để hoán đổi model không ngắt rtrb.
        let session_backend = backend_handle.clone();
        let session = TalkSession::new(
            session_backend,
            42,
            AVATAR_TAP_SAMPLE_RATE,
            1,
            audio_rx,
            DEFAULT_LATENCY_COMPENSATION_MS,
        )
        .map_err(|e| format!("Khởi tạo TalkSession thất bại: {e}"))?;

        Ok(Self {
            inner: Arc::new(Mutex::new(AvatarEngineInner {
                session,
                backend_handle,
                webgl_guard: WebGlContextGuard::default(),
                channel_sink: None,
                active_info: None,
                resource_dir,
            })),
            telemetry,
            ticker_started: AtomicBool::new(false),
            cancel: CancellationToken::new(),
            ticker_task: Mutex::new(None),
        })
    }

    /// Bật tác vụ nền 30 Hz đẩy `TalkFramePacket` lên WebView2 (idempotent).
    pub fn ensure_ticker_started(&self) {
        if self.ticker_started.swap(true, Ordering::AcqRel) {
            return;
        }
        // CLONE_REASON: Chia sẻ Arc<Mutex<AvatarEngineInner>> cho vòng lặp 30 Hz.
        let inner = Arc::clone(&self.inner);
        // CLONE_REASON: CancellationToken dùng chung để dừng vòng lặp 30 Hz khi tắt app.
        let cancel = self.cancel.clone();

        let handle = tauri::async_runtime::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(33));
            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    _ = interval.tick() => {
                        step_runtime_once(&inner);
                    }
                }
            }
        });

        if let Ok(mut guard) = self.ticker_task.lock() {
            *guard = Some(handle);
        }
    }

    /// Đăng ký `Channel<TalkFramePacket>` từ Frontend và tùy chọn nạp ngay nhân vật.
    pub fn attach_channel(
        &self,
        channel: Channel<TalkFramePacket>,
        character_id: Option<&str>,
    ) -> Result<Option<AvatarModelInfo>, String> {
        self.ensure_ticker_started();
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "Không thể khóa AvatarRuntime".to_owned())?;
            guard.channel_sink = Some(TauriChannelSink { channel });
        }
        if let Some(id) = character_id {
            let info = self.switch_character(id)?;
            Ok(Some(info))
        } else {
            let guard = self
                .inner
                .lock()
                .map_err(|_| "Không thể khóa AvatarRuntime".to_owned())?;
            // CLONE_REASON: Trả bản sao AvatarModelInfo hiện tại ra ngoài Mutex.
            Ok(guard.active_info.clone())
        }
    }

    /// Giải phóng hoàn toàn model `.p2lrt` cũ trước khi nạp model mới (`RT-08` 1-model slot).
    pub fn switch_character(&self, character_id: &str) -> Result<AvatarModelInfo, String> {
        let canonical = normalize_character_id(character_id)?;
        let resource_dir = {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "Không thể khóa AvatarRuntime".to_owned())?;
            if let Some(info) = &guard.active_info
                && info.character_id == canonical
            {
                // CLONE_REASON: Model đã nạp sẵn đúng nhân vật yêu cầu, trả bản sao DTO.
                return Ok(info.clone());
            }
            // Giải phóng triệt để model cũ TRƯỚC khi đọc file .p2lrt mới vào RAM.
            guard.backend_handle.unload();
            guard.webgl_guard.slot_mut().unload();
            guard.active_info = None;
            // CLONE_REASON: Lấy PathBuf resource_dir ra ngoài Mutex trước khi thực hiện I/O đĩa.
            guard.resource_dir.clone()
        };

        let model_path = resolve_p2lrt_path(&canonical, resource_dir.as_deref())?;
        let bytes = std::fs::read(&model_path).map_err(|err| {
            format!(
                "Không thể đọc file .p2lrt tại {}: {err}",
                model_path.display()
            )
        })?;
        let file_bytes = u64::try_from(bytes.len()).unwrap_or(0);
        let backend = P2lRigBackend::from_p2lrt_bytes(&bytes, 42)
            .map_err(|err| format!("Nạp .p2lrt `{canonical}` thất bại: {err}"))?;
        drop(bytes);

        let (cw, ch) = backend.canvas_size();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let atlas_px = cw.max(ch).round().clamp(1.0, 4096.0) as u32;
        let clamped_atlas_px = atlas_px.min(MAX_LIVE_ATLAS_PX);

        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "Không thể khóa AvatarRuntime".to_owned())?;
        guard
            .webgl_guard
            .slot_mut()
            .switch(&canonical, clamped_atlas_px)
            .map_err(|err| format!("Kiểm tra ngân sách LiveModelSlot thất bại: {err}"))?;
        guard.backend_handle.load_new(backend);
        let webgl_state = match guard.webgl_guard.state() {
            WebGlContextState::Active => "active".to_owned(),
            WebGlContextState::LostPaused => "lost_paused".to_owned(),
        };
        let info = AvatarModelInfo {
            character_id: canonical,
            model_path: model_path.display().to_string(),
            file_bytes,
            canvas_width: cw,
            canvas_height: ch,
            active_models: usize::from(guard.webgl_guard.slot_mut().active_model_id().is_some()),
            webgl_state,
        };
        guard.active_info = Some(
            // CLONE_REASON: Lưu AvatarModelInfo vào trạng thái đồng thời trả về UI.
            info.clone(),
        );
        info!(
            character = %info.character_id,
            bytes = info.file_bytes,
            path = %info.model_path,
            "Đã nạp model .p2lrt v2.0 (unload-before-load)"
        );
        Ok(info)
    }

    /// Gửi cue biểu cảm hoặc mệnh đề tới `PerformanceDirector`.
    pub fn submit_cue(&self, cue: DirectorCue) {
        if let Ok(mut guard) = self.inner.lock()
            && let Err(err) = guard.session.submit_cue(cue)
        {
            warn!(error = %err, "Gửi DirectorCue tới TalkSession thất bại");
        }
    }

    /// Kích hoạt Barge-In trên audio telemetry ngay lập tức (< 1 tick).
    pub fn trigger_barge_in(&self) {
        self.telemetry.request_barge_in();
    }

    /// Cập nhật trạng thái WebGL2 context (`webglcontextlost` / `webglcontextrestored`, `EC-11`).
    pub fn notify_webgl_context_state(&self, lost: bool) -> Result<Option<String>, String> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "Không thể khóa AvatarRuntime".to_owned())?;
        if lost {
            guard.webgl_guard.on_context_lost();
            if let Some(info) = &mut guard.active_info {
                info.webgl_state = "lost_paused".to_owned();
            }
            Ok(None)
        } else {
            let reload_id = guard.webgl_guard.on_context_restored();
            if let Some(info) = &mut guard.active_info {
                info.webgl_state = "active".to_owned();
            }
            Ok(reload_id)
        }
    }

    /// Render khung hình `RGBA8` (`width * height * 4` bytes, giới hạn `64..=1024px`) cho WebGL2.
    pub fn render_frame_rgba(&self, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let w = width.clamp(64, MAX_AVATAR_RENDER_PX);
        let h = height.clamp(64, MAX_AVATAR_RENDER_PX);
        let guard = self
            .inner
            .lock()
            .map_err(|_| "Không thể khóa AvatarRuntime".to_owned())?;
        if guard.webgl_guard.is_render_paused() {
            return Err("WebGL2 context đang ở trạng thái LostPaused".to_owned());
        }
        guard
            .backend_handle
            .render_rgba8(w, h)
            .map_err(|err| format!("Render frame .p2lrt thất bại: {err}"))
    }

    /// Dừng vòng lặp 30 Hz và giải phóng model `.p2lrt` khi thoát app.
    pub async fn shutdown(&self) {
        self.cancel.cancel();
        let handle = self
            .ticker_task
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(h) = handle {
            let _ = h.await;
        }
        if let Ok(mut guard) = self.inner.lock() {
            guard.backend_handle.unload();
            guard.webgl_guard.slot_mut().unload();
            guard.active_info = None;
            guard.channel_sink = None;
        }
    }
}

fn step_runtime_once(inner: &Arc<Mutex<AvatarEngineInner>>) {
    let Ok(mut guard) = inner.lock() else {
        return;
    };
    if guard.webgl_guard.is_render_paused() {
        return;
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let Some(mut sink) = guard.channel_sink.take() else {
        return;
    };
    let step_res = guard.session.step_30hz(now_ms, &mut sink);
    if step_res.is_ok() {
        guard.channel_sink = Some(sink);
    } else if let Err(err) = step_res {
        warn!(error = %err, "Dừng kênh TalkFramePacket 30 Hz do phía UI đã đóng");
    }
}

fn normalize_character_id(raw: &str) -> Result<String, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "izumi" => Ok("izumi".to_owned()),
        "hana" => Ok("hana".to_owned()),
        "fumi" => Ok("fumi".to_owned()),
        "nagi" => Ok("nagi".to_owned()),
        other => Err(format!(
            "Nhân vật `{other}` chưa có model .p2lrt v2.0 (hỗ trợ: izumi, hana, fumi, nagi)"
        )),
    }
}

fn title_case_character(canonical: &str) -> &'static str {
    match canonical {
        "hana" => "Hana",
        "fumi" => "Fumi",
        "nagi" => "Nagi",
        _ => "Izumi",
    }
}

fn resolve_p2lrt_path(canonical: &str, resource_dir: Option<&Path>) -> Result<PathBuf, String> {
    let title = title_case_character(canonical);
    let filename = format!("{title}.p2lrt");
    let mut candidates = vec![
        PathBuf::from("models").join("p2lrt_v2").join(&filename),
        PathBuf::from("..")
            .join("models")
            .join("p2lrt_v2")
            .join(&filename),
        PathBuf::from("..")
            .join("izumi-rig-work")
            .join("p2lrt_v2")
            .join(title)
            .join(&filename),
        PathBuf::from("..")
            .join("..")
            .join("izumi-rig-work")
            .join("p2lrt_v2")
            .join(title)
            .join(&filename),
    ];
    if let Some(res) = resource_dir {
        candidates.insert(0, res.join("models").join("p2lrt_v2").join(&filename));
    }

    for path in &candidates {
        if path.is_file() {
            return Ok(path.clone());
        }
    }
    Err(format!(
        "Không tìm thấy file `{filename}` trong models/p2lrt_v2/ hoặc izumi-rig-work/p2lrt_v2/"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use izumi_talk_bridge::audio_tap::create_audio_tap_pair;

    #[test]
    fn normalize_character_id_accepts_all_four_models() {
        assert_eq!(
            normalize_character_id("Izumi").ok().as_deref(),
            Some("izumi")
        );
        assert_eq!(normalize_character_id("HANA").ok().as_deref(), Some("hana"));
        assert_eq!(normalize_character_id("fumi").ok().as_deref(), Some("fumi"));
        assert_eq!(normalize_character_id("Nagi").ok().as_deref(), Some("nagi"));
        assert!(normalize_character_id("unknown").is_err());
    }

    #[test]
    fn live_switch_four_p2lrt_models_keeps_single_active_slot() {
        let (_tx, rx, tel) =
            create_audio_tap_pair(AVATAR_TAP_SAMPLE_RATE, AVATAR_TAP_RING_CAPACITY);
        let Ok(runtime) = AvatarRuntime::new(rx, tel, None) else {
            return;
        };

        for ch in ["izumi", "hana", "fumi", "nagi", "izumi"] {
            let res = runtime.switch_character(ch);
            if let Ok(info) = res {
                assert_eq!(info.character_id, ch);
                assert_eq!(info.active_models, 1);
                let frame = runtime.render_frame_rgba(256, 256);
                assert!(frame.is_ok());
                if let Ok(rgba) = frame {
                    assert_eq!(rgba.len(), 256 * 256 * 4);
                }
            }
        }
    }
}
