# Translation Measurement Suite

On 2026-12-21, the user decided to adopt the 18-check suite in [subtitle translation quality measurement research](../research/subtitle-translation-quality-measurement.md), section 7, in phases. The full 18-check table lives in that research file; this page records the adoption decisions and points to it.

## Decisions recorded on 2026-12-21

- On 2026-12-21, the user decided to adopt the 18-check suite in section 7 of the measurement research in phases.
- On 2026-12-21, the user decided that the golden set came first from a public bilingual dataset, with a small human/MQM subset added later for judge calibration.
- On 2026-12-21, the user decided that an LLM judge from the same model family was a soft signal only until calibrated.
- On 2026-12-21, the user decided that A/B/C arms were required before claiming the brief helped: arm A with no brief, arm B with brief, and arm C with brief plus repair.

## Ticket 06 surfacing (2026-12-22)

- Soft-fail cues (still over the spoken budget after repair and the critic
  pass) are no longer log-only: desktop lesson sidecars record
  `soft_fail_cues` per lesson, aggregate reports carry `soft_fail_count`,
  and companion dub-batch responses flag each cue with `soft_fail` plus a
  batch-level `spoken_fit` report.
- The companion path now records spoken-fit samples for every synthesized
  cue (allowed window vs produced audio duration at speed 1.0, before
  client-side speed-up), closing the ticket-04 follow-up.

## Ticket 08 listen-first cue integrity (2026-12-22)

On 2026-12-22 the user set the listen-first standard: narration quality is
judged by whether a viewer follows it by listening alone, without staring
at subtitles. A cue boundary that cuts mid-phrase and jumps to a new cue is
the defect this check exists to catch. Semantic translation quality stays
model-dependent and out of scope here; delivery completeness is the scope.

Priority rationale (2026-12-22, from the AI dubbing systems research):
listen-first wins over completeness of wording when the two conflict under
timing pressure — the ElevenLabs timing-fit finding is to break at clauses
so the voice starts on time and shorten the first element rather than
delay the whole cue. Speed-up stays a last resort (YouTube and HeyGen
findings). This ticket changes no budget or repair behavior; it only
measures.

The boundary classes adopt the published BBC Subtitle Guidelines v1.2.5 /
Netflix Vietnamese Timed Text Guide alignment rules instead of any
fixed-window behavior: clause boundaries first, then major phrases, never
split mid-phrase or inside a noun phrase, one contained sentence per
speaker line, and ellipsis only for pauses of 2 seconds or more. The
mapping is direct: `sentence_terminal` closes one contained sentence
group; `open_continuation` is an allowed clause or major-phrase join;
`mid_phrase_cut` is the banned split. The Vietnamese dangling-token rules
below stay as the detectors under that naming: a cue ending on a
classifier or determiner ends inside a noun phrase, and a cue ending on a
preposition, a governed negation or auxiliary, or mid-number cuts a phrase
in half.

The text-side metric is pure and deterministic (`measure_cue_integrity` in
`src/measurement.rs`, no model calls). It takes the ordered Displayed Text
cues of one run and classifies every non-empty cue by its ending:

- `sentence_terminal` — the cue ends a sentence.
- `open_continuation` — the next cue completes the thought. Allowed, but
  recorded as an open join.
- `mid_phrase_cut` — the cue ends mid-phrase. This is the defect.

Heuristic rules, in priority order. Terminal punctuation wins first, then
the strong dangling-token cut rules, then open-continuation signals, then a
fallback. When unsure, a cue is classified `open_continuation`, never a cut
invented by the heuristic.

- `terminal_punctuation`: ends in `.`, `!`, or `?`, optionally followed by
  a closing quote or bracket.
- `dangling_classifier` (cut): last token is a classifier or determiner —
  `cái, con, chiếc, quyển, cuốn, cây, quả, trái, bộ, đôi, tờ, trang, một,
  các, những, mọi, mỗi, vài, mấy`.
- `dangling_preposition` (cut): last token is a preposition — `trong,
  trên, dưới, của, cho, với, tại, từ, đến, về, bên, cạnh, trước, sau,
  giữa, qua, theo, bằng, nhờ, vào, ra, lên, xuống, ở`.
- `dangling_negation_auxiliary` (cut): last token is a negation or
  auxiliary separated from what it governs — `không, chưa, đừng, sẽ, đã,
  đang, được, bị, phải, cần, muốn`.
- `mid_number_unit` (cut): last token is `mươi` (a tens compound cannot end
  there), or a numeric last token whose next cue opens with a unit or scale
  token (`kg, kilôgam, gam, km, cm, mm, ml, lít, mét, nghìn, ngàn, triệu,
  tỷ, trăm, mươi, lẻ, đồng, đô, usd, vnd, phần, tuổi, ngày, năm, tháng,
  giờ, phút, giây`, and full forms of the same), or a scale token (`trăm,
  nghìn, ngàn, triệu, tỷ`) after a number whose next cue continues the
  number.
- `trailing_conjunction` (open): last token is `và, nhưng, mà, vì, nên,
  rồi, thì, khi, nếu, để, hoặc, hay, còn`.
- `trailing_subordinator` (open): last token is `rằng` or `là`.
- `trailing_comparative` (open): last token is `hơn` or `như`.
- `trailing_comma` (open): ends in `,`.
- `trailing_clause_punctuation` (open): ends in `;`, `:`, or `—`.
- `trailing_ellipsis` (open): ends in `…` or `...`. Checked before
  terminal punctuation, so an ellipsis never closes a group. Ellipsis is
  display-only: the Spoken Text renders this pause as a comma or a pause,
  never voiced as "chấm chấm". Spoken-text derivation converts the marker
  to a comma pause, so TTS never voices a literal ellipsis while Displayed
  Text keeps it. The
  2-second minimum-pause rule for ellipsis is a timing property; this
  text-only metric records the open join and cannot verify the pause
  length.
- `unterminated_tail` (open, fallback): none of the above matched.

Sentence groups are formed in cue order and close only on a
`sentence_terminal` cue. A group still open at the end of the run is
reported in `unclosed_groups` with its cue ids in
`unclosed_group_cue_ids`; `sentence_groups` counts closed groups. Empty
cues count in `cues` but are not classified, and rates use classified cues
as the denominator.

Surfaced additively, with serde defaults so older JSON still parses:
`LessonMeasurement.integrity` in the lesson sidecar (written by the engine
over the translated entries, and recomputed from the translated SRT by
`measure_lesson_files`), `AggregateMeasurement.integrity` merged across
lessons, and `ArmReport.integrity` per golden arm A/B/C (measured per
lesson, then merged; frozen `--golden-texts` runs produce the same fields
with zero translator calls). Each report carries terminal/open/cut counts
and rates, `cut_cue_ids`, per-cue `boundaries` with rule names, and the
sentence-group counts above. It gates nothing yet; it reports.

Limitations, honestly:

- This is a last-token heuristic, not a syntax parse. Multi-syllable
  phrases match only on their final token.
- Known false positives without terminal punctuation: an elliptical
  complete ending (`một` as "one", final `được` in "là được"). A trailing
  period makes the cue terminal before any cut rule applies.
- An abbreviation ending in `.` counts as terminal.
- Token matching is exact after lowercasing and punctuation trimming. No
  diacritic folding, so unaccented or differently normalized text matches
  fewer rules and falls back to `open_continuation`.
- Audio prosody is only proxied, not measured directly. The desktop path
  records per merged utterance (still not per cue) `cue_ids` (the first
  merged entry only in v1, a known provenance limitation), `start_ms`,
  `audible_end_ms`, `trailing_silence_ms` (next utterance start minus
  audible end, `None` for the last utterance), and the tail's boundary
  kind from the classifier above. `SpokenFitReport` aggregates counts
  and medians of that trailing silence for terminal vs non-terminal
  tails as a pause proxy: a longer pause after a sentence-final tail is
  consistent with a prosody reset, but the number is a timing gap, never
  F0. The value is reported raw, so a sub-200ms cue gap can go negative
  when the 200ms minimum write window overlaps the next start. The
  companion path is excluded from these medians (`trailing_silence_ms:
  None`, `boundary_kind: None`): it records untrimmed provider
  durations, whose padding would inflate the gap. Source SRT gaps are
  source timing, not synthesized pause, and are not used as a pause
  proxy anywhere. Ticket 12 adds a v2 desktop F0 final-fall estimator
  over PCM tails (see its section below); it is validated on synthetic
  tones only and is still not a validated real-voice prosody measure.

## Ticket 11 speaker-aware merge gate (2026-12-22)

`merge_short_entries_for_tts` (`src/engine.rs`) now merges only across a
weak boundary from a compatible speaker. The existing 2000/1000/12000 ms
duration and gap gates still apply, and on top of them the accumulator
tail must not classify as `sentence_terminal` under this page's
classifier (`classify_utterance_boundary_kind` over the accumulator text
and the candidate cue), and the speakers must be compatible. Compatible
means not both known and different: `None == None` and `None == Some`
both merge, so unlabeled SRT (the majority) keeps its old behavior. Only
two different known speakers block the merge.

`SrtEntry` (`src/srt.rs`) carries `speaker: Option<String>`, a normalized
key (lowercase, trimmed, whitespace-collapsed) with `None` for unknown.
It is label-only v1: no diarization, no model calls, no new
dependencies. `extract_speaker_prefix` recognizes only leading labels —
`NAME:`, `[NAME]`, `- NAME:`, and `**NAME**` with an optional colon —
where a label is short (up to 32 chars and 4 words) and digit-free, so
times such as `12:30` and long sentences with a later colon stay unknown.
The cue text is kept intact, label included, in display and in written
SRT; only the key is populated. The companion `dub-batch` input and
`transcribe-url` output carry an optional `speaker` slot (absent means
unknown); when a dub-batch cue has no speaker, the server falls back to
the same prefix extractor on the cue text. The browser extension does
not send a speaker in v1, so server-side extraction labels companion
cues. Golden cues carry the same optional field with a serde default, so
older golden JSON still parses as unknown.

## Ticket 12 F0 final-fall estimator v2 (2026-12-22)

The desktop path now estimates end-of-utterance F0 fall over the trimmed
PCM tail (`estimate_f0_fall_semitones` in `src/measurement.rs`, pure Rust
autocorrelation, no new dependencies). It takes up to the last 300 ms of
the trimmed PCM (48 kHz mono from `decode_pcm_s16le`; the engine passes
its `SAMPLE_RATE`), splits it into early and late halves, and estimates
each half's F0 as the median over voiced 40 ms frames at a 20 ms hop
(RMS gate, normalized-autocorrelation peak at least 0.6 in the 50-400 Hz
lag range). The fall is `12 * log2(late/early)` semitones, negative for
falling pitch. It returns `None` when either half has no voiced frame,
when the input is too short to fill one frame per half, on silence or
unvoiced tails, or when the sample rate is 0.

Surfaced like the ticket-10 trailing-silence fields: `f0_fall_semitones`
on `UtteranceFitSample`, and additive `#[serde(default)]`
`f0_fall_terminal_*` / `f0_fall_nonterminal_*` counts, medians, and
samples on `SpokenFitReport`, with aggregates recomputed from the merged
samples. `None` falls and `None` boundary kinds are excluded from both
classes. The companion path stays excluded in v2 (`f0_fall_semitones:
None`): it records untrimmed provider durations and decodes no PCM.
It gates nothing; it reports.

Limitations, honestly: validation is synthetic-tone only (falling,
rising, and flat generated sines, plus silence and too-short inputs
returning `None`, in `tests/measurement.rs`). No real-voice validation
data exists in this repo, so this is still NOT a validated real-voice
prosody measure. Treat the medians as an exploratory proxy until they
are calibrated against real synthesized tails; unvoiced or very short
tails stay `None` rather than guessing.

## Related pages and sources

- [Dubbing Quality Decisions](dubbing-quality-decisions.md)
- [Implementation Status](implementation-status.md)
- [Working Agreements](working-agreements.md)
- [Index](index.md)
- [Subtitle translation quality measurement research, section 7](../research/subtitle-translation-quality-measurement.md)
- [Glossary](../../GLOSSARY.md)
