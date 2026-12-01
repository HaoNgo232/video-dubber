# 02: Transcriber Seam with Local-First Whisper & API Fallback

**What to build:** Add the `Transcriber` seam and `HybridTranscriber` adapter that extracts 16kHz mono audio via `ffmpeg`, runs Local Whisper by default with retries, and automatically falls back to an OpenAI-compatible `/v1/audio/transcriptions` endpoint when local transcription is unavailable or fails repeatedly. Expose STT settings in `AppConfig` and Settings tab, plus informative status in `check_environment`.

**Blocked by:** 01 (Video-First Scan & Missing-Subtitle UI State)

**Status:** ready-for-agent

- [ ] `Transcriber` trait and STT config fields (`stt_provider`, `stt_api_url`, `stt_api_key`, `stt_model`) are added cleanly.
- [ ] `HybridTranscriber` tries Local Whisper first with retries, then falls back to `/v1/audio/transcriptions` (with cancellable retries) on missing binary or repeated local failure.
- [ ] `check_environment` reports Local Whisper availability without blocking execution when API fallback is available.
- [ ] Automated tests verify local->API fallback behavior and error reporting without network or real Whisper binaries.
