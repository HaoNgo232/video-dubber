Status: resolved

# Provider-Agnostic AI Standards & One-Click Local Whisper Installer

## Problem Statement

1. **Hidden TTS coupling**: While LLM translation (`/v1/chat/completions`) and STT (`/v1/audio/transcriptions`) already follow OpenAI-compatible standards, TTS still assumes non-VieNeu voices (`edge-tts/...`, `google-tts/...`) are served by a single gateway at `API Base URL`, and lacks separate `tts_api_url`, `tts_api_key`, and `tts_voice` fields required by standard `/v1/audio/speech` providers.
2. **No one-click Local Whisper install**: Users without `whisper-cli` / `faster-whisper` must manually install tools outside the app.
3. **Noisy environment banner**: The top warning banner shows `Mở Cài đặt` even when already on the Settings tab, and warns about `API Base URL` connectivity even when the active workflow does not require that API.

## Solution

1. **Decouple TTS & Add Native Edge TTS**:
   - Add `tts_api_url`, `tts_api_key`, and `tts_voice` to `AppConfig` (inheriting primary `API Base URL` / `API Key` when blank).
   - Support standard OpenAI `/v1/audio/speech` (`model` + `voice` + `input`), direct native Rust Edge TTS (zero Python/gateway required), and VieNeu-TTS.
2. **One-Click `whisper.cpp` Installer**:
   - Add an in-app installer that downloads prebuilt `whisper.cpp` Windows x64 CPU binaries (`whisper-cli.exe`) and a selectable GGML model (`small` ~466 MB default, or `base` ~142 MB) into `%LOCALAPPDATA%\video-dubber\whisper\` with progress updates and cancellation.
   - Update `HybridTranscriber` and `check_environment` to auto-discover `%LOCALAPPDATA%\video-dubber\whisper\`.
3. **Context-Aware Warning Banner & Pre-Flight Guard**:
   - Hide `Mở Cài đặt` when `active_tab == 1` (Settings).
   - Surface `Cài Local Whisper` directly in the banner and Section 4 when Local Whisper is not installed.
   - Only warn about missing/unreachable API endpoints when the active configuration requires them.
   - Before starting `Chạy` / `Chạy tất cả`, fail fast if translation is needed and `API Key` is empty for a non-localhost endpoint, surfacing a clear message and switching to the Settings tab instead of failing every lesson with `401 Unauthorized`.
4. **Output Beside Source by Default**:
   - Default `output_dir` to empty (`""`), meaning `.srt`, `.vi.srt`, and `.vi.m4a` are written right beside each source video (same folder and filename stem) unless the user explicitly picks a custom `output_dir`.
   - Remove legacy hardcoded `d:\udemy\...` default paths from `AppConfig::default()`.
5. **Bundled SQLite Settings Store & Auto-Save**:
   - Store `app_settings` and `recent_folders` in `%APPDATA%\video-dubber\video-dubber.db` via bundled `rusqlite` (`WAL` mode + `user_version` migrations), migrating any legacy `video-dubber.config.json`.
   - Keep `scan_course` on the filesystem as the sole source of truth for Lesson status (never cache live folder state in SQLite).
   - Auto-save settings on change and on `window().on_close_requested(...)`.

## Tickets

- `01-decouple-tts-and-native-edge-tts.md`
- `02-whisper-cpp-one-click-installer.md`
- `03-context-aware-banner-and-install-ui.md`
- `04-output-beside-source-by-default.md`
- `05-sqlite-settings-store-and-auto-save.md`
