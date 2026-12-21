# Existing Algorithms for Constrained Subtitle/Dubbing Translation and Two-Pass LLM Translation — Research Notes

Purpose: find existing applications, open-source projects, papers, and platform pipelines that already implement good algorithms for (a) constrained subtitle/dubbing translation — fitting a line into a time window / characters-per-second (CPS) budget, condensing, merging/splitting cues, isochrony fitting — and (b) two-pass LLM translation where a first pass reads the whole transcript/video and produces a style/terminology brief or draft that a second model translates under, or self-refinement loops. Each approach is tied to a primary source (official product docs, repo README/source, or a paper). Marketing claims are labelled as such and separated from documented mechanisms.

Sources accessed 2026-12-21. Companion file: `docs/research/dubbing-subtitle-standards.md` (broadcaster timing/display standards; not repeated here except where they define budgets).

## 0. Short answer

- **The two-pass brief idea already exists in shipped products and open source**, in three independent implementations: Closed Caption Creator context brief (vendor documentation), Subtitle Edit Generate-with-AI synopsis + glossary (open-source product docs), and agent mode of MIT-licensed `chatgpt-subtitle-translator` (repo README: Overview to Planning to Translation). None of these briefs makes per-utterance drop/merge/split decisions against a time budget — briefs carry tone, speakers, terminology. See 3.1-3.3.
- **Timing fit is solved elsewhere by a different pattern**: compute exact per-block/per-utterance length budget in deterministic code, generate, measure, iteratively repair only failures by stepping to shorter length class or minimal-edit rewrite. Best-documented: AppTek IWSLT 2025 (length-token stepping with per-line budgets), HW-TSC IWSLT 2026 (two-stage LLM compression), Laniqo WMT 2026 (candidate pool + Pareto reranking + fusion, compress only if over 30% over CPS cap), EMNLP 2025 Duration-based Translation (budget in predicted phonemes from source duration x TTS speaking rate). See 2.1, 2.4-2.6.
- **Self-refinement loops exist as designed pattern**: PeloTranslate (WMT 2026) separates translator/critic, audits with eight subtitle-specific checks, re-verifies every flag with skeptical second call defaulting to no-defect, then one-sentence correction hint back for guided retranslation. Human workflow it mirrors (literal translator then dialogue adaptor) documented at scale in Dubbing in Practice (TACL 2023), which also warns character-count isometry is poor proxy for timing fit. See 2.5, 4.1.
- **No system found** has planner pass decide per utterance drop/merge/split against its time window as part of brief. AppTek paper names gap: sentence-by-sentence condensation hits limit because whole sentences might have to be left out or multiple sentences condensed into single one [AppTek IWSLT 2025, 4.2].

## 1. Video Dubber baseline (what stolen ideas must plug into)

From current code:

- Translation prompt (`src/adapters.rs`, `translate_batch`) receives only `id` + `text` per cue, batches of 30 (`src/engine.rs`, `translate_lesson`). **No duration, CPS, or budget reaches translator.**
- Utterances for TTS merged *after* translation (`merge_short_entries_for_tts`: previous duration under 2000 ms, gap at most 1000 ms, combined at most 12000 ms).
- Timing fit at synthesis by speed only: `atempo`/`compress_internal_silence` against Allowed Window, capped max speed (default 1.5).
- Translated `.vi.srt` preserves source cue timestamps exactly.

Gaps: (1) segmentation after translation instead of before; (2) translator never sees budget; (3) over-length fixed by time-stretching audio, never rewording; (4) no whole-lesson consistency pass (`tts_text` phonetic respelling decided per batch, prompt-only).


## 2. Family A — Constrained generation and length budgeting

### 2.1 AppTek (IWSLT 2025): per-line space budgets + iterative length-token stepping

- **Source/evidence**: peer-reviewed system paper, AppTek Automatic Speech Translation (IWSLT 2025), https://aclanthology.org/2025.iwslt-1.21.pdf — high (compliance + BLEU/BLEURT/SubER, 3 tasks).
- **Mechanism**:
  1. Template segmentation first; available space expressed as **list of per-line character counts**, not one total: normally 2 lines x 42 chars, truncated per block by duration x CPS limit. Fig.2: 84-char budget (2x42) can still overflow at 74 chars because breaks only at word boundaries.
  2. Length-token MT: trained with prefix tokens for length classes (target/source char-ratio bins, quantile boundaries; 5 bins EN-DE, 7 EN-AR).
  3. Iterative stepping: pass1 unconstrained (model predicts own token); pass2 forces token implied by available/source chars; each iteration **next shorter length class**, stop when fits per-line space or shortest reached. Replaces older Length ROVER multi-pass (Wilken & Matusov 2022) with fewer passes.
  4. Segmentation lookahead pruning: partial hypotheses whose remaining words cannot fit remaining blocks/lines pruned.
  5. Duration relaxation: before translation extend block ends into following gap until target CPS met (17 CPS used, stricter than 21 eval cap); repeat after at 21 CPS (affects under 1% blocks).
- **Results** (2025 dev): CPL 100% all tasks; CPS 93.0% ITV DE, 92.1% Bloomberg DE, 99.8% Bloomberg AR vs unconstrained 80.8/76.9/99.6 — more compliant than human refs (88.6/78.4/97.4). BLEU/BLEURT slight drop; SubER improves. Remaining violations mostly short fast sentences, no removable words.
- **License/reuse**: proprietary system; paper open ACL Anthology. Algorithm imitable; no code.
- **Steal**: (a) budget as per-line/per-utterance list in code, never one total in prompt; (b) unconstrained then step-down-one-notch, stop-when-fits bounds cost; (c) relax window into following silence *before* budgeting (Allowed Window idea moved to text stage); (d) stated limitation = opening for planner drop/merge decisions.

### 2.2 Amazon automatic-dubbing line (2019-2023): length tokens, isometry, prosodic alignment

- **Sources/evidence**: Lakew et al. 2019 Controlling Output Length; Federico et al. IWSLT 2020 https://aclanthology.org/2020.iwslt-1.31.pdf; Lakew et al. ICASSP 2022 Isometric MT https://arxiv.org/abs/2112.08682; Tam et al. INTERSPEECH 2022 Isochrony-Aware NMT; Pal et al. INTERSPEECH 2023 target factors. High (peer-reviewed, human evals).
- **Mechanism**: pairs classified by target/source char ratio short under 0.95, normal 0.95-1.05, long over 1.05; length token prepended training, forced at inference; dubbing target typically plus/minus 10% source chars (isometric). Federico pipeline adds prosodic alignment (align translation pauses to source segments) + TTS duration fine-tuning. Isochrony-aware variants transfer source pause structure. Lakew 2022 self-training replaces N-best (N=50)+reranking, one decode, beats reranking on 4 pairs auto+manual.
- **License/reuse**: IWSLT 2022 isometric repo (dataset/recipes/eval) CC-BY-4.0 https://github.com/amazon-science/isometric-slt ; production proprietary. Fine-tuning out of scope for LLM pipeline; step-down idea maps to 2.1.
- **Steal**: pause structure first-class — planner marks internal pauses, translator places corresponding breaks; treat plus/minus 10% chars as fallback proxy only (see 4.1), budget from measured TTS rate (2.3).

### 2.3 EMNLP 2025 Duration-based Translation (DT): budget in predicted phonemes

- **Source/evidence**: End-to-End Multilingual Automatic Dubbing via Duration-based Translation with LLMs (EMNLP 2025 demo) https://aclanthology.org/2025.emnlp-demos.37.pdf — medium-high (COMET + speech overlap, EN/ES/KO).
- **Mechanism**: predicted phoneme count = source duration x typical TTS phonemes/sec (example: 2s x 10 phonemes/s = 20). LLM draft, count phonemes, **iteratively shorten or lengthen** (remove phrases / add modifiers) until close. Multiple candidates parallel; select balancing meaning vs count. AlignPauses inserts source pauses. Up to ~24% relative speech-overlap gain, competitive COMET (EN-ES 0.899/0.865 vs GPT-4o 0.774/0.729).
- **License/reuse**: academic, no code identified; prompt-level, imitable.
- **Steal**: most directly applicable unit. Vietnamese syllable-timed; Video Dubber already synthesizes all utterances, so voice syllables/sec (or chars/sec) **measurable from own TTS output**: syllable_budget = window_seconds x measured_rate. Replaces plus/minus 10% proxy and guessed CPS for audio fit (17 CPS Netflix VN still governs displayed .vi.srt). Lengthen direction matters: too-short leaves dead air.


### 2.4 HW-TSC (IWSLT 2026): two-stage LLM compression after translation

- **Source/evidence**: HW-TSC IWSLT 2026 subtitling submission https://aclanthology.org/2026.iwslt-1.10.pdf — medium-high (full prompts printed; EN-ZH news, caps at most 32 chars / 9 CPS are task-specific, not constants).
- **Mechanism**: ASR (VAD/sliding-window/forced alignment) to Qwen3 translation, then **compression stage rewrites only non-compliant segments** (detected by timestamps + duration/CPS/CPL): Stage1 greedy simplification temp 0, deterministic, may only remove redundant auxiliaries/conjunctions, preserve semantics/structure. Stage2 deep compression temp 0.3 only if still non-compliant. Both stages see original English + draft; hard rules: keep proper nouns, never omit core nouns, accuracy first.
- **License/reuse**: competition paper; no code; prompt pattern imitable.
- **Steal**: escalation ladder — minimal-edit repair temp0 first, deep rewrite only on continued failure. Cheaper/safer than always be-concise. Pairs with existing retry plumbing: repair only budget failures, prompt = source + draft + budget + never-drop list.

### 2.5 WMT 2026 systems: candidates, Pareto, translator-critic

Task: https://www2.statmt.org/wmt26/video-subtitle-translation.html ; findings https://aclanthology.org/2026.wmt-main.58.pdf (EN/TH/ID/MS/zh-TW from zh, under 20B open models). Findings conclusion: stronger results *associated* with contextual prompting, diverse candidates, constrained selection, translator-critic specialization, terminology control, deterministic validation — explicitly **not** controlled ablation evidence.

**(a) Laniqo — Pareto candidate fusion** https://aclanthology.org/2026.wmt-main.204.pdf
Per cue multiple candidates, 4 prompt variants hedged sampling (avg ~13 survive pruning); prune wrong-language/worst CPS-CPL; Pareto non-dominated set over xCOMET-XL-QE, MetricX-24-XL-QE, CPS/CPL compliance (avg 1.9/cue); LLM fusion selects/rewrites/merges on **windows of 12 cues + previous window last 3 fused as read-only context**, preserve timecodes. Fallback best compliant; compression only if still over CPS cap by over 30%; over-long lines split at punctuation or word boundary nearest midpoint. Results 91-100% CPS, 100% CPL vs 69-98% greedy; ranked 2nd (78.265).
Steal: candidates at different length targets + Pareto frontier (no magic weight); over-30% trigger avoids repair cost/meaning loss on borderline; fusion windows pattern for utterance batches. Cost warning: restrict multi-candidate to first-pass failures.

**(b) PeloTranslate — translator-critic skeptical verification** https://aclanthology.org/2026.wmt-main.208.pdf
7B translator up to 3 candidates (temp 0.7/0.95/1.0; 43.97% cues single distinct); 12B quantized instruction model selects/edits, audits vs **8 checks, one call each** (meaning, pronoun gender, context leak, honorific/register, mood, direction/agent, person attribution, no invented name). Every flag passes **second skeptical verification defaulting no-defect, confirms only with concrete offending text**; confirmed error = one short hint each, guided retranslation (2 candidates, consolidated, rechecked once). Deterministic finish: whole-file name consistency, line wrap soft 42/hard 84, SRT original indices/timestamps. 3rd/8 EN 74.705 (0.55 behind 2nd). Ablations: contextual prompting only gain established (paired sign test); instruction model better critic (fewer false alarms); separate roles because single-model self-refinement underperforms.
Steal: audit taxonomy + skeptical reverify portable as checklist adaptor pass; add checks over-budget, negation/number/name dropped. Guard: broad style instructions caused unnecessary rewriting — audit defects only.

**(c) ReopenAI — full-video context + anonymous selection** https://aclanthology.org/2026.wmt-main.207.pdf
Both models get **complete source sequence** (titles prepended) as background-only context every cue request, translate current cue only; identical prefix enables vLLM prefix caching. 4 candidates (2 models x 2 seeds) anonymized; selector picks in two opposite orders, accept only if both agree else fixed candidate. 1st overall/every direction 89.357. Ablation 122 cues: full context +4.1 to +18.0 points all targets. System-level, limited component isolation.
Steal: whole transcript read-only background simpler than brief for lesson lengths; reversed-order agreement guards position bias; guard context leakage (Pelo).

### 2.6 Prompt-only length control weak; multi-output selection fix

- **Source**: Prompting LLMs: Length Control for Isometric MT (IWSLT 2025) https://aclanthology.org/2025.iwslt-1.11.pdf arXiv:2506.04855 — high for negative claim (8 open LLMs, prompt/demo matrix).
- Findings: within plus/minus 10% instruction barely moves length; isometric demos often ignored; shorten reliably only with extreme Tiny/Short demos matching instruction wording; 5 to 20 shots marginal; **multiple outputs notably improve tradeoff** (final: keep compliant only, select COMETKiwi).
- **Steal**: do not rely on be-under-X prompt sentence. Either worked condensed examples per budget class, or k candidates + deterministic selection (compliance first, judge second) = Laniqo/ReopenAI pattern, no prompt tuning.

### 2.7 Cross-lingual sentence compression (trained) — supporting

Cross-Lingual Sentence Compression for Length-Constrained Subtitles (COLING 2025) https://aclanthology.org/2025.coling-main.429.pdf — trains on compression-ratio-organized corpora. Validates length-class conditioning; needs training data, not prompt-pipeline applicable beyond 2.1-2.2 concept.


## 3. Family B — Two-pass brief/planner systems (user idea)

### 3.1 Closed Caption Creator — automatically generated context brief (shipped commercial)

- **Source/evidence**: vendor feature documentation https://www.closedcaptioncreator.com/blog/articles/prompt-based-translation-subtitles.html — medium (vendor own feature, mechanism specific, no public eval).
- **Mechanism documented**:
  1. Context brief pass: Anthropic/OpenAI/Gemini only — system **reads entire transcript before translating any of it**, writes brief (content, tone, main speakers, recurring name/phrase renderings). Each section translated with brief + few neighbouring lines. Consequence stated: recurring rendering decided once in brief, applied consistently, vs re-decided per cue.
  2. Terminology guide (KNP): stored term base approved renderings + per-term notes, separate layer. Stacking: guide terms, term notes, job instructions, source.
  3. Provider asymmetry explicit: only those 3 LLM providers full two-pass. DeepL guide + up to 10 short instructions, **no document-level reading**. Amazon/Azure/Google/Lara: no brief fields.
  4. Vendor limits: wrong transcript = consistently wrong brief (fix source before); brief does not control CPS/timing — re-break/reformat on import handles it.
- **License/reuse**: proprietary SaaS; idea only.
- **Steal**: user idea shipped, usable brief schema (content/tone/speakers/term renderings) + guide-vs-brief layering. Copy cautions: persist/log brief inspectable; do not expect brief to solve timing — pair with Family A.

### 3.2 Subtitle Edit (OSS) — AI synopsis, glossary import, budgeted context, re-breaking

- **Sources/evidence**: official docs https://subtitleedit.github.io/subtitleedit/features/auto-translate-advanced.html and https://github.com/SubtitleEdit/subtitleedit/blob/main/docs/features/auto-translate.md ; CPS code CpsHelper.cs / NetflixCheckMaxCps.cs — high (docs match shipped code).
- **Mechanism**:
  - Synopsis optional (genre/setting/tone) every request; **Generate with AI drafts it with names/terms from whole subtitle** (local llama.cpp advanced model, else provider server). Planner-lite: generated once, user-editable, reused all batches.
  - Glossary source=translation lines; import TXT/TSV/CSV and **TBX from memoQ/Trados MultiTerm/Smartcat**; multilingual lists select columns by active languages.
  - Context: previous 12 translated + following 3 source default, or whole-subtitle-as-context nearest-first within char budget. Batch 10 default; **invalid reply retry then automatic halving**.
  - Layout repair after: over max-lines/line-length un-broken and re-broken target rules; speaker-per-line lost lines re-asked individually.
  - CPS tooling: configurable max/optimal CPS profiles shared; Netflix QC flags over-CPS with same calculator used to fix; CpsHelper rounding-up duration rules specified.
- **License/reuse**: mixed/confusing — app GPL-3.0 (project page, LICENSE.txt), libse BSD, GitHub repo currently MIT LICENSE file (2026). **Check exact repo/file before copying code**; design imitable.
- **Steal**: Generate-then-edit synopsis UX cheapest shipped brief; halve-on-invalid; deterministic re-break after translation not pleading model; nearest-first context budgeting.

### 3.3 Cerlancism chatgpt-subtitle-translator agent mode (MIT) — Overview, Planning, Translation

- **Source/evidence**: repo README Agent Mode https://github.com/Cerlancism/chatgpt-subtitle-translator — high mechanism (shipped CLI flags documented; MIT verified).
- **Mechanism**: passes before translating:
  1. Overview: samples file to content overview (identity/duration/genre-tone/characters), detects source language.
  2. Planning: token-bounded windows, each window batch summary (characters/locations/events/tone), consolidated to **refined translation instruction** (brief). Flags --no-refine (use original instruction), --no-fitting (skip token-range fitting), --context-summary (inject brief bypass planning).
  3. Translation: enriched instruction; after first batch sample checked target language before proceeding.
  - Timestamp structured mode: entries carry batch-relative offset/length ms, **model may merge adjacent entries**; retry only when output time-span boundaries mismatch, not line count. Only mode allowing merge/split.
- **License/reuse**: MIT (Chen Yu) code/prompts reusable with notice. Reference implementation of user architecture minus budget decisions.
- **Steal**: exact two-pass shape (sample, windowed summaries, consolidated brief, translate); fallback to original instruction if refinement disabled/fails; first-batch language check; merge contract = model may merge but validate output spans tile input spans.


### 3.4 llm-subs (GPL-3.0-or-later) — analyze, translate-with-memory, review, tighten

- **Source/evidence**: repo README authoritative https://github.com/azratul/llm-subs — medium (single-author community CLI; efficiency figure author-measured).
- **Mechanism**:
  - analyze builds per-series memory whole episode: memory.json (characters name/gender/style/relationships), glossary.json fixed terms, style_guide.json (locale/honorifics/tone/formality), conflicts.json (never silently overwrite discrete decisions). Source fingerprint stored; changed file vs stale memory warns.
  - translate injects memory **per block relevance-filtered** (only terms/chars block mentions; identity mappings dropped) author reports ~94% rules-payload cut real run; raw file never sent, only [ID] Speaker: text; checkpoint hash target+rules+lines+context re-translates only affected blocks.
  - review re-reads source+translation, applies only high-confidence fixes (gender/glossary/names), diff preview default.
  - tighten defaults 42 chars/line, 2 lines, **18 CPS**; over-limit LLM compaction **bounded by duration x CPS**; replies must map every ID non-empty string else rejected.
  - Overlaps merged by timeline split at every cue boundary stacking texts; analyze caps 4000 lines notice.
- **License/reuse**: GPL-3.0-or-later — code copy triggers copyleft; reimplement design free. Own non-goal: no golden-corpus benchmark; quality = review/tighten + human.
- **Steal**: relevance-filtered injection scales lesson glossary; fingerprint staleness warning; tighten strict reply validation copy even Rust; conflicts file parks planner uncertainties for user.

### 3.5 WMT26 glossary/brief variants — brief scoped to terminology

- rupiah https://aclanthology.org/2026.wmt-main.206.pdf : one LLM pass whole episode builds **episode glossary** (translator already has preferred rendering before generating), seeded synopsis metadata; relevant entries per cue + synopsis/preceding/history. After CometKiwi selection deterministic **lexical-recovery** replaces glossary term still verbatim — limited safeguard, misses paraphrases, can awkward morphology (authors state).
- QwenSub-MT https://aclanthology.org/2026.wmt-main.202.pdf : synopsis+metadata compressed context record (domain/setting/tone/characters/terminology); **dynamic glossary updated after each block**, later checked; revision stage, duration-aware length control, line-break opt, deterministic SRT validation. Caution: placed 6th 58.459 despite framework; authors conclude candidate diversity + independent QE still needed — brief alone insufficient.
- **Steal**: glossary-as-brief highest value-density slice for lessons (recurring UI/technical terms). Video Dubber glossary needs two renderings/term — on-screen form for .vi.srt and phonetic VN respelling for tts_text (none of these have); lexical recovery inverted: English term left in tts_text replaced approved respelling, deterministic fix real failure.

### 3.6 Human/industry two-pass workflow precedent

- Netflix TTAL https://netflixtechblog.com/introducing-netflix-timed-text-authoring-lineage-6fb57b72ad41 : multi-pass transcribe/time, annotate dialogue events character info, **localization notes** guide adaptation, translate, adapt specs (lip dub; reading speed/shot subtitles). Scripts carry timecodes+annotations between tools. Vendor blog process evidence.
- Classic dubbing: literal translator then adaptor rewrites isochrony/lip-sync/kinesic (confirmed Dubbing in Practice 4.1). Netflix adapter brief honour intent/culture, near-perfect sync except VO, natural target = human prompt+constraints.
- **Steal**: planner-brief then translator then adaptor/repair is how humans already organize work; localization-notes/annotation = brief role. Keep explicit annotation artifact per lesson travelling with cues.

## 4. Cross-cutting findings

### 4.1 Budget in measured spoken time, not source characters

Dubbing in Practice (TACL 2023) https://direct.mit.edu/tacl/article/doi/10.1162/tacl_a_00551/115968/Dubbing-in-Practice-A-Large-Scale-Study-of-Human — high (large professional study peer-reviewed).
- Char-length ratio target/source correlates weakly time overlap r=0.279 r2=0.078, moderately duration ratio r=0.620 r2=0.385: **isometry plus/minus 10% chars weak-moderate proxy isochrony**.
- Human dubbers largely do **not** vary speaking rate to hit timing; authors argue auto systems should not lean rate variation, optimize isochrony actual timing directly.
- Translation quality + vocal naturalness rated more important than strict isometry/lip-sync.
- Implication: current translate-freely then atempo up to 1.5 leans exactly avoided mechanism. Fixes converge budget from time: CPS/window display, predicted phonemes/syllables at measured TTS rate speech (2.3), atempo last-resort. Display also per-line word-boundary fit (2.1), not totals.


### 4.2 Segmentation/merging documented rules agree

- Break at real pauses: ElevenLabs BYO docs break wherever pause one second or longer, segments 0.1-25s, boundaries determine dub timing https://elevenlabs.io/docs/eleven-api/guides/how-to/dubbing/bring-your-own-transcript . Video Dubber post-translation merge gap at most 1000ms same constant applied after.
- Sentence extraction + lookahead (AppTek 2.1): segmentation constraint-satisfaction remaining words fit remaining lines, not heuristic split.
- Model-side merging span validation (Cerlancism 3.3): merge allowed only deterministic tiling output spans match input.
- Timeline-splitting overlaps (llm-subs 3.4): overlapping cues mechanically merged/stacked before translation.
- Non-merge counterpoint: Crazy-MT video-subtitle MIT https://github.com/Crazy-MT/video-subtitle preserves segment count/timestamps byte-for-byte, merge/split listed failure — burned-in subtitles retiming unacceptable. Merge permission deliberate validated choice per output type (.vi.srt cue timing vs TTS utterances already merge).

### 4.3 Commercial platforms documented vs marketing

- ElevenLabs Dubbing v2.5 vendor blog https://elevenlabs.io/blog/dubbing-translation + docs above: previous pipeline one model drafts, second critiques (two-step), replaced single post-trained model improved during post-training LLM judges scoring outputs (critique easier than generate). Blind native preference vs old in nine languages; vendor notes preference not proof correctness. BYO docs primary: translations rendered to fit segment span, aim comparable spoken length.
  - Meta-lesson: spend critique at prompt/design-tuning time (score prompts/few-shots samples, freeze) instead two-model every line forever; runtime budget deterministic check + targeted repair (2.4, 2.5b).
- pyVideoTrans OSS GPL-3.0 docs https://en.pyvideotrans.com/subtitle-sound-alignment https://en.pyvideotrans.com/blog/Synchronize : sync without touching translation length — audio speedup, video slowdown, or both split difference (recommended ratio over 1.2x), each subtitle end extended next start, coordinated mode **measured actual slowed slice duration** as audio target eliminating theoretical drift. No translation budgeting.
  - Steal: measure actual durations not theoretical ratios in atempo path (verify/re-trim iterate); absorb-gap window validates Allowed Window; negative example: speed-only ceiling user wants break — fallback layer not algorithm.

### 4.4 HOMURA taxonomy RL endpoint

HOMURA (2026) https://arxiv.org/abs/2601.10187 categories prior inference approaches: (2) prompt compression brevity prompts, (3) Best-of-N + selection budget, (4) pipeline post-editing translate then length-constrained rewrite; RL learns tradeoff one decode. Map confirmation not stealable for prompt app; corroborates 2.4-2.6 practical options post-editing/candidate selection.

## 5. Ranked shortlist — imitate first

### 1. Deterministic per-utterance budget + step-down/minimal-edit repair loop (AppTek 2.1 + HW-TSC 2.4 + EMNLP DT 2.3)

Why first: attacks actual defect (translator blind window; atempo-only fit) no training/new infra — budgets from timestamps already present.
- Segment utterances *before* translation (pause ~1s + sentence completeness 4.2), not merge translated after.
- Per utterance two code budgets: display window_s x 17 CPS .vi.srt also capped 2x42 per-line word-boundary fit; spoken window_s x measured syllables/sec chosen VN TTS voice calibrated synthesized utterances.
- Both numbers in prompt per line + worked correctly-sized VN examples (2.6 instructions alone weak).
- Deterministic verify; repair failures only escalation: (a) temp0 minimal edit drop fillers/aux source visible, (b) deeper rewrite budget + never-drop negations/numbers/names/terms, (c) planner-approved merge neighbour (3.3 tiling), (d) atempo last resort. Trigger over-budget margin (Laniqo over-30% tuned down speech) borderline keep fidelity — Dubbing in Practice quality outranks strict fit (4.1).

### 2. Planner brief pass (Cerlancism 3.3 + Subtitle Edit 3.2 + CCC 3.1 + rupiah/QwenSub 3.5)

Why second: cheapest, shipped 3x independently, user core idea — but brief alone fixes consistency/terminology not timing (CCC own limit; QwenSub needed candidates/QE). Build: windowed whole-lesson summaries consolidated brief (genre/tone/speakers; glossary both display + tts_text phonetic; fixed recurring renderings; never-drop; droppable fillers/greetings/repetitions) inject brief + neighbours read-only every batch. Persist brief lesson, fingerprint source (3.4), --no-refine fallback current static prompt. ReopenAI whole-transcript background (2.5c) simpler variant A/B lesson lengths.

### 3. Critic/adaptor pass skeptical verification (PeloTranslate 2.5b + human adaptor 3.6)

Why third: highest ceiling/cost. After 1+2 flagged lists: second pass same model separate prompt initially audits *only flagged* checklist — over budget, dropped negation/number/name, context leak, mood/person, untranslated term tts_text — skeptical default-no-defect + citation before rewrite spent, one-hint retranslation (2.5b). Deterministic finish whole-lesson terminology (tts respellings), re-breaking (3.2), SRT timestamps. Low yield promote Laniqo multi-candidate Pareto flagged only accepting cost.

Deliberately not ranked: fine-tuned length-token NMT (2.2) RL budget (4.4) strong wrong tool OpenAI-compatible pipeline; step-down/budget-in-time absorbed #1.


## 6. Derived recipe sketch for Video Dubber (application, not quotation)

1. Segment first: utterances from source cues pause/completeness, windows; .vi.srt original cue timing mapping utterance back cues.
2. Planner pass: windowed summaries brief JSON tone/speakers/two-form glossary/never-drop/droppable categories. Store fingerprint.
3. Budget table code/utterance: display chars 17 CPS at most 2x42 word-boundary; spoken syllables window x measured TTS rate. Calibrate/voice first synthesized reuse.
4. Translate brief+budgets+neighbours-read-only; 2-3 worked condensed examples.
5. Deterministic check repair ladder 5.1 minimal, rewrite, validated merge, atempo.
6. Critic sweep flagged only checklist+skeptical, deterministic terminology/layout finish, then TTS.

## 7. Source list primary

Family A:
1. AppTek IWSLT2025 https://aclanthology.org/2025.iwslt-1.21.pdf
2. Federico IWSLT2020 https://aclanthology.org/2020.iwslt-1.31.pdf
3. Lakew Isometric MT https://arxiv.org/abs/2112.08682 repo CC-BY-4.0 https://github.com/amazon-science/isometric-slt
4. EMNLP DT https://aclanthology.org/2025.emnlp-demos.37.pdf
5. Prompting LLMs Length Control https://aclanthology.org/2025.iwslt-1.11.pdf
6. HW-TSC IWSLT2026 https://aclanthology.org/2026.iwslt-1.10.pdf
7. Laniqo WMT26 https://aclanthology.org/2026.wmt-main.204.pdf
8. PeloTranslate WMT26 https://aclanthology.org/2026.wmt-main.208.pdf
9. ReopenAI WMT26 https://aclanthology.org/2026.wmt-main.207.pdf
10. rupiah WMT26 https://aclanthology.org/2026.wmt-main.206.pdf
11. QwenSub-MT WMT26 https://aclanthology.org/2026.wmt-main.202.pdf
12. WMT26 findings/task https://aclanthology.org/2026.wmt-main.58.pdf https://www2.statmt.org/wmt26/video-subtitle-translation.html
13. CLSC COLING2025 https://aclanthology.org/2025.coling-main.429.pdf
14. HOMURA https://arxiv.org/abs/2601.10187

Family B:
15. Closed Caption Creator https://www.closedcaptioncreator.com/blog/articles/prompt-based-translation-subtitles.html
16. Subtitle Edit https://subtitleedit.github.io/subtitleedit/features/auto-translate-advanced.html https://github.com/SubtitleEdit/subtitleedit/blob/main/docs/features/auto-translate.md https://github.com/SubtitleEdit/subtitleedit/blob/main/src/ui/Logic/CpsHelper.cs
17. Cerlancism MIT https://github.com/Cerlancism/chatgpt-subtitle-translator
18. llm-subs GPL-3.0-or-later https://github.com/azratul/llm-subs
19. Netflix TTAL https://netflixtechblog.com/introducing-netflix-timed-text-authoring-lineage-6fb57b72ad41

Analysis/platforms:
20. Dubbing in Practice TACL2023 https://direct.mit.edu/tacl/article/doi/10.1162/tacl_a_00551/115968/Dubbing-in-Practice-A-Large-Scale-Study-of-Human
21. ElevenLabs https://elevenlabs.io/blog/dubbing-translation https://elevenlabs.io/docs/eleven-api/guides/how-to/dubbing/bring-your-own-transcript
22. pyVideoTrans GPL-3.0 https://en.pyvideotrans.com/subtitle-sound-alignment https://en.pyvideotrans.com/blog/Synchronize https://github.com/jianchang512/pyvideotrans
23. Crazy-MT MIT https://github.com/Crazy-MT/video-subtitle
