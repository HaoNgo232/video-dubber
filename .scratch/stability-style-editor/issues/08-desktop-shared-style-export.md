# 08: Desktop honors shared Subtitle Style

**What to build:** the Translated Subtitle (`.vi.srt`) the desktop exports wraps Cues according to the shared Transcript Window (max-chars-per-Cue) from ticket 07, so what the user previews in the extension matches the file on disk.

**Blocked by:** 07 (needs the shared style settings shape from the editor modal).

**Status:** ready-for-agent

- [ ] Export path reads the shared style (max-chars, max lines) and wraps Cue text accordingly
- [ ] Round-trip test: long Cue in, wrapped Cue out, timestamps unchanged
- [ ] `cargo clippy --all-targets -- -D warnings && cargo test` green
