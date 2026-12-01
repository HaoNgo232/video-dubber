# 02: Two-Stage Async Course Pipeline in DubEngine & CLI

**What to build:** Decouple subtitle translation and speech synthesis into a two-stage producer–consumer pipeline behind `DubEngine::process_course`, with bounded backpressure between stages, provider-aware TTS concurrency clamping, clean cancellation, and CLI integration.

**Blocked by:** None (can start immediately)

**Status:** resolved

- [x] Translation Pool runs up to configured concurrency, produces Translated Subtitles, and queues ready Lessons into a bounded channel (`max(6, 2 * concurrency)`) before immediately picking up new Lessons.
- [x] Synthesis Pool runs up to configured concurrency for `edge-tts`, and automatically clamps to `1` worker when targeting `vieneu-tts` or `google-tts`.
- [x] Emits `CourseEvent` updates (`Translating`, `QueuedForTts`, `Synthesizing`, `Done`, `Error`, `Cancelled`, `Log`) and returns ordered `LessonResult` items.
- [x] Headless CLI uses `DubEngine::process_course` while preserving `--json`, `--filter`, `--only-translate`, `--limit`, `--jobs`, and exit codes (`0`/`1`).
- [x] Automated Fake Adapter tests prove true async overlap (translation advances while TTS is blocked), provider clamping, translation error isolation, and deadlock-free cancellation.
