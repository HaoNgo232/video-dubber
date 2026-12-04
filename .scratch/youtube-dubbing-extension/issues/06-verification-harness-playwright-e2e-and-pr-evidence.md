# 06: Verification Harness, Playwright E2E, and PR Evidence

**What to build:** Build the 3-tier **Verification Harness** so agents can autonomously verify the entire system like a real user: (1) Playwright E2E Fixture mode (CI-safe), (2) Real YouTube Smoke mode with live DOM `captionTracks` check, audio sync/ducking telemetry, and screenshot capture of the overlay & popup, (3) Real binary `--serve` lifecycle test, and (4) a one-command verification script emitting a consolidated PR evidence report.

**Blocked by:** 02: Extension Scaffold and YouTube Caption Overlay, 03: Streaming Playback, Audio Ducking, and OPFS Cache, 04: Settings UX, System Tray, and Windows Startup

**Status:** ready-for-agent

- [ ] Playwright Fixture E2E loads the unpacked extension in Chromium against a mock YouTube page + mock Companion Server, asserting bilingual overlay rendering, `Cue Batch` requests, `GainNode` ducking, and OPFS cache hits on seek.
- [ ] Real YouTube Smoke test opens a real YouTube video in Chromium with the unpacked extension, verifies live `captionTracks` parsing, checks zero console errors, records audio sync telemetry, and saves screenshots of the overlay and popup.
- [ ] Real binary lifecycle test spawns `video-dubber` with `--serve`, verifies `/health` and a full `/api/dub-batch` round-trip, and terminates cleanly.
- [ ] A single verification command runs Tier 1 (`cargo test`), Tier 2 (extension `vitest` + Playwright), and Tier 3 (binary lifecycle) and outputs a concise pass/fail summary with screenshot paths for PR review.
