# 02 — Tham khảo từ `animede/Realtime_Narration_Video`: Cắt Mệnh đề Tiếng Nhật & AivisSpeech

- **Repo gốc:** [https\://github.com/animede/Realtime\_Narration\_Video](https://github.com/animede/Realtime_Narration_Video) (Apache-2.0)  
- **Các file đã phân tích:** `app/chunker.py`, `app/tts.py`, `app/llm.py`

## 1\. Tại sao bắt buộc phải cắt mệnh đề phía Rust?

Theo tài liệu chính chủ `Aivis-Project/AivisSpeech-Engine`, AivisSpeech **không hỗ trợ** `POST /streaming_synthesis` và `POST /cancellable_synthesis` (trả `501 Not Implemented`). Để đạt độ trễ **\< 3.0 giây** trên RTX 5060 Ti, Rust phải vừa đọc SSE stream từ `llama-server` (Bonsai 2.5) vừa cắt từng câu ngắn đẩy gối đầu sang AivisSpeech `:10101`.

## 2\. Thuật toán cắt câu tự nhiên (`app/chunker.py`)

Nguyên tắc đúc kết từ thử nghiệm thực tế của tác giả (2026-09-14):

> **Không bao giờ cắt ngang giữa từ chỉ vì chạm giới hạn số ký tự** — một vết cắt gượng gạo giữa từ nghe khó chịu hơn rất nhiều so với chờ thêm vài trăm mili-giây.

Logic cắt 2 tầng trong `split_sentences(text, max_chars=48)`:

1. **Tầng 1 (Tách câu chuẩn):** Tách tại dấu kết câu tiếng Nhật/Anh hoặc xuống dòng: `(?<=[。！？!?])(?:[　 	]*| +)| +`  
2. **Tầng 2 (Tách phụ cho câu dài \> 48 ký tự):** Tìm vị trí dấu phẩy/hai chấm gần mốc `max_chars` nhất trong tập `、，,；;：:` để tách. Nếu câu dài nhưng không có dấu ngắt nào, **giữ nguyên cả câu** thay vì cắt ngang từ.

## 3\. Quy trình gọi AivisSpeech Engine (`app/tts.py`)

1. `POST http://127.0.0.1:10101/audio_query?text=<clause>&speaker=<id>` → nhận JSON `AudioQuery`.  
2. Tinh chỉnh `speedScale` trên JSON nhận được trước khi tổng hợp (ví dụ: `0.92` cho học viên N5 nghe rõ, `1.0`–`1.05` cho N3–N2). *Cảnh báo từ AivisSpeech Engine:* Không đẩy `intonationScale` quá cao vì Style-Bert-VITS2 sẽ bị méo giọng.  
3. `POST http://127.0.0.1:10101/synthesis?speaker=<id>` với body JSON `AudioQuery` → nhận `bytes` WAV chuẩn (24 kHz mono PCM16).  
4. **Cờ khởi động bắt buộc:** Chạy AivisSpeech với `--load_all_models` để nạp sẵn model vào bộ nhớ, tránh khựng 2–3 giây ở lượt nói đầu tiên.

## 4\. Ánh xạ sang `llm/segmenter.rs` của Izumi Talk (Rust 2024\)

- Kết hợp tầng cắt dấu câu của `Realtime_Narration_Video` với bộ lọc `<think>...</think>` của `mika` (`stream_sentences.rs`).  
- Tách thẻ biểu cảm `[E01]`–`[E10]` ngay ở 12 ký tự đầu của stream để bắn event đổi sprite cho React UI trước cả khi câu 1 tổng hợp xong WAV.  
- Đẩy từng mệnh đề vào `tokio::sync::mpsc::channel::<TtsJob>(8)` để `tts/aivis_client.rs` tổng hợp gối đầu câu 2 trong lúc `rodio` đang phát câu 1\.