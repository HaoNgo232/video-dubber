# Course Dubber v2 — Specification

## 1. Architecture (`codebase-design`)

- **`src/srt.rs`**: Pure SRT parser, formatter, and timestamp math.
- **`src/seams.rs`**: Defines the 3 traits (`Translator`, `TtsEngine`, `AudioProcessor`) + `AppConfig`, `LessonItem`, `LessonResult`, and `DubEvent`.
- **`src/adapters.rs`**: Concrete production adapters (`HttpTranslator`, `HttpTtsEngine`, `FfmpegAudioProcessor`) + `scan_course` + `launch_vlc` (with `--no-sub-autodetect-file`).
- **`src/engine.rs`**: Deep module `DubEngine` implementing:
  - Batch translation (30 cues/batch) with JSON fence stripping and validation.
  - Short-cue merging (`< 2000ms`, gap `<= 1000ms`, max `12000ms`) for TTS Utterances while preserving original `.vi.srt` Cues.
  - PCM silence trimming (`|sample| <= 180`), `atempo` speed fitting (default `1.4`, max `1.5`), `3ms` edge crossfade/fade (144 samples at 48kHz), and timeline mixing.
  - Automatic fallback to `edge-tts/vi-VN-NamMinhNeural` on `429` / `5xx`.
  - `only_translate` mode (skips TTS & audio encoding).
- **`src/cli.rs`**: Headless CLI handler supporting:
  - `--cli`, `--input`, `--output`, `--url`, `--key`, `--chat-model`, `--tts-model`, `--max-speed`
  - `--filter <substring>`: process only matching lessons
  - `--only-translate`: translate `.vi.srt` only
  - `--limit <N>`: cap number of lessons
  - `--json`: emit structured JSON lines per lesson + final summary JSON
  - Exit code `0` on full success, `1` if any lesson fails or no lessons/invalid config.
- **`ui/app.slint` & `src/main.rs`**:
  - Focused main view: Course folder bar, `Quét`, `Chạy` / `Dừng`, `Chạy lại lỗi`, `⚙ Cài đặt` toggle, `Xem Log` toggle, status filter pills (`Tất cả`, `Chưa làm`, `Lỗi`, `Hoàn tất`), search box, clean lesson list with `Mở VLC`.
  - Collapsible Settings panel (auto-opens only if `NINEROUTER_KEY` is missing): friendly voice presets (`Giọng Nam (Edge TTS)`, `Giọng Nữ (Edge TTS)`, `Google TTS`, `VieNeu-TTS`, `Tùy chỉnh`), Chat Model presets, `max_speed` selector, Output folder + `Mở thư mục Output`.
  - Auto-reads `NINEROUTER_KEY` from environment if saved key is empty.

## 2. QA Test Requirements

QA suite (`tests/` or `#[cfg(test)]`) must verify:
1. SRT parsing edge cases (BOM, CRLF, missing text, dot timestamps, empty files).
2. Short-cue merging rules (boundary `< 2000ms`, gap `> 1000ms` not merged, `> 12000ms` split, punctuation joining).
3. PCM silence trimming & 3ms fade-in/out edge smoothing.
4. `DubEngine` happy path with Fake Adapters (`only_translate = false` and `only_translate = true`).
5. `DubEngine` error triggers:
   - Translator HTTP 401/500 & malformed JSON response.
   - Primary TTS `429` triggering automatic fallback to `edge-tts/vi-VN-NamMinhNeural`.
   - Primary + Fallback both failing → returns structured error without panicking.
   - Audio longer than Allowed Window → triggers `atempo` factor `<= max_speed` and clamps cleanly without buffer overflow.
   - Cancellation flag mid-lesson → aborts cleanly.
6. CLI `--json`, `--filter`, `--only-translate`, and exit code behavior.
