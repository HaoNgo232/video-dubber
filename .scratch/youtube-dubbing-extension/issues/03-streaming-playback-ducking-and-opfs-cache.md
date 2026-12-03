# 03: Streaming Playback, Audio Ducking, and OPFS Cache

**What to build:** Add smooth real-time dubbed audio playback to the YouTube extension: stream **Cue Batches** ahead of the playhead (`translate-ahead` and `synthesis-ahead`), apply Web Audio `GainNode` **Audio Ducking** to the original YouTube `<video>` track, adjust TTS `playbackRate` for drift-free sync across seek/pause/speed changes, and cache synthesized audio segments in browser OPFS.

**Blocked by:** 02: Extension Scaffold and YouTube Caption Overlay

**Status:** ready-for-agent

- [ ] Streaming scheduler pre-fetches upcoming **Cue Batches** within a configurable lookahead window and cancels/reschedules cleanly when the user seeks or switches videos.
- [ ] Web Audio `AudioContext` + `GainNode` automatically ducks original `<video>` volume while Vietnamese TTS audio is playing and restores it smoothly during silences or when dubbing is paused/disabled.
- [ ] TTS playback adapts to YouTube `<video>` `playbackRate` (e.g., 1.25x, 1.5x) and applies bounded rate correction to prevent audio drift.
- [ ] Synthesized audio segments are cached in browser OPFS keyed by text/voice hash with 7-day TTL and LRU size cap eviction; backward seeks replay from cache without re-calling the server.
- [ ] Unit tests verify lookahead scheduler, seek cancellation, and OPFS LRU/TTL eviction logic.
