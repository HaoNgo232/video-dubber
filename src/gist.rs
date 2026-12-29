//! Listen-only gist-comprehension harness, P-mode v1 (finished product
//! lessons). A same-person spot-checker listens to short `.vi.m4a` segments
//! with no subtitles and answers frozen Vietnamese multiple-choice questions
//! per segment. This module builds the leak-safe packet plus the scorer-only
//! key, and scores a filled packet against that key. It makes no LLM calls.
//!
//! Schemas (v1):
//!
//! - Frozen questions artifact (`gist-questions.json`, builder input):
//!   `{"schema_version":1,"segments":{"g0001":{"questions":[{"qid":"g0001-q1",
//!   "prompt_vi":"...","options":{"A":"...","B":"...","C":"...","D":"..."},
//!   "correct":"B","kind":"gist"|"must_keep_probe","checked":true}]}}}`
//!   Segment ids `gNNNN` are assigned in plan order (lessons in sorted path
//!   order, segments in timeline order) before any shuffle, and question ids
//!   must be `{segment_id}-q{n}` in order. `checked` must be `true` for every
//!   question: the same person spot-checks the questions before listening.
//! - Packet (`gist-packet.jsonl`, one record per line, presentation order):
//!   `{"segment_id":"gNNNN","audio_file":"audio/gNNNN.wav","duration_s":…,
//!   "questions":[{"qid":"…","prompt_vi":"…","options":{"A":…},
//!   "choice":null,"answered":false}]}`. The packet carries no source or
//!   reference text, stratum, lesson id, cue id, or arm marker anywhere.
//! - Key (`gist-key.json`, scorer only, keys sorted):
//!   `{segment_id:{qid:correct_letter},"__meta__":{seed,lessons:[…]}}` where
//!   each meta lesson row is one segment's scorer-only provenance:
//!   `{lesson_id,segment_id,cue_ids,stratum:null,cut_start_ms,cut_end_ms,
//!   audio_sha256,kinds:{qid:kind}}`. `audio_sha256` is the SHA-256 of the
//!   source `.vi.m4a` bytes; `kinds` lives here because the packet must not
//!   leak it, while the scorer reports accuracy by kind.
//! - Filled answers: the packet JSONL with `choice` set to a letter `A`–`D`
//!   and `answered` set to `true` (or left `null`/`false` while unanswered).
//!
//! Segment plan: product lessons are discovered as `*.vi.srt` under the
//! audio directory (recursively, sorted by path); each needs its sibling
//! `*.vi.m4a`. Timings come from the `.vi.srt` cues, and a segment is one
//! merged utterance (engine merge predicate) extended to the next whole
//! merged utterance only while it is under 6s, never past a 20s total cut.

use crate::adapters::apply_no_window;
use crate::engine::SAMPLE_RATE;
use crate::measurement::{classify_utterance_boundary_kind, CueBoundaryKind};
use crate::srt::{parse_srt_file, SrtEntry};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const GIST_MERGED_MIN_SEGMENT_MS: u64 = 6_000;
pub const GIST_MAX_SEGMENT_MS: u64 = 20_000;
pub const GIST_KIND_GIST: &str = "gist";
pub const GIST_KIND_MUST_KEEP_PROBE: &str = "must_keep_probe";
const OPTION_LETTERS: [&str; 4] = ["A", "B", "C", "D"];

/// One frozen question in the builder-input artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GistQuestionSpec {
    pub qid: String,
    pub prompt_vi: String,
    pub options: BTreeMap<String, String>,
    pub correct: String,
    pub kind: String,
    #[serde(default)]
    pub checked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GistSegmentQuestions {
    #[serde(default)]
    pub questions: Vec<GistQuestionSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GistQuestionsArtifact {
    pub schema_version: u32,
    #[serde(default)]
    pub segments: BTreeMap<String, GistSegmentQuestions>,
}

/// Packet question options, in A–D order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GistOptions {
    #[serde(rename = "A")]
    pub a: String,
    #[serde(rename = "B")]
    pub b: String,
    #[serde(rename = "C")]
    pub c: String,
    #[serde(rename = "D")]
    pub d: String,
}

/// One question as shipped to (and filled in by) the listener.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GistPacketQuestion {
    pub qid: String,
    pub prompt_vi: String,
    pub options: GistOptions,
    #[serde(default)]
    pub choice: Option<String>,
    #[serde(default)]
    pub answered: bool,
}

/// One packet record, in presentation order. Leak-safe by construction: no
/// source/reference text, stratum, lesson, cue, or arm fields exist here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GistPacketRecord {
    pub segment_id: String,
    pub audio_file: String,
    pub duration_s: f64,
    pub questions: Vec<GistPacketQuestion>,
}

/// Scorer-only per-segment provenance row stored under the key's `__meta__`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GistKeyLesson {
    #[serde(default)]
    pub lesson_id: String,
    #[serde(default)]
    pub segment_id: String,
    #[serde(default)]
    pub cue_ids: Vec<String>,
    #[serde(default)]
    pub stratum: Option<String>,
    #[serde(default)]
    pub cut_start_ms: u64,
    #[serde(default)]
    pub cut_end_ms: u64,
    #[serde(default)]
    pub audio_sha256: String,
    #[serde(default)]
    pub kinds: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct GistKeyMeta {
    seed: u64,
    #[serde(default)]
    lessons: Vec<GistKeyLesson>,
}

/// Parsed gist key: segment -> (qid -> correct letter), plus scorer meta.
#[derive(Debug, Clone, PartialEq)]
pub struct GistKey {
    pub segments: BTreeMap<String, BTreeMap<String, String>>,
    pub seed: u64,
    pub lessons: Vec<GistKeyLesson>,
}

/// One planned segment within a single lesson, before global id assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LessonSegmentPlan {
    pub lesson_id: String,
    pub cue_ids: Vec<String>,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GistBuildSummary {
    pub segments: usize,
    pub questions: usize,
    pub seed: u64,
    pub packet_path: PathBuf,
    pub key_path: PathBuf,
    pub guide_path: PathBuf,
    pub audio_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GistLessonScore {
    pub lesson_id: String,
    pub questions: usize,
    pub correct: usize,
    pub accuracy: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GistKindScore {
    pub questions: usize,
    pub correct: usize,
    pub accuracy: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GistWrongAnswer {
    pub segment_id: String,
    pub qid: String,
    pub cue_ids: Vec<String>,
    pub stratum: Option<String>,
    pub correct: String,
    pub chosen: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GistScoreReport {
    pub schema_version: u32,
    pub verdict: String,
    pub segments: usize,
    pub questions: usize,
    pub correct: usize,
    pub accuracy: Option<f64>,
    pub by_lesson: Vec<GistLessonScore>,
    pub by_stratum: BTreeMap<String, GistKindScore>,
    pub by_kind: BTreeMap<String, GistKindScore>,
    pub wrong: Vec<GistWrongAnswer>,
    pub errors: Vec<String>,
}

fn rate_of(correct: usize, questions: usize) -> Option<f64> {
    if questions == 0 {
        None
    } else {
        Some(correct as f64 / questions as f64)
    }
}

fn normalize_letter(raw: &str) -> Option<String> {
    let letter = raw.trim().to_ascii_uppercase();
    if letter.chars().count() == 1 && OPTION_LETTERS.contains(&letter.as_str()) {
        Some(letter)
    } else {
        None
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn parse_questions_artifact(raw: &str) -> Result<GistQuestionsArtifact, String> {
    let artifact: GistQuestionsArtifact =
        serde_json::from_str(raw).map_err(|e| format!("invalid gist-questions JSON: {e}"))?;
    if artifact.schema_version != 1 {
        return Err(format!(
            "unsupported gist-questions schema_version {} (expected 1)",
            artifact.schema_version
        ));
    }
    Ok(artifact)
}

pub fn load_gist_questions(path: &Path) -> Result<GistQuestionsArtifact, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("cannot read gist questions {}: {e}", path.display()))?;
    parse_questions_artifact(&raw)
}

/// Parses a gist key: top-level segment maps plus the `__meta__` object.
pub fn parse_gist_key(raw: &str) -> Result<GistKey, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid gist-key JSON: {e}"))?;
    let root = value
        .as_object()
        .ok_or_else(|| "invalid gist-key JSON: top level must be an object".to_string())?;
    let meta_value = root
        .get("__meta__")
        .ok_or_else(|| "invalid gist key: missing __meta__".to_string())?;
    let meta: GistKeyMeta = serde_json::from_value(meta_value.clone())
        .map_err(|e| format!("invalid gist key __meta__: {e}"))?;
    let mut segments: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (segment_id, entry) in root {
        if segment_id == "__meta__" {
            continue;
        }
        let answers = entry.as_object().ok_or_else(|| {
            format!("invalid gist key: segment {segment_id} must map qids to letters")
        })?;
        let mut letters = BTreeMap::new();
        for (qid, letter) in answers {
            let letter = letter.as_str().unwrap_or("");
            let letter = normalize_letter(letter).ok_or_else(|| {
                format!("invalid gist key: {segment_id}/{qid} has no valid correct letter")
            })?;
            letters.insert(qid.clone(), letter);
        }
        segments.insert(segment_id.clone(), letters);
    }
    Ok(GistKey {
        segments,
        seed: meta.seed,
        lessons: meta.lessons,
    })
}

pub fn load_gist_key(path: &Path) -> Result<GistKey, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("cannot read gist key {}: {e}", path.display()))?;
    parse_gist_key(&raw)
}

/// Parses a packet (or filled packet) as JSONL, one record per line.
pub fn parse_answers_packet(raw: &str) -> Result<Vec<GistPacketRecord>, String> {
    let mut records = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let record: GistPacketRecord = serde_json::from_str(line)
            .map_err(|e| format!("invalid gist packet line {}: {e}", i + 1))?;
        records.push(record);
    }
    Ok(records)
}

pub fn load_answers_packet(path: &Path) -> Result<Vec<GistPacketRecord>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("cannot read gist answers {}: {e}", path.display()))?;
    parse_answers_packet(&raw)
}

struct Utterance {
    start_ms: u64,
    end_ms: u64,
    text: String,
    speaker: Option<String>,
    cue_ids: Vec<String>,
}

/// Pure per-lesson segment plan from parsed `.vi.srt` entries. First the
/// entries are merged into utterances with the engine merge predicate, then
/// each utterance becomes a segment extended to the next whole utterance
/// only while it is under 6s and the combined cut stays within 20s. A cut
/// therefore never lands inside a merged utterance.
pub fn plan_lesson_segments(lesson_id: &str, entries: &[SrtEntry]) -> Vec<LessonSegmentPlan> {
    let mut utterances: Vec<Utterance> = Vec::new();
    for entry in entries {
        let cue_id = format!("{}#{}", lesson_id, entry.index);
        if let Some(last) = utterances.last_mut() {
            let last_dur = last.end_ms.saturating_sub(last.start_ms);
            let gap = entry.start_ms.saturating_sub(last.end_ms);
            let combined_dur = entry.end_ms.saturating_sub(last.start_ms);
            let boundary_kind =
                classify_utterance_boundary_kind(&last.text, Some(entry.text.as_str()));
            let speakers_compatible = match (&last.speaker, &entry.speaker) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            };
            // Merge predicate duplicated from src/engine.rs:2279-2284 in
            // `merge_short_entries_for_tts` (ticket 11 form): last_dur<2000
            // && gap<=1000 && combined<=12000 && tail not SentenceTerminal
            // && speakers compatible. Keep in sync with that source.
            if last_dur < 2000
                && gap <= 1000
                && combined_dur <= 12000
                && boundary_kind != CueBoundaryKind::SentenceTerminal
                && speakers_compatible
            {
                last.end_ms = last.end_ms.max(entry.end_ms);
                if !last.text.ends_with(['.', '!', '?', ',', ';']) {
                    last.text.push(',');
                }
                last.text.push(' ');
                last.text.push_str(entry.text.trim());
                last.cue_ids.push(cue_id);
                continue;
            }
        }
        utterances.push(Utterance {
            start_ms: entry.start_ms,
            end_ms: entry.end_ms,
            text: entry.text.clone(),
            speaker: entry.speaker.clone(),
            cue_ids: vec![cue_id],
        });
    }

    let mut segments = Vec::new();
    let mut i = 0;
    while i < utterances.len() {
        let start_ms = utterances[i].start_ms;
        let mut end_ms = utterances[i].end_ms;
        let mut cue_ids = utterances[i].cue_ids.clone();
        let mut j = i;
        while end_ms.saturating_sub(start_ms) < GIST_MERGED_MIN_SEGMENT_MS {
            let Some(next) = utterances.get(j + 1) else {
                break;
            };
            if next.end_ms.saturating_sub(start_ms) > GIST_MAX_SEGMENT_MS {
                break;
            }
            j += 1;
            end_ms = next.end_ms;
            cue_ids.extend(next.cue_ids.iter().cloned());
        }
        segments.push(LessonSegmentPlan {
            lesson_id: lesson_id.to_string(),
            cue_ids,
            start_ms,
            end_ms,
        });
        i = j + 1;
    }
    segments
}

struct Xorshift64Star {
    state: u64,
}

impl Xorshift64Star {
    fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9e37_79b9_7f4a_7c15
            } else {
                seed
            },
        }
    }

    fn next_u64(&mut self) -> u64 {
        // Same xorshift64* step as src/golden.rs:515-521 (no new deps).
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
}

fn seeded_shuffle<T>(items: &mut [T], rng: &mut Xorshift64Star) {
    if items.len() < 2 {
        return;
    }
    for i in (1..items.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

/// Presentation order: shuffle each lesson's segments with one seeded RNG
/// stream (lessons in plan order), then interleave round-robin by lesson.
fn presentation_order(planned: &[PlannedSegment], seed: u64) -> Vec<usize> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut group_of: HashMap<&str, usize> = HashMap::new();
    for (idx, seg) in planned.iter().enumerate() {
        let slot = *group_of.entry(seg.lesson_id.as_str()).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[slot].push(idx);
    }
    let mut rng = Xorshift64Star::new(seed);
    for group in &mut groups {
        seeded_shuffle(group, &mut rng);
    }
    let mut order = Vec::with_capacity(planned.len());
    let rounds = groups.iter().map(|g| g.len()).max().unwrap_or(0);
    for round in 0..rounds {
        for group in &groups {
            if let Some(&idx) = group.get(round) {
                order.push(idx);
            }
        }
    }
    order
}

pub fn ffmpeg_available() -> bool {
    let mut cmd = Command::new("ffmpeg");
    apply_no_window(&mut cmd);
    cmd.arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Extracts one segment from a product lesson audio file to a WAV at the
/// engine sample rate. Seek is placed after `-i` for accurate cuts.
pub fn extract_gist_segment(
    src: &Path,
    start_ms: u64,
    end_ms: u64,
    out: &Path,
) -> Result<(), String> {
    if end_ms <= start_ms {
        return Err(format!(
            "invalid gist segment cut {start_ms}..{end_ms}ms for {}",
            src.display()
        ));
    }
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let start_s = format!("{:.3}", start_ms as f64 / 1000.0);
    let end_s = format!("{:.3}", end_ms as f64 / 1000.0);
    let mut cmd = Command::new("ffmpeg");
    apply_no_window(&mut cmd);
    cmd.args(["-y", "-loglevel", "error", "-i"])
        .arg(src)
        .args(["-ss", &start_s, "-to", &end_s, "-vn", "-ac", "1", "-ar"])
        .arg(SAMPLE_RATE.to_string())
        .args(["-f", "wav"])
        .arg(out);
    let output = cmd
        .output()
        .map_err(|e| format!("failed to spawn ffmpeg for gist extraction: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffmpeg gist extraction failed for {}: {}",
            src.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

struct DiscoveredLesson {
    lesson_id: String,
    srt_path: PathBuf,
    audio_path: PathBuf,
}

fn discover_product_lessons(audio_dir: &Path) -> Result<Vec<DiscoveredLesson>, String> {
    if !audio_dir.is_dir() {
        return Err(format!(
            "gist audio dir {} is not a directory",
            audio_dir.display()
        ));
    }
    let mut srt_paths = Vec::new();
    for entry in walkdir::WalkDir::new(audio_dir).sort_by_file_name() {
        let entry = entry.map_err(|e| format!("cannot scan {}: {e}", audio_dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.to_lowercase().ends_with(".vi.srt") {
            srt_paths.push(path.to_path_buf());
        }
    }
    srt_paths.sort();
    let mut lessons = Vec::new();
    for srt_path in srt_paths {
        let rel = srt_path.strip_prefix(audio_dir).unwrap_or(&srt_path);
        let rel_display = rel.to_string_lossy().replace('\\', "/");
        let lesson_id = rel_display
            .strip_suffix(".vi.srt")
            .or_else(|| rel_display.strip_suffix(".VI.SRT"))
            .unwrap_or(&rel_display)
            .to_string();
        let stem = srt_path
            .to_string_lossy()
            .trim_end_matches(".vi.srt")
            .trim_end_matches(".VI.SRT")
            .to_string();
        lessons.push(DiscoveredLesson {
            lesson_id,
            srt_path,
            audio_path: PathBuf::from(format!("{stem}.vi.m4a")),
        });
    }
    Ok(lessons)
}

#[derive(Debug, Clone)]
struct PlannedSegment {
    segment_id: String,
    lesson_id: String,
    source_audio: PathBuf,
    cue_ids: Vec<String>,
    start_ms: u64,
    end_ms: u64,
}

fn validate_questions(
    artifact: &GistQuestionsArtifact,
    planned: &[PlannedSegment],
) -> Result<(), String> {
    let planned_ids: HashSet<&str> = planned.iter().map(|p| p.segment_id.as_str()).collect();
    let artifact_ids: HashSet<&str> = artifact.segments.keys().map(|s| s.as_str()).collect();
    let mut missing: Vec<&str> = planned_ids.difference(&artifact_ids).copied().collect();
    let mut extra: Vec<&str> = artifact_ids.difference(&planned_ids).copied().collect();
    missing.sort();
    extra.sort();
    if !missing.is_empty() || !extra.is_empty() {
        return Err(format!(
            "gist questions segment mismatch: missing {:?}, extra {:?}",
            missing, extra
        ));
    }

    let mut errors = Vec::new();
    for seg in planned {
        let questions = &artifact.segments[&seg.segment_id].questions;
        if questions.is_empty() {
            errors.push(format!("segment {} has no questions", seg.segment_id));
            continue;
        }
        for (i, q) in questions.iter().enumerate() {
            let expected_qid = format!("{}-q{}", seg.segment_id, i + 1);
            if q.qid != expected_qid {
                errors.push(format!(
                    "segment {} question {}: qid '{}' does not match expected '{}'",
                    seg.segment_id,
                    i + 1,
                    q.qid,
                    expected_qid
                ));
            }
            if q.prompt_vi.trim().is_empty() {
                errors.push(format!("question {} has empty prompt_vi", q.qid));
            }
            let keys: Vec<&str> = q.options.keys().map(|k| k.as_str()).collect();
            if keys != OPTION_LETTERS.to_vec() {
                errors.push(format!(
                    "question {} options must be exactly A/B/C/D, found {:?}",
                    q.qid, keys
                ));
            }
            let mut seen_texts: HashMap<String, String> = HashMap::new();
            for (letter, text) in &q.options {
                if text.trim().is_empty() {
                    errors.push(format!("question {} option {letter} is empty", q.qid));
                }
                let normalized = text.trim().to_lowercase();
                if let Some(other) = seen_texts.insert(normalized, letter.clone()) {
                    errors.push(format!(
                        "question {} has duplicate options {other} and {letter}",
                        q.qid
                    ));
                }
            }
            if normalize_letter(&q.correct).is_none() {
                errors.push(format!(
                    "question {} is missing a valid correct letter (found '{}')",
                    q.qid, q.correct
                ));
            }
            if q.kind != GIST_KIND_GIST && q.kind != GIST_KIND_MUST_KEEP_PROBE {
                errors.push(format!(
                    "question {} has invalid kind '{}' (expected gist or must_keep_probe)",
                    q.qid, q.kind
                ));
            }
            if !q.checked {
                errors.push(format!(
                    "unchecked question {} in segment {} (checked must be true)",
                    q.qid, seg.segment_id
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub fn listener_guide_content(segments: usize, questions: usize) -> String {
    format!(
        "# Listen-only gist check\n\n\
         You will hear {segments} short audio segments ({questions} questions in total).\n\n\
         Rules:\n\n\
         - Listen audio-only. Do not open subtitles or transcripts.\n\
         - Play each segment at most 2 times.\n\
         - After listening, fill in `choice` (one letter: A, B, C, or D) and set `answered` to `true` for every question on that segment.\n\
         - Do not consult transcripts, subtitles, or the answer key.\n\n\
         Replay policy: at most 2 plays per segment. If you are unsure after the second play, answer with your best guess and mark it answered.\n"
    )
}

fn write_text_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    fs::write(path, content).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn packet_options(spec: &GistQuestionSpec) -> GistOptions {
    GistOptions {
        a: spec.options["A"].clone(),
        b: spec.options["B"].clone(),
        c: spec.options["C"].clone(),
        d: spec.options["D"].clone(),
    }
}

/// Builds the packet, key, listener guide, and (unless disabled by tests)
/// the per-segment WAV files under `out_prefix`. Makes no LLM calls.
pub fn build_gist_packet(
    questions_path: &Path,
    audio_dir: &Path,
    out_prefix: &Path,
    seed: u64,
) -> Result<GistBuildSummary, String> {
    build_gist_packet_inner(questions_path, audio_dir, out_prefix, seed, true)
}

fn build_gist_packet_inner(
    questions_path: &Path,
    audio_dir: &Path,
    out_prefix: &Path,
    seed: u64,
    extract_audio: bool,
) -> Result<GistBuildSummary, String> {
    let artifact = load_gist_questions(questions_path)?;
    let lessons = discover_product_lessons(audio_dir)?;
    if lessons.is_empty() {
        return Err(format!(
            "no product lessons (*.vi.srt) found under {}",
            audio_dir.display()
        ));
    }
    let missing_audio: Vec<String> = lessons
        .iter()
        .filter(|l| !l.audio_path.is_file())
        .map(|l| format!("{} (expected {})", l.lesson_id, l.audio_path.display()))
        .collect();
    if !missing_audio.is_empty() {
        return Err(format!(
            "missing lesson audio (.vi.m4a) for lessons: {}",
            missing_audio.join(", ")
        ));
    }
    if extract_audio && !ffmpeg_available() {
        return Err("ffmpeg not found in PATH; cannot extract gist segments".to_string());
    }

    let mut planned: Vec<PlannedSegment> = Vec::new();
    for lesson in &lessons {
        let entries = parse_srt_file(&lesson.srt_path)
            .map_err(|e| format!("lesson {}: {e}", lesson.lesson_id))?;
        if entries.is_empty() {
            return Err(format!("lesson {} has no cues in {}", lesson.lesson_id, lesson.srt_path.display()));
        }
        for plan in plan_lesson_segments(&lesson.lesson_id, &entries) {
            let segment_id = format!("g{:04}", planned.len() + 1);
            planned.push(PlannedSegment {
                segment_id,
                lesson_id: lesson.lesson_id.clone(),
                source_audio: lesson.audio_path.clone(),
                cue_ids: plan.cue_ids,
                start_ms: plan.start_ms,
                end_ms: plan.end_ms,
            });
        }
    }
    validate_questions(&artifact, &planned)?;

    let audio_out_dir = out_prefix.join("audio");
    if extract_audio {
        fs::create_dir_all(&audio_out_dir)
            .map_err(|e| format!("cannot create {}: {e}", audio_out_dir.display()))?;
        for seg in &planned {
            extract_gist_segment(
                &seg.source_audio,
                seg.start_ms,
                seg.end_ms,
                &audio_out_dir.join(format!("{}.wav", seg.segment_id)),
            )
            .map_err(|e| format!("segment {}: {e}", seg.segment_id))?;
        }
    }

    let order = presentation_order(&planned, seed);
    let mut packet_text = String::new();
    let mut question_count = 0usize;
    for &idx in &order {
        let seg = &planned[idx];
        let specs = &artifact.segments[&seg.segment_id].questions;
        question_count += specs.len();
        let record = GistPacketRecord {
            segment_id: seg.segment_id.clone(),
            audio_file: format!("audio/{}.wav", seg.segment_id),
            duration_s: seg.end_ms.saturating_sub(seg.start_ms) as f64 / 1000.0,
            questions: specs
                .iter()
                .map(|spec| GistPacketQuestion {
                    qid: spec.qid.clone(),
                    prompt_vi: spec.prompt_vi.clone(),
                    options: packet_options(spec),
                    choice: None,
                    answered: false,
                })
                .collect(),
        };
        packet_text.push_str(&serde_json::to_string(&record).expect("packet record serializes"));
        packet_text.push('\n');
    }
    let packet_path = out_prefix.join("gist-packet.jsonl");
    write_text_file(&packet_path, &packet_text)?;

    let mut lesson_hashes: HashMap<String, String> = HashMap::new();
    let mut lessons_meta: Vec<serde_json::Value> = Vec::new();
    let mut key_segments: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for seg in &planned {
        let specs = &artifact.segments[&seg.segment_id].questions;
        let mut letters = BTreeMap::new();
        let mut kinds = BTreeMap::new();
        for spec in specs {
            letters.insert(
                spec.qid.clone(),
                normalize_letter(&spec.correct).expect("validated correct letter"),
            );
            kinds.insert(spec.qid.clone(), spec.kind.clone());
        }
        key_segments.insert(seg.segment_id.clone(), letters);
        let hash = match lesson_hashes.get(&seg.lesson_id) {
            Some(h) => h.clone(),
            None => {
                let bytes = fs::read(&seg.source_audio).map_err(|e| {
                    format!("cannot read lesson audio {}: {e}", seg.source_audio.display())
                })?;
                let hash = sha256_hex(&bytes);
                lesson_hashes.insert(seg.lesson_id.clone(), hash.clone());
                hash
            }
        };
        // Keys inserted in sorted order so the written key is sort_keys stable.
        let mut row = serde_json::Map::new();
        row.insert("audio_sha256".to_string(), serde_json::json!(hash));
        row.insert(
            "cue_ids".to_string(),
            serde_json::json!(seg.cue_ids),
        );
        row.insert("cut_end_ms".to_string(), serde_json::json!(seg.end_ms));
        row.insert("cut_start_ms".to_string(), serde_json::json!(seg.start_ms));
        row.insert(
            "kinds".to_string(),
            serde_json::to_value(kinds).expect("kinds serialize"),
        );
        row.insert("lesson_id".to_string(), serde_json::json!(seg.lesson_id));
        row.insert("segment_id".to_string(), serde_json::json!(seg.segment_id));
        row.insert("stratum".to_string(), serde_json::Value::Null);
        lessons_meta.push(serde_json::Value::Object(row));
    }
    let mut meta = serde_json::Map::new();
    meta.insert("lessons".to_string(), serde_json::json!(lessons_meta));
    meta.insert("seed".to_string(), serde_json::json!(seed));
    let mut key_root = serde_json::Map::new();
    key_root.insert("__meta__".to_string(), serde_json::Value::Object(meta));
    for (segment_id, letters) in &key_segments {
        key_root.insert(
            segment_id.clone(),
            serde_json::to_value(letters).expect("key letters serialize"),
        );
    }
    let key_path = out_prefix.join("gist-key.json");
    let key_text = format!(
        "{}\n",
        serde_json::to_string_pretty(&serde_json::Value::Object(key_root))
            .expect("key serializes")
    );
    write_text_file(&key_path, &key_text)?;

    let guide_path = out_prefix.join("listener-guide.md");
    write_text_file(
        &guide_path,
        &listener_guide_content(planned.len(), question_count),
    )?;

    Ok(GistBuildSummary {
        segments: planned.len(),
        questions: question_count,
        seed,
        packet_path,
        key_path,
        guide_path,
        audio_dir: audio_out_dir,
    })
}

#[derive(Default)]
struct ScoreCounter {
    questions: usize,
    correct: usize,
    answered: usize,
}

impl ScoreCounter {
    fn accuracy(&self) -> Option<f64> {
        if self.questions > 0 && self.answered == self.questions {
            rate_of(self.correct, self.questions)
        } else {
            None
        }
    }

    fn to_kind_score(&self) -> GistKindScore {
        GistKindScore {
            questions: self.questions,
            correct: self.correct,
            accuracy: self.accuracy(),
        }
    }
}

/// Scores a filled answers packet against a parsed key. Structural problems
/// (segment/qid id mismatches, duplicates, bad or inconsistent choices,
/// missing scorer meta for a segment with questions) are hard errors. A
/// zero-question segment needs no meta row. Present-but-unanswered questions
/// produce a `blocked_on_human_answers` report with null accuracy instead
/// of a partial score presented as final.
pub fn score_gist_answers(
    key: &GistKey,
    answers: &[GistPacketRecord],
) -> Result<GistScoreReport, String> {
    let mut answer_by_segment: HashMap<&str, &GistPacketRecord> = HashMap::new();
    for record in answers {
        if answer_by_segment
            .insert(record.segment_id.as_str(), record)
            .is_some()
        {
            return Err(format!(
                "duplicate segment {} in gist answers",
                record.segment_id
            ));
        }
    }
    let mut missing: Vec<&str> = key
        .segments
        .keys()
        .filter(|id| !answer_by_segment.contains_key(id.as_str()))
        .map(|s| s.as_str())
        .collect();
    let mut extra: Vec<&str> = answer_by_segment
        .keys()
        .filter(|id| !key.segments.contains_key(**id))
        .copied()
        .collect();
    missing.sort();
    extra.sort();
    if !missing.is_empty() || !extra.is_empty() {
        return Err(format!(
            "gist answers segment mismatch: missing {:?}, extra {:?}",
            missing, extra
        ));
    }

    let mut meta_by_segment: HashMap<&str, &GistKeyLesson> = HashMap::new();
    for row in &key.lessons {
        if meta_by_segment.insert(row.segment_id.as_str(), row).is_some() {
            return Err(format!(
                "duplicate gist key meta for segment {}",
                row.segment_id
            ));
        }
    }

    let mut total = ScoreCounter::default();
    let mut by_lesson: BTreeMap<String, ScoreCounter> = BTreeMap::new();
    let mut by_kind: BTreeMap<String, ScoreCounter> = BTreeMap::new();
    by_kind.insert(GIST_KIND_GIST.to_string(), ScoreCounter::default());
    by_kind.insert(
        GIST_KIND_MUST_KEEP_PROBE.to_string(),
        ScoreCounter::default(),
    );
    let mut wrong: Vec<GistWrongAnswer> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    for (segment_id, letters) in &key.segments {
        let record = answer_by_segment[segment_id.as_str()];
        let row = match meta_by_segment.get(segment_id.as_str()) {
            Some(row) => row,
            None if letters.is_empty() && record.questions.is_empty() => continue,
            None => {
                return Err(format!(
                    "gist key __meta__ has no lesson row for segment {segment_id}"
                ));
            }
        };
        by_lesson.entry(row.lesson_id.clone()).or_default();

        let mut seen_qids: HashSet<&str> = HashSet::new();
        for question in &record.questions {
            if !seen_qids.insert(question.qid.as_str()) {
                return Err(format!(
                    "duplicate question {} in gist answers segment {segment_id}",
                    question.qid
                ));
            }
        }
        let mut answer_qids: Vec<&str> = seen_qids.iter().copied().collect();
        answer_qids.sort();
        let mut key_qids: Vec<&str> = letters.keys().map(|q| q.as_str()).collect();
        key_qids.sort();
        if answer_qids != key_qids {
            return Err(format!(
                "gist answers question mismatch in segment {segment_id}: key {:?}, answers {:?}",
                key_qids, answer_qids
            ));
        }

        for question in &record.questions {
            let correct_letter = letters
                .get(&question.qid)
                .expect("qid set validated above")
                .clone();
            let kind = row.kinds.get(&question.qid).ok_or_else(|| {
                format!(
                    "gist key __meta__ has no kind for {segment_id}/{}",
                    question.qid
                )
            })?;
            if kind != GIST_KIND_GIST && kind != GIST_KIND_MUST_KEEP_PROBE {
                return Err(format!(
                    "gist key __meta__ kind '{}' for {segment_id}/{} is invalid",
                    kind, question.qid
                ));
            }
            let chosen = question
                .choice
                .as_deref()
                .map(|c| c.trim().to_ascii_uppercase())
                .filter(|c| !c.is_empty());
            if let Some(letter) = &chosen {
                if normalize_letter(letter).is_none() {
                    return Err(format!(
                        "bad choice '{}' for {segment_id}/{} (expected A, B, C, or D)",
                        letter, question.qid
                    ));
                }
            }
            let (answered, is_correct) = match (&chosen, question.answered) {
                (Some(letter), true) => (true, *letter == correct_letter),
                (None, false) => (false, false),
                (Some(_), false) => {
                    return Err(format!(
                        "inconsistent answer for {segment_id}/{}: choice set but answered is false",
                        question.qid
                    ));
                }
                (None, true) => {
                    return Err(format!(
                        "inconsistent answer for {segment_id}/{}: answered is true but choice is empty",
                        question.qid
                    ));
                }
            };

            let lesson_counter = by_lesson.entry(row.lesson_id.clone()).or_default();
            let kind_counter = by_kind.entry(kind.clone()).or_default();
            for counter in [&mut total, lesson_counter, kind_counter] {
                counter.questions += 1;
                if answered {
                    counter.answered += 1;
                }
                if is_correct {
                    counter.correct += 1;
                }
            }
            if !answered {
                errors.push(format!("unanswered: {segment_id}/{}", question.qid));
            } else if !is_correct {
                wrong.push(GistWrongAnswer {
                    segment_id: segment_id.clone(),
                    qid: question.qid.clone(),
                    cue_ids: row.cue_ids.clone(),
                    stratum: row.stratum.clone(),
                    correct: correct_letter,
                    chosen: chosen.expect("answered implies choice"),
                });
            }
        }
    }

    let blocked = !errors.is_empty();
    Ok(GistScoreReport {
        schema_version: 1,
        verdict: if blocked {
            "blocked_on_human_answers".to_string()
        } else {
            "gist_scored".to_string()
        },
        segments: key.segments.len(),
        questions: total.questions,
        correct: total.correct,
        accuracy: if blocked {
            None
        } else {
            rate_of(total.correct, total.questions)
        },
        by_lesson: by_lesson
            .into_iter()
            .map(|(lesson_id, counter)| GistLessonScore {
                lesson_id,
                questions: counter.questions,
                correct: counter.correct,
                accuracy: counter.accuracy(),
            })
            .collect(),
        by_stratum: BTreeMap::new(),
        by_kind: by_kind
            .into_iter()
            .map(|(kind, counter)| (kind, counter.to_kind_score()))
            .collect(),
        wrong,
        errors,
    })
}

pub fn score_gist_files(
    key_path: &Path,
    answers_path: &Path,
) -> Result<GistScoreReport, String> {
    let key = load_gist_key(key_path)?;
    let answers = load_answers_packet(answers_path)?;
    score_gist_answers(&key, &answers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::wav_duration_secs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn entry(index: usize, start_ms: u64, end_ms: u64, text: &str, speaker: Option<&str>) -> SrtEntry {
        SrtEntry {
            index,
            start_ms,
            end_ms,
            text: text.to_string(),
            tts_text: None,
            speaker: speaker.map(|s| s.to_string()),
        }
    }

    struct TempWorkDir(PathBuf);

    impl TempWorkDir {
        fn new(name: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "video_dubber_gist_{name}_{}_{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp work dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempWorkDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_lesson(dir: &Path, name: &str, srt: &str, with_audio: bool) -> PathBuf {
        fs::create_dir_all(dir).expect("create lesson dir");
        fs::write(dir.join(format!("{name}.vi.srt")), srt).expect("write lesson srt");
        if with_audio {
            fs::write(dir.join(format!("{name}.vi.m4a")), b"dummy-audio-bytes")
                .expect("write lesson audio");
        }
        dir.join(format!("{name}.vi.srt"))
    }

    fn srt_block(index: usize, start_ms: u64, end_ms: u64, text: &str) -> String {
        format!(
            "{index}\n{} --> {}\n{text}\n\n",
            crate::srt::format_timestamp_ms(start_ms),
            crate::srt::format_timestamp_ms(end_ms)
        )
    }

    fn question_json(qid: &str, correct: &str, kind: &str, checked: bool) -> String {
        format!(
            r#"{{"qid":"{qid}","prompt_vi":"Câu hỏi {qid}?","options":{{"A":"một","B":"hai","C":"ba","D":"bốn"}},"correct":"{correct}","kind":"{kind}","checked":{checked}}}"#
        )
    }

    fn artifact_json(segments: &[(&str, Vec<String>)]) -> String {
        let parts: Vec<String> = segments
            .iter()
            .map(|(segment_id, questions)| {
                format!(
                    r#""{segment_id}":{{"questions":[{}]}}"#,
                    questions.join(",")
                )
            })
            .collect();
        format!(
            r#"{{"schema_version":1,"segments":{{{}}}}}"#,
            parts.join(",")
        )
    }

    fn one_segment_lesson() -> String {
        srt_block(1, 0, 7_000, "Câu duy nhất.")
    }

    fn write_questions(dir: &Path, json: &str) -> PathBuf {
        let path = dir.join("gist-questions.json");
        fs::write(&path, json).expect("write questions artifact");
        path
    }

    #[test]
    fn plan_never_splits_a_merged_utterance() {
        let entries = vec![
            entry(1, 0, 1_500, "Đang nói", None),
            entry(2, 1_600, 3_000, "tiếp theo.", None),
            entry(3, 3_500, 10_000, "Câu hai.", None),
            entry(4, 10_500, 11_500, "Câu ba", None),
            entry(5, 11_600, 12_500, "nói tiếp.", None),
            entry(6, 13_000, 21_000, "Câu bốn.", None),
        ];
        let segments = plan_lesson_segments("lesson-a", &entries);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].cue_ids, vec!["lesson-a#1", "lesson-a#2", "lesson-a#3"]);
        assert_eq!((segments[0].start_ms, segments[0].end_ms), (0, 10_000));
        assert_eq!(segments[1].cue_ids, vec!["lesson-a#4", "lesson-a#5", "lesson-a#6"]);
        assert_eq!((segments[1].start_ms, segments[1].end_ms), (10_500, 21_000));
    }

    #[test]
    fn plan_extends_short_segments_repeatedly_and_honors_cap() {
        let short = vec![
            entry(1, 0, 2_000, "Một.", None),
            entry(2, 2_000, 4_000, "Hai.", None),
            entry(3, 4_000, 6_000, "Ba.", None),
            entry(4, 6_000, 13_000, "Bốn.", None),
        ];
        let segments = plan_lesson_segments("lesson-a", &short);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].cue_ids.len(), 3);
        assert_eq!((segments[0].start_ms, segments[0].end_ms), (0, 6_000));

        let capped = vec![
            entry(1, 0, 5_000, "Một.", None),
            entry(2, 6_000, 25_000, "Câu rất dài tiếp theo.", None),
        ];
        let segments = plan_lesson_segments("lesson-a", &capped);
        assert_eq!(segments.len(), 2);
        assert_eq!((segments[0].start_ms, segments[0].end_ms), (0, 5_000));
        assert_eq!((segments[1].start_ms, segments[1].end_ms), (6_000, 25_000));
    }

    fn multi_lesson_fixture(work: &TempWorkDir, dir_name: &str) -> (PathBuf, PathBuf) {
        let audio_dir = work.path().join(dir_name);
        for lesson in ["lesson-a", "lesson-b"] {
            let mut srt = String::new();
            for i in 0..6 {
                srt.push_str(&srt_block(i + 1, i as u64 * 7_000, (i as u64 + 1) * 7_000, "Câu hỏi."));
            }
            write_lesson(&audio_dir, lesson, &srt, true);
        }
        let mut segment_parts = Vec::new();
        for n in 1..=12 {
            let segment_id = format!("g{:04}", n);
            let q1 = question_json(&format!("{segment_id}-q1"), "B", "gist", true);
            let q2 = question_json(&format!("{segment_id}-q2"), "C", "must_keep_probe", true);
            segment_parts.push((Box::leak(segment_id.into_boxed_str()) as &str, vec![q1, q2]));
        }
        let artifact = artifact_json(&segment_parts);
        let questions_path = write_questions(work.path(), &artifact);
        (audio_dir, questions_path)
    }

    #[test]
    fn build_is_deterministic_and_seed_changes_order() {
        let work = TempWorkDir::new("determinism");
        let (audio_dir, questions_path) = multi_lesson_fixture(&work, "audio");
        let out1 = work.path().join("out1");
        let out2 = work.path().join("out2");
        let out3 = work.path().join("out3");
        build_gist_packet_inner(&questions_path, &audio_dir, &out1, 7, false).expect("build 1");
        build_gist_packet_inner(&questions_path, &audio_dir, &out2, 7, false).expect("build 2");
        build_gist_packet_inner(&questions_path, &audio_dir, &out3, 8, false).expect("build 3");
        assert_eq!(
            fs::read(out1.join("gist-packet.jsonl")).unwrap(),
            fs::read(out2.join("gist-packet.jsonl")).unwrap()
        );
        assert_eq!(
            fs::read(out1.join("gist-key.json")).unwrap(),
            fs::read(out2.join("gist-key.json")).unwrap()
        );
        assert_ne!(
            fs::read_to_string(out1.join("gist-packet.jsonl")).unwrap(),
            fs::read_to_string(out3.join("gist-packet.jsonl")).unwrap()
        );
        let guide = fs::read_to_string(out1.join("listener-guide.md")).unwrap();
        assert!(guide.contains("at most 2 times"), "guide: {guide}");
        assert!(guide.contains("Do not consult transcripts"), "guide: {guide}");
    }

    #[test]
    fn build_round_robin_covers_every_lesson_first() {
        let work = TempWorkDir::new("roundrobin");
        let (audio_dir, questions_path) = multi_lesson_fixture(&work, "audio");
        let out = work.path().join("out");
        build_gist_packet_inner(&questions_path, &audio_dir, &out, 7, false).expect("build");
        let key = load_gist_key(&out.join("gist-key.json")).expect("load key");
        let lesson_of: HashMap<&str, &str> = key
            .lessons
            .iter()
            .map(|row| (row.segment_id.as_str(), row.lesson_id.as_str()))
            .collect();
        let packet = load_answers_packet(&out.join("gist-packet.jsonl")).expect("load packet");
        assert_eq!(packet.len(), 12);
        let first_two: Vec<&str> = packet[..2]
            .iter()
            .map(|record| lesson_of[record.segment_id.as_str()])
            .collect();
        assert_eq!(first_two, vec!["lesson-a", "lesson-b"]);
        let mut seen: HashSet<&str> = HashSet::new();
        for record in &packet {
            assert!(seen.insert(record.segment_id.as_str()), "duplicate segment");
        }
        assert_eq!(seen.len(), 12);
    }

    fn assert_banned_keys_absent(value: &serde_json::Value) {
        const BANNED: [&str; 6] = ["source_en", "reference_vi", "stratum", "arm", "cue_id", "lesson_id"];
        match value {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    assert!(!BANNED.contains(&key.as_str()), "banned packet key: {key}");
                    assert_banned_keys_absent(child);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    assert_banned_keys_absent(item);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn packet_is_leak_safe() {
        let work = TempWorkDir::new("leak");
        let (audio_dir, questions_path) = multi_lesson_fixture(&work, "audio");
        let out = work.path().join("out");
        build_gist_packet_inner(&questions_path, &audio_dir, &out, 3, false).expect("build");
        let raw = fs::read_to_string(out.join("gist-packet.jsonl")).unwrap();
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_banned_keys_absent(&value);
        }
        let records = parse_answers_packet(&raw).unwrap();
        assert!(records.iter().all(|r| r.questions.iter().all(|q| !q.answered && q.choice.is_none())));
    }

    fn build_error_for_artifact(work: &TempWorkDir, artifact: &str) -> String {
        let audio_dir = work.path().join("audio");
        write_lesson(&audio_dir, "lesson-a", &one_segment_lesson(), true);
        let questions_path = write_questions(work.path(), artifact);
        build_gist_packet_inner(&questions_path, &audio_dir, &work.path().join("out"), 1, false)
            .expect_err("builder must refuse")
    }

    #[test]
    fn builder_refuses_unchecked_question() {
        let work = TempWorkDir::new("unchecked");
        let artifact = artifact_json(&[("g0001", vec![question_json("g0001-q1", "B", "gist", false)])]);
        let err = build_error_for_artifact(&work, &artifact);
        assert!(err.contains("unchecked question g0001-q1"), "err: {err}");
    }

    #[test]
    fn builder_refuses_duplicate_and_empty_options_and_missing_correct() {
        let work = TempWorkDir::new("options");
        let duplicate = artifact_json(&[(
            "g0001",
            vec![question_json("g0001-q1", "B", "gist", true).replace(r#""B":"hai""#, r#""B":"một""#)],
        )]);
        let err = build_error_for_artifact(&work, &duplicate);
        assert!(err.contains("duplicate options"), "err: {err}");

        let work = TempWorkDir::new("options");
        let empty = artifact_json(&[(
            "g0001",
            vec![question_json("g0001-q1", "B", "gist", true).replace(r#""B":"hai""#, r#""B":" ""#)],
        )]);
        let err = build_error_for_artifact(&work, &empty);
        assert!(err.contains("option B is empty"), "err: {err}");

        let work = TempWorkDir::new("options");
        let missing = artifact_json(&[("g0001", vec![question_json("g0001-q1", "", "gist", true)])]);
        let err = build_error_for_artifact(&work, &missing);
        assert!(err.contains("missing a valid correct letter"), "err: {err}");
    }

    #[test]
    fn builder_refuses_segment_mismatch_and_missing_audio() {
        let work = TempWorkDir::new("se mismatch");
        let artifact = artifact_json(&[("g0002", vec![question_json("g0002-q1", "B", "gist", true)])]);
        let err = build_error_for_artifact(&work, &artifact);
        assert!(err.contains("missing [\"g0001\"]"), "err: {err}");
        assert!(err.contains("extra [\"g0002\"]"), "err: {err}");

        let work = TempWorkDir::new("missingaudio");
        let audio_dir = work.path().join("audio");
        write_lesson(&audio_dir, "lesson-x", &one_segment_lesson(), false);
        let questions_path = write_questions(work.path(), &artifact_json(&[]));
        let err = build_gist_packet_inner(
            &questions_path,
            &audio_dir,
            &work.path().join("out"),
            1,
            false,
        )
        .expect_err("builder must refuse missing audio");
        assert!(err.contains("missing lesson audio"), "err: {err}");
        assert!(err.contains("lesson-x"), "err: {err}");
    }

    fn gist_options() -> GistOptions {
        GistOptions {
            a: "một".to_string(),
            b: "hai".to_string(),
            c: "ba".to_string(),
            d: "bốn".to_string(),
        }
    }

    fn packet_question(qid: &str, choice: Option<&str>, answered: bool) -> GistPacketQuestion {
        GistPacketQuestion {
            qid: qid.to_string(),
            prompt_vi: format!("Câu hỏi {qid}?"),
            options: gist_options(),
            choice: choice.map(|c| c.to_string()),
            answered,
        }
    }

    fn scorer_key() -> GistKey {
        let raw = r#"{
          "__meta__": {
            "seed": 7,
            "lessons": [
              {"lesson_id":"lesson-a","segment_id":"g0001","cue_ids":["lesson-a#1"],"stratum":null,"cut_start_ms":0,"cut_end_ms":7000,"audio_sha256":"aa","kinds":{"g0001-q1":"gist","g0001-q2":"must_keep_probe"}},
              {"lesson_id":"lesson-a","segment_id":"g0002","cue_ids":["lesson-a#2"],"stratum":null,"cut_start_ms":7000,"cut_end_ms":14000,"audio_sha256":"aa","kinds":{"g0002-q1":"gist"}},
              {"lesson_id":"lesson-b","segment_id":"g0003","cue_ids":["lesson-b#1"],"stratum":null,"cut_start_ms":0,"cut_end_ms":7000,"audio_sha256":"bb","kinds":{"g0003-q1":"gist"}}
            ]
          },
          "g0001": {"g0001-q1":"B","g0001-q2":"C"},
          "g0002": {"g0002-q1":"A"},
          "g0003": {"g0003-q1":"D"}
        }"#;
        parse_gist_key(raw).expect("scorer key parses")
    }

    fn answered_packet() -> Vec<GistPacketRecord> {
        vec![
            GistPacketRecord {
                segment_id: "g0001".to_string(),
                audio_file: "audio/g0001.wav".to_string(),
                duration_s: 7.0,
                questions: vec![
                    packet_question("g0001-q1", Some("B"), true),
                    packet_question("g0001-q2", Some("C"), true),
                ],
            },
            GistPacketRecord {
                segment_id: "g0002".to_string(),
                audio_file: "audio/g0002.wav".to_string(),
                duration_s: 7.0,
                questions: vec![packet_question("g0002-q1", Some("B"), true)],
            },
            GistPacketRecord {
                segment_id: "g0003".to_string(),
                audio_file: "audio/g0003.wav".to_string(),
                duration_s: 7.0,
                questions: vec![packet_question("g0003-q1", Some("D"), true)],
            },
        ]
    }

    #[test]
    fn scorer_all_correct_accuracy_one() {
        let mut answers = answered_packet();
        answers[1].questions[0].choice = Some("A".to_string());
        let report = score_gist_answers(&scorer_key(), &answers).expect("score");
        assert_eq!(report.verdict, "gist_scored");
        assert_eq!(report.questions, 4);
        assert_eq!(report.correct, 4);
        assert_eq!(report.accuracy, Some(1.0));
        assert!(report.wrong.is_empty());
        assert!(report.errors.is_empty());
        assert_eq!(report.by_stratum.len(), 0);
    }

    #[test]
    fn scorer_mixed_math_by_lesson_and_kind() {
        let report = score_gist_answers(&scorer_key(), &answered_packet()).expect("score");
        assert_eq!(report.accuracy, Some(0.75));
        assert_eq!(report.correct, 3);
        let lesson_a = report.by_lesson.iter().find(|l| l.lesson_id == "lesson-a").unwrap();
        assert_eq!((lesson_a.questions, lesson_a.correct), (3, 2));
        assert_eq!(lesson_a.accuracy, Some(2.0 / 3.0));
        let lesson_b = report.by_lesson.iter().find(|l| l.lesson_id == "lesson-b").unwrap();
        assert_eq!(lesson_b.accuracy, Some(1.0));
        assert_eq!(report.by_kind["gist"].questions, 3);
        assert_eq!(report.by_kind["gist"].accuracy, Some(2.0 / 3.0));
        assert_eq!(report.by_kind["must_keep_probe"].accuracy, Some(1.0));
        assert_eq!(report.wrong.len(), 1);
        assert_eq!(report.wrong[0].segment_id, "g0002");
        assert_eq!(report.wrong[0].qid, "g0002-q1");
        assert_eq!(report.wrong[0].cue_ids, vec!["lesson-a#2"]);
        assert_eq!(report.wrong[0].stratum, None);
        assert_eq!(report.wrong[0].correct, "A");
        assert_eq!(report.wrong[0].chosen, "B");
    }

    #[test]
    fn scorer_zero_questions_accuracy_is_null_not_zero() {
        let key = parse_gist_key(r#"{"__meta__":{"seed":1,"lessons":[]},"g0001":{}}"#).unwrap();
        let answers = vec![GistPacketRecord {
            segment_id: "g0001".to_string(),
            audio_file: "audio/g0001.wav".to_string(),
            duration_s: 7.0,
            questions: vec![],
        }];
        let report = score_gist_answers(&key, &answers).expect("score");
        assert_eq!(report.verdict, "gist_scored");
        assert_eq!(report.questions, 0);
        assert_eq!(report.accuracy, None);
        assert_eq!(report.by_kind["gist"].accuracy, None);
    }

    #[test]
    fn scorer_unanswered_blocks_instead_of_partial_score() {
        let mut answers = answered_packet();
        answers[0].questions[0].choice = None;
        answers[0].questions[0].answered = false;
        let report = score_gist_answers(&scorer_key(), &answers).expect("blocked report");
        assert_eq!(report.verdict, "blocked_on_human_answers");
        assert_eq!(report.accuracy, None);
        assert_eq!(report.errors, vec!["unanswered: g0001/g0001-q1".to_string()]);
        let lesson_a = report.by_lesson.iter().find(|l| l.lesson_id == "lesson-a").unwrap();
        assert_eq!(lesson_a.accuracy, None);
    }

    #[test]
    fn scorer_refuses_bad_choice_and_id_mismatch() {
        let mut answers = answered_packet();
        answers[0].questions[0].choice = Some("E".to_string());
        let err = score_gist_answers(&scorer_key(), &answers).expect_err("bad choice");
        assert!(err.contains("bad choice 'E'"), "err: {err}");
        assert!(err.contains("g0001/g0001-q1"), "err: {err}");

        let mut answers = answered_packet();
        answers.pop();
        let err = score_gist_answers(&scorer_key(), &answers).expect_err("id mismatch");
        assert!(err.contains("missing [\"g0003\"]"), "err: {err}");
    }

    fn rms_of_wav(bytes: &[u8]) -> Option<f64> {
        let data_pos = bytes.windows(4).position(|w| w == b"data")?;
        let start = data_pos + 8;
        let mut sum = 0f64;
        let mut count = 0usize;
        for pair in bytes[start..].as_chunks::<2>().0 {
            let sample = i16::from_le_bytes([pair[0], pair[1]]) as f64;
            sum += sample * sample;
            count += 1;
        }
        if count == 0 {
            None
        } else {
            Some((sum / count as f64).sqrt())
        }
    }

    #[test]
    fn extraction_cut_duration_and_non_silent() {
        if !ffmpeg_available() {
            eprintln!("skipped: ffmpeg not available");
            return;
        }
        let work = TempWorkDir::new("extract");
        let tone = work.path().join("tone.wav");
        let mut cmd = Command::new("ffmpeg");
        apply_no_window(&mut cmd);
        let status = cmd
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-ar", "48000"])
            .arg(&tone)
            .status()
            .expect("spawn ffmpeg tone generation");
        assert!(status.success());
        let out = work.path().join("audio").join("g0001.wav");
        extract_gist_segment(&tone, 1_000, 2_000, &out).expect("extract cut");
        let bytes = fs::read(&out).expect("read extracted wav");
        let duration = wav_duration_secs(&bytes).expect("wav duration");
        assert!((0.9..=1.1).contains(&duration), "duration: {duration}");
        let rms = rms_of_wav(&bytes).expect("wav rms");
        assert!(rms > 100.0, "rms should be non-silent, got {rms}");
    }
}
