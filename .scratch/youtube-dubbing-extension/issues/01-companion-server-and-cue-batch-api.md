# 01: Companion Server and Cue Batch API

**What to build:** Expose a local HTTP **Companion Server** mode (`--serve`) on `127.0.0.1:<port>` inside `video-dubber` with `GET /health` and `POST /api/dub-batch` so external clients (such as the browser extension) can send a **Cue Batch** and receive Vietnamese translations and synthesized TTS audio using the existing `LLM Endpoint` and `TTS Endpoint` configuration.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] Running `video-dubber --cli --serve` (or `--serve`) binds to `127.0.0.1:<configured port>` with CORS headers allowing browser extension origins.
- [ ] `GET /health` returns server readiness, version, active provider summary, and capability flags.
- [ ] `POST /api/dub-batch` accepts `{ video_id, target_lang, cues, synthesize }`, reuses existing translation & TTS seams (Edge TTS, VieNeu-TTS, OpenAI-compatible), and returns translated text plus audio segments and timing metadata.
- [ ] In-flight batch requests can be cancelled cleanly on client disconnect or cancellation token.
- [ ] Rust contract & fault tests verify `/health`, `/api/dub-batch` schemas, error propagation, and cancellation using mock LLM/TTS seams (`cargo test` passes).
