# Spec: Ổn định + Style Editor (Video Dubber)

Mục tiêu: chạy ổn định trước, tính năng khác sau.

## Phạm vi IN

1. Timeout dài + kill thật + dọn `.tmp`.
2. Cancel giữa chừng lan tới worker/child/scheduler.
3. RAM video dài: stream/chunk, không PCM full-video.
4. Companion: giữ loopback-only + CORS mở, không auth (rủi ro đã chấp nhận).
5. MV3: re-attach overlay, fetch có deadline, resume sau auto-pause.
6. Cache OPFS + transcript segmentation.
7. Style editor modal: font-size + max-chars/cue + preview.

## OUT (spec sau)

Đa site, glossary, voice clone, tách nhạc, local player, 49 locale, account/cloud.

## Timeout chốt

- FFmpeg/Whisper/yt-dlp: 30 phút, quá kill child, báo lỗi rõ.
- Health: 10s. Dub-batch/transcribe: 10 phút.
- Header HTTP: cap 64KB. Body giữ 16MB.
- Mọi fetch extension có AbortController deadline riêng.

## Cancel

- Stop desktop kill child đang chạy, xóa `.tmp`, trạng thái về idle.
- Extension abort in-flight dub-batch, clear backoff, status rõ.
- Quit không để orphan process.

## RAM

- Bỏ `vec![0; total_samples]` full-video (`src/engine.rs:478-480`).
- Encode stream theo chunk, cap số cue/response dub-batch.
- Mục tiêu: video 4h không abort.

## Companion giữ mở

- Bind `127.0.0.1`, giữ `Access-Control-Allow-Origin: *`.
- Ghi nhận: web bất kỳ gọi được API local, đốt API key user. Chấp nhận vì tiện dev.

## MV3 ổn định

- Re-attach overlay root khi SPA đổi player.
- Guard SW suspend: fallback timedtext/baseUrl.
- Auto-pause có resume khi user bấm play/seek.
- `JSON.parse` timedtext có guard + fallback transcribe-url.
- Chỉ mount poller trên trang video.

## Style editor modal (popup)

- Mở thẳng vào nội dung, không hero/banner.
- Controls: font-size slider (px), max-chars/cue, max lines, màu chữ/nền, vị trí (segmented top/bottom), bật/tắt VI-only/bilingual (segmented).
- Preview trực tiếp 1 cue mẫu tiếng Việt, 1 CTA chính "Áp dụng".
- Lưu `chrome.storage.local`, overlay đọc ngay, desktop dùng cùng setting khi xuất `.vi.srt` (wrap theo max-chars).
- Không preset, không per-video style ở spec này.

## Verify

`cargo clippy --all-targets -- -D warnings && cargo test`; `npm test`; build chrome; e2e fixture + smoke; manual video dài + kill giữa chừng + quit giữa chừng.

## Files chạm

`src/adapters.rs`, `src/engine.rs`, `src/server.rs`, `src/main.rs`, `src/srt.rs`, `extension/src/lib/companionClient.ts`, `extension/src/lib/dubbingScheduler.ts`, `extension/src/content/*`, `extension/src/popup/*`, `extension/src/shared/storage.ts`.
