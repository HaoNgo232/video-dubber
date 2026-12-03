# 04: Companion loopback contract

**What to build:** the Companion Server stays convenient for local dev (loopback-only, open CORS) but enforces sane HTTP limits and a correct cancel contract, with the accepted CORS risk recorded in-repo.

**Blocked by:** None (can start immediately).

**Status:** ready-for-agent

- [ ] Request line + headers capped (64KB); oversized body returns 413, not a misleading 400
- [ ] Cancel endpoint accepts the same key forms the batch endpoint registers (no empty-key 400 mismatch)
- [ ] Companion tests cover the 413 case and the fixed cancel-key case
- [ ] `cargo clippy --all-targets -- -D warnings && cargo test` green
