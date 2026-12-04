# 04: Companion loopback contract

**What to build:** the Companion Server stays convenient for local dev (loopback-only, open CORS) but enforces sane HTTP limits and a correct cancel contract, with the accepted CORS risk recorded in-repo.

**Blocked by:** None (can start immediately).

**Status:** done (branch `feat/stability-style-editor`)

- [x] Request line + headers capped (64KB); oversized body returns 413, not a misleading 400
- [x] Cancel endpoint accepts the same key forms the batch endpoint registers (no empty-key 400 mismatch)
- [x] Companion tests cover the 413 case and the fixed cancel-key case
- [x] `cargo clippy --all-targets -- -D warnings && cargo test` green

Proof: `cargo test --test companion_server` → 20 passed, including `dub_batch_rejects_oversized_body_with_413`, `unterminated_oversized_header_line_is_capped_while_reading`, and `cancel_with_empty_request_id_falls_back_to_video_id`. Accepted CORS/no-auth risk recorded in `docs/adr/0006-youtube-extension-companion-architecture.md` (Decision 4). `cargo clippy --all-targets -- -D warnings` → exit 0; full `cargo test` → 107 passed, 0 failed.
