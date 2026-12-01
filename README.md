# Video Dubber

Desktop GUI and CLI tool for batch-translating course/video subtitles into Vietnamese and synthesizing timestamp-synced Vietnamese voiceover (`.vi.srt` + `.vi.m4a`) with one-click VLC playback.

## Features

- **Video-First Discovery & Auto-Subtitle (STT)**: Scans `.mp4`, `.mkv`, and `.webm` videos recursively, flags videos missing `.srt` as `Chưa có phụ đề`, and automatically generates source subtitles using Local Whisper (`whisper-cli` / `faster-whisper`) with automatic fallback to OpenAI-compatible `/v1/audio/transcriptions` (9Router / Groq).
- **3-Stage Concurrent Pipeline**: Overlaps `Transcribing -> Translating -> QueuedForTts -> Synthesizing` across configurable worker pools (`1..=8` threads) with cancellation support.
- **Reliable Resume & Atomic Writes**: Writes `.srt` and `.vi.m4a` via `.tmp` + atomic rename, and validates existing artifacts (`> 0` cues for `.srt`, `> 512` bytes for `.vi.m4a`) before skipping on resume.
- **Multiple TTS Backends**: Edge TTS (`edge-tts/vi-VN-NamMinhNeural`, `HoaiMyNeural`), Google TTS, and offline VieNeu-TTS with automatic retry & fallback.
- **Timing & Audio Polish**: Trims leading/trailing TTS silence, compresses internal pauses, applies gentle `atempo` when needed, and adds 3ms edge fades.
- **Headless CLI & JSON Streaming**: Full CLI mode (`--cli`, `--json`, `--filter`, `--only-translate`, `--jobs`) for automation.

## Requirements

- **FFmpeg & FFprobe** in `PATH` (required for audio extraction, decoding, time-stretching, and AAC `.m4a` encoding).
- **9Router** (or OpenAI-compatible chat/TTS/STT endpoint) for subtitle translation and cloud TTS/STT.
- **VLC Media Player** (optional, for one-click playback with dubbed audio + Vietnamese subtitles).
- **Local Whisper** (`whisper-cli` or `faster-whisper`, optional — falls back to API STT when not installed).

## Quick Start

1. Download the latest `video-dubber.exe` from **Releases** (or build from source with `cargo build --release`).
2. Launch `video-dubber.exe`, open **Cài đặt** (Settings), and configure your 9Router URL / API Key (or set `NINEROUTER_KEY` in your environment).
3. Select your video folder and click **Chạy tất cả** (Run All) or **Chạy** on an individual video.
4. Once `Hoàn tất`, click **▶ Mở VLC** to watch with Vietnamese dubbing and subtitles.

## CLI Usage

```bash
# Dub all videos in a folder using 4 parallel workers
video-dubber --cli --input "D:\Courses\MyCourse" --output "D:\Courses\output_vi" --jobs 4

# Translate subtitles only, filtering by title, streaming JSON progress
video-dubber --cli --only-translate --filter "01 Intro" --json
```

## Architecture

- `src/seams.rs`: Core domain types (`AppConfig`, `LessonItem`, `LessonStage`, `CourseEvent`) and trait seams (`Translator`, `TtsEngine`, `AudioProcessor`, `Transcriber`).
- `src/srt.rs`: SRT parser, atomic writer (`.tmp` + rename), and artifact validators.
- `src/adapters.rs`: Concrete adapters (`HttpTranslator`, `HttpTtsEngine`, `FfmpegAudioProcessor`, `HybridTranscriber`, `scan_course`, `check_environment`).
- `src/engine.rs`: `DubEngine` 3-stage concurrent pipeline, retry/fallback logic, and PCM timeline assembly.
- `src/cli.rs` & `src/main.rs` & `ui/app.slint`: CLI runner and Slint desktop GUI.
