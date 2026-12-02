Status: resolved

# Ticket 03: Context-Aware Environment Banner & Settings UI

## Scope
- `ui/app.slint` & `src/main.rs`:
  - Hide `Mở Cài đặt` button in the top warning banner whenever `active-tab == 1` (already on Settings).
  - When `has_local_whisper == false`, show a **`Cài Local Whisper`** action button on the warning banner and in Section 4 (`4. Tự động tạo phụ đề (STT / Whisper)`), with a quick model selector (`small (466 MB)` / `base (142 MB)`), live download progress text, and a `Hủy` button while installing.
  - Add optional `TTS API URL`, `TTS API Key`, and `TTS Voice` inputs in Section 2 (`Giọng đọc & Model dịch`) when using custom OpenAI-compatible TTS.
- `src/adapters.rs` (`check_environment`):
  - Only warn about missing/unreachable `API Base URL` when the active configuration requires it (e.g. skip LLM API warning if `--only-translate` isn't set? No — LLM translation always needs an LLM endpoint unless skipped, whereas TTS API warning is only emitted if TTS uses an external HTTP endpoint, and STT API warning is only emitted if `stt_provider == "api"` or Local Whisper is missing and STT API is unreachable).
- `src/main.rs` (Pre-flight start guard):
  - Before starting `Chạy` / `Chạy tất cả`, check if any queued lesson needs LLM translation and `API Key` is empty for a non-localhost endpoint (`!url.contains("localhost") && !url.contains("127.0.0.1")`). If so, block execution immediately, log a clear Vietnamese prompt, and switch to `active-tab = 1` (Settings) instead of letting all lessons fail with `401 Unauthorized`.

## Acceptance Criteria
- Top banner never shows `Mở Cài đặt` while `active-tab == 1`.
- Missing Local Whisper surfaces `Cài Local Whisper` directly in the UI and automatically re-runs `check_environment` upon completion.
- Clicking `Chạy` / `Chạy tất cả` with an empty API key on a non-localhost endpoint fails fast and opens Settings instead of spawning failing `401` jobs.
- `cargo clippy --all-targets -- -D warnings && cargo test` passes with 0 warnings.
