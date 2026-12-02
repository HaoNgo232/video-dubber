# ADR-0004: Provider-Agnostic AI Capabilities and Self-Contained Local Whisper Installer

- **Status**: Accepted
- **Date**: 2026-12-02

## Context

After removing hardcoded 9Router defaults in favor of generic OpenAI-compatible settings, two structural gaps remained:

1. **Implicit TTS gateway coupling**: `HttpTtsEngine` still sent `edge-tts/...` and `google-tts/...` model strings to the primary `API Base URL` (`/v1/audio/speech`), with no dedicated `tts_api_url` / `tts_api_key` or `tts_voice` field. Standard OpenAI-compatible endpoints (such as OpenAI, Kokoro, or OpenedAI-Speech) expect separate `model` and `voice` fields, while providers like OpenRouter or Groq do not host Edge TTS at all.
2. **Manual Local Whisper setup**: When `whisper-cli` / `faster-whisper` was missing, the environment banner only warned the user without offering an in-app install path, and also showed `Mở Cài đặt` even while already on the Settings tab.

## Decision

1. **Decoupled 3-Capability AI Configuration**:
   - Split AI configuration into three independent, standard-based capabilities: **LLM** (OpenAI Chat Completions), **TTS** (OpenAI `/v1/audio/speech` with separate `model` + `voice`, direct native Edge TTS, or VieNeu-TTS), and **STT** (Local Whisper or OpenAI `/v1/audio/transcriptions`).
   - `tts_api_url` / `tts_api_key` and `stt_api_url` / `stt_api_key` remain optional: when left blank, they inherit the primary `API Base URL` and `API Key` so single-gateway users keep a minimal setup.
2. **Native Rust Edge TTS**:
   - Implement direct Edge TTS synthesis in Rust inside `video-dubber.exe` so Vietnamese Edge voices (`NamMinhNeural`, `HoaiMyNeural`) work with zero Python runtime or external gateway dependency.
3. **Self-Contained `whisper.cpp` Installer**:
   - Provide an in-app **Cài Local Whisper** action that downloads a prebuilt Windows x64 CPU `whisper.cpp` release (`whisper-cli.exe`) and a user-selected GGML model (`small` ~466 MB default, or `base` ~142 MB) into `%LOCALAPPDATA%\video-dubber\whisper\` with progress reporting and cancellation.
   - `HybridTranscriber` and `check_environment` discover binaries and models in `%LOCALAPPDATA%\video-dubber\whisper\` in addition to `PATH`.
4. **Context-Aware Environment Banner**:
   - Hide the `Mở Cài đặt` button when already on the Settings tab, surface an inline `Cài Local Whisper` action when Local Whisper is missing, and only emit API connection warnings when the active configuration actually depends on that API.

## Consequences

- Users can mix any standard providers freely (for example: OpenRouter/OpenAI for translation, Groq or Local Whisper for STT, and native Edge TTS or local Kokoro/VieNeu for voiceover) without vendor lock-in.
- Windows users can enable offline Whisper transcription in one click without installing Python, pip, or build tools.
- The single-binary distribution model (`video-dubber.exe`) is preserved.
