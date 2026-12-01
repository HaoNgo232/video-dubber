# 03: Granular Stage Statuses in Slint UI

**What to build:** Wire the desktop GUI worker to `DubEngine::process_course` and display granular per-Lesson stage statuses (`Đang dịch...`, `Chờ lồng tiếng`, `Đang lồng tiếng...`, `Hoàn tất`, `Lỗi`) in the Lesson list while preserving calm visual hierarchy and safe cancellation.

**Blocked by:** 02 (Two-Stage Async Course Pipeline in DubEngine & CLI)

**Status:** resolved

- [x] Desktop GUI delegates course execution to `DubEngine::process_course` instead of managing its own ad-hoc worker loop.
- [x] Lesson rows display distinct visual states for `Đang dịch...`, `Chờ lồng tiếng`, `Đang lồng tiếng...`, `Hoàn tất`, and `Lỗi` in real time.
- [x] Full `cargo test` suite and release build pass cleanly with zero regressions.
