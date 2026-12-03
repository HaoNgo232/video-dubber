# 04: Settings UX, System Tray, and Windows Startup

**What to build:** Add a clean **"Browser Extension & Background Service"** card inside the dedicated Settings tab of the Slint desktop UI to toggle the **Companion Server**, configure its port, view live status, minimize/close to **System Tray**, and opt into **"Start minimized in background on Windows startup"** (`HKCU\...\Run` launching `--serve --tray`).

**Blocked by:** 01: Companion Server and Cue Batch API

**Status:** ready-for-agent

- [ ] Settings tab includes a dedicated, uncluttered card for Companion Server enable/disable, port configuration, live status indicator, and Windows startup toggle (persisted in `Settings Store`).
- [ ] Main `Lessons` view remains clean and unaffected.
- [ ] System Tray icon provides Show/Hide window, Server status, and Quit actions; closing the main window hides to tray when the background server is active.
- [ ] Windows startup registration is abstracted behind a trait seam (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) and verified by unit tests without mutating the host registry.
- [ ] Launching with `--serve --tray` starts the Companion Server silently in the tray without popping up the main window.
