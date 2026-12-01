# ADR-0002: Two-Stage Asynchronous Translation & Synthesis Pipeline

- **Status**: Accepted
- **Date**: 2026-12-01

## Context

Previously, each worker thread executed translation and speech synthesis sequentially per Lesson (`translate -> synthesize -> next lesson`), leaving translation capacity idle while waiting on TTS and `ffmpeg` encoding. Conversely, running unconstrained parallel TTS workers against rate-limited (`google-tts`) or single-stream (`vieneu-tts`) backends causes `429` throttling or queue timeouts.

## Decision

1. **Unified Course Pipeline (`DubEngine::process_course`)**:
   - Decouple translation and synthesis into two concurrent pools inside `DubEngine` shared by GUI, CLI, and integration tests.
   - **Translation Pool**: Runs up to `cfg.concurrency` workers, translating `.vi.srt` files and pushing ready Lessons into a bounded `sync_channel` (`capacity = max(6, 2 * concurrency)`) before immediately picking up the next Lesson.
   - **Synthesis Pool**: Consumes translated Lessons from the channel, synthesizes `.vi.m4a`, and emits granular stage events (`Translating`, `QueuedForTts`, `Synthesizing`, `Finished`, `Log`).
2. **Provider-Aware TTS Concurrency**:
   - Default TTS worker count matches `cfg.concurrency` (e.g., `3` for `edge-tts`), but automatically clamps to `1` when `cfg.tts_model` targets `vieneu-tts` (`max_streams=1`) or `google-tts` (strict rate limits).
3. **Bounded Backpressure**:
   - Using `sync_channel` prevents the Translation Pool from burning excessive LLM tokens far ahead if the Synthesis Pool stalls or errors.

## Consequences

- Translation and TTS overlap across Lessons, cutting total course wall-clock time without risking `google-tts`/`vieneu-tts` overload.
- Both GUI and CLI share a single tested implementation in `DubEngine`.
