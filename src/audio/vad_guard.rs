//! Bộ đệm thu âm thuần (Pre-roll 300ms, RMS Silence Gate, Trần 60 giây & đóng gói WAV 16kHz).
//!
//! Tách hoàn toàn khỏi phần cứng `cpal` để unit test 100% không cần micro thật và giữ mỗi module <= 500 LOC.

use std::collections::VecDeque;

use crate::error::{AppError, AppResult};

/// Tần số mẫu chuẩn cho Whisper CUDA (16 kHz mono PCM16).
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Cấu hình thu âm Push-to-Talk an toàn trên 16 GB RAM.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureConfig {
    /// Thời lượng vòng đệm pre-roll giữ âm tiết đầu khi bấm mic (mặc định 300ms).
    pub pre_roll_ms: u64,
    /// Thời lượng tối đa của 1 lượt nói tính theo giây (mặc định 60s = ~1.92 MB PCM16).
    pub max_duration_sec: u64,
    /// Thời lượng tối thiểu để chống spam mic (mặc định 300ms).
    pub min_duration_ms: u64,
    /// Ngưỡng biên độ RMS tối thiểu (0.0..=1.0) để lọc clip im lặng (mặc định 0.008).
    pub min_rms: f32,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            pre_roll_ms: 300,
            max_duration_sec: 60,
            min_duration_ms: 300,
            min_rms: 0.008,
        }
    }
}

impl CaptureConfig {
    /// Xác thực cấu hình thu âm.
    pub fn validate(&self) -> AppResult<()> {
        if self.pre_roll_ms > 2_000 {
            return Err(AppError::invalid_input(
                "capture.pre_roll_ms",
                format!("pre_roll_ms={} vượt quá 2000ms", self.pre_roll_ms),
                "Đặt pre_roll_ms trong khoảng 0..=2000ms (mặc định 300ms).",
            ));
        }
        if !(5..=120).contains(&self.max_duration_sec) {
            return Err(AppError::invalid_input(
                "capture.max_duration_sec",
                format!(
                    "max_duration_sec={} nằm ngoài 5..=120",
                    self.max_duration_sec
                ),
                "Đặt max_duration_sec từ 5 đến 120 giây (mặc định 60s).",
            ));
        }
        if !self.min_rms.is_finite() || !(0.0..=1.0).contains(&self.min_rms) {
            return Err(AppError::invalid_input(
                "capture.min_rms",
                format!("min_rms={} không hợp lệ", self.min_rms),
                "Đặt min_rms trong 0.0..=1.0 (mặc định 0.008).",
            ));
        }
        Ok(())
    }
}

/// Kết quả sau khi người học thả nút Mic.
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureOutcome {
    /// Đạt ngưỡng độ dài và âm lượng — trả về WAV 16 kHz mono trong RAM.
    ValidWav {
        /// Dữ liệu tệp WAV sẵn sàng gửi Whisper CUDA.
        wav_bytes: Vec<u8>,
        /// Thời lượng thực tế tính theo mili-giây.
        duration_ms: u64,
        /// Biên độ RMS đo được (0.0..=1.0).
        rms: f32,
        /// `true` nếu lượt nói chạm trần `max_duration_sec` và tự động cắt.
        capped: bool,
    },
    /// Clip quá ngắn (< 300ms) hoặc im lặng — bỏ qua không gửi STT/LLM.
    TooShortOrSilent {
        /// Thời lượng thực tế tính theo mili-giây.
        duration_ms: u64,
        /// Biên độ RMS đo được.
        rms: f32,
    },
}

/// Bộ đệm ghi âm thuần giữ pre-roll 300ms và giới hạn cứng 60s PCM16.
#[derive(Debug)]
pub struct CaptureBuffer {
    config: CaptureConfig,
    pre_roll_cap: usize,
    max_samples: usize,
    pre_roll: VecDeque<i16>,
    recording: bool,
    capped: bool,
    captured: Vec<i16>,
}

impl CaptureBuffer {
    /// Tạo bộ đệm mới theo `CaptureConfig`.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::audio::vad_guard::{CaptureBuffer, CaptureConfig};
    ///
    /// let buf = CaptureBuffer::new(CaptureConfig::default());
    /// assert!(!buf.is_recording());
    /// ```
    #[must_use]
    pub fn new(config: CaptureConfig) -> Self {
        let pre_roll_cap = samples_for_ms(config.pre_roll_ms, TARGET_SAMPLE_RATE);
        let max_samples = samples_for_ms(
            config.max_duration_sec.saturating_mul(1_000),
            TARGET_SAMPLE_RATE,
        );
        Self {
            config,
            pre_roll_cap,
            max_samples,
            pre_roll: VecDeque::with_capacity(pre_roll_cap),
            recording: false,
            capped: false,
            captured: Vec::new(),
        }
    }

    /// Trả về `true` nếu đang trong trạng thái ghi âm.
    #[must_use]
    pub const fn is_recording(&self) -> bool {
        self.recording
    }

    /// Bắt đầu ghi âm mới, tự động ghép sẵn vòng đệm pre-roll 300ms vào đầu clip.
    pub fn start_recording(&mut self) {
        self.captured.clear();
        self.capped = false;
        self.recording = true;
        self.captured.extend(self.pre_roll.drain(..));
    }

    /// Nạp thêm mẫu 16 kHz mono; trả về `true` nếu vừa chạm trần `max_duration_sec`.
    pub fn absorb_mono_16k(&mut self, samples: &[i16]) -> bool {
        if !self.recording {
            if self.pre_roll_cap == 0 {
                return false;
            }
            for &s in samples {
                if self.pre_roll.len() >= self.pre_roll_cap {
                    let _ = self.pre_roll.pop_front();
                }
                self.pre_roll.push_back(s);
            }
            return false;
        }

        let remaining = self.max_samples.saturating_sub(self.captured.len());
        let to_take = remaining.min(samples.len());
        if let Some(slice) = samples.get(..to_take) {
            self.captured.extend_from_slice(slice);
        }
        if self.captured.len() >= self.max_samples {
            self.capped = true;
            return true;
        }
        false
    }

    /// Dừng ghi âm, kiểm tra RMS silence gate + độ dài tối thiểu và đóng gói WAV trong RAM.
    pub fn stop_and_encode_wav(&mut self) -> CaptureOutcome {
        self.recording = false;
        let duration_ms = duration_ms_for_samples(self.captured.len(), TARGET_SAMPLE_RATE);
        let rms = compute_rms_i16(&self.captured);

        if duration_ms < self.config.min_duration_ms || rms < self.config.min_rms {
            self.captured.clear();
            return CaptureOutcome::TooShortOrSilent { duration_ms, rms };
        }

        let wav_bytes = encode_pcm16_mono_wav(&self.captured, TARGET_SAMPLE_RATE);
        let capped = self.capped;
        self.captured.clear();
        CaptureOutcome::ValidWav {
            wav_bytes,
            duration_ms,
            rms,
            capped,
        }
    }
}

/// Chuyển đổi luồng `f32` nhiều kênh ở `src_rate` sang mono 16 kHz `i16` (zero indexing_slicing).
#[must_use]
pub fn downsample_to_mono_16k(interleaved_f32: &[f32], channels: usize, src_rate: u32) -> Vec<i16> {
    if interleaved_f32.is_empty() || channels == 0 || src_rate == 0 {
        return Vec::new();
    }

    let mono: Vec<f32> = interleaved_f32
        .chunks_exact(channels)
        .map(|frame| frame.iter().copied().sum::<f32>() / channels as f32)
        .collect();

    if src_rate == TARGET_SAMPLE_RATE {
        return mono.into_iter().map(f32_to_i16).collect();
    }

    let ratio = f64::from(src_rate) / f64::from(TARGET_SAMPLE_RATE);
    let out_len = ((mono.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let pos = (i as f64) * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - (idx as f64)) as f32;
        let s0 = mono.get(idx).copied().unwrap_or(0.0);
        let s1 = mono.get(idx + 1).copied().unwrap_or(s0);
        let interp = s0 + (s1 - s0) * frac;
        out.push(f32_to_i16(interp));
    }
    out
}

/// Tính biên độ RMS chuẩn hóa (0.0..=1.0) cho mảng PCM16.
#[must_use]
pub fn compute_rms_i16(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let norm = f64::from(s) / f64::from(i16::MAX);
            norm * norm
        })
        .sum();
    (sum_sq / (samples.len() as f64)).sqrt() as f32
}

/// Đóng gói mảng mẫu PCM16 mono thành tệp WAV chuẩn 44-byte header trong bộ nhớ RAM.
///
/// # Examples
/// ```
/// use izumi_talk_core::audio::vad_guard::encode_pcm16_mono_wav;
///
/// let wav = encode_pcm16_mono_wav(&[0, 1000, -1000], 16_000);
/// assert_eq!(wav.get(0..4), Some(b"RIFF".as_slice()));
/// assert_eq!(wav.len(), 44 + 6);
/// ```
#[must_use]
pub fn encode_pcm16_mono_wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_bytes = u32::try_from(samples.len().saturating_mul(2)).unwrap_or(u32::MAX);
    let riff_size = data_bytes.saturating_add(36);
    let byte_rate = sample_rate.saturating_mul(2);

    let mut out = Vec::with_capacity(44 + samples.len().saturating_mul(2));
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn f32_to_i16(sample: f32) -> i16 {
    let clamped = sample.clamp(-1.0, 1.0);
    (clamped * f32::from(i16::MAX)) as i16
}

fn samples_for_ms(ms: u64, rate: u32) -> usize {
    usize::try_from(ms.saturating_mul(u64::from(rate)) / 1_000).unwrap_or(usize::MAX)
}

fn duration_ms_for_samples(samples: usize, rate: u32) -> u64 {
    if rate == 0 {
        return 0;
    }
    let s = u64::try_from(samples).unwrap_or(u64::MAX);
    s.saturating_mul(1_000) / u64::from(rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_preserves_pre_roll_enforces_silence_gate_and_caps_duration() {
        let cfg = CaptureConfig {
            pre_roll_ms: 100,
            max_duration_sec: 5,
            min_duration_ms: 300,
            min_rms: 0.01,
        };
        let mut buf = CaptureBuffer::new(cfg);

        assert!(!buf.absorb_mono_16k(&vec![12_000_i16; 1_600]));
        buf.start_recording();
        assert!(!buf.absorb_mono_16k(&vec![10_000_i16; 6_400]));
        let outcome = buf.stop_and_encode_wav();
        assert!(matches!(
            outcome,
            CaptureOutcome::ValidWav {
                duration_ms: 500,
                capped: false,
                ..
            }
        ));

        buf.start_recording();
        let _ = buf.absorb_mono_16k(&vec![0_i16; 8_000]);
        assert!(matches!(
            buf.stop_and_encode_wav(),
            CaptureOutcome::TooShortOrSilent { .. }
        ));

        buf.start_recording();
        assert!(buf.absorb_mono_16k(&vec![8_000_i16; 100_000]));
        assert!(matches!(
            buf.stop_and_encode_wav(),
            CaptureOutcome::ValidWav { capped: true, .. }
        ));
    }

    #[test]
    fn downsample_and_wav_encoding_handle_empty_and_stereo_48k() {
        assert!(downsample_to_mono_16k(&[], 2, 48_000).is_empty());
        let stereo_48k = vec![0.5_f32; 960];
        let mono_16k = downsample_to_mono_16k(&stereo_48k, 2, 48_000);
        assert_eq!(mono_16k.len(), 160);

        let wav = encode_pcm16_mono_wav(&mono_16k, TARGET_SAMPLE_RATE);
        assert_eq!(wav.get(0..4), Some(b"RIFF".as_slice()));
        assert_eq!(wav.len(), 44 + 320);
    }
}
