# 01: Translation Brief end-to-end on both paths

**What to build:** A Translation Brief generated once per Lesson (desktop
pipeline) or session (companion server) from the title and a large opening
run of source segments, injected into every translation batch prompt of
that run, carrying a prose style prompt, a terminology table (displayed
form + spoken respelling per term), and a never-drop list. When brief
generation fails, translation silently uses today's static prompt.

**Blocked by:** None (can start immediately)

**Status:** done

- [x] A Lesson translation run generates exactly one brief before its first batch and passes that same brief to every batch
- [x] A companion dub request generates exactly one brief before its translation batches and passes it to every batch
- [x] The translator prompt contains the brief's style prose, terminology table, and never-drop list when a brief exists
- [x] Brief generation failure (error or empty) leaves translation behaviour identical to today on both paths, with no user-visible error
- [x] No-behaviour-change guarantee: with no brief, the prompt sent is unchanged from the current static prompt
- [x] No vendor URL, port, or model is hardcoded; the configured endpoint and chat model are reused
- [x] Repo verification passes (clippy with warnings denied, full test suite)
