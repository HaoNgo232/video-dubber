# 06: Extension overlay and player resilience

**What to build:** dubbing survives YouTube's player lifecycle. The overlay re-attaches when the SPA swaps players, a paused-for-missing-translation video resumes on user play/seek, malformed caption payloads fall back cleanly, and background pollers run only on video pages.

**Blocked by:** None (can start immediately).

**Status:** ready-for-agent

- [ ] Overlay root re-attaches after SPA player replacement (no silent detached node)
- [ ] Auto-paused Cue resumes after user presses play or seeks (no permanent stall)
- [ ] Malformed timedtext JSON falls back to transcribe-url instead of a raw parse error
- [ ] Pollers/observers mount only on video pages, not every youtube.com page
- [ ] `npm test` green in `extension/`
