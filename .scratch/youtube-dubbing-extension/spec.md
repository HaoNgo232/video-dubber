# Specification: YouTube Dubbing Browser Extension & Companion Server

## Problem Statement

Users of `video-dubber` can currently translate and dub local video files, but watching foreign-language YouTube videos in the browser requires manually downloading files first or relying on third-party extensions with separate subscriptions and duplicated AI/TTS setups. Maintaining a second, independent translation and TTS implementation inside a browser extension would duplicate provider logic, break consistency across Edge TTS, VieNeu-TTS, and OpenAI-compatible endpoints, and double maintenance effort.

## Solution

Expose `video-dubber` as a local **Companion Server** (`127.0.0.1`) alongside a thin **Browser Extension** scaffolded with Extension.js (`TypeScript` + `React`). The extension extracts YouTube **Caption Tracks** (`timedtext`), segments word-level auto-captions into coherent sentences, streams **Cue Batches** ahead of playback to the Companion Server for translation and TTS synthesis, caches synthesized audio in browser OPFS, and plays dubbed audio with Web Audio **Audio Ducking** and drift-free rate sync. For videos without any Caption Track, the Companion Server falls back to `yt-dlp` audio extraction and the existing **Transcriber**. A dedicated Settings section, System Tray mode, and optional Windows startup toggle keep the local service running unobtrusively in the background, backed by a 3-tier **Verification Harness** so agents can autonomously validate every change like a real user.

## User Stories

1. As a viewer, I want to click a dubbing button on a YouTube video so that I hear Vietnamese dubbed audio synced to the video without downloading files manually.
2. As a viewer, I want the extension to reuse my existing `video-dubber` LLM, TTS, and voice settings so that I configure API keys and voices in one place.
3. As a viewer, I want word-level YouTube auto-captions (`asr`) to be fetched in full and grouped into complete sentences before translation so that the Vietnamese translation preserves full context.
4. As a viewer, I want dubbed audio to stream ahead of my current playback position so that long videos start playing within seconds instead of waiting for the whole video to finish.
5. As a viewer, I want the original YouTube audio to automatically duck when Vietnamese speech plays so that both tracks do not clash.
6. As a viewer, I want dubbed speech to stay in sync when I pause, seek, or change YouTube playback speed (e.g., 1.25x, 1.5x).
7. As a viewer, I want previously synthesized segments to be cached in the browser so that seeking backward replays immediately without re-calling the server.
8. As a viewer, I want a bilingual subtitle overlay on the YouTube player with customizable visibility (bilingual, translated-only, or hidden) so that I can read along.
9. As a viewer, I want a clear fallback via `yt-dlp` and the local **Transcriber** when a video has no YouTube Caption Track at all so that even uncaptioned videos can be dubbed.
10. As a user, I want a clean Settings section in `video-dubber` to enable the Companion Server, configure its port, minimize to System Tray, and opt into starting minimized on Windows startup so that the extension always works when I open YouTube.
11. As a developer/reviewer, I want a 3-tier **Verification Harness** (Rust contract tests, dual-mode Playwright E2E with real YouTube smoke + screenshots, and real binary lifecycle checks) so that PRs are verified end-to-end with minimal manual review.

## Implementation Decisions

- **Architecture (Thin Extension + Local Companion Server)**:
  - Add a local HTTP/WebSocket **Companion Server** mode (`--serve`, `--tray`) to the Rust application, bound to `127.0.0.1:<port>` (configurable in `Settings Store`), reusing the existing translation, TTS, and `Transcriber` pipelines.
  - Scaffold the browser extension inside the repository using Extension.js (`TypeScript` + `React` for Popup/Options; lightweight DOM/Web Audio modules for Content Scripts).
- **Companion Server API Contracts**:
  - `GET /health`: returns server readiness, version, active provider summary, and capabilities (e.g., `yt_dlp_available`, `transcriber_available`).
  - `POST /api/dub-batch`: accepts `{ video_id, target_lang, cues: [{ id, start_ms, end_ms, text }], synthesize: bool }` and returns translated text plus base64/binary audio segments and timing metadata, supporting request cancellation on seek/video change.
  - `POST /api/transcribe-url`: fallback endpoint when `Caption Tracks` are absent; extracts audio via `yt-dlp` and runs the existing `Transcriber` to return segmented `Cues`.
- **YouTube Caption Segmentation & Streaming Playback**:
  - Fetch the complete `timedtext?fmt=json3` payload once per video (prioritizing manual tracks, then `kind: "asr"` auto-captions).
  - Merge word-level `segs` into complete sentences using punctuation, silence gaps, and max-length thresholds before dispatching **Cue Batches** ahead of the playhead.
  - Cache synthesized audio segments in browser OPFS keyed by content/voice hash with LRU/TTL eviction.
  - Route the YouTube `<video>` element through a Web Audio `GainNode` for **Audio Ducking** and dynamically adjust TTS `playbackRate` for drift correction.
- **Desktop UX, System Tray & Windows Startup**:
  - Place Companion Server controls (enable toggle, port, live connection status) and the **"Start minimized in background on Windows startup"** toggle inside the dedicated Settings tab, keeping the primary Lessons view unchanged.
  - When minimized to System Tray while the server is active, closing the main window hides to tray rather than terminating the server.
  - Abstract Windows startup registration (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) behind a trait seam for safe testing.

## Testing Decisions

- **Tier 1 — Rust Contract & Seam Tests**: Test Companion Server HTTP handlers, JSON payload contracts, sentence segmentation, cancellation, and Windows startup registration via trait mocks without touching real OS registry or external networks.
- **Tier 2 — Extension Unit & Dual-Mode Playwright E2E**:
  - Unit tests (`vitest`) for `json3` parsing, sentence segmentation, batch window scheduling, and OPFS cache eviction logic.
  - Playwright Chromium tests loading the unpacked extension in two modes: (a) deterministic mock YouTube fixture + mock Companion Server (CI-safe) verifying overlay rendering, `GainNode` ducking, seek/cache behavior; and (b) live YouTube smoke test capturing real DOM `captionTracks` extraction, audio sync telemetry, and screenshots of the overlay and popup for PR review.
- **Tier 3 — Real Binary Lifecycle & One-Command PR Evidence**: A verification script that builds/runs the real desktop binary in `--serve` mode, validates `/health` and a full round-trip, runs the Playwright suite, and outputs a consolidated report with screenshot artifacts.
- **Prior Art**: Follows the repository's existing trait-seam and fault-injection testing style (`engine_faults`, `store_sqlite`, `whisper_installer`).

## Out of Scope

- Supporting non-YouTube video platforms (Vimeo, Google Drive, Kinescope, etc.) in this release.
- Cloud-hosted accounts, billing, or remote server relays outside `127.0.0.1`.
- Client-side browser WASM music/vocal stem separation (ONNX); audio mixing relies on Web Audio ducking.
- Live-stream (real-time unbuffered broadcast) dubbing.

## Further Notes

- Governed by `GLOSSARY.md` and `ADR-0006` (`0006-youtube-extension-companion-architecture.md`).
- Each implementation ticket is scoped as a small vertical slice suitable for a single agent context window.
