# Subtitle Translation / Dubbing Quality Measurement — Research Notes

Purpose: design a "bo do" (measurement set) that can prove, not assert, that a Vietnamese voice-over + displayed-subtitle output is good — and whether a planner model writing a whole-video style/terminology brief, then a translator under that brief, then TTS fitted per cue, improves quality over translating without a brief. Companion to `docs/research/dubbing-subtitle-standards.md` (same directory), which establishes Netflix/BBC timing/display limits; this file covers how to *measure* against limits, meaning, terminology, and speakability.

Sources accessed 2026-12-21. Primary claims carry title + URL inline. Anything labelled **(derived)** is this project adaptation, not a quotation.

## 0. Three objects measured — do not conflate them

| Artefact | Consumer | Failure |
|---|---|---|
| Displayed VN subtitle `text` | eyes, reading speed | >42 chars/line, >17 CPS, bad line break |
| Spoken VN `tts_text` (phonetically respelled English terms; omitted when none) | TTS voice, ears | unpronounceable respelling, too long for window |
| Audio fitted to cue window | ears | atempo-squeezed or silently truncated speech |

Grounding: translator prompt already asks separate `text`/`tts_text`, English terms kept in display, respelled only for TTS (`src/adapters.rs:96`). TTS allows `next_start-start-30ms` (min 200ms), compresses internal silence, then `atempo` to `max_speed` (default 1.5, clamp 1.0-1.5), then truncates (`src/engine.rs:542-579`, `src/seams.rs:115`). Short cues merged before TTS (`merge_short_entries_for_tts`, `src/engine.rs:897`). **No condense-retry loop exists today** — translation retry is API retry, not fit-driven rewrite. Retry/condense rates below are measurements to add or offline proxies.

Principle (derived): report hard compliance (deterministic), meaning errors (MQM), TTS fit as three numbers with separate gates. One blended score hides the core trade-off: condense harder vs lose meaning.

## 1. Hard compliance

### 1.1 Thresholds (primary)

| Parameter | Netflix Vietnamese (use this) | Netflix English (US) | BBC |
|---|---|---|---|
| Max chars/line | **42** | 42 | 37 broadcast Teletext; online width-based (68% of 16:9) |
| Max lines/event | **2** | 2 | 2 landscape/square; 3 vertical 9:16 |
| Reading speed | **17 CPS adult / 13 children** (SDH adult 20) | 20 adult / 17 children | 160-180 WPM = 0.33-0.375 s/word; ~0.3 s/word min |
| Duration | 5/6 s min, 7 s max (General) | same | ~0.3 s x words |
| Gap | >=2 frames; either 2 frames or >=0.5 s chaining | same | if gap left: >=1 s, preferably 1.5 s |

- *Netflix, Vietnamese Timed Text Style Guide*, https://studiopartner.netflix.net/studio/vietnamese-timed-text-style-guide
- *Netflix, English (US) Timed Text Style Guide*, https://studiopartner.netflix.net/studio/us-english-timed-text-style-guide
- *Netflix, Timed Text Style Guide: General Requirements*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/215758617
- *BBC Subtitle Guidelines v1.2.5*, https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/

Computation notes: CPS counts spaces+punctuation, per event not file average. Netflix does not auto-enforce 42 for most languages (hard rejection only KO/ZH 23, AR 50) — 42 remains correct gate here as VN guide value. — *Netflix, "What is maximum characters per line..."*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/215274938 . BBC WPM and Netflix CPS not interchangeable; do not convert (derived). Pick ONE gap profile; mixing profiles manufactures false failures (derived).

### 1.2 Deterministic subtitle checks (code over emitted `.vi.srt`)

1. **CPS pass rate**: % events chars(incl spaces/punct)/duration <=17 adult VN; also p95/max CPS.
2. **Chars/line violations**: % lines >42.
3. **Lines/event violations**: % events >2 lines.
4. **Duration violations**: % <5/6 s or >7 s (source-inherited windows flagged separately, not translator fault).
5. **Gap violations**: % adjacent pairs violating chosen profile (Netflix open interval (2 frames, 0.5s); BBC 0<gap<1s).
6. **Leakage**: % empty, % identical to source English, % consecutive duplicates where source differs.
7. **VN number lint**: 1-10 spelled out, sentence-initial spelled, decimal comma/thousands point (VN guide s12); regex, soft gate (guide allows rhythm/space exceptions).

### 1.3 TTS-fit checks (no primary atempo threshold exists)

Binding quantity: `raw_TTS_duration / allowed_window` (implicit `src/engine.rs:542-554`).

| Metric | Definition | Why |
|---|---|---|
| Fit-at-1.0 rate | % merged utterances trimmed raw duration <= allowed | Headline "translation fits speech", no speed damage |
| Silence-only fit | % fitting after internal-silence compression alone (`engine.rs:549`) | Nearly free quality-wise |
| Atempo rate/factors | % needing >1.0; mean, p95 factor | Rising atempo = translator problem; p95>~1.3 audibly rushed (derived, calibrate listening) |
| Overflow-after-cap | % still over at 1.5 | Silently truncated today (`engine.rs:576-579`); hard gate 0% |
| Truncated-audio rate | % where write_len < trimmed len | Lost words |
| Speak-rate proxy (pre-TTS) | tts_text chars/s, syllables/s vs window | Cheap predictor before TTS spend; calibrate per voice |
| Condense/retry rate | % flagged over-length sent back; fixed in 1/2/never rounds | Needs condense loop; until then proxy-predicted atempo rate is leading indicator |
| Merge distortion | % merged utterances spanning >1 cue; speaker-change merges (=0) | Attribution muddies at merges |

Dubbing evidence: professionals prioritise semantic fidelity/naturalness over isometry (char-length match) and lip-sync, vary speaking rate only slightly, violate isochrony often — so "fits at 1.0x at any cost" is wrong target. — *Brannon et al., Dubbing in Practice, TACL 2023*, https://aclanthology.org/2023.tacl-1.25.pdf

## 2. Automatic translation metrics — signals, not gates, for subtitles

| Metric | Definition (primary) | Source |
|---|---|---|
| BLEU | Corpus modified n-gram precision + brevity penalty vs reference | Papineni et al., *BLEU*, ACL 2002, https://aclanthology.org/P02-1040/ |
| chrF | Char n-gram (<=6) F-score, beta weights recall, tokenisation-free | Popovic, *chrF*, WMT 2015, https://aclanthology.org/W15-3049/ |
| COMET | Neural regressor source+hypothesis+reference, trained on human DA/HTER/MQM judgments | Rei et al., *COMET*, EMNLP 2020, https://aclanthology.org/2020.emnlp-main.213/ |
| GEMBA-MQM/XCOMET/MetricX | LLM- or MQM-trained, reference-free QE, span-level | Kocmi & Federmann, *GEMBA-MQM*, WMT 2023, https://aclanthology.org/2023.wmt-1.64/ |

Evidence: WMT22 title verdict "Stop Using BLEU" — overlap metrics correlate poorly with expert humans, neural metrics better (https://research.google/pubs/results-of-wmt22-metrics-shared-task-stop-using-bleu-neural-metrics-are-better-and-more-robust/). WMT24 (MQM ground truth, LLM systems): of 26 metrics BLEU 23rd, spBLEU 22nd, chrF 20th; XCOMET/MetricX/GEMBA-ESA led; QE metrics strong. — *Are LLMs Breaking MT Metrics? WMT 2024*, https://www2.statmt.org/wmt24/pdf/2024.wmt-1.2.pdf

Why they mislead here (2.2):
1. **Reference is one valid rendering; task licenses many.** Condensing/deleting repetitions/re-registering under window pressure is required behaviour (VN guide s15; reduction/deletion/condensing when reading speed binds). BLEU/chrF recall vs literal reference punishes licensed behaviour (derived from 1.1 sources).
2. **Never score tts_text vs display reference.** Respellings (`Claude -> Clo-do`) correctly score ~0 overlap; score `text` only, judge `tts_text` by pronunciation/listening (derived).
3. **Short cues = segment noise.** Corpus BLEU on few hundred fragments unstable; WMT meta-evaluation moved to pairwise accuracy. — WMT24, URL above.
4. **Metrics do not know the window.** High-COMET cue at 30 CPS unusable; condensed fitting cue good. Fit is 1.3 deterministic job (derived).
5. **Domain shift.** COMET trained mainly news/general; spoken dialogue/humour off-domain. Absolute scores uncalibrated; only paired rankings on fixed golden set defensible (derived).

Role (derived): chrF+COMET (display text) soft regression signals, paired deltas + bootstrap CI (4.4). Never sole gate. Metric drop + flat MQM majors + better fit = condense loop working.

## 3. LLM-as-judge

Evidence (3.1):
- GEMBA-MQM: GPT-4 three-shot MQM span marking, SOTA system ranking reference-free, authors warn black-box dependence. — https://aclanthology.org/2023.wmt-1.64/ , https://arxiv.org/abs/2310.13988
- Self-preference measurable/large: GPT-4 over-rates own outputs vs humans; mechanism familiarity/perplexity. — Wataoka et al., *Self-Preference Bias in LLM-as-a-Judge*, 2024, https://arxiv.org/abs/2410.21819 . On MQM itself GEMBA-MQM assigns zero errors to GPT-4 outputs humans flag. — *Can Automatic Metrics Assess HQ Translations?* EMNLP 2024, https://aclanthology.org/2024.emnlp-main.802.pdf
- Position/verbosity/self-enhancement quantified MT-Bench: GPT-4 only ~65% order-swap consistency on near-identical pairs; repetitive-list verbosity attack fooled weaker judges; ~10pt self win-rate excess (inconclusive small n). Mitigations: swap twice, win only if consistent else tie; few-shot consistency 65->77.5% possibly new biases. — Zheng et al., *Judging LLM-as-a-Judge...*, NeurIPS 2023, https://arxiv.org/abs/2306.05685

Rubric (3.2, derived on MQM spans, never bare 1-10 scalar — scalars are where verbosity/style bias enters):
- **Accuracy**: mistranslation/addition/omission; negation/number/name/causal qualifier omission = major by default.
- **Condensation correctness**: deleting filler/repetition licensed (judge sees window seconds + char budget); deleting negation/number/name/step/qualifier = major.
- **Natural spoken VN**: reads aloud naturally, register matches speaker/brief, no written calques.
- **Terminology consistency**: same source term -> same VN rendering doc-wide; matches planner glossary.
- **TTS speakability**: respellings pronounceable vi-VN; numbers/abbreviations speakable; no skippable characters.
- **Display soft**: natural line break only (CPS/42/2-line are code checks).
Severity major=meaning wrong/lost or unusable speech, minor=awkward understandable. Weight major5/minor1 (Freitag WMT scheme, minor fluency/punct 0.1; most stable under resampling) — *Freitag et al. TACL 2021*, https://aclanthology.org/2021.tacl-1.87.pdf — always also report raw majors/100 cues.

Protocol/calibration (3.3, derived protocol on 3.1 evidence):
1. Judge family != planner/translator family; if unavoidable treat scores upper-bound, human-confirm majors.
2. Blind pairwise A/B, order-swapped, inconsistent=tie.
3. Temperature 0, k=3 repeats, disagreement rate reported as judge QC (no primary source fixes temperature — derived).
4. In-rubric anti-verbosity: "shorter correct when fits window and preserves meaning; length not evidence".
5. Calibrate vs human MQM golden labels before gating: pairwise accuracy + major precision/recall; pre-register acceptance (derived: pairwise accuracy >= human-human agreement -10pp); re-calibrate on any judge/rubric change. Uncalibrated = soft only.
6. Span-cited majors only — operator spot-listens exactly those cues.

## 4. Human evaluation: MQM -> tiny golden regression set

Framework: MQM = span error annotation (category+severity) with full context, flexible typology; standing version 7 dimensions (Terminology, Accuracy, Linguistic conventions, Style, Locale, Audience, Design/markup), MQM Core default subset. — *MQM Council, The MQM Error Typology*, https://www.themqm.org/mqm-pillars/typology/ ; Lommel et al. 2014 https://doi.org/10.5565/rev/tradumatica.77 . Freitag large study (professionals, full context, 1418 en-de + 2000 zh-en segments): accuracy/mistranslation dominates majors; MQM rankings diverged sharply from crowd scalars; expert spans = reliable ground truth. — https://aclanthology.org/2021.tacl-1.87.pdf . WMT24 kept professional MQM for reliability. — https://www2.statmt.org/wmt24/pdf/2024.wmt-1.2.pdf

Adapted categories (derived subtype selection, add 2 subtitle-specific):
- **Accuracy**: mistranslation; omission-critical (negation/number/name/step); omission-licensed (filler/repetition, neutral recorded); addition; numbers/names/units; untranslated leakage.
- **Condensation***: unjustified shortening dropping content; unjustified length forcing atempo/truncation.
- **Fluency**: grammar; register vs brief/speaker; unnatural spoken phrasing.
- **Terminology**: vs glossary/brief; same term 3+ renderings.
- **TTS-speakability***: respelling wrong; number/abbrev unspeakable; English left in tts_text.
- **Locale VN**: number formatting, punctuation.
- Severity major/minor; critical reserved meaning-reversal (negation/number/name) reported separately never averaged away (derived).

Golden set build (4.3 derived): freeze per cue source text+timings+video id+neighbour context; must-keep list (entities/numbers/negations/steps); one literal display reference (chrF/COMET only, never correctness definition); expected tts_text pronunciations; brief v1 per video frozen. **Stratify**: fast speech, must-condense long cues, terms/numbers/names, humour/register, repetitions, dual-speaker, English-dense, impossible-window edge cues (correct = flagged condense). **Split dev vs regression**; tune only on dev — bootstrap does not repair a tuned-on test. — Koehn 2004 https://aclanthology.org/W04-3250/

Sample sizes (4.4): primary — bootstrap usable at **n=300 sentences**, 100 noticeably error-prone, 2-3pt BLEU gaps resolvable at 300 only. — Koehn, *Statistical Significance Tests for MT Evaluation*, 2004, https://aclanthology.org/W04-3250/ . Derived paired translation (same cues brief on/off): **smoke 100 cues** gross breakage only, never improvement claims; **standard 300 cues** primary endpoint MQM majors/100 + weighted score, paired bootstrap 95% CI (resample videos if few), claim helps only CI excludes 0 AND guardrails (CPS, fit-at-1.0, truncation) non-regressing; **release audit 1000+ cues/full pass** + judge calibration set. Paired detectable resolution governed by disagreement rate (~15% differing of 300 => ~+-4-5pp win-rate, derived; publish bootstrap on own rate).

Protocol (4.5 derived): 1 bilingual rater/cue full-context blind randomised; 20% second-rater overlap (human-human ceiling for 3.3 calibration); operator adjudicates majors, spot-listens speakability majors; anchored major/minor example per category before scoring (Freitag guidelines model).

## 5. Proving planner architecture helps

Same golden inputs, translator model/temp, TTS voice. Arms: **A** current prompt no brief (`src/adapters.rs:96`); **B** frozen planner brief (glossary/register/speakers/numbers) + translator under brief; **C** B + condense loop (over-length returned with window stated), meaning cost measured.

Planner-specific (secondary; MQM outcome decides): brief coverage/recall human checklist; **glossary adherence** deterministic % terms rendered as briefed (target >=95% derived, main causal pathway); term consistency % terms single rendering doc-wide; ignored-brief rate (major correct form was in brief = translator fault); wrong-brief rate (output followed wrong brief = planner fault). Every major gets stage tag (planner/translator/condense/TTS-fit/source-ASR). Single-arm score never proves arm better; require A/B/C + CIs + guardrails + attribution.

## 6. Sources (primary)

1. Netflix *Vietnamese Timed Text Style Guide* https://studiopartner.netflix.net/studio/vietnamese-timed-text-style-guide
2. Netflix *English (US) Timed Text Style Guide* https://studiopartner.netflix.net/studio/us-english-timed-text-style-guide
3. Netflix *Timed Text Style Guide: General Requirements* https://partnerhelp.netflixstudios.com/hc/en-us/articles/215758617
4. Netflix *Maximum characters per line* https://partnerhelp.netflixstudios.com/hc/en-us/articles/215274938
5. BBC *Subtitle Guidelines v1.2.5* https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/
6. Papineni et al. *BLEU* ACL2002 https://aclanthology.org/P02-1040/
7. Popovic *chrF* WMT2015 https://aclanthology.org/W15-3049/
8. Rei et al. *COMET* EMNLP2020 https://aclanthology.org/2020.emnlp-main.213/
9. Freitag et al. *WMT22 Metrics: Stop Using BLEU* https://research.google/pubs/results-of-wmt22-metrics-shared-task-stop-using-bleu-neural-metrics-are-better-and-more-robust/
10. Freitag et al. *WMT24 Metrics: Are LLMs Breaking MT Metrics?* https://www2.statmt.org/wmt24/pdf/2024.wmt-1.2.pdf
11. Kocmi & Federmann *GEMBA-MQM* WMT2023 https://aclanthology.org/2023.wmt-1.64/
12. Zheng et al. *Judging LLM-as-a-Judge* NeurIPS2023 https://arxiv.org/abs/2306.05685
13. Wataoka et al. *Self-Preference Bias in LLM-as-a-Judge* 2024 https://arxiv.org/abs/2410.21819
14. *Can Automatic Metrics Assess HQ Translations?* EMNLP2024 https://aclanthology.org/2024.emnlp-main.802.pdf
15. Lommel et al. *MQM* 2014 https://doi.org/10.5565/rev/tradumatica.77 ; https://www.themqm.org/mqm-pillars/typology/
16. Freitag et al. *Experts, Errors, and Context* TACL2021 https://aclanthology.org/2021.tacl-1.87.pdf
17. Koehn *Statistical Significance Tests* 2004 https://aclanthology.org/W04-3250/
18. Brannon et al. *Dubbing in Practice* TACL2023 https://aclanthology.org/2023.tacl-1.25.pdf
19. Internal companion `docs/research/dubbing-subtitle-standards.md`

## 7. Proposed measurement suite ("bo do")

Stages: **P** planner brief, **T** translator output (text/tts_text), **F** final TTS fit/audio. Gate = blocks release/architecture claim; Soft = paired delta + CI. (VN)=Netflix Vietnamese primary; (derived)=starting targets to calibrate on golden set.

| # | Check | Measures | How computed | Gate/Soft | Stage | Threshold/target |
|---|---|---|---|---|---|---|
| 1 | CPS pass rate | Reading speed/event | Deterministic chars incl spaces/punct / duration | **Gate** | T | >=99% <=17 CPS adult (13 children) (VN); report p95/max |
| 2 | Chars/line + lines/event | Display geometry | Deterministic on SRT lines | **Gate** | T | 0% >42 chars/line; 0% >2 lines (VN) |
| 3 | Duration+gap rules | Timing sanity | Deterministic 5/6-7s; Netflix 2-frame/>=0.5s chaining | **Gate** (source-inherited flagged) | T | 0% violations on translator-set timings |
| 4 | Empty/unchanged/duplicated | Leakage/collapse | Deterministic diff vs source SRT | **Gate** | T | 0% empty; 0% English-identical excl name-only cues |
| 5 | VN number-format lint | Locale | Deterministic regex spell1-10, initial spelled, decimal comma | Soft | T | Trend only (guide exceptions) |
| 6 | Fit-at-1.0 rate | Speakable in window, no speed-up | Measured raw trimmed TTS dur <= allowed, merged utterance | **Gate guardrail** | F | >=90% (derived), CI-reported |
| 7 | Atempo usage | Speed damage | Measured factor mean/p95 from synthesis | Soft, gate extremes | F | Mean <=1.10 p95 <=1.30 (derived); >1.4 flagged |
| 8 | Overflow-after-cap + truncation | Lost words | Measured % over window at 1.5; write_len<trimmed | **Gate=0%** | F | Zero truncated utterances |
| 9 | Condense-loop efficacy | Over-length fixed by shortening + meaning cost | Measured rounds-to-fit + MQM delta check13 | Soft now, Gate when loop exists | T-F | %fixed 1 round; 0 fixes introducing major omission |
| 10 | Speak-rate proxy pre-TTS | Predicted overflow | Deterministic tts_text chars/s syllables/s vs window, voice-calibrated | Soft leading indicator | T | Per-voice chars/s ceiling from measured durations (derived) |
| 11 | Merge integrity | Cross-cue/speaker merges | Deterministic over merge_short_entries_for_tts | **Gate** | F | 0 speaker-change merges; cross-cue logged |
| 12 | chrF+COMET display-only | Similarity frozen human reference | Metric model paired/cue | Soft | T | Paired delta+bootstrap CI; never on tts_text; never sole gate |
| 13 | MQM humans golden | Meaning, condensation, fluency, terminology, speakability | Human spans blind A/B major5/minor1 stage-tagged | **Gate PRIMARY** | P+T | Majors/100 cues delta CI excludes 0; criticals separate target 0 regressions |
| 14 | LLM-judge MQM spans calibrated | Same axes at scale | Diff-family judge temp0 x3 order-swapped pairwise | Soft until calibrated, then supporting | P+T | Publish judge-vs-human accuracy+major recall; recalibrate any change |
| 15 | Glossary adherence | Translator obeyed brief | Deterministic term match vs frozen brief | **Gate** | T | >=95% terms as briefed (derived) |
| 16 | Term consistency | 1 source term -> 1 VN rendering/video | Deterministic term map | Soft | T | Brief arm >> no-brief; report scatter |
| 17 | Brief coverage/correctness | Planner quality pre-translation | Human checklist frozen brief recall + wrong entries | Soft (caps ceiling) | P | Recall/entry reported; wrong entries = planner majors in 13 |
| 18 | A/B/C verdict | Planner(+condense) actually helps | Checks1-17 identical 300-cue golden, arms A/B/C, paired bootstrap | **Gate architecture claims** | P+T+F | Improvement only if MQM delta CI excludes 0 AND guardrails 1,2,6,8 non-regress; 100-cue smoke never supports claim |
