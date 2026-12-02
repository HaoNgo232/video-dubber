Status: resolved

# Ticket 04: Output Beside Source by Default

## Scope
- `src/seams.rs`:
  - Remove legacy `d:\udemy\facebookmarketingsystem` and `d:\udemy\output_vi` defaults from `AppConfig::default()`.
  - Default `input_dir` and `output_dir` to `String::new()` (`""`).
- `src/adapters.rs` (`scan_course`):
  - When `output_dir` is empty (`output_dir.as_os_str().is_empty()` or whitespace-only), resolve `out_base` directly beside the source file (`video_path.with_extension("")` or `srt_path.with_extension("")`) instead of joining onto a separate root directory.
  - When `output_dir` is non-empty, keep the existing mirrored `output_dir.join(&rel_no_ext)` behavior.
- `ui/app.slint` & `src/main.rs`:
  - Add placeholder `"Để trống = xuất cạnh video nguồn"` on the `Thư mục xuất` input and a clear/reset button (or `Mở thư mục` fallback to `input_dir` when `output_dir` is empty).

## Acceptance Criteria
- Fresh installations default to `output_dir = ""` (no hardcoded `d:\udemy\...` paths).
- Scanning a folder with `output_dir = ""` places `.srt`, `.vi.srt`, and `.vi.m4a` right beside each source video, and ignores existing `*.vi.srt` when scanning.
- Setting a custom `output_dir` still writes to that mirrored directory as before.
- Unit tests cover both empty `output_dir` (beside-source) and custom `output_dir` in `scan_course`.
