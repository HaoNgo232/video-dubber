# Dubbing / Voice-over and Subtitle Standards — Research Notes

Purpose: what a "standard" dubbed or voice-over narrated video entails — timing/editing alignment, translation for dubbing, and subtitle-segment display — grounded in primary sources (platform/broadcaster style guides and format specifications). The final section applies these sources to a Vietnamese, TTS voice-over workflow; those applications are labelled as derived, not quoted.

Sources accessed 2026-12-21.

## 1. Overview: dubbing vs voice-over vs subtitling

These are three different synchronisation contracts. Confusing them is the main cause of "bad dub" defects.

| Mode | What replaces what | Synchronisation target |
|---|---|---|
| **Lip-sync dubbing** | Original voice replaced entirely; dialogue performed to mouth movement | Internal: match mouth flaps, labial closures, and open/close shapes; lines start when the actor opens the mouth and end when it closes |
| **Voice-over (VO / UN-style)** | Original voice is briefly audible, then ducked under the translated voice | External only: start delayed after the original begins, end at the same time as the original; no adaptation to internal lip movements |
| **Subtitles / SDH** | Original audio kept; translated (or transcribed) text shown on screen | Text in/out timed to speech onset and shot changes, within reading-speed limits |

Primary-source basis:

- Lip-sync: "Dialogues should start when the on-screen actors move/open their mouths, and should end when their mouths close" and editors should "edit against the reference image and not just the audio waveforms." — *Netflix, Dubbing Creative Guidelines – Films & Series*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/10258693072403-Dubbing-Creative-Guidelines-Films-Series
- VO: "allow the original dialogue to be heard at normal volume for a beat--usually 1-3 seconds" before the dubbed line, and "The dubbed dialogue should end at the same time as the OV." — *Netflix, Dubbing Creative Guidelines – Nonfiction/Unscripted*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/11220999686163-Dubbing-Creative-Guidelines-Nonfiction-Unscripted-English
- Subtitles are governed by timed-text guides (character limits, reading speed, shot timing), not by mouth shapes. — *Netflix, Timed Text Style Guide: General Requirements*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/215758617 ; *BBC Subtitle Guidelines v1.2.5*, https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/

Terminology note: "isochrony" (matching the *duration* and start/end points of an utterance) is the external-timing requirement shared by VO and lip-sync dubbing. Lip-sync adds the internal requirement (flap/labial/open-mouth shapes). Netflix's guides operationalise this without using the word "isochrony": account for every flap, start/end with accurate mouth shapes, and do not ignore labials. — *Netflix, Dubbing Guiding Principles*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/10258052221459-Dubbing-Guiding-Principles

## 2. Editing and timing alignment

### 2.1 Aligning dubbed speech to source timing

**Lip-sync dubbing (on-screen dialogue)**

- Edit to picture, not only to waveform; start on mouth-open, end on mouth-close. — *Netflix, Dubbing Creative Guidelines – Films & Series* (Editing → Lip Sync), URL in §1.
- Account for every mouth flap in longer lines; lines should start and end with accurate mouth shapes. Labials (e.g. "m", "b", "p", "w" in English) must not be ignored anywhere in the line; do not exchange labials for semi-labials ("v", "f") unless the mouth is obscured; choose words whose vowel/open-mouth shapes match. — *Netflix, Dubbing Guiding Principles* (Key Moments), URL in §1. Note this labial inventory is stated for English; the principle (match visible articulation) is language-general, the specific letters are not.
- For **off-screen** audible dialogue, match the original waveform instead. — *Netflix, Dubbing Creative Guidelines – Films & Series* (Editing → Off-screen dialogue), URL in §1.

**Voice-over (nonfiction/unscripted, interviews, narration)**

- Edit against the audio reference: let the original be heard **1–3 seconds** before the dubbed dialogue starts; the dubbed line **ends at the same time** as the original. — *Netflix, Dubbing Creative Guidelines – Nonfiction/Unscripted* (Editing → Audio Sync), URL in §1.
- Simul-sync variant for reality/competition titles: if a character begins speaking on camera, allow a **1-second pre-lap** of original dialogue; in overlapping dialogue, line up each subsequent line's start and finish (including internal pauses) to the original events; do not pre-lap each new overlapping speaker. On-screen first voice then ducks the original to 15–19 dB below the dubbed dialogue. — *Netflix, Dubbing Creative Guidelines – Nonfiction/Unscripted* (Simul Sync Guidelines), URL in §1.
- Translation for VO is "synchronize dialogue to match original audio timing, without rewriting or adapting to internal lip movements." — *Netflix, Dubbing Creative Guidelines – Nonfiction/Unscripted* (Simul Sync → Adaptation), URL in §1.

**Subtitles timed to speech (same onset discipline)**

- In-time on the first frame of audio (within 1–2 frames acceptable), waveform as reference; if no subtitle follows immediately, out-time ideally at least **half a second past** the end of the audio, unless that crosses a shot change the dialogue does not cross. — *Netflix, Timed Text Style Guide: Subtitle Timing Guidelines*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/360051554394-Timed-Text-Style-Guide-Subtitle-Timing-Guidelines
- BBC: match subtitle to speech onset, keep lag behind speech to a minimum, display while lips are moving, and do not pre-empt an effect. — *BBC Subtitle Guidelines v1.2.5*, §§5.1–5.5, https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/

### 2.2 Sentence segmentation

- Segment at natural linguistic breaks — clause boundaries preferred, major phrase boundaries acceptable; each subtitle should be an integrated linguistic unit. Random mid-phrase splits are explicitly to be avoided. A single long sentence may extend over more than one subtitle. — *BBC Subtitle Guidelines v1.2.5*, §§3.2, 3.9 and segmentation guidance, https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/
- Subtitles should normally contain a single sentence. — *BBC Subtitle Guidelines v1.2.5*, §3.2, URL above.
- In a two-speaker subtitle, each line must be a contained sentence that does not carry into the neighbouring subtitle; create shorter sentences and time appropriately. — *Netflix, Vietnamese Timed Text Style Guide*, §6, https://partnerhelp.netflixstudios.com/hc/en-us/articles/220447048-Vietnamese-Timed-Text-Style-Guide (same rule in *English (USA) Timed Text Style Guide* §I.6, https://partnerhelp.netflixstudios.com/hc/en-us/articles/217350977-English-USA-Timed-Text-Style-Guide)

### 2.3 Pauses and gaps

- **Subtitle-to-subtitle gaps (Netflix):** minimum **2 frames** between events at any frame rate; gaps should be either 2 frames or **half a second or more** — close intermediate gaps by extending the previous out-time ("chaining"). At 24 fps, no gap of 3–11 frames should remain. — *Netflix, Subtitle Timing Guidelines* §5, URL in §2.1.
- **Subtitle gaps (BBC):** if a gap is left between subtitles at a speech pause, it must be at least **1 second, preferably 1.5 seconds**; shorter gaps look "very jerky" and the time is usually better used for reading. — *BBC Subtitle Guidelines v1.2.5*, §4.5, https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/
- **Continuity punctuation for pauses:** use an ellipsis for a pause of **2 seconds or more** or trailing off; do not use ellipses when a sentence is merely split across continuous subtitles with a short/no pause (<2 s in the English guide). — *Netflix, English (USA) Timed Text Style Guide* §§I.3/II.5, URL in §2.2. (The Vietnamese guide states the same ellipsis rules without the explicit 2-second figure: §4, URL in §2.2.)
- Shot changes: bring in/out-times to the shot change when within half a second of it; subtitles may cross a shot change only when the dialogue does; keep a 2-frame minimum gap from the cut when mismatched. — *Netflix, Subtitle Timing Guidelines* §§2–4, URL in §2.1; *BBC Subtitle Guidelines* §6, URL above.

### 2.4 Reading speed: CPS and WPM

Reading speed is computed **per subtitle event** (and as a file average); **spaces and punctuation count** toward both character count and CPS. — *Netflix, "How is reading speed measured? Do punctuation and spaces count?"*, https://partnerhelp.netflixstudios.com/hc/en-us/articles/115001352212-How-is-reading-speed-measured-Do-punctuation-and-spaces-count

Numeric limits:

| Source | Adult | Children | Unit / note |
|---|---|---|---|
| Netflix English (USA) | up to **20 CPS** | up to **17 CPS** | §§I.14/II.17, URL in §2.2 |
| Netflix Vietnamese | up to **17 CPS** | up to **13 CPS** | §14 of the Vietnamese guide, URL in §2.2. Vietnamese SDH may rise to 20 CPS adult / 17 CPS children (§21) |
| BBC | **160–180 WPM** recommended (= **0.33–0.375 s/word**); target minimum display ≈ **0.3 s/word** (e.g. 1.2 s for 4 words) | — | §4/§4.1, https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/ |

BBC adds that timings are an editorial decision: give more time for unfamiliar words, several speakers, labels, visuals/graphics, placed subtitles, long figures, shot changes and slow speech; give less only for defined reasons (shot changes, lip-read words, catchwords, humour, critical information, very technical items). — *BBC Subtitle Guidelines v1.2.5*, §§4.2–4.3, URL above.

### 2.5 Duration limits (subtitles)

- Netflix general: minimum **5/6 s** per event (20 frames at 24 fps), maximum **7 s** per event. — *Netflix, Timed Text Style Guide: General Requirements* §1, https://partnerhelp.netflixstudios.com/hc/en-us/articles/215758617
- Netflix timing guide: reserve the 20-frame minimum for one/two-word subtitles and extend longer subtitles where possible. — *Netflix, Subtitle Timing Guidelines* §3, URL in §2.1.
- BBC expresses minimum duration through reading time (≈0.3 s/word, §4.1) rather than a single fixed floor, URL in §2.4.

## 3. Translation of lines for dubbing

### 3.1 Intent first, lip-sync second (except close-ups/"Key Moments")

- Preserving original intent is the priority; adapters make judgement calls when perfect lip-sync cannot be achieved simultaneously — except in identified close-up "Key Moments," where lip-sync must not be compromised. — *Netflix, Dubbing Creative Guidelines – Films & Series* (Lip Sync & Intent), URL in §1.
- Reword to improve sync using alternate colloquial expressions, provided basic meaning and intent stay consistent. — *Netflix, Dubbing Guiding Principles* (Key Moments), URL in §1.
- The adapter's brief: honour creative intent and cultural references, get as close to perfect sync as possible **except for VO dubs**, and sound natural in the target language in wording and phrasing. — *Netflix, Dubbing Guiding Principles* (Adaptation), URL in §1.

### 3.2 Condensation under time/space pressure

- For subtitles/SDH: truncating dialogue is limited to cases where reading speed and synchronicity are an issue; when editing for reading speed, favour **text reduction, deletion and condensing**; do not simplify or water down otherwise, and (for SDH) do not paraphrase away from the audio. — *Netflix, English (USA) Timed Text Style Guide* §I.1, URL in §2.2.
- BBC's counterweight: prefer verbatim subtitles; if there is time for verbatim speech, do not edit unnecessarily; never deprive the viewer of words when time allows. — *BBC Subtitle Guidelines v1.2.5*, §§2.1–2.2, URL in §2.4.
- Where constraints conflict, BBC prioritises well-edited text and timing over line-break aesthetics. — *BBC Subtitle Guidelines v1.2.5*, §3.10, URL in §2.4.

### 3.3 Register, tone, colloquialism

- Match tone, register, class and formality equivalently in the target language; replicate the tone while remaining relevant to the target audience. — *Netflix, Vietnamese Timed Text Style Guide* §20, URL in §2.2; same rule in *English (USA) Timed Text Style Guide* §II.21, URL in §2.2.
- Use colloquial language when the content justifies it (unless period piece / deliberately dated speech); rewrite casual lines so they sound natural in the target language and avoid repetitions that sound awkward when carried over. — *Netflix, Dubbing Creative Guidelines – Films & Series* (Colloquialisms), URL in §1; *Nonfiction/Unscripted* (Simul Sync → Adaptation), URL in §1.
- Render profanity faithfully at equivalent severity/intent; do not soften or censor (subject to local law); avoid literal translations that become stronger or weaker. — *Netflix, Dubbing Creative Guidelines – Films & Series* (Censorship), URL in §1; *Vietnamese Timed Text Style Guide* §20, URL in §2.2.
- Research topic vocabulary so the dubbed version keeps the same level of verbal expertise, and align pronunciation of special terms across all contributors. — *Netflix, Dubbing Creative Guidelines – Films & Series* (Research), URL in §1.

### 3.4 Names, repetitions, numbers, brands

- Proper names are not translated unless an approved translation exists; nicknames only when meaning is clear and contextually fitting (do not translate literally if it does not fit the story). — *Netflix, Vietnamese Timed Text Style Guide* §3, URL in §2.2.
- Repetitions (Vietnamese subs): do not translate words/phrases repeated more than once by the same speaker; if repeated twice in a row, time to the audio but translate once (exceptions: changed tone/mood, song/poem rhythm). — *Netflix, Vietnamese Timed Text Style Guide* §15, URL in §2.2.
- Numbers (Vietnamese): spell out 1–10, numerals above 10, always spell out a sentence-initial number; conversions to metric unless the original unit is plot-relevant; decimal comma and thousands separator point (e.g. "2,5 triệu", "1.000 đồng"). — *Netflix, Vietnamese Timed Text Style Guide* §12, URL in §2.2.
- Currency amounts in dialogue are **not converted**; brand names keep the same name, use the local-territory name, or use a generic term — never swap in another company's trademark. — *Netflix, Timed Text Style Guide: General Requirements* §§9–10, URL in §2.5; *Vietnamese Timed Text Style Guide* §20, URL in §2.2.

## 4. Subtitle segment display

### 4.1 Numeric limits by source

| Parameter | Netflix English (USA) | Netflix Vietnamese | BBC |
|---|---|---|---|
| Max characters per line | **42** (§§I.2/II.3) | **42** (§2) | Broadcast: **37** fixed-width (Teletext constraint: 3 of 40 bytes are control codes). Online: width-based — 68% of width for 16:9 landscape; 90% for 4:3, 1:1 and 9:16 (§3.1) |
| Max lines per subtitle | **2** (§§I.10/II.13) | **2** (§11) | **2** for landscape/square; **3** recommended for vertical 9:16 (§3.3) |
| Reading speed | 20 CPS adult / 17 CPS children | 17 CPS adult / 13 CPS children (SDH: 20/17) | 160–180 WPM; ≈0.3 s/word minimum target |
| Min duration | 5/6 s per event (General Req. §1) | (General Req. applies) | ≈0.3 s × words (§4.1) |
| Max duration | 7 s per event | (General Req. applies) | — |
| Inter-subtitle gap | ≥2 frames; either 2 frames or ≥0.5 s ("chaining") | (Timing Guidelines apply) | If a gap is left: ≥1 s, preferably 1.5 s (§4.5) |

Source URLs: Netflix English https://partnerhelp.netflixstudios.com/hc/en-us/articles/217350977-English-USA-Timed-Text-Style-Guide · Netflix Vietnamese https://partnerhelp.netflixstudios.com/hc/en-us/articles/220447048-Vietnamese-Timed-Text-Style-Guide · Netflix General Requirements https://partnerhelp.netflixstudios.com/hc/en-us/articles/215758617 · Netflix Timing Guidelines https://partnerhelp.netflixstudios.com/hc/en-us/articles/360051554394-Timed-Text-Style-Guide-Subtitle-Timing-Guidelines · BBC https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/

BBC's online equivalence example: 37 characters in a 75%-width region of a 16:9 video corresponds to roughly **25 characters** in a 90%-width region of a vertical 9:16 video; with proportional fonts, character width ("lilly" vs "mummy") changes how many fit. — *BBC Subtitle Guidelines v1.2.5*, §3.1, URL above.

### 4.2 Line breaks

- Keep text to one line unless it exceeds the character limit. Prefer a **bottom-heavy pyramid** when two lines are needed; avoid leaving just one or two words on the top line. — *Netflix, Vietnamese Timed Text Style Guide* §11, URL in §4.1 (identical rule in English guide §§I.10/II.13).
- Break after punctuation, before conjunctions, before prepositions. Do not separate: noun from article, noun from adjective, first from last name, verb from subject pronoun, prepositional verb from its preposition, verb from auxiliary/reflexive/negation. — *Netflix, Timed Text Style Guide: General Requirements* §4, URL in §4.1.
- BBC: break at natural points; consider the image and speaker positioning; a subtitle should normally be a single sentence. — *BBC Subtitle Guidelines v1.2.5*, §§3.2–3.7, URL in §4.1.

### 4.3 Positioning and styling

- Netflix general: subtitles centre-justified at top or bottom of screen; avoid overlapping on-screen text; if overlap is unavoidable, place where it is easier to read (Vietnamese guide: prefer bottom, avoid mouths/faces and important lower-third action, and raise a whole credit sequence consistently rather than jumping up and down). — *Netflix, General Requirements* §5, URL in §4.1; *Vietnamese Timed Text Style Guide* §18, URL in §4.1.
- Font (Netflix Vietnamese): Arial as generic placeholder for proportional sans-serif; size relative to resolution and to fitting 42 characters across the screen; white text. — *Vietnamese Timed Text Style Guide* §7, URL in §4.1.
- TTML technical basis (Netflix): percentage values only, `tts:textAlign`/`tts:displayAlign` for positioning, `tts:fontSize` 100%. — *Netflix, General Requirements* §13, URL in §4.1.

### 4.4 Format specifications vs editorial guides

Editorial limits (CPL/CPS/min-duration) come from broadcaster/platform guides above. The carriage formats themselves define timing, positioning and styling *mechanisms*, not reading-speed editorial rules:

- **EBU-TT-D (EBU Tech 3380)** is the EBU-TT distribution profile for subtitles over IP-based networks, TTML-based; BBC requires online files to conform to it, with programme-relative timing from 00:00:00.000 and timebase `media`. BBC's sample EBU-TT file declares `documentMaximumNumberOfDisplayableCharacterInAnyRow` = 37. — *EBU, Tech 3380: EBU-TT-D Subtitling Distribution Format*, https://tech.ebu.ch/publications/tech3380 (PDF: https://tech.ebu.ch/docs/tech/tech3380.pdf) · *BBC Subtitle Guidelines* §2.3 and sample file, https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/sample-ebutt-prepared.html
- **WebVTT (W3C)** defines cues as text with start/end timestamps, plus cue settings (`line`, `position`, `size`, `align`, `vertical`, `region`) and CSS styling via `::cue`; explicit line breaks are honoured and user agents wrap as needed — authors are encouraged to write cues on one line unless a break is definitely necessary. The spec prescribes no CPL/CPS editorial limits. — *W3C, WebVTT: The Web Video Text Tracks Format*, https://w3c.github.io/webvtt/ (§1.2 line breaking, §1.3 styling, §1.4 cue settings)

## 5. Derived application: Vietnamese TTS voice-over workflow

The following are applications of the cited rules to a foreign-language → Vietnamese TTS voice-over pipeline. They are recommendations derived from §2–§4, not quotations.

1. **Segment by clause/sentence, timed to the original waveform.** Split source speech at clause/phrase boundaries that fall inside the utterance (§3.9 BBC segmentation, §2.2 above); keep each segment a single speaker and a contained sentence where possible (Netflix dual-speaker rule, §2.2).
2. **Choose VO timing for TTS.** Let the original voice be heard **1–3 s** before the TTS line starts (shorter lines may need proportionally less), and end the TTS line **no later than the original end** (Nonfiction VO rules, §2.1). For on-camera speech, a ~1 s pre-lap is the simul-sync reference point.
3. **Condense the Vietnamese translation to fit the segment.** The binding constraint is whichever bites first: (a) segment duration for speech — the translation must be speakable at natural TTS speed inside the original window; (b) reading speed for the matching subtitle — **≤17 CPS** for Vietnamese adult content (Netflix VN §14), counting spaces and punctuation. If the faithful translation is too long, condense (reduce/delete/condense, Netflix EN §I.1) rather than speeding the voice up unnaturally; borrow time from a neighbouring segment only within the shot-change/gap rules (§2.3).
4. **Register and meaning.** Preserve intent, tone, register, class and formality equivalently in Vietnamese (§3.3); keep profanity at equivalent severity; keep names/brands/currency unconverted (§3.4); apply Vietnamese number formatting (spell out 1–10, decimal comma, thousands point, §12 VN guide).
5. **Subtitle display per event.** ≤**42 characters/line**, ≤**2 lines**, bottom-heavy pyramid breaks (§4.2); centre-justified at bottom, avoiding mouths/faces/lower-third action (§4.3); min duration **5/6 s**, max **7 s** (§2.5); gaps either 2 frames or ≥0.5 s — chain smaller gaps (§2.3); extend out-time ~0.5 s past speech end when nothing follows and no shot change intervenes (§2.1); ellipsis only for pauses ≥2 s (§2.3).
6. **QC the file numerically.** For every event compute CPS = (characters incl. spaces/punctuation) ÷ duration and enforce the §14 Vietnamese limit per event, not just on average (Netflix reading-speed measurement, §2.4); then watch the full programme end-to-end (Netflix Timing Guidelines introduction, §2.1).

## 6. Source list (primary only)

1. Netflix — *English (USA) Timed Text Style Guide*: https://partnerhelp.netflixstudios.com/hc/en-us/articles/217350977-English-USA-Timed-Text-Style-Guide
2. Netflix — *Vietnamese Timed Text Style Guide*: https://partnerhelp.netflixstudios.com/hc/en-us/articles/220447048-Vietnamese-Timed-Text-Style-Guide
3. Netflix — *Timed Text Style Guide: General Requirements*: https://partnerhelp.netflixstudios.com/hc/en-us/articles/215758617
4. Netflix — *Timed Text Style Guide: Subtitle Timing Guidelines*: https://partnerhelp.netflixstudios.com/hc/en-us/articles/360051554394-Timed-Text-Style-Guide-Subtitle-Timing-Guidelines
5. Netflix — *How is reading speed measured?*: https://partnerhelp.netflixstudios.com/hc/en-us/articles/115001352212-How-is-reading-speed-measured-Do-punctuation-and-spaces-count
6. Netflix — *Dubbing Guiding Principles*: https://partnerhelp.netflixstudios.com/hc/en-us/articles/10258052221459-Dubbing-Guiding-Principles
7. Netflix — *Dubbing Creative Guidelines – Films & Series*: https://partnerhelp.netflixstudios.com/hc/en-us/articles/10258693072403-Dubbing-Creative-Guidelines-Films-Series
8. Netflix — *Dubbing Creative Guidelines – Nonfiction/Unscripted (English)*: https://partnerhelp.netflixstudios.com/hc/en-us/articles/11220999686163-Dubbing-Creative-Guidelines-Nonfiction-Unscripted-English
9. BBC — *Subtitle Guidelines v1.2.5*: https://www.bbc.co.uk/accessibility/forproducts/guides/subtitles/
10. EBU — *Tech 3380: EBU-TT-D Subtitling Distribution Format*: https://tech.ebu.ch/publications/tech3380
11. W3C — *WebVTT: The Web Video Text Tracks Format*: https://w3c.github.io/webvtt/
