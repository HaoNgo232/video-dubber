# Video Dubber Agent Guide

## Navigation

- Domain types and trait seams: `src/seams.rs`
- Pipeline orchestration: `src/engine.rs`
- HTTP / FFmpeg / Whisper adapters: `src/adapters.rs`
- SRT parsing and atomic writes: `src/srt.rs`
- CLI & Slint desktop UI: `src/cli.rs`, `src/main.rs`, `ui/app.slint`
- Companion HTTP server: `src/server.rs`
- Browser extension: `extension/src/` (`content/youtubeExtractor.ts`, `content/ContentApp.tsx`, `lib/companionClient.ts`, `popup/PopupApp.tsx`)
- Companion architecture & contracts: `docs/adr/0006-youtube-extension-companion-architecture.md`
- Runtime log: `video-dubber.log` (written next to `video-dubber.exe`)
- CI & Release workflow: `.github/workflows/ci-release.yml`
- Skill package: `skills/video-dubber/SKILL.md`

## Rules

- Keep AI provider defaults, UI copy, CLI help, and public docs OpenAI-compatible generic; never hardcode a single vendor URL, port, or model prefix.
- Public README and repo assets should be written in English unless requested otherwise.
- Pushing to `main` runs tests only; publishing a GitHub Release requires pushing a `v*` tag after `main` is ready.
- Keep temporary probe or scratch files outside the repo (use the agent artifact scratch directory), never committed or left in workspace root.

## Verification

Run before committing code changes:

```bash
cargo clippy --all-targets -- -D warnings && cargo test
npm --prefix extension run typecheck && npm --prefix extension test && npm --prefix extension run build
```
