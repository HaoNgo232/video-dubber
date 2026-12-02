# ADR-0005: Bundled SQLite Settings Store with Filesystem as Status SSOT

- **Status**: Accepted
- **Date**: 2026-12-02

## Context

`AppConfig` previously saved to `video-dubber.config.json` next to the `.exe` binary and only persisted on 3 actions (voice preset change, environment check, and starting a batch). Closing the app, editing settings without running, or moving/rebuilding `video-dubber.exe` caused all settings to reset to defaults.

At the same time, storing live Lesson status (`Chưa có phụ đề`, `Chưa dịch`, `Thiếu audio`, `Hoàn tất`) in a database would go stale whenever a user manually deletes or moves `.srt` or `.vi.m4a` files on disk.

## Decision

1. **Bundled SQLite Store in `%APPDATA%\video-dubber\video-dubber.db`**:
   - Embed SQLite into `video-dubber.exe` via `rusqlite` (`features = ["bundled"]`) so no external DLLs are required and the single-binary distribution is preserved.
   - Store the database file at `%APPDATA%\video-dubber\video-dubber.db` with `PRAGMA journal_mode = WAL;` and schema versioning (`user_version`).
   - Initial schema holds `app_settings` (persistent `AppConfig`) and `recent_folders` (recently opened video folders), keeping the door open for future `translation_cache` or historical `run_logs` tables.
   - Automatically migrate legacy `video-dubber.config.json` (next to `.exe`) into SQLite on first run when present.
2. **Filesystem Remains Single Source of Truth (SSOT) for Lesson Status**:
   - `scan_course` on disk remains the sole authority for which Lessons exist and what stage/artifacts they currently have. SQLite never caches or overrides live folder status.
3. **Save on Change and Window Close**:
   - Persist `AppConfig` on every settings/folder/model change and on `window().on_close_requested(...)` so closing the app never discards user configuration.

## Consequences

- User settings and recent folders survive app restarts, binary rebuilds, and `.exe` upgrades.
- Manual file additions or deletions in the video folder are always reflected accurately on scan/re-scan without stale database state.
- Future features (translation memory, multi-project history) can add tables cleanly via `user_version` migrations.
