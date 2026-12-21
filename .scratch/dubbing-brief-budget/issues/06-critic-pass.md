# 06: Critic pass and measurement suite completion

**What to build:** The remaining suite phases and the highest-ceiling
quality layer. A separate critic/adaptor pass audits only flagged output
(over-budget, dropped never-drop items, terminology or respelling defects)
with skeptical verification that defaults to no-defect, then hands back a
one-line correction hint for guided retranslation. The suite gains its
soft signals: display-only similarity deltas, calibrated LLM-judge MQM
spans, term consistency, and the full A/B/C architecture verdict
(no-brief vs brief vs brief+repair).

**Blocked by:** 02 Per-Utterance budget and repair loop; 03 Spoken Text
derived from Displayed Text; 05 Golden set and paired brief on/off MQM verdict

**Status:** ready-for-agent

- [ ] Critic audits flagged items only; unflagged compliant output is never rewritten
- [ ] Every proposed defect passes skeptical re-verification citing concrete offending text before a rewrite is spent
- [ ] Guided retranslation is bounded to one hint round-trip per flagged item
- [ ] Soft signals (similarity delta, judge MQM, term consistency) are reported with confidence intervals and never gate alone until calibrated
- [ ] The A/B/C verdict is publishable from suite output: MQM delta plus guardrails, per the adopted suite
