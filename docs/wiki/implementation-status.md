# Implementation Status

This page is a dated status record. On 2026-12-21, the user asked for this page to record the feature state and to update its claim when the delegated report arrived.

## Status as of 2026-12-21

- As of D:\Projects\video-dubber@a830b6b on branch feat/dubbing-brief-budget (2026-12-21), the research files and glossary terms were created. Sources: [dubbing and subtitle standards research](../research/dubbing-subtitle-standards.md), [existing dubbing and translation algorithms research](../research/existing-dubbing-translation-algorithms.md), [subtitle translation quality measurement research](../research/subtitle-translation-quality-measurement.md), and [Glossary](../../GLOSSARY.md).
- As of D:\Projects\video-dubber@a830b6b on branch feat/dubbing-brief-budget (2026-12-21), the integration branch `feat/dubbing-brief-budget` was created.
- On 2026-12-21, a background subagent was delegated to write `.scratch/dubbing-brief-budget/spec.md` plus tickets and to implement ticket 01, the Translation Brief. The outcome was pending report-back on 2026-12-21. The claim on this page was to be updated when the report arrived; that update was TBD on 2026-12-21.
- On 2026-12-21, this wiki was created at `docs/wiki/` with an index grouped by Decisions, Working agreements, and Implementation status.

## Status update as of 2026-12-21 - ticket 01 reported complete (supersedes pending claim above)

- On 2026-12-21, ticket 01 (Translation Brief end-to-end) was reported complete by the implementer subagent on integration branch `feat/dubbing-brief-budget` at commits `7afc171` (docs: research + glossary) and `43bf6ab` (feat: brief on desktop + companion paths, spec + tickets + tests). Sources: [Dubbing Quality: Translation Brief and Budget spec](../../.scratch/dubbing-brief-budget/spec.md), [01: Translation Brief end-to-end on both paths](../../.scratch/dubbing-brief-budget/issues/01-translation-brief.md).
- As of D:\Projects\video-dubber@43bf6ab on branch feat/dubbing-brief-budget (2026-12-21), verification reported by the implementer subagent was: 7 new tests in `tests/translation_brief.rs` passed; `cargo clippy --all-targets -- -D warnings` exit 0; full `cargo test` exit 0 with all binaries green.
- As of D:\Projects\video-dubber@43bf6ab on branch feat/dubbing-brief-budget (2026-12-21), the browser extension was untouched at that commit and had not sent a title yet, so companion briefs were generated from cues alone (empty title); wiring the extension title was a follow-up outside ticket 01 as of 2026-12-21.
- On 2026-12-21, the ticket graph after ticket 01 was reported as: 02 (build budget + repair loop) and 04 (measurement phase 1) on the frontier, both unblocked by 01; 03 blocked by 02; 05 blocked by 04; 06 blocked by 02, 03, and 05.

## Status update as of 2026-12-22 - tickets 01 to 05 merged (supersedes pending claims above)

Integration branch `feat/dubbing-brief-budget` at `eab6658` (2026-12-22) contains tickets 01 through 05. Ticket 06 is in progress in a separate worktree and is not merged at this HEAD.

| Ticket | State at `eab6658` | Evidence |
|---|---|---|
| 01 Translation Brief end-to-end | Merged | Commit `43bf6ab` |
| 04 Deterministic measurement phase 1 | Merged | Merge `5d1d03a` |
| 02 Per-utterance budget and repair loop | Merged | Merge `cfa5022`. The `src/engine.rs` conflict was resolved keeping both fit-sample recording and syllable-rate recording. |
| 05 Golden set and paired A/B harness | Merged, Arm C deferred | Merge `a90ea86`. Dataset is TED2020 (CC BY-NC-ND 4.0). The golden JSON is gitignored and rebuilt with `tools/build_golden.py`. See [Golden Set](golden-set.md). |
| 03 Spoken Text derived from Displayed Text | Merged | Merge `eab6658`, feature commit `dd3c07b` |
| 06 Critic pass and measurement suite completion | In progress in a separate worktree, not done | No merge at `eab6658` |

- At `eab6658` on branch `feat/dubbing-brief-budget` (2026-12-22), integration verification was reported as `cargo clippy --all-targets -- -D warnings` clean and `cargo test` with 154 tests passed.

## Known limitations as of 2026-12-22

- The MQM improvement verdict is `blocked_on_human_labels` pending a human rating pass. An LLM judge is a soft signal only until precision and recall reach at least 0.8 against human labels.
- The companion path does not yet record spoken-fit samples.
- Desktop derivation from a cached `.vi.srt` is acronym-only, because no brief is persisted on that path.
- Unknown mixed-case English terms remain in English spelling after derivation. Leftover logging covers brief terms and all-caps acronyms. The ticket 06 critic pass is the pending follow-up.
- The golden harness has no spoken-fit guardrail, because the harness has no TTS. Its verdict records `unavailable_no_tts_in_golden_harness`.
- The budget soft-fail flag is outcome and log only so far.

## Update rule

- When the delegated report-back arrived, this page was to receive a new dated entry naming the report date and, for any claim about code, the commit it was true at in the form used above. Until that report arrived, the ticket 01 outcome claim on this page remained TBD, as recorded on 2026-12-21.

## Related pages and sources

- [Dubbing Quality Decisions](dubbing-quality-decisions.md)
- [Translation Measurement Suite](translation-measurement-suite.md)
- [Working Agreements](working-agreements.md)
- [Index](index.md)
- [Glossary](../../GLOSSARY.md)
- [Agent guide](../../AGENTS.md)
