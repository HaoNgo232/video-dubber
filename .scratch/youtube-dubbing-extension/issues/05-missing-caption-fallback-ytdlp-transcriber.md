# 05: Missing Caption Fallback via yt-dlp and Transcriber

**What to build:** Support YouTube videos that have zero `Caption Tracks` (neither manual nor `kind: "asr"`) by adding `POST /api/transcribe-url` to the **Companion Server**, extracting audio via `yt-dlp`, running the existing `Transcriber` (`Local Whisper` or `STT Endpoint`), and returning segmented `Cues` to the extension's dubbing pipeline.

**Blocked by:** 01: Companion Server and Cue Batch API

**Status:** ready-for-agent

- [ ] `GET /health` accurately reports `yt_dlp_available` and `transcriber_available` capabilities.
- [ ] When YouTube `captionTracks` is empty, the extension offers/triggers fallback transcription via `POST /api/transcribe-url` with clear progress feedback.
- [ ] Companion Server extracts audio via `yt-dlp` (abstracted behind a trait seam) and transcribes it using the existing `Transcriber` seam, returning segmented `Cues`.
- [ ] Missing `yt-dlp` or missing `Transcriber` returns an actionable, user-friendly error message without crashing the server.
- [ ] Rust tests verify fallback orchestration, error handling, and cancellation using mocked `yt-dlp` and `Transcriber` seams.
