Status: resolved

# Internal Silence Compression & Simplified Settings UI

## Problem Statement

When synthesizing a Vietnamese Dubbed Track for a Lesson whose spoken Utterance is longer than its Allowed Window, the current pipeline trims silence only at the start and end of the audio segment before immediately accelerating playback speed (`atempo`). Long sentences with natural mid-sentence pauses are sped up unnecessarily, making the voiceover sound rushed. Additionally, exposing a technical "Max Speed" dropdown in the Settings panel adds cognitive clutter for end users who expect pacing synchronization to work automatically out of the box.

## Solution

Port the internal silence compression strategy from YouTube-Dubbing into `DubEngine` so that natural mid-sentence pauses are shortened before any speed-up is applied. Remove the manual speed selector from the Slint Settings UI so pacing is handled automatically with sensible defaults.

## User Stories

1. As a learner watching a dubbed Lesson, I want mid-sentence pauses in long Vietnamese Utterances to be shortened before speeding up the voice, so that the narration sounds natural at 1.0x speed instead of sounding rushed.
2. As a learner watching a dubbed Lesson, I want speech segments to fit cleanly inside their Allowed Window without overlapping the next Utterance, so that audio never collides across Cue boundaries.
3. As a learner watching a dubbed Lesson, I want smooth transitions around compressed pauses and segment edges, so that there are no audible clicks or pops.
4. As a non-developer end user, I want the Settings panel to omit low-level speed compression controls, so that I only configure my 9Router connection, voice preset, and folders.
5. As an agent or power user running the headless CLI, I want internal silence compression to apply automatically during dubbing without requiring extra flags, so that CLI output matches GUI quality.
6. As a maintainer, I want all pacing logic (edge silence trimming, internal silence compression, and fallback `atempo`) to remain behind `DubEngine`'s existing seams, so that it can be verified deterministically without network calls or external binaries.

## Implementation Decisions

- **Internal Silence Compression (`DubEngine`)**:
  - After trimming leading and trailing silence from decoded 48kHz mono PCM samples (`|sample| <= 180`), if the Utterance duration still exceeds the Allowed Window:
    1. Scan for contiguous internal silence runs where `|sample| <= 180` for at least `120ms` (`5760` samples at 48kHz).
    2. Compute the excess duration needed to fit within the Allowed Window, and proportionally shorten internal silence runs (retaining a minimum natural pause of `60ms` per gap and applying a `3ms` crossfade across each splice) before resorting to `atempo`.
    3. Only if the Utterance still exceeds the Allowed Window after compressing internal pauses, invoke `AudioProcessor::decode_pcm_s16le` with `atempo` capped at `1.5`.
- **Existing Seams Preserved**:
  - No changes to `Translator`, `TtsEngine`, or `AudioProcessor` trait signatures. Internal silence compression operates purely on the PCM buffer returned by `AudioProcessor::decode_pcm_s16le`.
- **UI Simplification**:
  - Remove the "Nén tốc độ tối đa" (`speed-preset-idx`) ComboBox from the Settings panel in the Slint window, using `1.5` as the automatic upper bound in `AppConfig`.

## Testing Decisions

- Tests exercise external behavior of `DubEngine` and pure PCM compression helpers using in-memory Fake Adapters (`FakeTranslator`, `FakeTtsEngine`, `FakeAudioProcessor`).
- Verify:
  1. An Utterance with long internal pauses (`>= 120ms`) that fits after pause compression does **not** trigger `atempo` (`decode_pcm_s16le` is called only once with `None`).
  2. An Utterance with no internal pauses (or still exceeding Allowed Window after pause compression) falls back to `atempo <= 1.5`.
  3. Short internal pauses (`< 120ms`) are preserved untouched, and minimum `60ms` pause floor is respected.
  4. Existing fault-injection tests (`429` fallback, `401` fail-fast, cancellation, CLI `--json`) continue to pass without regression.

## Out of Scope

- Real-time video playback rate slowing (not applicable to static `.vi.m4a` tracks played over `1.0x` video in VLC).
- Per-word alignment via external forced-alignment models.

## Further Notes

- Builds upon `ADR-0001` (Deep Module Seams, Audio Sync Pipeline, and Edge TTS Fallback) and uses canonical terms from `GLOSSARY.md`.
