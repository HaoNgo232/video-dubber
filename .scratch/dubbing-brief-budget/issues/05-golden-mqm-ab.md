# 05: Golden set and paired brief on/off MQM verdict

**What to build:** A frozen golden set of cues (stratified: fast speech,
must-condense lines, terms/numbers/names, register/humour, repetitions,
impossible-window edges) with must-keep lists and one literal display
reference, plus the paired experiment the architecture claim rests on:
same inputs, translator, and voice; arm A no brief, arm B frozen brief.
Human MQM scoring (major/minor, stage-tagged planner/translator) decides,
with paired bootstrap confidence intervals and non-regression guardrails
from ticket 04. A 100-cue smoke run may gate nothing but gross breakage.

**Blocked by:** 04 Measurement phase 1 — deterministic compliance and fit checks

**Status:** ready-for-agent

- [ ] Golden set frozen and split dev/regression before any tuning
- [ ] Brief coverage/correctness and glossary adherence are measured on the frozen briefs
- [ ] MQM majors/100 cues reported per arm with paired bootstrap CI; improvement claimed only if the interval excludes zero and guardrails do not regress
- [ ] Every major carries a stage tag (planner/translator/condense/TTS-fit/source)
- [ ] Judge-based scoring, if used, is calibrated against the human labels before it may gate anything
