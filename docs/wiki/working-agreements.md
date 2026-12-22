# Working Agreements

This page records durable user preferences. On 2026-12-21, the user confirmed each agreement below.

## Grilling questions

- On 2026-12-21, the user decided that when the user triggered the grilling, grill-me, or grill-with-docs skills, agents asked frontier questions with the Question tool instead of plain chat text. Saved memory `m_ef7edcb30c30`, 2026-12-21.

## Planner, judge, and testing model

- On 2026-12-21, the user decided that planner and judge work and testing on this feature used only model `ocg/beam-contributor` via the user local 9Router endpoint `http://localhost:20128`, with quota near-unlimited, so agents tested freely. Bases with a trailing `/v1` are normalized by the app, so both forms are accepted. Saved memory `m_f2bbefb657cf`, 2026-12-21.
- On 2026-12-21, the user decided that agents never stored or echoed the API key for that endpoint.

## Generic product defaults

- On 2026-12-21, the user decided that product code stayed generic and OpenAI-compatible per the [agent guide](../../AGENTS.md): no hardcoding that endpoint or model into shipped defaults.

## EA delegation pattern

- On 2026-12-21, the user confirmed the EA delegation pattern: the main session delegated to fresh-context subagents and relayed their results.

## Related pages and sources

- [Dubbing Quality Decisions](dubbing-quality-decisions.md)
- [Translation Measurement Suite](translation-measurement-suite.md)
- [Implementation Status](implementation-status.md)
- [Index](index.md)
- [Agent guide](../../AGENTS.md)
