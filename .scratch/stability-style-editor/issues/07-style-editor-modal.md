# 07: Subtitle Style editor modal

**What to build:** a style editor modal inside the extension popup where the user tunes the Subtitle Style (font size, max chars per Cue, max lines, colors, position via segmented control) against a live Vietnamese preview Cue, then applies it with one primary action. No presets, no per-video styles in this spec.

**Blocked by:** None (can start immediately).

**Status:** ready-for-agent

- [ ] Modal edits font size, max-chars-per-Cue, max lines, text/background color, and position
- [ ] Live preview renders a sample bilingual Cue in the chosen style
- [ ] Apply persists to `chrome.storage.local` and the overlay reflects it immediately
- [ ] Utility-tool layout: content first, one primary CTA, segmented controls for mode/position choices
