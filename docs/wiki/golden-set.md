# Golden Set (ticket 05)

Frozen English→Vietnamese cue set for the paired brief on/off experiment.
Builder: `tools/build_golden.py`. Harness: `src/golden.rs`, CLI flags
`--cli --golden <file> [--golden-split dev|regression|all] [--golden-limit N]
[--mqm-labels <file>] [--judge-labels <file>]`.

## Source and license

- Dataset: TED2020 v1 raw XML from OPUS
  (`https://object.pouta.csc.fi/OPUS-TED2020/v1/raw/en.zip` and `vi.zip`),
  grouped by talk and aligned by segment id.
- License: TED talks carry the original sources' license (CC BY-NC-ND 4.0
  for TED2020). The golden JSON is therefore **not committed to git**.
  Rebuild it locally (internal, non-commercial measurement use):

```bash
python tools/build_golden.py --out golden.json
# optional: --cache <dir> --seed 42 --total 300
```

The builder downloads the zips if missing and is deterministic: same seed
and same source zips produce a byte-identical file (verified by SHA-256).

## Frozen set shape

- 300 cues (210 dev / 90 regression), split by whole talk before any tuning.
- Strata in both splits: `fast_speech`, `must_condense`,
  `terms_numbers_names`, `register_humour`, `repetitions`,
  `impossible_window`, plus `general` filler.
- Lessons are contiguous 10-cue excerpts of a talk, so brief generation
  sees a genuine opening run. Each cue carries: source text, one literal
  Vietnamese display reference, neighbour context, a must-keep list
  (numbers, acronyms, names extracted from the source), and timings.
- TED2020 ships no timings. Windows are synthesized deterministically from
  source length and stratum (e.g. natural ≈15 CPS, fast ≈22 CPS,
  impossible ≈45 CPS), then laid out sequentially per lesson. Display-CPS
  strata are reproducible by construction, not measured from video.

## Paired experiment and verdict rules

- Arm A: no brief. Arm B: one frozen brief per lesson (generated once,
  hashed with SHA-256 in the report, handed only to arm B).
- Deterministic, no human needed: display report (ticket 04), must-keep
  hit rate, glossary adherence against the frozen briefs.
- Human MQM (major/minor/critical, stage-tagged
  planner/translator/condense/tts_fit/source) decides the claim: paired
  bootstrap 95% CI on majors/100 cues must exclude zero **and** ticket-04
  display guardrails must not regress. Without human labels the verdict is
  `blocked_on_human_labels` — that step is not fabricated.
- An LLM judge may be supplied as labels JSON, but it is a soft signal
  only until calibrated against human majors (precision/recall ≥ 0.8 to
  gate). Same-family judge bias is assumed until calibration proves
  otherwise.
- Arm C (brief + repair) was deferred by ticket 05 and implemented in
  ticket 06: it runs the briefed arm B output through the same
  deterministic budgets and spoken-overflow repair as the product path,
  offline and without TTS. The report carries `arm_c` next to `arm_a` /
  `arm_b`, human MQM majors/criticals/CI for C vs A and C vs B, plus
  `brief_improvement_claimed` / `repair_improvement_claimed` /
  `architecture_improvement_claimed` booleans (the primary `verdict`
  field keeps the ticket-05 B-vs-A meaning; without human labels every
  claim stays false and the verdict stays blocked).
- Soft signals with paired CIs, reported but never gating on their own:
  chrF-style displayed similarity to the reference translation
  (`similarity`) and brief-term rendering consistency across occurrences
  within a lesson (`term_consistency`), each for all three arms.
- Spoken fit is not scored by this harness (no TTS in the golden path);
  the verdict records `unavailable_no_tts_in_golden_harness`. Since
  ticket 06 the companion path does record spoken-fit samples per
  synthesized cue in `DubBatchResponse.spoken_fit`.
- A run of ≤100 cues is a smoke run: it may gate only gross breakage
  (`smoke_gross_breakage`), never a quality claim.
- Frozen candidate texts (ticket 07): every golden run JSON carries an
  additive `per_cue_texts: [{cue_id, a, b, c}]` array — the Displayed Texts
  as measured, in selected-cue order — feeding the human MQM rating packet.
  `--golden-texts <file>` replays measurement and the MQM verdict over those
  frozen texts with zero translator calls (bare list, or a
  `{per_cue_texts: [...]}` wrapper). A selected cue missing from the file is
  a hard error naming the missing cues, never a silent regeneration. Frozen
  runs skip brief generation: lessons report `brief_generated: false` and
  the glossary/term-consistency signals come back empty.
- Listen-first cue integrity (ticket 08, 2026-12-22): every arm report
  carries additive `integrity` (terminal/open/cut counts and rates,
  `cut_cue_ids`, per-cue boundary rules, sentence-group closure), measured
  per lesson then merged. Frozen runs produce the same fields with zero
  translator calls. Definitions, rules, and the prosody limitation live in
  [Translation Measurement Suite](translation-measurement-suite.md),
  ticket 08 section.
