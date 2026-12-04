# 01: Killable media processes

**What to build:** every FFmpeg / Whisper / yt-dlp child the desktop spawns dies on a generous deadline, and a hung child can never freeze a worker forever. From the user's view: a stuck transcription or encode ends with a clear error instead of a frozen progress bar.

**Blocked by:** None (can start immediately).

**Status:** done (`feat/t01-killable-media`)

- [x] FFmpeg, Whisper (`whisper-cli` / `faster-whisper`), and yt-dlp invocations each enforce the spec deadline (30 min) and kill the child on expiry
- [x] Kill path verified by a regression test that spawns a hanging child and asserts the call returns with an error
- [x] `cargo clippy --all-targets -- -D warnings && cargo test` green
