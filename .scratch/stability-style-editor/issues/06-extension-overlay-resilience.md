# 06: Extension overlay and player resilience

**What to build:** dubbing survives YouTube's player lifecycle. The overlay re-attaches when the SPA swaps players, a paused-for-missing-translation video resumes on user play/seek, malformed caption payloads fall back cleanly, and background pollers run only on video pages.

**Blocked by:** None (can start immediately).

**Status:** done (branch `feat/stability-style-editor`)

- [x] Overlay root re-attaches after SPA player replacement (no silent detached node)
- [x] Auto-paused Cue resumes after user presses play or seeks (no permanent stall)
- [x] Malformed timedtext JSON falls back to transcribe-url instead of a raw parse error
- [x] Pollers/observers mount only on video pages, not every youtube.com page
- [x] `npm test` green in `extension/`

Proof: `cd extension && npm test` → 13 files / 71 tests passed, including `overlayRoot.test.ts` (3 tests), `videoPageGate.test.ts` (4 tests), and `youtubeExtractor.test.ts` malformed-JSON fallback (4 tests).
