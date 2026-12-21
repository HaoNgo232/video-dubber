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

## Status update as of 2026-12-22 - ticket 06 implemented on its ticket branch

- On 2026-12-22, ticket 06 (critic pass and measurement suite completion) was implemented on branch `ticket/06-critic-pass` at commit `6994322`, based on integration tip `eab6658`. Not merged into `feat/dubbing-brief-budget` as of 2026-12-22; a merger integrates it later. Source: [06: Critic pass and measurement suite completion](../../.scratch/dubbing-brief-budget/issues/06-critic-pass.md).
- As of `6994322` on branch `ticket/06-critic-pass` (2026-12-22): the critic/adaptor pass audits only deterministically flagged utterances (over-budget, dropped never-drop items, terminology, respelling including unknown mixed-case English terms left raw), skeptical re-verification requires a flagged category plus quoted offending text, and guided retranslation is bounded to one hint round-trip per flagged item. Golden now runs arm C (brief + repair) with similarity and term-consistency soft signals (paired CIs, never gating alone) and a publishable A/B/C verdict that stays blocked without human MQM labels. Soft-fail cues are recorded in desktop measurement sidecars/aggregates and companion responses, and the companion path records spoken-fit samples. Human MQM labels still do not exist as of 2026-12-22, so no quality claim is published from soft signals.
- Verification at `6994322` (2026-12-22): `cargo clippy --all-targets -- -D warnings` exit 0; `cargo test` green except the known `cubic_red_regression` flake (`transcribe_url_rejects_non_youtube_url` failed once under full-suite load, passed on single-test rerun); extension `npm run typecheck`, `npm test` (46 passed), and `npm run build` all exit 0.

## Update rule

- When the delegated report-back arrived, this page was to receive a new dated entry naming the report date and, for any claim about code, the commit it was true at in the form used above. Until that report arrived, the ticket 01 outcome claim on this page remained TBD, as recorded on 2026-12-21.

## Related pages and sources

- [Dubbing Quality Decisions](dubbing-quality-decisions.md)
- [Translation Measurement Suite](translation-measurement-suite.md)
- [Working Agreements](working-agreements.md)
- [Index](index.md)
- [Glossary](../../GLOSSARY.md)
- [Agent guide](../../AGENTS.md)
