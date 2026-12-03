# 05: Extension fetch deadlines

**What to build:** the extension never hangs forever on a dead Companion Server. Health checks fail fast (10s) and dub/transcribe Cue Batch requests carry long but finite deadlines, with the popup and overlay showing a clear offline state instead of "Checking…" forever.

**Blocked by:** None (can start immediately).

**Status:** done (branch `feat/t05-fetch-deadlines`, commit d76b6a3)

- [x] Every Companion fetch has an AbortController deadline (health 10s, dub-batch/transcribe 10 min)
- [x] Timeout surfaces as offline status in popup and overlay with retry affordance
- [x] Unit test with a never-resolving fetch asserts the call rejects on deadline
- [x] `npm test` green in `extension/`
