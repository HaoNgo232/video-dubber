Status: resolved

# Ticket 02: Self-Contained `whisper.cpp` One-Click Installer & Discovery

## Scope
- `src/adapters.rs` (or a new focused module `src/whisper_installer.rs`):
  - Define managed install directory helper: `%LOCALAPPDATA%\video-dubber\whisper\` (with injectable path for tests).
  - Implement `install_local_whisper(model_variant: &str, on_progress, cancel_flag) -> Result<PathBuf, String>`:
    1. Downloads Windows x64 CPU `whisper-bin-x64.zip` from `ggerganov/whisper.cpp` GitHub Releases and extracts `whisper-cli.exe` + required DLLs atomically.
    2. Downloads the selected GGML model (`ggml-small.bin` ~466 MB default, or `ggml-base.bin` ~142 MB) via `.tmp` + atomic rename.
    3. Reports byte/percentage progress and cleans up partial `.tmp` files if cancelled.
- `HybridTranscriber` & `check_environment`:
  - Discover `whisper-cli.exe` in both `PATH` and `%LOCALAPPDATA%\video-dubber\whisper\`.
  - Automatically locate the installed `ggml-*.bin` model in `%LOCALAPPDATA%\video-dubber\whisper\` when `stt_model` is not an explicit file path.

## Acceptance Criteria
- Clicking install downloads `whisper-cli.exe` + selected GGML model without Python or admin rights.
- Cancelling mid-download leaves no corrupted `.bin` or `.exe` behind.
- `check_environment` reports `has_local_whisper = true` once installed in `%LOCALAPPDATA%\video-dubber\whisper\`.
- Offline tests verify path discovery, atomic `.tmp` handling, and cancellation cleanup.
