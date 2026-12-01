# 03: Three-Stage Pipeline Integration (STT -> Translate -> TTS)

**What to build:** Integrate `Transcriber` into `DubEngine` so videos marked `Chưa có phụ đề` automatically run transcription (`LessonStage::Transcribing` / `"Đang tạo phụ đề..."`), persist the generated Source Subtitle atomically, and flow seamlessly into translation and TTS across both GUI and CLI.

**Blocked by:** 02 (Transcriber Seam with Local-First Whisper & API Fallback)

**Status:** ready-for-agent

- [ ] `DubEngine` invokes `Transcriber` when `has_source_srt` is false, writes `.srt` atomically, and transitions to `Translating` -> `QueuedForTts` -> `Synthesizing` -> `Done`.
- [ ] GUI displays `Đang tạo phụ đề...` in real time during transcription.
- [ ] Integration tests with `FakeTranscriber` verify full 3-stage execution, atomic `.srt` persistence, and error/cancel isolation when transcription fails.
- [ ] Full `cargo test` and `cargo clippy --all-targets -- -D warnings` pass cleanly.
