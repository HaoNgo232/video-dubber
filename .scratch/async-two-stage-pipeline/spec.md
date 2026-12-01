Status: resolved

# Two-Stage Asynchronous Translation & Synthesis Pipeline

## Problem Statement

Currently, `course-dubber` processes each Lesson end-to-end on a single worker thread: translation finishes, then TTS runs, and only after `.vi.m4a` encoding completes does that worker pick up the next Lesson. While waiting on TTS synthesis and `ffmpeg` encoding, translation capacity sits idle. Additionally, GUI (`main.rs`) and CLI (`cli.rs`) duplicate their own worker-pool loops instead of sharing one deep module interface.

## Solution

Introduce `DubEngine::process_course(...)` as a two-stage producer–consumer pipeline where a **Translation Pool** translates subtitles ahead into `.vi.srt` and immediately moves on to new Lessons, while a **Synthesis Pool** concurrently processes already-translated Lessons into `.vi.m4a`. Users see granular per-Lesson stage updates (`Đang dịch...`, `Chờ lồng tiếng`, `Đang lồng tiếng...`, `Hoàn tất`, `Lỗi`) in the UI.

## User Stories

1. As a learner dubbing a multi-lesson course, I want translation workers to immediately start translating the next batch of Lessons as soon as the first batch is translated, so that I don't wait idly while TTS is still synthesizing earlier Lessons.
2. As a user with `edge-tts`, I want both translation and TTS pools to run up to my configured `concurrency` (default `3`), so that total course processing time is minimized.
3. As a user with `VieNeu-TTS` (single-stream CPU) or `Google TTS` (rate-limited), I want the TTS pool to automatically clamp to `1` worker while keeping translation at `concurrency`, so that TTS does not overload or hit `429` unnecessarily.
4. As a user with limited API quota, I want a bounded queue (`max(6, 2 * concurrency)`) between translation and TTS, so that translation stays ahead without running uncontrollably far if TTS slows down.
5. As a user watching the Lesson list in the GUI, I want to see distinct statuses (`Đang dịch...`, `Chờ lồng tiếng`, `Đang lồng tiếng...`, `Hoàn tất`, `Lỗi`), so that I know exactly which stage each Lesson is in.
6. As a user clicking `Dừng` (Stop), I want both pools to halt cleanly after their active step without deadlocking on a full channel.
7. As a maintainer and QA engineer, I want both GUI and CLI to call `DubEngine::process_course(...)`, so that all concurrency, backpressure, cancellation, and error-propagation behavior is tested once through Fake Adapters.

## Implementation Decisions

- **Pipeline Interface (`DubEngine`)**:
  - Add `DubEngine::process_course(&self, cfg: &AppConfig, lessons: &[LessonItem], only_translate: bool, cancel_flag: &Arc<AtomicBool>, on_event: &(dyn Fn(CourseEvent) + Sync)) -> Vec<LessonResult>`.
  - `CourseEvent` variants:
    - `StageChanged { index: usize, stage: LessonStage }` (`Translating`, `QueuedForTts`, `Synthesizing`, `Done`, `Error(String)`, `Cancelled`)
    - `Log { index: usize, title: String, message: String }`
- **Two-Stage Execution**:
  - **Translation Pool** (`workers = cfg.concurrency.clamp(1, 8).min(lessons.len())`):
    - Translates missing `.vi.srt` files (or loads existing `.vi.srt`).
    - If `only_translate == true`, emits `Done` and skips synthesis.
    - Otherwise, emits `QueuedForTts` and pushes `(index, vi_entries)` into a bounded `mpsc::sync_channel(max(6, 2 * workers))`.
    - Uses polling/loop or check on `cancel_flag` before/after channel send (or drops receiver/unblocks cleanly on cancel).
    - If translation fails for a Lesson, emits `Error(err)` and does **not** send to the TTS channel.
  - **Synthesis Pool** (`tts_workers = 1` if `tts_model` starts with `vieneu` or `google-tts`, else `workers`):
    - Receives `(index, vi_entries)` from a `Mutex<Receiver<...>>` shared across `tts_workers`.
    - Emits `Synthesizing`, runs PCM synthesis/compression/encoding, and emits `Done` or `Error(err)`.
- **GUI & CLI Consolidation**:
  - `cli.rs` delegates to `engine.process_course(...)` and preserves `--json` / exit code `0`/`1`.
  - `main.rs` delegates to `engine.process_course(...)` and maps `CourseEvent::StageChanged` to Lesson row states (`Đang dịch...`, `Chờ lồng tiếng`, `Đang lồng tiếng...`, `Hoàn tất`, `Lỗi`).
- **Settings Tab Layout Fix (`ui/app.slint`)**:
  - Fix vertical stretching inside the Settings `ScrollView` by setting `alignment: start` on the outer `VerticalLayout`, pinning `LineEdit`, `ComboBox`, and `Button` controls to a crisp `36px` height, and grouping settings into clean sections (`Kết nối 9Router`, `Giọng đọc & Model dịch`, `Hiệu năng & Thư mục`) with compact action buttons.

## Testing Decisions

- All tests run offline via `DubEngine::process_course` with Fake Adapters (`FakeTranslator`, `FakeTtsEngine`, `FakeAudioProcessor`) in `tests/engine_faults.rs`:
  1. **True Async Overlap Proof**: Block `FakeTtsEngine` on Lesson 0 using an `Arc<Barrier>` (or channel/sleep) until `FakeTranslator` has translated Lessons 1 and 2, proving translation proceeds ahead without waiting for TTS.
  2. **Provider-Aware TTS Clamping**: Verify `tts_model = "vieneu-tts"` or `"google-tts/vi"` limits concurrent active TTS calls to `1` even when `cfg.concurrency = 3`.
  3. **Translation Error Isolation**: Verify a translation error on Lesson 1 records `Error` in `results[1]` without blocking Lessons 0 and 2 from completing TTS.
  4. **Cancellation Safety**: Verify setting `cancel_flag = true` mid-flight terminates both pools cleanly without hanging on a full bounded channel.
  5. **Existing Suite**: All 25 existing tests (`unit_logic`, `engine_faults`, `regression_bugs`) continue to pass.

## Out of Scope

- Separate user-facing sliders for translation vs TTS worker counts in Settings UI.
- Cross-process / distributed worker execution.

## Further Notes

- Extends `ADR-0001` and `ADR-0002`, and uses canonical terms from `GLOSSARY.md`.
