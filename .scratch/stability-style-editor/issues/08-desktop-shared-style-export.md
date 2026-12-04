# 08: Desktop honors shared Subtitle Style

**What to build:** the Translated Subtitle (`.vi.srt`) the desktop exports wraps Cues according to the shared Transcript Window (max-chars-per-Cue) from ticket 07, so what the user previews in the extension matches the file on disk.

**Blocked by:** 07 (needs the shared style settings shape from the editor modal).

**Status:** done (branch `feat/t08-shared-style-export`, commit `a8385e7`, merged integration tip `912e6ab`)

- [x] Export path reads the shared style (max-chars, max lines) and wraps Cue text accordingly
- [x] Round-trip test: long Cue in, wrapped Cue out, timestamps unchanged
- [x] `cargo clippy --all-targets -- -D warnings && cargo test` green

Notes: shared style is served by `GET/POST /api/style` and persisted under the SQLite `app_settings` key `subtitle_style`; extension Apply fire-and-forgets a POST when connected. On SRT export the `max-lines` cap merges overflow words into the last line rather than dropping text.

Proof: `cargo clippy --all-targets -- -D warnings` → clean; `cargo test` → 95 passed, 0 failed; `npm test` → 12 files / 62 tests passed.
