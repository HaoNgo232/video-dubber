Status: resolved

# Reliable Resume & Atomic Output Validation

## Problem Statement

Currently, `course-dubber` determines whether a Lesson's Translated Subtitle or Dubbed Track can be skipped on resume solely by checking whether the target file path exists on disk. If a previous run crashed, lost power, or failed mid-write, an empty `.vi.srt` or a truncated/corrupt `.vi.m4a` file may remain on disk. Subsequent runs treat that broken artifact as complete, silently skipping translation or producing a silent/unplayable audio track. Additionally, switching TTS voices or clicking "Làm lại" (Re-run) on an already-completed Lesson skips synthesis because the existing `.vi.m4a` file is still present.

## Solution

Replace naive file-existence checks with **atomic temporary-file writes** and **artifact validity checks** for both Translated Subtitles and Dubbed Tracks, and ensure explicit single-Lesson re-runs (`force_rerun` / "Làm lại") overwrite stale outputs cleanly.

## User Stories

1. As a learner resuming an interrupted course run, I want partially written or truncated Dubbed Track files to never be mistaken for completed outputs, so that interrupted Lessons are automatically re-synthesized instead of skipped.
2. As a learner resuming after an incomplete translation, I want an empty or malformed Translated Subtitle (0 Cues) to be rejected and re-translated automatically, so that I never end up with a silent Dubbed Track.
3. As a learner inspecting the Lesson list, I want `scan_course` to mark a Lesson as completed only when both its Translated Subtitle and Dubbed Track are valid and non-empty, so that corrupted files are flagged as incomplete rather than "Hoàn tất".
4. As a learner clicking "Làm lại" on a completed Lesson (for example after changing the TTS voice), I want the app to re-synthesize and overwrite the existing output instead of immediately skipping it.
5. As a maintainer, I want all atomic-write and validation behavior covered by deterministic offline tests through existing seams without requiring real crashes or external media binaries.

## Implementation Decisions

- **Atomic Writes**:
  - Subtitle writing (`write_srt_file`) writes to a sibling temporary path (`.vi.srt.tmp`) and atomically renames it to `.vi.srt` only after flushing succeeds.
  - Audio encoding (`AudioProcessor::encode_m4a` and `DubEngine`) writes to a sibling temporary path (`.vi.m4a.tmp`) and renames it to `.vi.m4a` only after encoding succeeds and the output size is non-zero; failed encodes clean up the temporary file.
- **Artifact Validation on Scan & Resume**:
  - A Translated Subtitle is considered valid/skippable only if it exists, parses cleanly, and contains at least one Cue (and when source Cues are readable, is non-empty).
  - A Dubbed Track is considered valid/skippable only if it exists and has a non-zero file size above a minimal header threshold (`> 512` bytes).
- **Explicit Re-run (`force` support)**:
  - Add a `force` flag (or clean existing outputs before running when triggered via "Làm lại" on an already-done Lesson) so single-Lesson re-runs regenerate `.vi.m4a` with the newly selected voice instead of skipping.

## Testing Decisions

- All tests exercise `DubEngine` and `scan_course` using temp directories and Fake Adapters:
  1. **Empty/Corrupt `.vi.srt` Rejection**: Pre-creating a 0-byte or malformed `.vi.srt` forces `DubEngine` to re-translate instead of producing a silent track.
  2. **Truncated `.vi.m4a` Rejection**: Pre-creating a tiny/empty `.vi.m4a` (`<= 512` bytes) forces `DubEngine` to re-synthesize instead of skipping.
  3. **Atomic Write Cleanup on Encode Failure**: When `AudioProcessor::encode_m4a` returns an error, no final `.vi.m4a` is left behind on disk.
  4. **Scan Validation**: `scan_course` reports `has_srt_vi = false` / `has_audio_vi = false` for 0-byte or tiny corrupt artifacts.

## Out of Scope

- Storing per-Cue checksums or embedding voice metadata tags inside `.vi.m4a` containers to auto-invalidate completed courses globally on voice switch.
- Running `ffprobe` on every existing `.vi.m4a` during `scan_course` (kept lightweight via size + atomic rename guarantees).

## Further Notes

- Builds on `ADR-0001` and `ADR-0002`, and uses canonical terms from `GLOSSARY.md`.
