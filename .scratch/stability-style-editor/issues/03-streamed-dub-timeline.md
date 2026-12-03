# 03: Streamed dub timeline

**What to build:** dubbing a long video no longer risks an allocation abort. The Dubbed Track timeline is encoded in chunks rather than one full-video PCM buffer, so a 4-hour Lesson completes with bounded memory.

**Blocked by:** 01 (long encodes must remain killable while streaming).

**Status:** ready-for-agent

- [ ] No single allocation sized by total video duration on the dub path
- [ ] Dub-batch response size is capped (cue/response count limit) with a clear error when exceeded
- [ ] Existing engine regression tests still pass; add a test asserting bounded memory behavior or chunked output on a synthetic long timeline
- [ ] `cargo clippy --all-targets -- -D warnings && cargo test` green
