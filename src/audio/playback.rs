//! Phát âm thanh WAV hàng đợi (`rodio 0.20`) hỗ trợ ngắt lời Barge-in < 20ms.
//!
//! `rodio::OutputStream` là `!Send` trên Windows (WASAPI COM), nên toàn bộ thiết bị đầu ra
//! sống cố định trên một luồng OS riêng (`izumi-audio-out`) nhận lệnh qua bounded `sync_channel`.
//! Mỗi lần `barge_in_stop()` sẽ tăng `generation` atomic để xả sạch mọi chunk WAV cũ tức thì.

use std::borrow::Cow;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rodio::{Decoder, OutputStream, Sink};
use tracing::{info, warn};

use crate::error::{AppError, AppResult};

enum PlaybackCmd {
    PlayWav { generation: u64, wav_bytes: Vec<u8> },
    StopNow,
    Shutdown,
}

/// Kiểm tra một chunk WAV có còn hợp lệ so với thế hệ phát hiện tại hay đã bị barge-in hủy bỏ.
///
/// # Examples
/// ```
/// use izumi_talk_core::audio::playback::is_generation_current;
///
/// assert!(is_generation_current(3, 3));
/// assert!(!is_generation_current(2, 3));
/// ```
#[must_use]
pub const fn is_generation_current(chunk_generation: u64, current_generation: u64) -> bool {
    chunk_generation == current_generation
}

/// Handle điều khiển phát giọng AivisSpeech an toàn từ mọi luồng async/UI.
pub struct AudioPlaybackHandle {
    cmd_tx: SyncSender<PlaybackCmd>,
    generation: Arc<AtomicU64>,
    playing: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

impl AudioPlaybackHandle {
    /// Mở thiết bị loa mặc định trên luồng OS riêng.
    pub fn start_default() -> AppResult<Self> {
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<PlaybackCmd>(16);
        let (init_tx, init_rx) = mpsc::sync_channel::<AppResult<()>>(1);
        let generation = Arc::new(AtomicU64::new(0));
        let playing = Arc::new(AtomicBool::new(false));

        // CLONE_REASON: Chia sẻ bộ đếm thế hệ atomic (Arc refcount) giữa handle và luồng phát audio.
        let worker_gen = Arc::clone(&generation);
        // CLONE_REASON: Chia sẻ cờ trạng thái đang phát (Arc refcount) cho UI kiểm tra lock-free.
        let worker_playing = Arc::clone(&playing);

        let worker = thread::Builder::new()
            .name("izumi-audio-out".to_owned())
            .spawn(move || run_playback_worker(cmd_rx, init_tx, worker_gen, worker_playing))
            .map_err(|source| AppError::Io {
                context: Cow::Borrowed("spawn audio output thread"),
                source,
                recovery_hint: "Kiểm tra tài nguyên hệ thống Windows.",
            })?;

        match init_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(Self {
                cmd_tx,
                generation,
                playing,
                worker,
            }),
            Ok(Err(err)) => {
                let _ = worker.join();
                Err(err)
            }
            Err(_) => {
                let _ = worker.join();
                Err(AppError::Audio {
                    context: Cow::Borrowed("init rodio output timeout"),
                    detail: "Khởi tạo thiết bị loa mặc định quá 3 giây".to_owned(),
                    recovery_hint: "Kiểm tra thiết bị loa/tai nghe trong Windows Sound Settings.",
                })
            }
        }
    }

    /// Đưa một mệnh đề WAV vào hàng đợi phát gối đầu (non-blocking).
    pub fn enqueue_wav(&self, wav_bytes: Vec<u8>) -> AppResult<()> {
        if wav_bytes.is_empty() {
            return Err(AppError::invalid_input(
                "playback.wav_bytes",
                "Buffer WAV rỗng",
                "Chỉ gửi dữ liệu WAV hợp lệ từ AivisSpeech.",
            ));
        }
        let generation = self.generation.load(Ordering::Acquire);
        self.cmd_tx
            .try_send(PlaybackCmd::PlayWav {
                generation,
                wav_bytes,
            })
            .map_err(|err| AppError::Audio {
                context: Cow::Borrowed("enqueue_wav"),
                detail: format!("Hàng đợi phát âm thanh đầy hoặc đã đóng: {err}"),
                recovery_hint: "Đợi câu hiện tại phát xong hoặc gọi barge_in_stop().",
            })
    }

    /// Ngắt lời tức thì (< 20ms): tăng `generation` để bỏ mọi chunk cũ và xả sạch `rodio::Sink`.
    pub fn barge_in_stop(&self) {
        let _ = self.generation.fetch_add(1, Ordering::AcqRel);
        self.playing.store(false, Ordering::Release);
        let _ = self.cmd_tx.try_send(PlaybackCmd::StopNow);
    }

    /// Trả về `true` nếu loa đang phát giọng NPC.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    /// Dừng sạch luồng phát âm thanh trước khi thoát ứng dụng.
    pub fn shutdown(self) {
        self.barge_in_stop();
        let _ = self.cmd_tx.try_send(PlaybackCmd::Shutdown);
        let _ = self.worker.join();
    }
}

fn run_playback_worker(
    cmd_rx: mpsc::Receiver<PlaybackCmd>,
    init_tx: SyncSender<AppResult<()>>,
    generation: Arc<AtomicU64>,
    playing: Arc<AtomicBool>,
) {
    let (_stream, stream_handle) = match OutputStream::try_default() {
        Ok(pair) => pair,
        Err(err) => {
            let _ = init_tx.send(Err(AppError::Audio {
                context: Cow::Borrowed("rodio OutputStream::try_default"),
                detail: err.to_string(),
                recovery_hint: "Cắm loa/tai nghe và kiểm tra thiết bị đầu ra mặc định trên Windows.",
            }));
            return;
        }
    };

    let sink = match Sink::try_new(&stream_handle) {
        Ok(s) => s,
        Err(err) => {
            let _ = init_tx.send(Err(AppError::Audio {
                context: Cow::Borrowed("rodio Sink::try_new"),
                detail: err.to_string(),
                recovery_hint: "Thử khởi động lại dịch vụ Windows Audio.",
            }));
            return;
        }
    };

    info!("Audio playback worker (rodio 0.20) đã sẵn sàng");
    let _ = init_tx.send(Ok(()));

    loop {
        playing.store(!sink.empty(), Ordering::Release);
        match cmd_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(PlaybackCmd::PlayWav {
                generation: chunk_gen,
                wav_bytes,
            }) => {
                let current_gen = generation.load(Ordering::Acquire);
                if !is_generation_current(chunk_gen, current_gen) {
                    continue;
                }
                match Decoder::new(Cursor::new(wav_bytes)) {
                    Ok(source) => {
                        sink.append(source);
                        sink.play();
                        playing.store(true, Ordering::Release);
                    }
                    Err(err) => {
                        warn!(error = %err, "Giải mã WAV từ AivisSpeech thất bại — bỏ qua chunk");
                    }
                }
            }
            Ok(PlaybackCmd::StopNow) => {
                sink.clear();
                playing.store(false, Ordering::Release);
            }
            Ok(PlaybackCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                sink.stop();
                playing.store(false, Ordering::Release);
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_check_drops_stale_chunks_after_barge_in() {
        assert!(is_generation_current(0, 0));
        assert!(is_generation_current(5, 5));
        assert!(!is_generation_current(4, 5));
        assert!(!is_generation_current(0, u64::MAX));
    }
}
