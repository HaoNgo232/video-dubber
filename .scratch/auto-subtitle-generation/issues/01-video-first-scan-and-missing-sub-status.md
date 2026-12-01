# 01: Video-First Scan & Missing-Subtitle UI State

**What to build:** Update `scan_course` to discover videos (`.mp4`, `.mkv`, `.webm`) as the primary items, detect whether a valid Source Subtitle exists (beside the video or in `output_dir`), surface `Chưa có phụ đề` status in the Lesson list, and add a `Chưa có phụ đề` filter pill in the Slint UI.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] `scan_course` discovers all `.mp4`/`.mkv`/`.webm` videos even when no `.srt` file exists.
- [ ] `LessonItem` tracks `has_source_srt`; missing/empty `.srt` sets `has_source_srt = false`.
- [ ] GUI displays `Chưa có phụ đề` status badge and a working `Chưa có phụ đề` filter pill.
- [ ] Unit tests verify `scan_course` detects videos without `.srt` as `has_source_srt = false` and finds `.srt` in either input or output directories.
