# ADR-0003: Video-First Scanning and Local-First Auto-Subtitle Generation

- **Status**: Accepted
- **Date**: 2026-12-01

## Context

Previously, `scan_course` discovered Lessons by walking `.srt` files and matching them to videos. Videos lacking a Source Subtitle were completely invisible in the UI and CLI, forcing users to generate subtitles externally before using `video-dubber`.

## Decision

1. **Video-First Discovery**:
   - `scan_course` walks supported video files (`.mp4`, `.mkv`, `.webm`) as the primary source of truth (while remaining compatible with standalone `.srt` files if present).
   - A video without a valid Source Subtitle (`.srt` beside the video or in `output_dir`) is surfaced with the status `Chưa có phụ đề` (`MissingSubtitle`) and a dedicated UI filter pill.
2. **Testable `Transcriber` Seam**:
   - Introduce a `Transcriber: Sync` trait behind `DubEngine` (`transcribe_video(cfg, video_path, cancel_flag) -> Result<Vec<SrtEntry>, String>`).
   - Production `HybridTranscriber` extracts 16kHz mono audio via `ffmpeg` and runs **Local Whisper** (`whisper-cli` / `faster-whisper`) by default.
   - If the local binary is unavailable or fails after consecutive retries, it automatically falls back to an OpenAI-compatible `/v1/audio/transcriptions` endpoint (9Router or Groq Whisper API).
3. **Seamless 3-Stage Execution**:
   - `DubEngine::translate_lesson` checks for a valid Source Subtitle; if missing and a video exists, it invokes `Transcriber`, persists the generated `.srt` atomically into `output_dir`, and proceeds directly to translation and TTS.

## Consequences

- Any video folder can be dropped into `video-dubber` regardless of whether `.srt` files exist.
- Offline privacy and zero API cost are preserved by default via Local Whisper, while still recovering automatically via API fallback when local tools are missing.
- All transcription, retry, and fallback paths remain 100% testable via Fake Adapters.
