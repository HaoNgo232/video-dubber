# 02: Extension Scaffold and YouTube Caption Overlay

**What to build:** Scaffold the browser extension in `extension/` using **Extension.js** (`TypeScript` + `React`), implement YouTube `Caption Track` extraction (`timedtext?fmt=json3`, prioritizing manual tracks then `kind: "asr"`), segment word-level events into complete sentences, call `POST /api/dub-batch` on the **Companion Server**, and render a bilingual subtitle overlay on the YouTube player plus a Popup showing connection status and quick toggles.

**Blocked by:** 01: Companion Server and Cue Batch API

**Status:** ready-for-agent

- [ ] `extension/` builds cleanly with Extension.js for Chromium MV3 (`popup`, `background`, `content` script on YouTube).
- [ ] Content script extracts `captionTracks` from YouTube player metadata and fetches the full `timedtext?fmt=json3` payload once per video.
- [ ] Sentence segmentation merges word-level `asr` segments into coherent sentences (by punctuation, pause gaps, and max length) before sending **Cue Batches** (never word-by-word).
- [ ] Bilingual subtitle overlay renders synced to `<video>` `currentTime` with mode switching (bilingual / translated-only / hidden).
- [ ] Popup displays Companion Server `/health` status, target port setting, and dubbing toggle.
- [ ] Unit tests (`vitest`) verify `json3` parsing and sentence segmentation edge cases.
