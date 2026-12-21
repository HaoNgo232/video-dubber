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

## Related pages and sources

- [Dubbing Quality Decisions](dubbing-quality-decisions.md)
- [Implementation Status](implementation-status.md)
- [Working Agreements](working-agreements.md)
- [Index](index.md)
- [Subtitle translation quality measurement research, section 7](../research/subtitle-translation-quality-measurement.md)
- [Glossary](../../GLOSSARY.md)
