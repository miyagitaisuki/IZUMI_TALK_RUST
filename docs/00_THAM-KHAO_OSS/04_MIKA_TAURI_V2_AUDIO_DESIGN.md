# 04 — Tham khảo từ `juninmd/mika`: Thiết kế Voice & Expression trên Tauri v2

- **Repo gốc:** [https\://github.com/juninmd/mika](https://github.com/juninmd/mika)  
- **Các file đã phân tích:** `modules/voice/auto_speak/stream_sentences.rs`, `expression_sync.rs`, `barge_in_recorder.rs`, `pcm_wav.rs`, `turn_timing.rs`, `events/bus.rs`

## 1\. Tách câu Streaming & Lọc khối suy luận (`stream_sentences.rs`)

- **Regex ranh giới câu hỗ trợ sẵn tiếng Nhật:**

```rust
r#"[。！？]+[」』）”’"')\]]*|[.!?…][\s"'”’)\]]|
```

"\#

````
Chú ý nhóm `[」』）”’"')\]]*` ngay sau `。！？` giúp giữ dấu ngoặc đóng tiếng Nhật đi liền câu trước thay vì đẩy sang câu sau làm hỏng TTS.
- **Lọc sạch block suy luận (`strip_reasoning_spans`):** Loại bỏ hoàn toàn `<think>...</think>`, `<thinking>...</thinking>`, `<reasoning>...</reasoning>` ngay giữa stream. **Cực kỳ quan trọng với Bonsai 2.5 27B** để phòng trường hợp model lỡ phát ra thẻ thinking dù đã tắt `reasoning_effort`, tuyệt đối không cho AivisSpeech đọc thành tiếng.
- **Nhận thức khối mã (` ``` `):** Không coi dấu xuống dòng bên trong code fence là dấu kết câu.

## 2. Đồng bộ Biểu cảm Nhân vật không nhấp nháy (`expression_sync.rs`)
- **Kiến trúc Pure Core / Impure Shell:** Tách `PureExpressionSync` thành máy trạng thái thuần (không chứa `EventBus`, không chứa `tokio::time::sleep`) → test unit đạt **95–100% coverage** siêu nhanh và deterministically.
- **Debounce 800ms khi quay về `Idle`:** Khi câu 1 vừa đọc xong (`SpeechFinished`) và câu 2 sắp bắt đầu sau ~200–400ms, nếu đổi ngay về `Idle` thì sprite nhân vật sẽ bị chớp giật khó chịu. `expression_sync.rs` trì hoãn 800ms mới về `Idle`; nếu câu 2 phát tín hiệu `SpeechStarted` trong khoảng 800ms đó thì hủy hẹn giờ ngay!
- **Áp dụng vào Izumi Talk:** Dùng đúng mẫu `PureExpressionSync` + debounce 800ms để giữ sprite biểu cảm `E01`–`E10` mượt mà suốt 1 lượt nói nhiều mệnh đề.

## 3. Ghi âm Barge-in không mất âm tiết đầu (`barge_in_recorder.rs`)
- **Vòng đệm Pre-roll 300ms:** Giữ một `VecDeque<i16>` cố định dung lượng `4,800` mẫu (300ms ở 16 kHz mono). Khi sự kiện ngắt lời (`FORCE_STOP_TTS` / Push-to-Talk) kích hoạt, ghép luôn 300ms trước đó vào đầu clip để không bị cụt phụ âm đầu (rất hay gặp khi người học bấm mic hơi trễ nửa nhịp).
- **Quy tắc chống rơi mẫu âm thanh:** Không bao giờ đẩy PCM thô đi qua `tokio::sync::broadcast` (vì `broadcast` sẽ bỏ gói khi subscriber chậm làm méo tiếng Whisper). Chỉ dùng `EventBus` (`broadcast`) cho tín hiệu nhẹ (UI state, sprite change, telemetry), còn PCM thô truyền trực tiếp qua lời gọi đồng bộ hoặc bounded `mpsc`.

## 4. Ghi chú tuân thủ Guardrails khi học từ `mika`
- `mika` dùng `.expect(...)` trong một số chỗ khởi tạo `LazyLock<Regex>` và `captures.get(0)`. Khi triển khai trong `IZUMI_TALK_RUST`, bắt buộc thay bằng xử lý `Result`/`Option` chuẩn theo **Rule 1** (không `unwrap`/`expect`/`panic!` trong business logic).
````

