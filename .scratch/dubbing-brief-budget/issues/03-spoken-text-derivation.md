# 03: Spoken Text derived from Displayed Text

**What to build:** The derivation policy made explicit and enforced.
Displayed Text is canonical and preserves meaning in full. Spoken Text is
derived from it: foreign terms are always respelled for speech (using the
brief's per-term spoken form when one exists), and the wording is
condensed only when the Utterance still overflows its Allowed Window
after the repair loop has run. Displayed characters-per-second stays a
soft signal and never, by itself, cuts meaning from either variant.

**Blocked by:** 02 Per-Utterance budget and repair loop (condensation is
gated on "after repair attempts", which only exist once 02 lands)
**Also uses:** 01 Translation Brief terminology table

**Status:** ready-for-agent

- [ ] Spoken Text always carries respelled foreign terms, sourced from the brief terminology table where available
- [ ] Condensation of Spoken Text happens only on overflow after repair; no other path shortens the spoken wording
- [ ] Displayed Text is never shortened to satisfy a display soft signal
- [ ] A term left in English spelling in Spoken Text is caught deterministically (or repaired) rather than voiced raw
- [ ] Both desktop and companion paths apply the same derivation policy
