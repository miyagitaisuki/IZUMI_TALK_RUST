# 03 — Tham khảo từ `blocksdevpro/boris-assistant`: Kiến trúc Rust Audio (`boris-audio`)

- **Repo gốc:** [https\://github.com/blocksdevpro/boris-assistant](https://github.com/blocksdevpro/boris-assistant) (Apache-2.0)  
- **Các file đã phân tích:** `crates/boris-audio/Cargo.toml`, `README.md`, `src/{service,input,output,devices,resampler}.rs`

## 1\. Stack Crate Rust thực chiến trên Windows 11

`boris-audio` đã kiểm chứng thực tế trên Windows với Tauri v2 bằng bộ 4 crate cực gọn:

- `cpal = "0.18"` — thu/phát âm thanh WASAPI trên Windows.  
- `rubato = "3.0"` — resample chất lượng cao từ sample rate phần cứng (44.1 / 48 kHz) về chuẩn **16 kHz mono** cho Whisper.  
- `sonora = "0.2"` — WebRTC Audio Processing Module (HPF \+ AGC2 \+ **AEC3**).  
- `crossbeam-channel` — kênh giao tiếp lock-free/bounded giữa Real-Time callback và Worker thread.

## 2\. Nguyên tắc vàng chống vỡ tiếng & chống treo UI (Real-Time Threading)

| Luồng | RT Callback (`cpal`) — CẤM BLOCK | Worker Thread |
| :---- | :---- | :---- |
| **Input (Mic)** | Chỉ chuyển mẫu sang `f32` \+ `try_send` vào bounded channel | Resample (`rubato`) → HPF/AGC2/AEC3 (`sonora`) → đẩy buffer cho STT |
| **Output (Loa)** | Chỉ rút mẫu PCM từ ring/channel \+ báo sự kiện `drain` bằng `try_send` | Nhận lệnh điều khiển (`play`, `append`, `pause`, `resume`, `Flush`) \+ resample 1 lần \+ gửi bản sao 16 kHz làm **AEC far-end** |

> **Bài học quan trọng cho Izumi Talk:** Không bao giờ thực hiện cấp phát lớn, khóa `Mutex` chờ lâu, ghi file hay gọi `.await` bên trong callback `cpal`.

## 3\. Chống tiếng loa lọt vào Mic (AEC3) & Barge-in sạch

- Khi AivisSpeech phát âm thanh ra loa, `boris-audio` copy một bản PCM 16 kHz đẩy sang làm tín hiệu tham chiếu (**AEC far-end**) đồng bộ với luồng thu mic. Nhờ vậy khi người học bấm mic ngắt lời giữa lúc NPC đang nói (hoặc dùng loa ngoài trên lớp học không đeo tai nghe), tiếng NPC không bị thu ngược vào Whisper.  
- **Lưu ý Noise Suppression:** `boris-audio` chủ động **tắt Noise Suppression** vì nó hay làm méo âm đầu của ASR (như Whisper/Parakeet), chỉ giữ HPF \+ AGC2 \+ AEC3.  
- **Control Transitions an toàn:** `stop` / `Flush` xả sạch hàng đợi âm thanh hiện tại ngay lập tức (\< 20ms) mà không làm sập luồng output đang mở.

## 4\. Ánh xạ sang `audio/` của Izumi Talk (16 GB RAM Safe)

- Giới hạn cứng kích thước `RecordingBuffer` tối đa **60 giây** ở 16 kHz mono `f32` (\~3.84 MB, hoặc `i16` \~1.92 MB) — ngăn chặn tuyệt đối tràn RAM nếu người học quên thả nút mic 20 phút.  
- Phát hiện lỗi thiết bị WASAPI trong error callback của `cpal` để phát sự kiện `AudioDeviceDisconnected` kích hoạt hot-swap về default device.