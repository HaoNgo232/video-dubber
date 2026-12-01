Status: ready-for-agent

# Auto-Subtitle Generation (STT) & Missing-Subtitle State

## Problem Statement

Currently, `video-dubber` discovers items by scanning `.srt` files. Any video (`.mp4`, `.mkv`, `.webm`) that does not already have an `.srt` file is completely invisible in the UI and CLI. Users cannot tell which videos are missing subtitles, nor can they generate subtitles automatically inside the app.

## Solution

Switch `scan_course` to video-first discovery so videos without a Source Subtitle appear clearly with a `Chưa có phụ đề` state and filter pill. Add a `Transcriber` seam with a Local-First Whisper implementation and automatic retry + fallback to OpenAI-compatible `/v1/audio/transcriptions` (9Router / Groq), integrated seamlessly before translation in `DubEngine`.

## User Stories

1. As a user opening a folder of videos where some lack `.srt` files, I want those videos to appear in the list with status `Chưa có phụ đề`, so that I immediately know which videos need transcription.
2. As a user, I want a `Chưa có phụ đề` filter pill in the UI, so that I can isolate and inspect videos missing subtitles.
3. As a user running `Chạy` or `Chạy tất cả` on a video without subtitles, I want the app to automatically extract audio, transcribe it into `.srt`, translate it to `.vi.srt`, and synthesize `.vi.m4a` in one flow.
4. As a user preferring offline/free processing, I want Local Whisper (`whisper-cli` or `faster-whisper`) used by default when available on my machine.
5. As a user on a machine without Local Whisper (or when Local Whisper fails repeatedly), I want the app to retry and automatically fall back to an API transcription endpoint (9Router `/v1/audio/transcriptions` or Groq Whisper) with clear log messages.
6. As a user running Environment Preflight Check, I want to know whether Local Whisper is installed on my machine (and that API fallback will be used if not), without blocking me from running.
7. As a QA engineer, I want `scan_course`, missing-subtitle UI state, Local->API fallback, and 3-stage pipeline execution tested offline using Fake Adapters.

## Implementation Decisions

- **Video-First Discovery (`scan_course`)**:
  - Scan `.mp4`, `.mkv`, `.webm` files recursively; look for matching Source Subtitle (`.srt`) beside the video or in `output_dir`.
  - Add `has_source_srt: bool` to `LessonItem`. Videos with `has_source_srt == false` report status `Chưa có phụ đề` (`status-kind: 5`) and match the new `Chưa có phụ đề` filter pill.
- **`Transcriber` Seam (`src/seams.rs`, `src/adapters.rs`)**:
  - `pub trait Transcriber: Sync { fn transcribe(&self, cfg: &AppConfig, video_path: &Path, cancel_flag: &Arc<AtomicBool>) -> Result<Vec<SrtEntry>, String>; }`
  - `HybridTranscriber`:
    1. Extracts 16kHz mono WAV/MP3 via `ffmpeg` (`CREATE_NO_WINDOW`).
    2. Attempts Local Whisper (`whisper-cli` or `faster-whisper` CLI) with up to 2 retries if present.
    3. On missing local binary or repeated local failure, falls back to `POST {stt_url}/v1/audio/transcriptions` (multipart form with `model` + `file` + `response_format=srt`) with up to 3 cancellable retries.
  - `AppConfig` adds `stt_provider` (`"auto"` default = local-first + API fallback, `"local"`, `"api"`), `stt_api_url` (defaults to `ninerouter_url`), `stt_api_key`, and `stt_model` (e.g. `"whisper-large-v3-turbo"`).
- **3-Stage Pipeline Integration (`DubEngine`)**:
  - `DubEngine` holds `pub transcriber: Option<&'a dyn Transcriber>` (or `&'a dyn Transcriber` with a `NoopTranscriber` for legacy callers) and emits `LessonStage::Transcribing` (`"Đang tạo phụ đề..."`) before `LessonStage::Translating`.
  - Generated Source Subtitles are written atomically (`.srt.tmp` -> `.srt`) into `output_dir` before translation begins.

## Testing Decisions

- All tests run offline using temp directories and `FakeTranscriber`:
  1. `scan_course` detects `.mp4` with no `.srt` (`has_source_srt == false`) and `.mp4` with `.srt` in either `input_dir` or `output_dir` (`has_source_srt == true`).
  2. `DubEngine` calls `Transcriber` when `has_source_srt == false`, writes `.srt` atomically, emits `LessonStage::Transcribing`, then completes translation & TTS.
  3. `HybridTranscriber` / fallback logic: when Local fails repeatedly, falls back to API and succeeds; when both fail, returns a clear error without leaving partial `.srt` files.
  4. `check_environment` reports Local Whisper availability informatively.

## Out of Scope

- Bundling multi-gigabyte Whisper model weights inside the `video-dubber.exe` binary.
- Speaker diarization or word-level karaoke highlighting.

## Further Notes

- Builds on `ADR-0001`, `ADR-0002`, and `ADR-0003`, using canonical terms from `GLOSSARY.md`.
