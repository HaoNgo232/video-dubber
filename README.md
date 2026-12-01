# Video Dubber

Video Dubber is a Windows desktop app (Rust and Slint) and headless CLI that turns foreign-language videos into Vietnamese-dubbed videos with synced subtitles.

Point it at a folder of `.mp4`, `.mkv`, or `.webm` files. For each video, it creates missing source subtitles, translates them into Vietnamese, synthesizes a time-aligned Vietnamese audio track (`.vi.m4a`) alongside `.vi.srt`, and plays the dubbed video in VLC with one click.

## How it works

Video Dubber runs a three-stage concurrent pipeline across `1` to `8` configurable worker threads:

1. Scan and transcribe. Recursively scans the input folder for `.mp4`, `.mkv`, and `.webm` files. Videos without a matching `.srt` file are flagged as missing subtitles and transcribed using local Whisper (`whisper-cli` or `faster-whisper`), with automatic fallback to any OpenAI-compatible `/v1/audio/transcriptions` endpoint.
2. Translate. Sends subtitle cues in batches to any OpenAI-compatible chat completions endpoint to produce Vietnamese `.vi.srt` files.
3. Dub and sync. Synthesizes Vietnamese voiceover via Edge TTS (`edge-tts/vi-VN-NamMinhNeural`, `HoaiMyNeural`), Google TTS, or offline VieNeu-TTS. FFmpeg trims leading and trailing silence, compresses internal pauses, applies `atempo` when speech runs long, and adds 3ms edge fades before writing `.vi.m4a`.

All `.srt` and `.vi.m4a` outputs are written through `.tmp` files and atomic renames. When you resume a batch, Video Dubber validates existing files (`> 0` cues for `.srt`, `> 512` bytes for `.vi.m4a`) and skips completed work.

## Requirements

- FFmpeg and FFprobe in `PATH` for audio extraction, time-stretching, and AAC `.m4a` encoding.
- An OpenAI-compatible API endpoint for subtitle translation, cloud TTS, and cloud STT fallback.
- VLC Media Player if you want one-click playback with the dubbed `.vi.m4a` track and `.vi.srt` subtitles.
- Local Whisper (`whisper-cli` or `faster-whisper`) if you prefer offline transcription before falling back to an API.

## Quick start

1. Download `video-dubber.exe` from Releases, or build from source with `cargo build --release`.
2. Open the app, go to **Cài đặt** (Settings), and enter your OpenAI-compatible API URL and key (or set `OPENAI_API_KEY` in your environment).
3. Choose a video folder and click **Chạy tất cả** (Run All) or **Chạy** on a single video.
4. When a video reaches `Hoàn tất`, click **Mở VLC** to watch it with Vietnamese audio and subtitles.

## CLI usage

Run headless batches or pipe progress into scripts with `--cli` and `--json`:

```bash
# Dub all videos in a folder using 4 parallel workers
video-dubber --cli --input "D:\Courses\MyCourse" --output "D:\Courses\output_vi" --jobs 4

# Translate subtitles only, filtered by title, with JSON progress output
video-dubber --cli --only-translate --filter "01 Intro" --json
```

## Project layout

- `src/seams.rs`: domain types (`AppConfig`, `LessonItem`, `LessonStage`, `CourseEvent`) and trait boundaries (`Translator`, `TtsEngine`, `AudioProcessor`, `Transcriber`).
- `src/srt.rs`: SRT parser, atomic writer, and artifact validators.
- `src/adapters.rs`: HTTP translator, TTS engine, FFmpeg audio processor, hybrid transcriber, folder scanner, and environment checks.
- `src/engine.rs`: `DubEngine` pipeline, retry and fallback logic, and PCM timeline assembly.
- `src/cli.rs`, `src/main.rs`, `ui/app.slint`: CLI runner and Slint desktop interface.

## License

Video Dubber source code is licensed under the [Apache License 2.0](LICENSE).

The desktop UI is built with [Slint](https://slint.dev) and distributed under the Slint Royalty-Free License. Made with [Slint](https://slint.dev).
