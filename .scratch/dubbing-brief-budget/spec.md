# Dubbing Quality: Translation Brief and Budget

Status: ready-for-agent

## Problem Statement

As a learner watching a foreign-language Lesson with Vietnamese Voice-Over
Narration and a Translated Subtitle, I hear and read a translation that was
produced cue-by-cue with no whole-Lesson orientation. Recurring terms,
names, and register are re-decided in every batch, so the same term can be
rendered several ways, a foreign term can be displayed acceptably but
spoken unpronounceably, and nothing in the translation step knows the tone
or subject of the Lesson. Listen-comprehension suffers first: the spoken
line is what I actually follow, and it is also the line over-length
handling later compresses by speed alone.

## Solution

Once per Lesson, before any cue is translated, the translator seam writes
a Translation Brief from the Lesson title and a large opening run of
source segments. The brief is a prose style prompt (subject, tone,
register, speakers) plus a terminology table — one row per recurring term
giving its displayed form and its spoken respelling — plus a never-drop
list (negations, numbers, names, and steps that no later condensation may
remove). Every translation batch for that Lesson is then made under the
brief. If brief generation fails for any reason, translation silently
falls back to today's static prompt: a missing brief must never block a
Lesson.

The product standard is Voice-Over Narration, not lip-sync dubbing: spoken
lines fit alongside the source speech, timed but not matched to mouth
movements. Displayed Text is the canonical translation and preserves
meaning in full; displayed characters-per-second is a soft signal, not a
reason to cut meaning. Spoken Text is derived from Displayed Text —
respelling foreign terms is always allowed, condensing the wording is
allowed only when an Utterance overflows its Allowed Window after repair
attempts. That derivation-and-repair policy is designed in this batch but
implemented in later tickets; this batch's first slice delivers only the
brief.

Both product paths share the brief seam: the Desktop Lesson pipeline and
the YouTube Companion server path. Each generates its brief once for its
Lesson or session, from its title (when available) and opening segments,
injects it into every translation request of that run, and falls back
silently on failure.

Quality is eventually proven, not asserted: the measurement suite adopted
from the subtitle-translation-quality-measurement research (hard display
compliance, spoken fit, glossary adherence, human MQM on a frozen golden
set, paired brief-on/brief-off verdict) lands in phases in later tickets.

## User Stories

1. As a learner, I want recurring terms rendered the same way throughout a
   Lesson, so that I learn one Vietnamese rendering per term instead of
   re-learning renamed concepts.
2. As a learner, I want foreign terms in the spoken line respelled the same
   way every time, so that the voice pronounces a name identically at
   every mention.
3. As a learner, I want the displayed form of a term kept in its original
   spelling on screen, so that I can still recognise the term in the
   source material.
4. As a learner, I want the translation to match the Lesson's tone and
   register from the first batch, so that formal instruction does not
   drift into casual phrasing mid-Lesson.
5. As a learner, I want names, numbers, negations, and steps never dropped
   when a line is later shortened, so that condensed speech stays true.
6. As a learner, I want a failed brief generation to be invisible, so that
   my Lesson still translates exactly as it did before briefs existed.
7. As a desktop user, I want the brief generated once per Lesson, so that
   a long Lesson pays one extra model call, not one per batch.
8. As a YouTube Companion user, I want the same brief behaviour in the
   server path, so that watching in the browser gets the same consistency
   as the desktop pipeline.
9. As a learner, I want listen-comprehension prioritised over displayed
   reading-speed limits, so that soft display signals never cut meaning
   from the line I hear.
10. As an operator, I want the brief inspectable per Lesson, so that a
    consistently wrong translation can be traced to a wrong brief instead
    of guessed at.
11. As an operator, I want later budget-and-repair work to reuse the
    brief's terminology table and never-drop list, so that condensation
    decisions and brief decisions cannot diverge.
12. As an operator, I want quality claims about the brief gated on paired
    measurement (brief on vs off, same inputs), so that I never ship on a
    single-arm score.

## Implementation Decisions

- The Translation Brief is generated once per Lesson (desktop) or session
  (companion) from the title plus a large opening run of source segments,
  through the existing LLM translator seam. No new provider seam, and no
  hardcoded vendor URL, port, or model anywhere in product code: the
  configured OpenAI-compatible endpoint and chat model are reused as-is.
- The brief is prose, not a rigid schema: a style prompt section, a
  terminology table with displayed form and spoken respelling per term,
  and a never-drop list. It is injected into the translator prompt of
  every batch of the run so terminology is decided once and applied
  consistently.
- Brief generation failure (endpoint error, empty or unusable brief) falls
  back silently to the current static prompt. Translation behaviour with
  no brief is byte-for-byte today's behaviour.
- Displayed Text remains canonical: the brief orients translation, it does
  not license cutting meaning to meet a display soft signal.
- Spoken Text respelling uses the brief's per-term spoken form; the
  translator's freedom to produce it is unchanged in this slice.
- Condensation-on-overflow and the budget-plus-repair loop are designed
  alongside the brief but land in later tickets. This slice changes no
  speed, truncation, or segmentation behaviour.
- Both paths share one seam: the desktop engine generates the brief once
  before its batch loop; the companion server generates it once before
  its batch loop for a dub request. Neither path needs a new interface
  for callers of translation.
- Testing is at the highest existing seam: fake translators at the
  translator seam record what prompt context they were given, and the
  model-facing prompt builder is tested for brief presence/absence. No
  test asserts internal prompt wording beyond the brief block itself.

## Testing Decisions

- Good tests assert observable behaviour at the translator seam: a run
  with a brief asks the translator for a brief exactly once, hands every
  batch the same brief, and a failing brief generator leaves translation
  output identical to the no-brief path.
- The HTTP translator's prompt construction is tested for: brief present
  (style, terminology, never-drop sections reach the prompt) and brief
  absent (today's prompt unchanged).
- Both call paths are covered: a desktop Lesson translation run and a
  companion dub-batch request each generate one brief and translate under
  it; each falls back silently when brief generation fails.
- Prior art: existing fake-translator tests at the same seam in the engine
  and companion test suites, and existing prompt-shape regression tests
  for the translator adapter.

## Out of Scope

- Budget-plus-repair loop: per-Utterance spoken/display budgets, minimal-
  edit repair escalation, and overflow-triggered condensation of Spoken
  Text.
- Display re-segmentation of the Translated Subtitle.
- Any change to speed-up (atempo) or truncation policy.
- The full measurement suite in this slice; it lands in phases (deterministic
  checks, then golden-set MQM) via later tickets.
- Lip-sync adaptation of any kind; the standard is Voice-Over Narration.
- Persisting or displaying the brief in the UI; inspectability is a later
  concern unless the brief itself proves un-debuggable without it.
- Hardcoding any single vendor endpoint, port, or model as a default.

## Further Notes

- Research basis: shipped two-pass brief systems (context brief +
  terminology guide) validate the shape; none of them solve timing fit,
  which is why the budget loop is the next ticket, not an afterthought.
- The brief is the planner half of a planner/translator split: the
  translator still owns per-cue wording, the brief owns whole-Lesson
  consistency (tone, recurring renderings, never-drop items).
- A wrong brief produces consistently wrong output; the measurement
  tickets stage-tag errors (planner vs translator) so this failure mode
  is attributable when it happens.
