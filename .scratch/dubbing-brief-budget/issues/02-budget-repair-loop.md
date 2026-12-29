# 02: Per-Utterance budget and repair loop

**What to build:** Translation becomes budget-aware and self-repairing.
Each Utterance carries two code-computed budgets — a display budget
(window seconds at the Vietnamese adult reading-speed limit, respecting
per-line limits) and a spoken budget (window seconds at the measured
speak rate of the chosen voice). The translator sees its budgets; output
is checked deterministically; only failures are repaired, escalating from
minimal-edit shortening to a deeper rewrite that must still honour the
brief's never-drop list. Speed-up of audio remains a last resort, after
repair attempts, not the first resort.

**Blocked by:** 01 Translation Brief end-to-end on both paths

**Status:** ready-for-agent

- [ ] Each translated Utterance is checked against its display and spoken budgets before synthesis
- [ ] Over-budget output is repaired only (compliant output is never rewritten) with a bounded escalation ladder ending before audio speed-up
- [ ] Repairs preserve the brief's never-drop items (negations, numbers, names, steps)
- [ ] Borderline over-budget lines within the agreed margin keep their faithful wording (fidelity outranks strict fit)
- [ ] Repair rounds and outcomes are observable in logs/metrics so the measurement tickets can score them
- [ ] Both desktop and companion paths share the budget/repair seam
