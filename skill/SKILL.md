---
name: video-dubber
description: >
  Translate course subtitles (.srt) into Vietnamese via 9Router (OpenCode Go / LLM) and synthesize
  timestamp-synced Vietnamese voiceover (.vi.m4a + .vi.srt) via 9Router TTS (Edge TTS / Google TTS) or VieNeu-TTS.
  Includes a Rust + Slint desktop GUI with one-click VLC playback (video + dubbed audio + Vietnamese subtitles) and a headless CLI mode for agents.
---

# Video Dubber

- **Source & Releases**: `D:\Projects\video-dubber` (`https://github.com/HaoNgo232/video-dubber/releases`)
- **Binary location**: `D:\Projects\video-dubber\target\release\video-dubber.exe` (or downloaded `video-dubber.exe` from GitHub Releases)

## 1. Headless CLI Mode (Recommended for Agents)

```powershell
D:\Projects\video-dubber\target\release\video-dubber.exe --cli `
  --input "d:\udemy\facebookmarketingsystem" `
  --output "d:\udemy\output_vi" `
  --url "http://localhost:20128" `
  --key "$env:NINEROUTER_KEY" `
  --chat-model "ocg/deepseek-v4.1-flash" `
  --tts-model "edge-tts/vi-VN-NamMinhNeural" `
  --jobs 3 `
  --max-speed 1.5 `
  --json
```

Useful flags:
- `--jobs <N>` / `-j <N>`: Number of parallel lessons (`1..8`, default `3`; synthesis automatically clamps to `1` for `vieneu-tts` or `google-tts`).
- `--filter "<substring>"`: Process only lessons whose relative path matches (case-insensitive).
- `--only-translate`: Translate `.vi.srt` only, skipping TTS & `.vi.m4a` encoding.
- `--limit <N>`: Cap the number of lessons processed.
- `--json`: Stream structured JSON lines per completed lesson and a final summary JSON (`total`, `succeeded`, `failed`, `results`).
- Exit code `0` when all matched lessons succeed; `1` on any failure or empty match.
- Resume-safe: validates existing `.vi.srt` (`> 0` cues) and `.vi.m4a` (`> 512` bytes) and writes via `.tmp` + atomic rename.

## 2. GUI Mode (Slint Desktop App)

```powershell
Start-Process D:\Projects\video-dubber\target\release\video-dubber.exe
```

Features:
- **3-tab collapsible Navigation Sidebar**: `Bài học` (auto-scans on startup/folder pick, granular stage statuses), `Cài đặt` (dynamic 9Router `/v1/models`, voice presets, environment preflight check), `Nhật ký` (copyable logs + `video-dubber.log`).
- **One-click VLC playback**: `▶ Mở VLC` loads video + `.vi.m4a` + `.vi.srt` (`--no-sub-autodetect-file`).
