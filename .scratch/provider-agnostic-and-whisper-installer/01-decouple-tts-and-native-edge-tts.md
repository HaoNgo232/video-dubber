Status: resolved

# Ticket 01: Decouple TTS Endpoint & Add Native Edge TTS

## Scope
- `src/seams.rs`:
  - Add `tts_api_url: String`, `tts_api_key: String`, and `tts_voice: String` (with `#[serde(default)]` for backward-compatible config loading).
  - Preserve existing preset behavior (`Giọng Nam (Edge TTS)`, `Giọng Nữ (Edge TTS)`, `VieNeu-TTS`) and add a standard `OpenAI-compatible (/v1/audio/speech)` mode.
- `src/adapters.rs`:
  - Update `HttpTtsEngine::synthesize`:
    1. For direct Edge TTS (`edge-tts/...`), synthesize directly via native Rust Edge TTS protocol (no external gateway or Python required), falling back to gateway `/v1/audio/speech` only if a custom gateway is explicitly configured or direct connection fails.
    2. For standard OpenAI-compatible TTS, send `POST {tts_url}/v1/audio/speech` with JSON `{ "model": tts_model, "voice": tts_voice, "input": text }` using `tts_api_key` (falling back to primary `ninerouter_url` / `ninerouter_key` when blank).
    3. Keep `vieneu-tts` behavior intact.
- `src/cli.rs`:
  - Add `--tts-url`, `--tts-key`, and `--tts-voice` flags.

## Acceptance Criteria
- TTS works with any OpenAI-compatible `/v1/audio/speech` server independently of the LLM `API Base URL`.
- Edge TTS Vietnamese voices work out-of-the-box without requiring 9Router or Python.
- Existing `video-dubber.config.json` files deserialize without error (`#[serde(default)]`).
- Unit/integration tests cover inheritance when `tts_api_url`/`tts_api_key` are empty, separate TTS override, and OpenAI `{ model, voice, input }` payload format.
