# 01: Fix Settings Tab Layout

**What to build:** Redesign the Settings tab inside the Slint application so controls never stretch vertically to fill the window. Group settings into clean visual sections with top-aligned vertical layout and crisp fixed control heights, keeping the layout calm and usable across window sizes.

**Blocked by:** None (can start immediately)

**Status:** resolved

- [x] Controls inside the Settings tab (`LineEdit`, `ComboBox`, `Button`) keep a compact, uniform height (`36px`) regardless of window height.
- [x] Settings are grouped into readable sections (9Router connection, Voice & Translation models, Concurrency & Output folders) with top alignment inside the scrollable area.
- [x] Release check passes cleanly with zero UI compilation warnings or errors.
