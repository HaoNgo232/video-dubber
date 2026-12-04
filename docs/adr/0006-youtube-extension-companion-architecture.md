# ADR-0006: Browser Extension via Local Companion Server and 3-Tier Verification Harness

- **Status**: Accepted
- **Date**: 2026-12-03

## Context

We want to add a browser extension (initially targeting YouTube) for real-time subtitle translation and Vietnamese dubbing while strictly avoiding duplicating or maintaining core translation, TTS, STT, and provider-configuration logic in two separate codebases.

The desktop core (`video-dubber`) is written in synchronous Rust (`reqwest::blocking`, `rusqlite`, `tungstenite` for Edge TTS, `ffmpeg`, `whisper-cli`), which cannot compile cleanly to browser WASM without rewriting I/O, TTS transports, and storage. Meanwhile, browser-side YouTube playback requires low-latency DOM integration, `timedtext` extraction, Web Audio ducking, and local browser audio caching.

Additionally, to ensure high reliability and minimize manual human review effort on pull requests, agents must be able to verify both the Rust backend and the live browser extension end-to-end.

## Decision

1. **Thin Browser Extension + Local Companion Server**:
   - Scaffold the browser extension inside `extension/` in this monorepo using **Extension.js** (`TypeScript` + `React` for Popup/Options; lightweight DOM/Web Audio controllers for Content Scripts).
   - Add a local HTTP/1.1 **Companion Server** mode (`127.0.0.1:<port>`) to `video-dubber` (`--serve` / background mode) so the extension delegates all translation, TTS (Edge TTS, VieNeu-TTS, OpenAI-compatible), and fallback transcription to the single Rust core and `Settings Store`.
   - Avoid Chrome Native Messaging (Windows Registry host manifests) in favor of `127.0.0.1` HTTP/1.1 for cross-Chromium compatibility and simpler debugging.

2. **Caption Retrieval, Segmentation, and Streaming Playback**:
   - **Priority 1 (`Caption Track`)**: Fetch the full `timedtext?fmt=json3` payload (including YouTube `kind: "asr"` auto-captions) in one request when opening a video. Segment word-level ASR events into complete, context-preserving sentences/utterances before sending **Cue Batches** to the Companion Server—never translate word-by-word.
   - **Priority 2 (Fallback)**: Only when a video has no `captionTracks` at all, fall back to `yt-dlp` audio extraction + the existing `Transcriber` (Local Whisper / STT Endpoint) on the Companion Server.
   - **Browser Playback**: Stream ahead of the playhead (`translate-ahead` + `synthesis-ahead`), cache synthesized audio in browser OPFS, apply Web Audio `GainNode` **Audio Ducking**, and adjust TTS `playbackRate` for drift-free sync.

3. **Settings UX, System Tray, and Windows Startup**:
   - Place Companion Server controls (enable/port/status) and an opt-in **"Start minimized in background on Windows startup"** toggle (`HKCU\...\Run` launching `--serve --tray`) inside the dedicated **Settings** tab in `ui/app.slint`, keeping the main `Lessons` view uncluttered.
   - Support minimizing/closing to System Tray when the background server is active.

4. **Loopback-only, open CORS, no authentication — accepted risk**:
   - The Companion Server binds `127.0.0.1` only and keeps `Access-Control-Allow-Origin: *` with no auth token.
   - Consequence: any website open in the user's browser can call the local API and spend the user's configured provider keys. This is accepted by the user for local development convenience. HTTP limits reduce exposure: request line + headers capped at 64KB, bodies at 16MB.

5. **3-Tier Real-User Verification Harness**:
   - **Tier 1 — Rust Contract & Fault Tests (`cargo test`)**: Test Companion Server HTTP/1.1 endpoints, JSON schemas, segmentation, cancellation, and Windows startup seam via mocks.
   - **Tier 2 — Extension Unit & Dual-Mode Playwright E2E (`vitest` + Playwright Chromium)**:
     - *Fixture mode* (CI-safe): Load the unpacked extension in Chromium against a deterministic mock YouTube page + Companion Server to verify subtitle overlay, batching, OPFS cache hits on seek, and `GainNode` ducking.
     - *Real YouTube Smoke mode* (PR verification): Run Chromium with the unpacked extension on a real YouTube video to verify `captionTracks` parsing against live YouTube DOM, audio sync telemetry, and capture screenshots of the overlay and popup.
   - **Tier 3 — Real Binary Lifecycle & One-Command PR Evidence**: Spawn the compiled `video-dubber` binary in `--serve` mode, verify `/health` and a full round-trip, and emit a consolidated pass/fail report with screenshot paths.

## Consequences

- Zero duplication of LLM translation prompts, TTS engines (Edge TTS, VieNeu-TTS, OpenAI-compatible), or provider credentials; the desktop app remains the single source of truth.
- Users must have `video-dubber` running in the background (automated via the optional Windows startup + System Tray setting) when using the browser extension.
- Every future PR modifying either `src/` or `extension/` can be autonomously verified by agents with reproducible test logs and visual screenshots, minimizing human review overhead.
