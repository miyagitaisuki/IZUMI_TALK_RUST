//! Luồng thu âm phần cứng `cpal 0.15` WASAPI trên Windows 11.
//!
//! Callback real-time của `cpal` CHỈ chuyển mẫu sang 16 kHz mono và gọi `try_send`
//! (không bao giờ block). `cpal::Stream` sống trên luồng OS riêng (`izumi-audio-in`).

use std::borrow::Cow;
use std::sync::mpsc::{self, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use tracing::{info, warn};

use crate::audio::vad_guard::{
    CaptureBuffer, CaptureConfig, CaptureOutcome, downsample_to_mono_16k,
};
use crate::error::{AppError, AppResult};

enum CaptureCmd {
    Start,
    Stop(mpsc::Sender<CaptureOutcome>),
    Shutdown,
}

/// Handle điều khiển luồng thu âm `cpal` WASAPI an toàn từ bất kỳ luồng async/UI nào.
pub struct MicCaptureHandle {
    cmd_tx: SyncSender<CaptureCmd>,
    worker: JoinHandle<()>,
}

impl MicCaptureHandle {
    /// Mở thiết bị mic mặc định của Windows (WASAPI) trên luồng OS riêng.
    pub fn start_default(config: CaptureConfig) -> AppResult<Self> {
        config.validate()?;
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<CaptureCmd>(16);
        let (init_tx, init_rx) = mpsc::sync_channel::<AppResult<()>>(1);

        let worker = thread::Builder::new()
            .name("izumi-audio-in".to_owned())
            .spawn(move || run_capture_worker(config, cmd_rx, init_tx))
            .map_err(|source| AppError::Io {
                context: Cow::Borrowed("spawn audio input thread"),
                source,
                recovery_hint: "Kiểm tra tài nguyên hệ thống Windows.",
            })?;

        match init_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(Self { cmd_tx, worker }),
            Ok(Err(err)) => {
                let _ = worker.join();
                Err(err)
            }
            Err(_) => {
                let _ = worker.join();
                Err(AppError::Audio {
                    context: Cow::Borrowed("init cpal mic timeout"),
                    detail: "Khởi tạo thiết bị mic WASAPI quá 3 giây".to_owned(),
                    recovery_hint: "Kiểm tra quyền truy cập Micro trong Windows Privacy Settings.",
                })
            }
        }
    }

    /// Bắt đầu phiên ghi âm Push-to-Talk (ghép kèm pre-roll 300ms).
    pub fn start_recording(&self) -> AppResult<()> {
        self.cmd_tx
            .try_send(CaptureCmd::Start)
            .map_err(|err| AppError::Audio {
                context: Cow::Borrowed("start_recording"),
                detail: format!("Không gửi được lệnh bắt đầu ghi âm: {err}"),
                recovery_hint: "Kiểm tra thiết bị micro có bị ngắt kết nối không.",
            })
    }

    /// Dừng ghi âm và nhận về WAV 16 kHz mono (hoặc `TooShortOrSilent`).
    pub fn stop_and_take_wav(&self) -> AppResult<CaptureOutcome> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .try_send(CaptureCmd::Stop(reply_tx))
            .map_err(|err| AppError::Audio {
                context: Cow::Borrowed("stop_and_take_wav"),
                detail: format!("Không gửi được lệnh dừng ghi âm: {err}"),
                recovery_hint: "Thử cắm lại micro USB và mở lại phiên.",
            })?;

        reply_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|err| AppError::Audio {
                context: Cow::Borrowed("wait capture outcome"),
                detail: format!("Chờ kết quả thu âm thất bại: {err}"),
                recovery_hint: "Khởi động lại luồng thu âm micro.",
            })
    }

    /// Dừng sạch luồng thu âm trước khi thoát ứng dụng.
    pub fn shutdown(self) {
        let _ = self.cmd_tx.try_send(CaptureCmd::Shutdown);
        let _ = self.worker.join();
    }
}

fn run_capture_worker(
    config: CaptureConfig,
    cmd_rx: mpsc::Receiver<CaptureCmd>,
    init_tx: SyncSender<AppResult<()>>,
) {
    let host = cpal::default_host();
    let Some(device) = host.default_input_device() else {
        let _ = init_tx.send(Err(AppError::Audio {
            context: Cow::Borrowed("default_input_device"),
            detail: "Không tìm thấy thiết bị Micro mặc định".to_owned(),
            recovery_hint: "Cắm Micro USB hoặc chọn thiết bị đầu vào trong Windows Sound Settings.",
        }));
        return;
    };

    let supported = match device.default_input_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            let _ = init_tx.send(Err(AppError::Audio {
                context: Cow::Borrowed("default_input_config"),
                detail: err.to_string(),
                recovery_hint: "Kiểm tra driver âm thanh Windows.",
            }));
            return;
        }
    };

    let channels = usize::from(supported.channels());
    let src_rate = supported.sample_rate().0;
    let stream_cfg: cpal::StreamConfig = supported.into();
    let (pcm_tx, pcm_rx) = mpsc::sync_channel::<Vec<i16>>(32);

    let stream_res = device.build_input_stream(
        &stream_cfg,
        move |data: &[f32], _: &cpal::InputCallbackInfo| {
            let mono = downsample_to_mono_16k(data, channels, src_rate);
            if !mono.is_empty() {
                let _ = pcm_tx.try_send(mono);
            }
        },
        move |err| {
            warn!(error = %err, "cpal input stream báo lỗi thiết bị (có thể USB mic vừa rút)");
        },
        None,
    );

    let stream = match stream_res {
        Ok(s) => s,
        Err(err) => {
            let _ = init_tx.send(Err(AppError::Audio {
                context: Cow::Borrowed("build_input_stream"),
                detail: err.to_string(),
                recovery_hint: "Kiểm tra micro có đang bị ứng dụng khác chiếm độc quyền không.",
            }));
            return;
        }
    };

    if let Err(err) = stream.play() {
        let _ = init_tx.send(Err(AppError::Audio {
            context: Cow::Borrowed("stream.play"),
            detail: err.to_string(),
            recovery_hint: "Thử khởi động lại thiết bị âm thanh.",
        }));
        return;
    }

    info!(src_rate, channels, "WASAPI mic capture worker đã sẵn sàng");
    let _ = init_tx.send(Ok(()));

    let mut buffer = CaptureBuffer::new(config);
    loop {
        while let Ok(chunk) = pcm_rx.try_recv() {
            if buffer.absorb_mono_16k(&chunk) {
                warn!("Lượt nói chạm trần 60 giây — tự động ngừng nhận thêm mẫu");
            }
        }
        match cmd_rx.recv_timeout(Duration::from_millis(15)) {
            Ok(CaptureCmd::Start) => buffer.start_recording(),
            Ok(CaptureCmd::Stop(reply)) => {
                while let Ok(chunk) = pcm_rx.try_recv() {
                    let _ = buffer.absorb_mono_16k(&chunk);
                }
                let _ = reply.send(buffer.stop_and_encode_wav());
            }
            Ok(CaptureCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    drop(stream);
}
