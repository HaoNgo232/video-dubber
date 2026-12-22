# AI Video Translation/Dubbing Systems — Landscape and Adoptable Mechanisms

Purpose: whether proven AI video-translation/dubbing technology exists that this Rust pipeline should adopt instead of inventing script segmentation and delivery rhythm from scratch — grounded in primary sources only (vendor documentation/blogs, platform help pages, papers, source repositories). Mechanisms vendors do not publish are labelled as such; nothing below is inferred from secondary write-ups.

Sources accessed 2026-12-22.

## 1. How leading systems segment and fit translated script

### 1.1 ElevenLabs Dubbing (v2.5 default)

- Automatic Dubbing v2.5 (default) and v2 dub sung vocals in the same pass as speech; input/output is a full mix; levels follow the source; "timing locked to picture"; up to 32 speakers; output is a ~1080p preview, not a production master; audio is mono (v1) / at most stereo (v2/v2.5); 90+ languages with BCP-47 tags/dialects. — *ElevenLabs, Dubbing overview*, https://elevenlabs.io/docs/overview/capabilities/dubbing
- Voice-cloning trade-off is exposed as `cloning_strength` 0–10 (default 7): higher = more voice similarity but less natural delivery and may carry accent; lower = more natural freedom. — Same page, URL above.
- **Timing-fit translation (the one mechanism ElevenLabs describes in depth):** the previous pipeline used two models (one drafting, one critiquing); the current pipeline is a single-shot, post-trained dubbing-specific model, with LLM judges scoring critiques during post-training. The translator must fit the original time window (worked example: a 4-second window); it must balance necessary information, natural phrasing, and time, and *may cut information* to fit. Register/formality/gender are inferred from transcript text (social context is often absent). Validation was blind native-speaker preference tests; the new model was preferred in 9 languages (largest gains Brazilian Portuguese, German, Hindi). ElevenLabs notes preference is not proof of accuracy. — *ElevenLabs blog, "How AI Dubbing Translation Fits Each Line To The Timing"*, 2026-12-18, https://elevenlabs.io/blog/dubbing-translation
- **No chunking algorithm is published.** The blog describes per-line ("each line") window-fitting, not how source audio is segmented into lines, how a translated sentence is re-split across windows, or any pause/prosody model between lines. — Same blog, URL above.
- Editing is per-segment with stable IDs, per-project and per-language `revision` counters, `output_revision` behind `revision` ⇒ status `stale` until regenerated; translation override per segment (`null` clears it for re-translation); regenerate returns 409 until the project is settled. Transcript editing/regeneration API is Enterprise-only. — *ElevenLabs, "Refine and regenerate a dub"*, https://elevenlabs.io/docs/eleven-api/guides/how-to/dubbing/refine-and-regenerate

### 1.2 Rask AI

- Dubbing v2 is a "meaning-first" model (v1 is legacy). The API exposes `text_adaptation`: `context` = text adapted to the interval after meaning-first translation (automatic dubbing path); `as_written` = the supplied text is voiced exactly as written. — *Rask AI API documentation, Dubbing model recipe*, https://docs.api.rask.ai/v3/recipes/dubbing-model
- This is the same architectural idea as §1.1, exposed as an explicit per-job switch: translate for meaning once, then adapt the text to each interval's time budget, rather than translating under a hard length constraint in the first pass. No segmentation or prosody algorithm is published. — Same page, URL above.

### 1.3 HeyGen

- `enable_dynamic_duration` defaults to `true`: output duration may vary to match natural speech pacing instead of being forced to the source duration (billing remains by source duration). Related options include `translate_audio_only`, `disable_music_track`, `enable_speech_enhancement`, `brand_glossary_id` (terminology), a proofread-SRT workflow, captions, and an Enterprise stock voice. — *HeyGen API documentation (video-translate endpoints)*, https://developers.heygen.com/
- Chunking/prosody internals are not published; the only documented timing lever is the dynamic-duration flag above. — Same documentation, URL above.

### 1.4 YouTube auto dubbing / Google Aloud

- Aloud is described only at pipeline level: audio separation, machine translation, speech synthesis; the creator supplies the video plus subtitles/transcript; it is designed for informative dubs and requires transparency that dubs are synthetic. No segmentation, timing-fit, or prosody mechanism is published in the blog/paper material. — *Google, Aloud announcements/blog*, https://blog.google/
- YouTube auto dubbing "translates the original audio into new languages and dubs over the video with the same cadence as the original" (27 languages; 8 with Expressive Speech). — *YouTube Blog, "How auto dubbing works"*, https://blog.youtube/
- Eligibility rules reveal an implicit timing contract: videos over 120 minutes, with no/very little speech, an unsupported or undetected source language, **speech pacing too fast to dub without an unlistenable sped-up result**, or copyrighted content are ineligible. Auto dubs cannot be edited after generation; "Expressive Speech" (marked with an asterisk in the language list) replicates pitch/intonation of the original speaker. The language matrix includes Vietnamese → English. — *YouTube Help, "Auto dubbing eligibility and settings"*, https://support.google.com/youtube/
- Read against §1.1–1.3: YouTube's published contract is "same cadence or ineligible" — timing fit is enforced by refusing fast speech, not by a published re-segmentation algorithm.

### 1.5 Cross-system pattern (derived, labelled)

All four vendors converge on the same unpublished core: **segment → translate → adapt text to each segment's time window → synthesize per segment → place on the original timeline**. The only vendor that describes the adaptation step is ElevenLabs (§1.1), and even it does not publish how segments are formed or how a translated sentence that no longer matches the source windows is re-split. Anyone claiming a published "syntactic/phrase-boundary alignment" algorithm from these vendors is overstating the record.

## 2. Prosody continuity across chunks

- **Per-segment synthesis is the industry default, not per-paragraph.** ElevenLabs operates on per-segment IDs with per-segment regeneration (§1.1); Rask's `as_written`/`context` modes voice text per interval (§1.2). No vendor publishes a cross-segment prosody model (continuation pitch, declination reset, pause-duration modelling between chunks). — Sources in §1.1–1.2.
- YouTube's "Expressive Speech" is the only published prosody feature: it replicates the original speaker's pitch and intonation, marked with an asterisk in the dub language list. No mechanism (per-phoneme? per-phrase?) is given. — *YouTube Help*, URL in §1.4.
- HeyGen's `enable_dynamic_duration` (default `true`) is a *duration* lever, not a prosody lever: it lets a line run long/short instead of speed-correcting it. — URL in §1.3.
- Practical consequence for a per-cue TTS pipeline: prosody breaks at cue boundaries are the accepted industry behaviour; the mitigations that *are* documented are (a) merging short adjacent cues so one TTS call spans them (see §4, stable-ts regrouping — the open-source analogue), and (b) keeping pauses that exist in the source (gap handling in §4). Cross-cue intonation continuity beyond that is unpublished everywhere.

## 3. Delivery standards to adopt instead of inventing heuristics

Full citations and the Vietnamese-specific numbers are already collected in `docs/research/dubbing-subtitle-standards.md`; the rules that bear directly on segmentation/rhythm are:

- **Segment at linguistic breaks:** clause boundaries preferred, major phrase boundaries acceptable; each subtitle an integrated linguistic unit; random mid-phrase splits explicitly avoided; a single long sentence may span multiple subtitles. Normally one sentence per subtitle. — *BBC Subtitle Guidelines v1.2.5*, §§3.2/3.9, https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/
- **Two-speaker subtitles:** each line a contained sentence that does not carry into the neighbouring subtitle. — *Netflix, Vietnamese Timed Text Style Guide*, §6, https://partnerhelp.netflixstudios.com/hc/en-us/articles/220447048-Vietnamese-Timed-Text-Style-Guide
- **VO timing contract:** original audible 1–3 s before the dubbed line; dubbed line ends at the original's end. — *Netflix, Dubbing Creative Guidelines – Nonfiction/Unscripted*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/11220999686163-Dubbing-Creative-Guidelines-Nonfiction-Unscripted-English
- **Reading speed (display):** Netflix Vietnamese 17 CPS adult / 13 CPS children, max 42 chars/line, max 2 lines; Netflix English 20/17 CPS; spaces and punctuation count. BBC: 160–180 WPM (≈0.3 s/word minimum target). — *Netflix reading-speed FAQ*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/115001352212-How-is-reading-speed-measured-Do-punctuation-and-spaces-count ; *BBC Guidelines*, URL above.
- **Duration floor/ceiling (display):** Netflix general minimum 5/6 s per event, maximum 7 s. — *Netflix, Timed Text Style Guide: General Requirements*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/215758617
- **Gaps/pauses:** Netflix — minimum 2 frames between events; gaps either 2 frames or ≥0.5 s (chain intermediate gaps). BBC — a left gap between subtitles at a speech pause must be ≥1 s, preferably 1.5 s. Ellipsis marks a pause of ≥2 s or trailing off; not used for mere sentence splits across continuous subtitles. — *Netflix, Subtitle Timing Guidelines* §5 and *English (USA) Timed Text Style Guide* §§I.3/II.5, URLs in `dubbing-subtitle-standards.md` §2.3.
- **Line breaking:** break after punctuation / before conjunctions and prepositions; keep noun phrases (article+noun, adjective+noun) together; bottom-heavy two-line balance preferred. — *Netflix Timed Text guides*, URL above; *BBC Guidelines* §3, URL above.

## 4. Open-source components worth adopting (license, maturity, fit)

| Component | What it does (own README/paper) | License | Maturity / fit for this pipeline |
|---|---|---|---|
| **WhisperX** (m-bain/whisperX) | Forced phoneme alignment (wav2vec2) over Whisper output → word-level timestamps; VAD-based batching; optional pyannote diarization; ~70× realtime claim; INTERSPEECH 2023. — https://github.com/m-bain/whisperX ; arXiv:2303.00747 | MIT ( diarization component model is CC-BY-4.0 and gated — check before use) | Mature, widely used. Fit: only if word-level timestamps on the *source* side are needed; this pipeline already has Whisper transcription with fixed source segments, so alignment is a drop-in improvement to segment boundaries, not a segmentation solution. |
| **stable-ts** (jianfch/stable-ts) | Silence suppression and re-segmentation/regrouping of Whisper segments by punctuation and speech gaps; gap adjustment; aims for sentence-level segments. — https://github.com/jianfch/stable-ts | MIT | **Development paused indefinitely** (README). Fit: the regroup-by-punctuation+gap logic is a useful reference design for merge/split heuristics, but adopting unmaintained code is a liability; port the idea, not the dependency. |
| **faster-whisper** (SYSTRAN) | CTranslate2 reimplementation of Whisper inference (faster, lower memory). — https://github.com/SYSTRAN/faster-whisper | MIT | Mature. Fit: inference backend only; no segmentation/prosody contribution. |
| **Silero VAD** (snakers4/silero-models) | Voice-activity detection model + VAD utilities for splitting audio on speech/silence. — https://github.com/snakers4/silero-vad | MIT | Mature, small. Fit: candidate for refining source segment boundaries/gaps before translation; does not segment *translated text*. |
| **pySBD** (nipunsadvilkar/pySBD) | Rule-based sentence boundary disambiguation, port of Pragmatic Segmenter; EMNLP 2020 NLP-OSS paper. — https://pypi.org/project/pysbd/ | MIT | **Caution:** paper abstract claims 22 languages, but the package README states it "currently supports only English". Fit: pattern reference for rule-based sentence splitting; **not** usable for Vietnamese text as shipped. |

No open-source component found that performs Vietnamese syntactic re-segmentation of a translated script or prosody-aware TTS grouping for Vietnamese. That gap is real, not a search failure: the mature components operate on the audio/source side (VAD, alignment, regrouping of ASR segments), while vendors keep the translated-text side (§1, §5) proprietary.

## 5. Gap analysis vs. this pipeline

Current pipeline (per `src/engine.rs` and `docs/research/existing-dubbing-translation-algorithms.md`, 2026-12-21 baseline, since extended with translation brief, per-utterance time budgets, repair loop, deterministic measurement):

- `merge_short_entries_for_tts` (`src/engine.rs:2150`): merges adjacent cues when last duration < 2000 ms, gap ≤ 1000 ms, combined ≤ 12000 ms; joins with a comma when no terminal punctuation; mirrors the join into `tts_text`. This is a fixed-window heuristic of exactly the kind §1 shows vendors do not publish — but its *shape* (merge only across short gaps, cap total length) matches the stable-ts regrouping idea (§4) and the "synthesize merged chunk as one TTS call" prosody mitigation (§2).
- Timing fit historically: `atempo` speed-up (cap default 1.5) + internal-silence compression after translation; `.vi.srt` preserves source timestamps. Compare YouTube's refusal to dub speech that would need unlistenable speed-up (§1.4) and HeyGen's dynamic duration (§1.3): both suggest speed correction is the *last* resort, after text adaptation.

### 5.1 Parts we would be reinventing (adoptable now)

1. **Translate-for-meaning, then adapt to interval** (Rask `context` mode, §1.2; ElevenLabs single-shot timing-fit model, §1.1): pass each utterance's time budget to the translator *as an adaptation constraint* with permission to cut/condense low-value content — ElevenLabs explicitly allows cutting information to fit the window. Our brief+budget+repair loop already has this shape; the adoptable change is making "cut to fit" a first-class, measured outcome rather than a failure the repair loop retries against.
2. **Phrase-boundary segmentation rules** (BBC/Netflix, §3): break at clause/phrase boundaries, never mid-phrase at fixed character counts; keep noun phrases together; ellipsis only for ≥2 s pauses. These are published, citable rules — use them verbatim in the segmenter instead of local heuristics.
3. **Merge-for-TTS across weak boundaries only** (stable-ts regrouping reference, §4; per-segment synthesis reality, §2): merging adjacent cues into one TTS call is the documented industry prosody mitigation. Boundary strength should gate it: comma/clause joins and ≤1 s gaps merge; sentence-final + speaker change does not.
4. **Speed-up as last resort with a hard listenability cap** (YouTube eligibility, §1.4): if a line cannot fit even after adaptation, surfacing it as unfit (or cutting) beats `atempo` beyond the cap.

### 5.2 Parts genuinely novel / unpublished (we must invent, and should measure)

1. **Vietnamese syntactic re-segmentation of the translated script.** No vendor publishes its segmenter; no OSS component does Vietnamese clause segmentation (§4, pySBD is English-only as shipped). A punctuation + conjunction/preposition boundary rule set for Vietnamese, validated against the BBC/Netflix principles in §3, is original work here — but it is *rule-writing*, not research risk: the principles are published, only the Vietnamese boundary inventory is missing.
2. **Cross-cue prosody beyond merge-or-not.** Nobody publishes a continuation-prosody model (§2). Deterministic measurement of boundary artefacts (e.g. pitch reset at merged vs unmerged joins) on our own TTS is the way to close this; vendors offer no method to copy.
3. **The repair-loop/measurement integration.** Vendors publish preference-test outcomes (§1.1), not deterministic per-utterance fit metrics. Our existing measurement approach has no vendor equivalent to adopt.

## 6. Recommendation for the listen-first cue-integrity heuristic ticket

No file matching `cue-integrity` / `listen-first` exists in `docs/` (grep, 2026-12-22); the ticket appears to live outside this repo. Against the evidence above, its heuristic should change in four ways:

1. **Keep listen/comprehension priority** — it is consistent with ElevenLabs' explicit "cut information to fit the window" (§1.1) and YouTube's refusal to speed up past listenability (§1.4). Do not trade audibility for display CPS.
2. **Replace any fixed-window/character-count split rule with the published phrase-boundary rules** (§3): clause > major phrase > minor phrase; never split noun phrases; one contained sentence per speaker line.
3. **Gate TTS merging on boundary strength, not only duration/gap** (§5.1.3): the current thresholds in `merge_short_entries_for_tts` (2000 ms / 1000 ms / 12000 ms) are reasonable starting values but should be a *necessary* condition combined with a weak-boundary (comma/clause, same speaker) condition, and a *sufficient* condition should not override a sentence-final boundary.
4. **Treat ellipsis/pause cosmetics as display-only**: ≥2 s pause ⇒ ellipsis in `.vi.srt` (Netflix), but the spoken `tts_text` should carry a real pause/comma, not the ellipsis glyph.

## 7. What remains unpublished / unknown

- Every vendor's segmentation algorithm (source-audio → segments, and translated-text → re-segmentation across windows): unpublished (§1.5).
- ElevenLabs' timing-fit model internals beyond the blog description; Rask's meaning-first adaptation internals; HeyGen's dynamic-duration fitting: unpublished.
- Any cross-chunk prosody model (continuation pitch, pause-duration prediction between synthesized chunks): unpublished by all vendors checked (§2). YouTube's Expressive Speech is a feature name, not a mechanism.
- Vietnamese-specific dubbed-script segmentation: no published standard found in primary sources; Netflix's Vietnamese guide covers subtitles (§3), not spoken-line re-segmentation.
