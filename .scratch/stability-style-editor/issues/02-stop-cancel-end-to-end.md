# 02: Stop and cancel end to end

**What to build:** pressing Stop (or quitting mid-run) actually stops work: running workers halt, in-flight children die, partial `.tmp` outputs are removed, and the Lesson returns to idle instead of hanging.

**Blocked by:** 01 (needs the killable-child primitive from ticket 01).

**Status:** done (branch `feat/stability-style-editor`)

- [x] Stop propagates from UI/CLI to every running worker and its child process within seconds
- [x] Partial `.tmp` artifacts of cancelled Lessons are cleaned up
- [x] Quit during processing leaves no orphan ffmpeg/whisper/yt-dlp processes
- [x] `cargo clippy --all-targets -- -D warnings && cargo test` green

Proof: `cargo test --test killable_media` → 5 passed, including `cancelled_child_returns_error_immediately`, `cancelled_encode_leaves_no_partial_tmp_file`, `quitting_kills_tracked_media_children`, `quitting_kills_in_progress_m4a_encoder`; `cargo test --test companion_server` → 20 passed, including `dub_batch_cancels_in_flight_work_on_client_disconnect` and `transcribe_url_cancels_in_flight_download_via_cancel_endpoint`; full `cargo test` → 107 passed, 0 failed.
