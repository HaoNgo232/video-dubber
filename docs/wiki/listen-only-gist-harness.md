# Listen-Only Gist Harness (ticket 13, P-mode v1)

Listen-only spot-check of finished product lessons. The listener hears short
Vietnamese audio segments with no subtitles and answers frozen
multiple-choice questions. The harness measures whether the gist and the
must-keep facts survive in the dubbed audio. Harness and CLI live in
`src/gist.rs` and `src/cli.rs`.

## Purpose and P-mode v1 scope

- Population: finished product lessons only, the `.vi.m4a` + `.vi.srt` pair
  in a directory. No golden-mode audio synthesis in v1.
- Single product arm. There are no A/B/C packets and no arm comparison in
  v1. G-mode (synthesized golden audio) is deferred.
- The same person spot-checks the questions before listening. The builder
  refuses any question whose `checked` flag is not `true`, so that gate
  stays enforced in code rather than by convention.
- The builder makes no LLM calls. Questions are a frozen human artifact
  (`gist-questions.json`); real packet generation is a later human step.
- No paired bootstrap confidence intervals in v1.

## Flow

```bash
video-dubber --cli --gist-build --gist-questions gist-questions.json \
  --gist-audio <dir-with .vi.m4a/.vi.srt lessons> --out-prefix <out-dir> --seed 7

video-dubber --cli --gist-score --gist-key <out-dir>/gist-key.json \
  --gist-answers <filled-packet.jsonl> --json
```

Build outputs under `--out-prefix`: `gist-packet.jsonl`,
`gist-key.json`, `listener-guide.md`, and `audio/gNNNN.wav` per segment.
The listener fills `choice` (`A`–`D`) and `answered: true` in a copy of the
packet. The scorer compares that filled packet with the key and prints one
JSON report.

## Segment plan

Lessons are discovered recursively under `--gist-audio` as `*.vi.srt`,
sorted by path (lesson id is the relative path without `.vi.srt`). Every
lesson needs its sibling `.vi.m4a`; a missing audio file is a hard error
naming the lesson. Timings come from the `.vi.srt` cues and their speaker
field.

1. Cues are merged into utterances with the engine merge predicate
   (`last_dur < 2000ms`, gap `<= 1000ms`, combined `<= 12000ms`, tail not
   sentence-terminal, speakers compatible), duplicated in `src/gist.rs`
   from `merge_short_entries_for_tts` in `src/engine.rs`.
2. A segment is one merged utterance, extended to the next whole merged
   utterance only while it is under 6s, and never past a 20s total cut.
   A cut never lands inside a merged utterance. A single cue longer than
   20s stays whole, because cutting inside it would break rule 1.

Segment ids `gNNNN` are assigned in plan order across lessons before any
shuffle. Presentation order shuffles each lesson's segments with a seeded
xorshift64* stream, then interleaves the lessons round-robin. Same seed,
byte-identical packet and key.

## Schemas

Frozen questions artifact (`gist-questions.json`):

```json
{"schema_version":1,"segments":{"g0001":{"questions":[
  {"qid":"g0001-q1","prompt_vi":"…","options":{"A":"…","B":"…","C":"…","D":"…"},
   "correct":"B","kind":"gist","checked":true}]}}}
```

`kind` is `gist` or `must_keep_probe`. Question ids must be
`{segment}-q{n}` in order. The builder refuses, naming the offender:
unchecked questions, duplicate or empty options, a missing or invalid
correct letter, an empty prompt, an invalid kind, question segments that
do not exactly match the plan segments, and missing lesson audio.

Packet (`gist-packet.jsonl`, one record per line, presentation order):

```json
{"segment_id":"g0001","audio_file":"audio/g0001.wav","duration_s":12.5,
 "questions":[{"qid":"g0001-q1","prompt_vi":"…",
   "options":{"A":"…","B":"…","C":"…","D":"…"},"choice":null,"answered":false}]}
```

The packet is leak-safe by construction: no source or reference text, no
stratum, lesson id, cue id, or arm marker appears anywhere in it.

Key (`gist-key.json`, scorer only, keys sorted):

```json
{"__meta__":{"seed":7,"lessons":[
  {"lesson_id":"…","segment_id":"g0001","cue_ids":["…#1"],"stratum":null,
   "cut_start_ms":0,"cut_end_ms":12500,"audio_sha256":"…",
   "kinds":{"g0001-q1":"gist"}}]},
 "g0001":{"g0001-q1":"B"}}
```

Each `__meta__.lessons` row is one segment's provenance. `audio_sha256` is
the SHA-256 of the source `.vi.m4a`. `kinds` lives in the key because the
packet must not leak it, while the scorer reports accuracy by kind.

## Replay policy and listener guide

The generated `listener-guide.md` states the rules: audio-only, no
subtitles, at most 2 plays per segment, mark `choice` and `answered` for
every question, and do not consult transcripts, subtitles, or the answer
key.

## Scorer behavior

- Structural problems are hard errors (exit 1, no report): segment or
  question id mismatches between key and answers, duplicates, a choice
  outside `A`–`D`, inconsistent `choice`/`answered` pairs, or missing
  scorer meta for a segment with questions (a zero-question segment needs
  no meta row).
- Present-but-unanswered questions produce a report with
  `verdict: "blocked_on_human_answers"`, per-question errors, and null
  accuracy. A partial human pass is never presented as a final score.
- A complete pass has `verdict: "gist_scored"`. Zero questions give null
  accuracy, never `0.0`.
- `by_stratum` is always `{}` in P-mode and each wrong answer carries
  `stratum: null`. The field stays in the report so the shape is stable
  when strata exist later; in v1 the nulls are honest, not filled.

## Honest limits

- Same-person spot-checker: the question author and listener are the same
  person. This is smoke-level evidence, not an independent comprehension
  study. The `checked` gate proves the questions were reviewed before
  listening; it does not remove author bias.
- Small-n: segment counts are small, so accuracy differences of a few
  questions swing the rate. Read counts, not just the rate. No confidence
  intervals are reported in v1.
- AAC cut artifacts: segments are cut from `.vi.m4a` with ffmpeg (seek
  after `-i` for accuracy, decoded to WAV). The first frames of a cut can
  carry AAC encoder-delay artifacts; a word clipped by the source cue
  timings will sound clipped in the segment.
- No arm comparison in v1: one product arm only. Nothing here compares
  brief on/off, and G-mode synthesized golden audio is deferred.
