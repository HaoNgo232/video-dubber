# 04: Measurement phase 1 — deterministic compliance and fit checks

**What to build:** The first phase of the adopted measurement suite:
deterministic, code-computed checks over emitted output — display
compliance (reading speed, characters per line, lines per event, leakage)
and spoken fit (fit-at-natural-speed rate, speed-up usage, overflow after
cap, truncation) — reported as pass rates with percentiles, per the
hard-compliance section of the adopted suite. Display and spoken checks
are reported separately, never blended into one score.

**Blocked by:** 01 Translation Brief end-to-end on both paths

**Status:** ready-for-agent

- [ ] Display checks (reading speed incl. spaces/punctuation, chars/line, lines/event, empty/unchanged leakage) are computed per event with pass rates and p95
- [ ] Spoken-fit checks (fit-at-1.0 rate, after-silence-compression fit, speed-up factor distribution, overflow-after-cap, truncation) are computed per Utterance
- [ ] Source-inherited timing violations are flagged separately from translator-caused ones
- [ ] Results are reportable per Lesson and aggregated across Lessons, without blending display and spoken scores
- [ ] Checks run offline over existing artifacts; no model calls required
