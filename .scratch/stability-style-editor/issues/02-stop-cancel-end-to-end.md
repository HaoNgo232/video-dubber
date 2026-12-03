# 02: Stop and cancel end to end

**What to build:** pressing Stop (or quitting mid-run) actually stops work: running workers halt, in-flight children die, partial `.tmp` outputs are removed, and the Lesson returns to idle instead of hanging.

**Blocked by:** 01 (needs the killable-child primitive from ticket 01).

**Status:** ready-for-agent

- [ ] Stop propagates from UI/CLI to every running worker and its child process within seconds
- [ ] Partial `.tmp` artifacts of cancelled Lessons are cleaned up
- [ ] Quit during processing leaves no orphan ffmpeg/whisper/yt-dlp processes
- [ ] `cargo clippy --all-targets -- -D warnings && cargo test` green
