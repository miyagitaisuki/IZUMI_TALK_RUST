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

use izumi_talk_bridge::audio_tap::{AudioTapProducer, LockFreeAudioTelemetry};
use rodio::{Decoder, OutputStream, Sink, Source};
use tracing::{info, warn};

use crate::error::{AppError, AppResult};

enum PlaybackCmd {
    PlayWav { generation: u64, wav_bytes: Vec<u8> },
    StopNow,
    Shutdown,
}

/// Bộ bọc `rodio::Source` không `unsafe`, đẩy mẫu PCM đã chuẩn hóa sang `AudioTapProducer`
/// và áp dụng suy giảm Barge-In tức thì trên luồng phát âm thanh.
pub struct TappedSource<S> {
    inner: S,
    tap: Option<AudioTapProducer>,
    return_tx: Option<SyncSender<AudioTapProducer>>,
    eof_sent: bool,
}

impl<S> TappedSource<S> {
    /// Tạo `TappedSource` mới bọc quanh nguồn phát `rodio::Source<Item = i16>`.
    #[must_use]
    pub const fn new(
        inner: S,
        tap: AudioTapProducer,
        return_tx: Option<SyncSender<AudioTapProducer>>,
    ) -> Self {
        Self {
            inner,
            tap: Some(tap),
            return_tx,
            eof_sent: false,
        }
    }
}

impl<S> Drop for TappedSource<S> {
    fn drop(&mut self) {
        if let Some(mut tap) = self.tap.take() {
            if !self.eof_sent {
                tap.on_eof();
                self.eof_sent = true;
            }
            if let Some(tx) = &self.return_tx {
                let _ = tx.try_send(tap);
            }
        }
    }
}

impl<S> Iterator for TappedSource<S>
where
    S: Source<Item = i16>,
{
    type Item = i16;

    fn next(&mut self) -> Option<Self::Item> {
        match self.inner.next() {
            Some(sample) => {
                let norm = f32::from(sample) / 32_768.0;
                let faded = match &mut self.tap {
                    Some(tap) => tap.process_sample(norm),
                    None => norm,
                };
                let scaled = (faded * 32_767.0).round().clamp(-32_768.0, 32_767.0);
                #[allow(clippy::cast_possible_truncation)]
                Some(scaled as i16)
            }
            None => {
                if !self.eof_sent {
                    if let Some(tap) = &mut self.tap {
                        tap.on_eof();
                    }
                    self.eof_sent = true;
                }
                None
            }
        }
    }
}

impl<S> Source for TappedSource<S>
where
    S: Source<Item = i16>,
{
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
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
    telemetry: Option<LockFreeAudioTelemetry>,
    worker: JoinHandle<()>,
}

impl AudioPlaybackHandle {
    /// Mở thiết bị loa mặc định trên luồng OS riêng (không gắn tap lip-sync).
    pub fn start_default() -> AppResult<Self> {
        Self::start_default_inner(None, None)
    }

    /// Mở thiết bị loa mặc định kèm `AudioTapProducer` và `LockFreeAudioTelemetry` để nuôi lip-sync 30 Hz.
    pub fn start_default_with_tap(
        tap_producer: AudioTapProducer,
        telemetry: LockFreeAudioTelemetry,
    ) -> AppResult<Self> {
        Self::start_default_inner(Some(tap_producer), Some(telemetry))
    }

    fn start_default_inner(
        tap_producer: Option<AudioTapProducer>,
        telemetry: Option<LockFreeAudioTelemetry>,
    ) -> AppResult<Self> {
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
            .spawn(move || {
                run_playback_worker(cmd_rx, init_tx, worker_gen, worker_playing, tap_producer)
            })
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
                telemetry,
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
        if let Some(tel) = &self.telemetry {
            tel.begin_utterance();
        }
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
    mut tap_producer: Option<AudioTapProducer>,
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
    let (tap_return_tx, tap_return_rx) = mpsc::sync_channel::<AudioTapProducer>(1);

    loop {
        if tap_producer.is_none()
            && let Ok(returned) = tap_return_rx.try_recv()
        {
            tap_producer = Some(returned);
        }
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
                if tap_producer.is_none()
                    && let Ok(returned) = tap_return_rx.try_recv()
                {
                    tap_producer = Some(returned);
                }
                match Decoder::new(Cursor::new(wav_bytes)) {
                    Ok(source) => {
                        if let Some(tap) = tap_producer.take() {
                            // CLONE_REASON: SyncSender nhẹ dùng để hoàn trả AudioTapProducer khi source phát xong.
                            let tapped =
                                TappedSource::new(source, tap, Some(tap_return_tx.clone()));
                            sink.append(tapped);
                        } else {
                            sink.append(source);
                        }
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
                if tap_producer.is_none()
                    && let Ok(returned) = tap_return_rx.try_recv()
                {
                    tap_producer = Some(returned);
                }
                if let Some(tap) = &mut tap_producer {
                    tap.on_eof();
                }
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
    use izumi_talk_bridge::audio_tap::create_audio_tap_pair;
    use rodio::buffer::SamplesBuffer;

    #[test]
    fn generation_check_drops_stale_chunks_after_barge_in() {
        assert!(is_generation_current(0, 0));
        assert!(is_generation_current(5, 5));
        assert!(!is_generation_current(4, 5));
        assert!(!is_generation_current(0, u64::MAX));
    }

    #[test]
    fn tapped_source_forwards_pcm_and_returns_producer_on_drop() {
        let (tx, mut rx, telemetry) = create_audio_tap_pair(24_000, 4096);
        telemetry.begin_utterance();
        let samples = vec![16_384_i16; 480];
        let buf = SamplesBuffer::new(1, 24_000, samples);
        let (ret_tx, ret_rx) = mpsc::sync_channel(1);

        {
            let mut tapped = TappedSource::new(buf, tx, Some(ret_tx));
            let count = (&mut tapped).take(480).count();
            assert_eq!(count, 480);
            assert!(telemetry.load_rms() > 0.1);
        }

        let drained = rx.drain_latest_window(480);
        assert_eq!(drained.len(), 480);
        assert!(telemetry.load_rms().abs() < f32::EPSILON);
        assert!(ret_rx.try_recv().is_ok());
    }
}
