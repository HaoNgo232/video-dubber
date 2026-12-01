# Glossary

- **Lesson**: A single instructional unit consisting of a source subtitle file (`.srt`) and, optionally, a matching source video file (`.mp4`, `.mkv`, or `.webm`).
- **Cue**: An individual timed subtitle entry with a start timestamp, end timestamp, and text content.
- **Utterance**: A spoken segment sent to speech synthesis; may represent a single Cue or multiple short consecutive Cues merged together for natural pacing.
- **Allowed Window**: The time span from a Utterance's start timestamp up to the next Utterance's start timestamp (minus a safety margin), within which the synthesized speech must finish without overlapping.
- **Dubbed Track**: The synthesized, timestamp-aligned Vietnamese audio file (`.vi.m4a`) produced for a Lesson.
- **Translated Subtitle**: The Vietnamese subtitle file (`.vi.srt`) preserving the original Cue timestamps for on-screen display.
- **Fallback Voice**: The secondary speech synthesis voice automatically activated when the primary voice fails or hits rate limits.
- **Source Subtitle**: The timed subtitle file (`.srt`) in the video's original language, either supplied alongside the video or generated via transcription.
- **Transcriber**: The speech-to-text component that generates a Source Subtitle from a video's audio track when no Source Subtitle exists.
