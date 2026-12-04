//! Máy trạng thái thuần cho phiên luyện nói Izumi Talk (Mục tiêu coverage >= 95%).
//!
//! Không chứa I/O, không lock, không panic; mọi chuyển trạng thái hợp lệ/bất hợp lệ đều xác định.

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

/// Trạng thái hợp lệ của một phiên gọi luyện nói Visual Novel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallState {
    /// Đang kiểm tra 3 dịch vụ AI và xung đột GPU trước khi bắt đầu.
    PreflightCheck,
    /// Đã vượt qua Preflight, sẵn sàng mở phiên học.
    Ready,
    /// Đang chờ người học nhấn giữ mic hoặc bấm gợi ý.
    WaitingUser,
    /// Đang thu âm giọng nói người học (Push-to-Talk).
    Recording,
    /// Đang gửi âm thanh sang Whisper CUDA để nhận diện.
    Transcribing,
    /// Đang nhận SSE stream từ Bonsai 2.5 và tách mệnh đề đầu tiên.
    StreamingReply,
    /// Đang phát giọng AivisSpeech (cho phép user nhấn mic barge-in).
    Speaking,
    /// Đang tổng hợp báo cáo đánh giá cuối buổi học.
    GeneratingSummary,
    /// Phiên học đã hoàn tất và lưu vào SQLite.
    Completed,
}

/// Sự kiện kích hoạt chuyển trạng thái của máy trạng thái phiên gọi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEvent {
    /// Preflight 3 dịch vụ thành công và 0 xung đột GPU.
    PreflightPassed,
    /// Bắt đầu phiên luyện nói mới.
    StartSession,
    /// Người học nhấn giữ nút Mic (kể cả khi ngắt lời lúc `Speaking`).
    MicPressed,
    /// Người học thả nút Mic với âm thanh hợp lệ (>= 300ms, đủ biên độ RMS).
    MicReleasedValid,
    /// Người học thả nút Mic nhưng clip quá ngắn hoặc im lặng.
    MicReleasedEmpty,
    /// Whisper CUDA trả về bản chữ hợp lệ.
    TranscriptReady,
    /// Whisper CUDA lỗi hoặc timeout (yêu cầu người học nói lại).
    AsrFailed,
    /// Đã đẩy mệnh đề tiếng Nhật đầu tiên sang AivisSpeech.
    FirstClauseDispatched,
    /// Hoàn tất lượt thoại hiện tại.
    TurnCompleted {
        /// `true` nếu đã đạt `max_turns` hoặc hoàn thành toàn bộ chặng.
        reached_end: bool,
    },
    /// Người dùng chủ động bấm kết thúc cuộc gọi.
    EndRequested,
    /// Đã lưu xong báo cáo tổng kết vào SQLite.
    SummaryPersisted,
}

/// Hàm chuyển trạng thái thuần (pure function).
///
/// # Examples
/// ```
/// use izumi_talk_core::conversation::state_machine::{CallEvent, CallState, transition};
///
/// assert_eq!(
///     transition(CallState::WaitingUser, CallEvent::MicPressed).ok(),
///     Some(CallState::Recording)
/// );
/// assert_eq!(
///     transition(CallState::Speaking, CallEvent::MicPressed).ok(),
///     Some(CallState::Recording)
/// );
/// ```
pub fn transition(current: CallState, event: CallEvent) -> AppResult<CallState> {
    match (current, event) {
        (CallState::PreflightCheck, CallEvent::PreflightPassed) => Ok(CallState::Ready),
        (CallState::Ready, CallEvent::StartSession) => Ok(CallState::WaitingUser),
        (CallState::WaitingUser | CallState::Speaking, CallEvent::MicPressed) => {
            Ok(CallState::Recording)
        }
        (CallState::Recording, CallEvent::MicReleasedValid) => Ok(CallState::Transcribing),
        (CallState::Recording, CallEvent::MicReleasedEmpty) => Ok(CallState::WaitingUser),
        (CallState::Transcribing, CallEvent::TranscriptReady) => Ok(CallState::StreamingReply),
        (CallState::Transcribing, CallEvent::AsrFailed) => Ok(CallState::WaitingUser),
        (CallState::StreamingReply, CallEvent::FirstClauseDispatched) => Ok(CallState::Speaking),
        (
            CallState::Speaking | CallState::StreamingReply,
            CallEvent::TurnCompleted { reached_end: false },
        ) => Ok(CallState::WaitingUser),
        (
            CallState::Speaking | CallState::StreamingReply,
            CallEvent::TurnCompleted { reached_end: true },
        )
        | (CallState::WaitingUser, CallEvent::EndRequested) => Ok(CallState::GeneratingSummary),
        (CallState::GeneratingSummary, CallEvent::SummaryPersisted) => Ok(CallState::Completed),
        _ => Err(AppError::invalid_input(
            "state_machine.transition",
            format!("Chuyển trạng thái không hợp lệ: {current:?} + {event:?}"),
            "Giữ nguyên trạng thái hiện tại và đồng bộ lại giao diện từ snapshot AppState.",
        )),
    }
}

/// Tiến độ lượt thoại và chặng (Milestone) của phiên học hiện tại.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionProgress {
    /// Số lượt đã hoàn tất (bắt đầu từ 0).
    pub completed_turns: u32,
    /// Số lượt tối đa của bài học (thường 12–20).
    pub max_turns: u32,
    /// Chỉ số chặng hiện tại (0-based).
    pub current_milestone_idx: usize,
    /// Tổng số chặng của bài học.
    pub total_milestones: usize,
}

impl SessionProgress {
    /// Khởi tạo bộ theo dõi tiến độ phiên học.
    ///
    /// # Examples
    /// ```
    /// use izumi_talk_core::conversation::state_machine::SessionProgress;
    ///
    /// let mut p = SessionProgress::new(16, 4);
    /// assert!(!p.record_turn());
    /// assert_eq!(p.completed_turns, 1);
    /// ```
    #[must_use]
    pub fn new(max_turns: u32, total_milestones: usize) -> Self {
        Self {
            completed_turns: 0,
            max_turns: max_turns.max(1),
            current_milestone_idx: 0,
            total_milestones,
        }
    }

    /// Ghi nhận thêm 1 lượt hoàn tất; trả về `true` nếu phiên đã chạm mốc kết thúc.
    pub fn record_turn(&mut self) -> bool {
        self.completed_turns = self.completed_turns.saturating_add(1);
        self.completed_turns >= self.max_turns
    }

    /// Chuyển sang chặng kế tiếp (không vượt quá `total_milestones`).
    pub fn advance_milestone(&mut self) {
        if self.total_milestones > 0 && self.current_milestone_idx + 1 < self.total_milestones {
            self.current_milestone_idx += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_full_session_lifecycle() {
        let mut s = CallState::PreflightCheck;
        let steps = [
            (CallEvent::PreflightPassed, CallState::Ready),
            (CallEvent::StartSession, CallState::WaitingUser),
            (CallEvent::MicPressed, CallState::Recording),
            (CallEvent::MicReleasedValid, CallState::Transcribing),
            (CallEvent::TranscriptReady, CallState::StreamingReply),
            (CallEvent::FirstClauseDispatched, CallState::Speaking),
            (
                CallEvent::TurnCompleted { reached_end: false },
                CallState::WaitingUser,
            ),
            (CallEvent::EndRequested, CallState::GeneratingSummary),
            (CallEvent::SummaryPersisted, CallState::Completed),
        ];
        for (ev, expected) in steps {
            let next = transition(s, ev);
            assert!(matches!(next, Ok(st) if st == expected));
            if let Ok(st) = next {
                s = st;
            }
        }
    }

    #[test]
    fn barge_in_empty_mic_and_asr_failure_recovery() {
        assert_eq!(
            transition(CallState::Speaking, CallEvent::MicPressed).ok(),
            Some(CallState::Recording)
        );
        assert_eq!(
            transition(CallState::Recording, CallEvent::MicReleasedEmpty).ok(),
            Some(CallState::WaitingUser)
        );
        assert_eq!(
            transition(CallState::Transcribing, CallEvent::AsrFailed).ok(),
            Some(CallState::WaitingUser)
        );
        assert_eq!(
            transition(
                CallState::Speaking,
                CallEvent::TurnCompleted { reached_end: true }
            )
            .ok(),
            Some(CallState::GeneratingSummary)
        );
    }

    #[test]
    fn rejects_invalid_transitions() {
        assert!(transition(CallState::PreflightCheck, CallEvent::MicPressed).is_err());
        assert!(transition(CallState::Completed, CallEvent::StartSession).is_err());
        assert!(transition(CallState::WaitingUser, CallEvent::SummaryPersisted).is_err());
        assert!(transition(CallState::Recording, CallEvent::EndRequested).is_err());
    }

    #[test]
    fn session_progress_handles_zero_milestones_and_large_turns() {
        let mut zero_ms = SessionProgress::new(2, 0);
        zero_ms.advance_milestone();
        assert_eq!(zero_ms.current_milestone_idx, 0);
        assert!(!zero_ms.record_turn());
        assert!(zero_ms.record_turn());

        let mut p = SessionProgress::new(16, 3);
        for _ in 0..10 {
            p.advance_milestone();
        }
        assert_eq!(p.current_milestone_idx, 2);
    }
}
