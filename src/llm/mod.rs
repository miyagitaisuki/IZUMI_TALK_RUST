//! Tầng xử lý mô hình ngôn ngữ Bonsai 2.5 27B: SSE client, bộ tách mệnh đề và phòng thủ prompt injection.

pub mod bonsai_client;
pub mod sanitizer;
pub mod segmenter;
