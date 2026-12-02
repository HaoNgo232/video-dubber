Status: resolved

# Ticket 05: Bundled SQLite Settings Store & Auto-Save

## Scope
- `Cargo.toml`:
  - Add `rusqlite = { version = "0.32", features = ["bundled"] }` (keeps single-binary distribution with zero external DLLs).
- `src/store.rs` (new focused module) & `src/seams.rs`:
  - Resolve DB path at `%APPDATA%\video-dubber\video-dubber.db` (creating parent directory automatically; injectable path for tests).
  - Initialize SQLite with `PRAGMA journal_mode = WAL;`, `PRAGMA user_version`, and tables:
    - `app_settings(key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at INTEGER NOT NULL)`
    - `recent_folders(path TEXT PRIMARY KEY, last_opened_at INTEGER NOT NULL)`
  - Implement `AppConfig::load_file_only` / `save` backed by `store.rs`, with automatic one-time migration from legacy `video-dubber.config.json` (next to `.exe`) if SQLite `app_settings` is empty.
  - **Constraint**: Do NOT store or override live Lesson status (`has_source_srt`, `has_srt_vi`, `has_audio_vi`) in SQLite; `scan_course` on the filesystem remains the SSOT.
- `src/main.rs`:
  - Save `AppConfig` on `ui.window().on_close_requested(...)` and on every settings/folder/model change (`on_browse_input`, `on_browse_output`, `on_chat_preset_changed`, `on_refresh_models_clicked`, `on_jobs_preset_changed`, `on_stt_provider_changed`, etc.).
  - Record opened `input_dir` in `recent_folders`.

## Acceptance Criteria
- Changing `API Base URL`, `API Key`, `Model`, `STT` settings, or `input_dir` / `output_dir` and immediately closing the app preserves all values on next launch.
- Replacing or moving `video-dubber.exe` preserves settings in `%APPDATA%\video-dubber\video-dubber.db`.
- Legacy `video-dubber.config.json` migrates automatically on first launch.
- Deleting `.vi.m4a` or `.vi.srt` on disk is immediately reflected as not done on next `scan_course` (zero stale DB status).
- Unit tests verify SQLite schema creation, save/reload roundtrip, legacy JSON migration, and `recent_folders` ordering using temp paths.
