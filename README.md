# Video Dubber

Foreign-language courses and videos are slow to follow when you only have raw subtitles or no subtitles at all. Video Dubber is a Windows desktop application (Rust and Slint), headless CLI, and browser extension that turns local video folders and live YouTube videos into Vietnamese-dubbed audio with synchronized subtitles.

Each concept below is defined once in [Learn](#learn) and uses the terms in [GLOSSARY.md](GLOSSARY.md).

## Quick start

Video Dubber has three modes: Desktop App, CLI, and YouTube Companion Extension.

### Desktop App

1. Install via PowerShell (downloads the latest Windows release and portable FFmpeg/FFprobe if missing into `%LOCALAPPDATA%\VideoDubber`, and adds it to User `PATH`):

```powershell
irm https://raw.githubusercontent.com/HaoNgo232/video-dubber/main/scripts/install.ps1 | iex
```

Or build from source (requires FFmpeg and FFprobe in `PATH`):

```bash
cargo build --release
```

Install VLC Media Player if you want one-click playback from the desktop app.

3. Launch `video-dubber.exe`, open **Cài đặt** (Settings), and configure your [LLM Endpoint](#cue-and-translated-subtitle) URL and API key (or set `OPENAI_API_KEY` in the environment).
4. Select a folder containing `.mp4`, `.mkv`, or `.webm` files and click **Chạy tất cả** (Run All) or **Chạy** on a single [Lesson](#lesson-and-source-subtitle).
5. Click **Mở VLC** when a Lesson completes to play the video with its [Dubbed Track](#utterance-allowed-window-and-dubbed-track) and [Translated Subtitle](#cue-and-translated-subtitle).

### CLI

Run headless batches against a course directory with `--cli`:

```bash
video-dubber --cli --input "D:\Courses\MyCourse" --output "D:\Courses\output_vi" --jobs 4
```

See [CLI Reference](#cli-reference) for all flags.

### YouTube Companion Extension

1. Build the browser extension:

```bash
npm --prefix extension ci
npm --prefix extension run build
```

2. Load the built bundle from `extension/dist/chromium` as an unpacked extension in Chrome or Edge.
3. Start the desktop app (or run `video-dubber --serve`) so the [Companion Server](#companion-server-caption-track-cue-batch-and-audio-ducking) listens on `127.0.0.1:17890`.
4. Open a YouTube watch page and click the Video Dubber waveform button on the player bar.

## Learn

Each section below introduces one group of concepts in dependency order.

### Lesson and Source Subtitle

A **Lesson** is one unit of work: a video file (`.mp4`, `.mkv`, or `.webm`) paired with an optional subtitle file (`.srt`).

A **Source Subtitle** is the timed `.srt` file in the video's original language. When a video has no `.srt` file beside it, the **Transcriber** generates one from the video's audio track. It tries **Local Whisper** (`whisper-cli` or `faster-whisper`) first and falls back to an OpenAI-compatible **STT Endpoint** (`/v1/audio/transcriptions`) when local transcription is unavailable.

### Cue and Translated Subtitle

A **Cue** is a single timed entry in an `.srt` file with a start timestamp, end timestamp, and text body.

Video Dubber sends Source Subtitle Cues in batches to an OpenAI-compatible **LLM Endpoint** (`/v1/chat/completions`) and writes a Vietnamese **Translated Subtitle** (`.vi.srt`) that preserves the original Cue timestamps.

### Utterance, Allowed Window, and Dubbed Track

An **Utterance** is a spoken segment sent to speech synthesis; short consecutive Cues may be merged into one Utterance for natural pacing.

An **Allowed Window** is the time span from an Utterance's start timestamp to the next Utterance's start timestamp minus a safety margin. Each Utterance must finish inside its Allowed Window so dubbed lines do not overlap.

Video Dubber synthesizes each Utterance using the configured **TTS Endpoint** (OpenAI-compatible `/v1/audio/speech`, direct Edge TTS, Google TTS, or offline VieNeu-TTS). If the primary voice fails or hits rate limits, it switches to the **Fallback Voice**. FFmpeg trims leading and trailing silence, compresses internal pauses, speeds up speech within `max_speed` (`1.0` to `1.5`), applies 3ms edge fades, and writes the final **Dubbed Track** (`.vi.m4a`).

### Settings Store

The **Settings Store** persists user configuration and recent folders in SQLite across restarts. Live Lesson status is always derived from files on disk (`> 0` Cues for `.srt`, `> 512` bytes for `.vi.m4a`), and all outputs are written via `.tmp` files and atomic renames so interrupted runs resume safely.

### Companion Server, Caption Track, Cue Batch, and Audio Ducking

The **Companion Server** is the local HTTP service embedded in the desktop app (default `127.0.0.1:17890`) that handles translation, transcription, and TTS for the browser extension without duplicating core pipeline code. See [docs/adr/0006-youtube-extension-companion-architecture.md](docs/adr/0006-youtube-extension-companion-architecture.md) for the contract details.

On YouTube, the extension extracts the video's **Caption Track** and segments it into complete sentences before requesting work from the Companion Server. It requests synthesis in contiguous **Cue Batch** windows ahead of the playhead, caches audio in browser OPFS, and applies **Audio Ducking** to lower the original YouTube audio while dubbed speech plays.

## Reference

### CLI Reference

Verified against [src/cli.rs](src/cli.rs):

| Flag | Description |
| --- | --- |
| `--cli` | Run in headless CLI mode instead of opening the Slint GUI. |
| `--input <DIR>` | Input course directory containing `.srt` and video files. |
| `--output <DIR>` | Output directory for `.vi.srt` and `.vi.m4a`. |
| `--url <URL>` | OpenAI-compatible API base URL (`OPENAI_BASE_URL` env fallback). |
| `--key <KEY>` | API key (`OPENAI_API_KEY` env fallback). |
| `--chat-model <MODEL>` | Chat model for subtitle translation. |
| `--tts-model <MODEL>` | TTS model or engine identifier. |
| `--tts-url <URL>` | Override base URL for `/v1/audio/speech`. |
| `--tts-key <KEY>` | Override API key for `/v1/audio/speech`. |
| `--tts-voice <VOICE>` | Voice name for `/v1/audio/speech`. |
| `--max-speed <FACTOR>` | Maximum `atempo` speed factor, clamped to `1.0..1.5`. |
| `--filter <SUBSTR>` | Process only Lessons whose relative title contains `<SUBSTR>`. |
| `--only-translate` | Generate `.vi.srt` only without synthesizing `.vi.m4a`. |
| `--limit <N>` | Maximum number of Lessons to process. |
| `--jobs <N>`, `-j <N>` | Parallel Lesson worker count (`1..8`). |
| `--json` | Emit JSON progress lines and a final JSON summary. |
| `--serve` | Run the Companion Server on `127.0.0.1:<port>`. |
| `--port <PORT>` | Companion Server port (default `17890`). |
| `--tray` | Start minimized in the Windows system tray. |

### Project Layout and Logs

- `src/seams.rs`: domain types and trait seams.
- `src/srt.rs`: SRT parser, atomic writer, and artifact validators.
- `src/adapters.rs`: LLM, TTS, STT, FFmpeg, and folder scanner adapters.
- `src/engine.rs`: `DubEngine` orchestration and timeline assembly.
- `src/server.rs`: Companion Server HTTP endpoints.
- `src/cli.rs`, `src/main.rs`, `ui/app.slint`: CLI runner and Slint desktop UI.
- `extension/src/`: YouTube Companion Extension source.
- `video-dubber.log`: runtime log written beside `video-dubber.exe`.

### Verification Harness

Run the full **Verification Harness** before committing changes (see [AGENTS.md](AGENTS.md)):

```bash
cargo clippy --all-targets -- -D warnings && cargo test
npm --prefix extension run typecheck && npm --prefix extension test && npm --prefix extension run build
```

## License

Video Dubber source code is licensed under the [Apache License 2.0](LICENSE).

The desktop UI is built with [Slint](https://slint.dev) and distributed under the Slint Royalty-Free License. Made with [Slint](https://slint.dev).
