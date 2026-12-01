# ADR-0001: Deep Module Seams, Audio Sync Pipeline, and Edge TTS Fallback

- **Status**: Accepted
- **Date**: 2026-12-01

## Context

The initial prototype coupled subtitle translation, TTS HTTP calls, `ffmpeg` subprocess execution, and timeline mixing inside a single `pipeline.rs` module. This made it impossible to run deterministic tests without live network calls or `ffmpeg`, and `google-tts/vi` frequently hit HTTP `429` rate limits on rapid cue-by-cue requests.

## Decision

1. **Three Testable Seams behind `DubEngine`**:
   - `Translator`: translates batches of Cues into Vietnamese.
   - `TtsEngine`: synthesizes raw audio bytes for a Utterance.
   - `AudioProcessor`: decodes raw audio to 48kHz mono PCM, applies speed adjustment (`atempo`), and encodes the final `.vi.m4a` Dubbed Track.
   Production uses `NineRouterTranslator`, `NineRouterOrVieNeuTts`, and `FfmpegAudioProcessor`; tests inject in-memory fake adapters.
2. **Timestamp Synchronization & Pacing**:
   - Merge consecutive short Cues (`duration < 2000ms`, `gap <= 1000ms`, `combined <= 12000ms`) into a single Utterance for TTS while keeping `.vi.srt` Cues intact for display.
   - Trim leading/trailing PCM silence (`|sample| <= 180`) before measuring duration.
   - If trimmed duration exceeds Allowed Window, speed up via `atempo` up to `max_speed` (default `1.4`, hard cap `1.5`), and apply a `3ms` fade-in/fade-out at segment edges to prevent clicks.
3. **Automatic TTS Fallback**:
   - On `429` or `5xx` from the primary TTS model, retry once after `1s`, then automatically switch to `edge-tts/vi-VN-NamMinhNeural` for the remainder of the Lesson.

## Consequences

- All core dubbing logic and error paths (429 fallback, malformed JSON, overflow clamping) are 100% unit-testable offline in milliseconds.
- Production binaries remain zero-runtime-overhead and resilient against Google TTS rate limits.
