# 01 — Tham khảo từ `yeshsanchez/Kaiwa`: Sư phạm, Prompting, Sửa lỗi & AivisSpeech

- **Repo gốc:** [https\://github.com/yeshsanchez/Kaiwa](https://github.com/yeshsanchez/Kaiwa)  
- **Các file đã trích xuất & học hỏi:** `server/prompts.py`, `server/scenarios.py`, `server/jp.py`, `server/tts.py`, `server/stt.py`, `server/backup.py`

## 1\. Hệ thống phân tầng trình độ (`LEVEL_GUIDE` từ `server/prompts.py`)

Kaiwa kiểm soát độ khó rất chặt bằng mô tả định lượng theo từng cấp JLPT (áp dụng trực tiếp vào trường `level` trong `lessons` của Izumi Talk):

- **N5:** Câu cực ngắn (5–10 từ), chỉ dùng từ vựng hằng ngày, thể ngắn hiện tại/quá khứ và `です/ます`, tránh từ nặng Kanji và thành ngữ.  
- **N4:** Câu đơn với liên kết cơ bản (`て-form`, `から`, `けど`), mỗi câu đúng 1 ý.  
- **N3:** Tiếng Nhật đời thường tự nhiên, có câu ghép, tránh từ hiếm/văn viết và kính ngữ dày đặc.  
- **N2:** Nói tự nhiên như người bản xứ, có thể thân mật và thành ngữ thông dụng.  
- **N1 / Business:** Tự nhiên hoàn toàn, dùng kính ngữ (`keigo`) và sắc thái phù hợp ngữ cảnh.

## 2\. Các quy tắc vàng trong System Prompt hội thoại (Áp dụng cho Lane A)

1. **Chào theo giờ & không chào lặp:** Truyền khung giờ hiện tại (`morning/afternoon/evening/late night`) để tránh chào `おはよう` vào buổi tối; chỉ chào duy nhất ở lượt 1, từ lượt 2 trở đi tuyệt đối không chào lại.  
2. **Kỹ thuật Recasting (không giảng đạo trong thoại):** Khi học viên nói sai, NPC **không lên lớp sửa lỗi trực tiếp** trong câu thoại mà tự lồng cách nói đúng một cách tự nhiên vào lời đáp. Phần giải thích lỗi bằng tiếng Việt đẩy hoàn toàn sang **Async Coach Lane** của Izumi Talk.  
3. **Chống reaction giả tạo:** Chỉ dùng tối đa 1 từ cảm thán ngắn (`すごい`, `いいですね`, `へえ`, `そうなんだ`) khi thực sự cần, không lặp cùng 1 từ 2 lượt liên tiếp.  
4. **STAY IN THE SCENE:** Khóa cứng vai diễn và bối cảnh. Nếu người học lái sang chủ đề khác hoặc nói tiếng Việt, NPC phản hồi ngắn đúng vai bằng **100% tiếng Nhật** rồi kéo về mục tiêu của bài (khớp hoàn toàn Luật cứng \#15 của Izumi Talk).  
5. **Khi người học bị bí:** Đặt câu hỏi đóng hoặc đưa 2 lựa chọn A/B đơn giản để giữ nhịp gọi.

## 3\. Kỹ thuật tiền xử lý STT & TTS thực chiến (`server/stt.py` & `server/tts.py`)

- **Xóa artifact của Whisper (`stt.py`):** Whisper hay sinh các nhãn phi ngôn ngữ như `[音楽]`, `(笑い)`, `【拍手】`. Cần lọc sạch trước khi đưa vào LLM:

```
[\[(（【][^\])）】]*[\])）】]
```

- **Làm sạch văn bản trước khi gọi AivisSpeech (`tts.py`):** Xóa ký tự Markdown (`*_#`\~\>\|`) và các dải Unicode Emoji để AivisSpeech` :10101\` không đọc lỗi hoặc vấp nhịp.  
- **Tích hợp AivisSpeech (`tts.py`):** Kaiwa định nghĩa trực tiếp `"aivis": ("AivisSpeech", "http://localhost:10101")` chung giao thức VOICEVOX (`GET /version`, `GET /speakers`, `POST /audio_query`, `POST /synthesis`) và cache WAV theo `(text, voice, speed, intonation)`.

## 4\. Xử lý Tiếng Nhật & Furigana (`server/jp.py`)

- **Bẫy tách từ:** Không dùng bộ chuyển đổi đọc thô theo từng ký tự vì dễ cắt sai ranh giới từ ghép Kanji (ví dụ `ご飯食べた` bị đọc sai nếu không tokenize trước).  
- **Quy tắc trợ từ:** Xử lý riêng trợ từ `は → わ`, `へ → え`, `を → お` khi gắn phiên âm/furigana.  
- **Ứng dụng vào Izumi Talk:** Ở Rust có thể dùng crate tokenizer nhẹ (`lindera` với từ điển IPADIC nhúng) hoặc nhận định dạng `漢字{かな}` từ Coach Lane rồi render thẳng sang `<ruby>漢字<rt>かな</rt></ruby>` trên React WebView2.