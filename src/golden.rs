use crate::engine::{
    budgets_for_entries, repair_over_budget, BudgetRepair, DEFAULT_SYLLABLES_PER_SEC,
};
use crate::measurement::{
    measure_cue_integrity, merge_cue_integrity, CueIntegrityReport, DisplayReport,
};
use crate::seams::{AppConfig, Translator};
use crate::srt::SrtEntry;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

pub const GOLDEN_BATCH_SIZE: usize = 30;
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoldenSplit {
    Dev,
    Regression,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoldenStratum {
    FastSpeech,
    MustCondense,
    TermsNumbersNames,
    RegisterHumour,
    Repetitions,
    ImpossibleWindow,
    General,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MustKeepKind {
    Number,
    Name,
    Acronym,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MustKeep {
    pub text: String,
    pub kind: MustKeepKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoldenCue {
    pub id: String,
    pub lesson_id: String,
    pub lesson_title: String,
    pub split: GoldenSplit,
    pub stratum: GoldenStratum,
    pub source_text: String,
    pub reference_vi: String,
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(default)]
    pub must_keep: Vec<MustKeep>,
    #[serde(default)]
    pub context_prev: String,
    #[serde(default)]
    pub context_next: String,
    #[serde(default)]
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoldenDatasetMeta {
    pub name: String,
    pub source_url: String,
    pub license: String,
    pub builder_seed: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoldenSet {
    pub schema_version: u32,
    pub dataset: GoldenDatasetMeta,
    pub cues: Vec<GoldenCue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitFilter {
    All,
    Dev,
    Regression,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArmKind {
    A,
    B,
    C,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MqmSeverity {
    Major,
    Minor,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MqmStage {
    Planner,
    Translator,
    Condense,
    TtsFit,
    Source,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MqmLabel {
    pub cue_id: String,
    pub arm: ArmKind,
    pub category: String,
    pub severity: MqmSeverity,
    pub stage: MqmStage,
    #[serde(default)]
    pub evidence: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GoldenRunOptions {
    pub split: SplitFilter,
    pub limit_cues: Option<usize>,
    pub bootstrap_reps: usize,
    pub bootstrap_seed: u64,
    /// Frozen per-cue candidate texts (ticket 07): when set, the harness
    /// measures these texts and makes no translator calls at all.
    pub frozen_texts: Option<Vec<PerCueTexts>>,
}

impl Default for GoldenRunOptions {
    fn default() -> Self {
        Self {
            split: SplitFilter::All,
            limit_cues: None,
            bootstrap_reps: 2000,
            bootstrap_seed: 0x9e37_79b9_7f4a_7c15,
            frozen_texts: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlossaryAdherence {
    pub checks: usize,
    pub hits: usize,
    pub rate: Option<f64>,
    pub uncovered_terms: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MustKeepReport {
    pub checks: usize,
    pub hits: usize,
    pub rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmReport {
    pub display: DisplayReport,
    pub glossary: GlossaryAdherence,
    pub must_keep: MustKeepReport,
    /// Listen-first cue integrity over this arm's ordered Displayed Texts
    /// (additive; measured per lesson, then merged).
    #[serde(default)]
    pub integrity: CueIntegrityReport,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LessonBriefReport {
    pub lesson_id: String,
    pub cue_count: usize,
    pub brief_generated: bool,
    pub brief: Option<String>,
    pub brief_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MqmVerdict {
    BlockedOnHumanLabels,
    ImprovementClaimed,
    NoClaimCiIncludesZero,
    NoClaimGuardrailRegression,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MqmSummary {
    pub verdict: MqmVerdict,
    pub cues_paired: usize,
    pub majors_per_100_a: f64,
    pub majors_per_100_b: f64,
    pub majors_per_100_c: f64,
    pub critical_a: usize,
    pub critical_b: usize,
    pub critical_c: usize,
    pub paired_ci95_per_100: Option<(f64, f64)>,
    /// A minus C majors per 100 cues: positive means C improves on A.
    pub paired_ci95_c_vs_a_per_100: Option<(f64, f64)>,
    /// B minus C majors per 100 cues: positive means repair improves on B.
    pub paired_ci95_c_vs_b_per_100: Option<(f64, f64)>,
    pub guardrail_regression: bool,
    pub guardrail_notes: Vec<String>,
    pub spoken_guardrail: String,
    pub stage_counts_major_a: BTreeMap<String, usize>,
    pub stage_counts_major_b: BTreeMap<String, usize>,
    pub stage_counts_major_c: BTreeMap<String, usize>,
    /// Publishable claim flags: CI excludes zero, display guardrails hold,
    /// and criticals do not regress for that comparison.
    pub brief_improvement_claimed: bool,
    pub repair_improvement_claimed: bool,
    pub architecture_improvement_claimed: bool,
}

/// Paired soft signal over the three arms (reference similarity and term
/// consistency): arm means, paired deltas with bootstrap CIs. These never
/// gate a verdict on their own; `soft_only` stays true until calibrated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoftSignalSummary {
    pub arm_a: Option<f64>,
    pub arm_b: Option<f64>,
    pub arm_c: Option<f64>,
    pub delta_b_vs_a: Option<f64>,
    pub delta_c_vs_a: Option<f64>,
    pub delta_c_vs_b: Option<f64>,
    pub ci95_b_vs_a: Option<(f64, f64)>,
    pub ci95_c_vs_a: Option<(f64, f64)>,
    pub ci95_c_vs_b: Option<(f64, f64)>,
    pub soft_only: bool,
}

fn soft_signal_summary(
    values_a: &[f64],
    values_b: &[f64],
    values_c: &[f64],
    bootstrap_reps: usize,
    bootstrap_seed: u64,
) -> SoftSignalSummary {
    let mean = |values: &[f64]| -> Option<f64> {
        if values.is_empty() {
            None
        } else {
            Some(values.iter().sum::<f64>() / values.len() as f64)
        }
    };
    let paired = |x: &[f64], y: &[f64]| -> Option<(f64, (f64, f64))> {
        if x.is_empty() || x.len() != y.len() {
            return None;
        }
        let diffs: Vec<f64> = x.iter().zip(y.iter()).map(|(a, b)| a - b).collect();
        let delta = diffs.iter().sum::<f64>() / diffs.len() as f64;
        Some((delta, paired_bootstrap_ci(&diffs, bootstrap_reps, bootstrap_seed, 1.0)))
    };
    let (delta_b_vs_a, ci95_b_vs_a) = paired(values_b, values_a)
        .map(|(d, ci)| (Some(d), Some(ci)))
        .unwrap_or((None, None));
    let (delta_c_vs_a, ci95_c_vs_a) = paired(values_c, values_a)
        .map(|(d, ci)| (Some(d), Some(ci)))
        .unwrap_or((None, None));
    let (delta_c_vs_b, ci95_c_vs_b) = paired(values_c, values_b)
        .map(|(d, ci)| (Some(d), Some(ci)))
        .unwrap_or((None, None));
    SoftSignalSummary {
        arm_a: mean(values_a),
        arm_b: mean(values_b),
        arm_c: mean(values_c),
        delta_b_vs_a,
        delta_c_vs_a,
        delta_c_vs_b,
        ci95_b_vs_a,
        ci95_c_vs_a,
        ci95_c_vs_b,
        soft_only: true,
    }
}

/// Character n-gram similarity in the spirit of chrF: multiset F-score
/// (beta=2, recall-weighted) averaged over character orders 1..=4 between
/// the normalized candidate and reference strings.
pub fn display_chrf_similarity(candidate: &str, reference: &str) -> f64 {
    let normalize = |s: &str| -> String {
        s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let cand = normalize(candidate);
    let refr = normalize(reference);
    if cand.is_empty() && refr.is_empty() {
        return 1.0;
    }
    if cand.is_empty() || refr.is_empty() {
        return 0.0;
    }
    let cand_chars: Vec<char> = cand.chars().collect();
    let refr_chars: Vec<char> = refr.chars().collect();
    let mut total = 0.0;
    let mut orders = 0usize;
    for n in 1..=4usize {
        if cand_chars.len() < n || refr_chars.len() < n {
            continue;
        }
        let mut cand_counts: HashMap<String, usize> = HashMap::new();
        for i in 0..=cand_chars.len() - n {
            *cand_counts
                .entry(cand_chars[i..i + n].iter().collect())
                .or_insert(0) += 1;
        }
        let mut refr_counts: HashMap<String, usize> = HashMap::new();
        for i in 0..=refr_chars.len() - n {
            *refr_counts
                .entry(refr_chars[i..i + n].iter().collect())
                .or_insert(0) += 1;
        }
        let mut matches = 0usize;
        for (gram, count) in &cand_counts {
            if let Some(ref_count) = refr_counts.get(gram) {
                matches += (*count).min(*ref_count);
            }
        }
        let cand_total: usize = cand_counts.values().sum();
        let refr_total: usize = refr_counts.values().sum();
        if cand_total == 0 || refr_total == 0 {
            continue;
        }
        let precision = matches as f64 / cand_total as f64;
        let recall = matches as f64 / refr_total as f64;
        let beta2 = 4.0;
        let f = if precision + recall == 0.0 {
            0.0
        } else {
            (1.0 + beta2) * precision * recall / (beta2 * precision + recall)
        };
        total += f;
        orders += 1;
    }
    if orders == 0 {
        0.0
    } else {
        total / orders as f64
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgeCalibration {
    pub true_positives: usize,
    pub false_positives: usize,
    pub false_negatives: usize,
    pub precision: f64,
    pub recall: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgeSummary {
    pub soft_only: bool,
    pub may_gate: bool,
    pub calibration: Option<JudgeCalibration>,
    pub majors_per_100_a: f64,
    pub majors_per_100_b: f64,
    pub majors_per_100_c: f64,
    /// Judge majors improvement (baseline minus arm) per 100 cues with
    /// paired bootstrap CIs. Soft signal only unless calibrated.
    pub improvement_ci95_b_vs_a_per_100: Option<(f64, f64)>,
    pub improvement_ci95_c_vs_a_per_100: Option<(f64, f64)>,
    pub improvement_ci95_c_vs_b_per_100: Option<(f64, f64)>,
}

/// One cue's candidate Displayed Texts for arms A/B/C, exactly as measured.
/// Field names match the rating-packet builder (`build_packet.py`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerCueTexts {
    pub cue_id: String,
    pub a: String,
    pub b: String,
    pub c: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoldenReport {
    pub schema_version: u32,
    pub dataset_name: String,
    pub split: String,
    pub cues_per_arm: usize,
    /// Per-cue arm candidate texts in selected-cue order (additive in
    /// ticket 07; consumed by the human MQM rating packet builder).
    #[serde(default)]
    pub per_cue_texts: Vec<PerCueTexts>,
    pub lessons: Vec<LessonBriefReport>,
    pub arm_a: ArmReport,
    pub arm_b: ArmReport,
    pub arm_c: ArmReport,
    pub similarity: Option<SoftSignalSummary>,
    pub term_consistency: Option<SoftSignalSummary>,
    pub mqm: Option<MqmSummary>,
    pub judge: Option<JudgeSummary>,
    pub smoke_gross_breakage: Option<bool>,
    pub errors: Vec<String>,
}

pub fn parse_golden_set(raw: &str) -> Result<GoldenSet, String> {
    let set: GoldenSet =
        serde_json::from_str(raw).map_err(|e| format!("invalid golden set JSON: {e}"))?;
    validate_golden_set(&set)?;
    Ok(set)
}

pub fn load_golden_set(path: &std::path::Path) -> Result<GoldenSet, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read golden set {}: {e}", path.display()))?;
    parse_golden_set(&raw)
}

fn validate_golden_set(set: &GoldenSet) -> Result<(), String> {
    if set.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "unsupported golden schema_version {} (expected {})",
            set.schema_version, SCHEMA_VERSION
        ));
    }
    if set.cues.is_empty() {
        return Err("golden set has no cues".to_string());
    }
    let mut seen = HashSet::new();
    for cue in &set.cues {
        if !seen.insert(cue.id.clone()) {
            return Err(format!("duplicate golden cue id: {}", cue.id));
        }
        if cue.end_ms <= cue.start_ms {
            return Err(format!("golden cue {} has end_ms <= start_ms", cue.id));
        }
        if cue.source_text.trim().is_empty() {
            return Err(format!("golden cue {} has empty source_text", cue.id));
        }
    }
    Ok(())
}

pub fn select_cues(set: &GoldenSet, split: SplitFilter, limit: Option<usize>) -> Vec<GoldenCue> {
    let mut cues: Vec<GoldenCue> = set
        .cues
        .iter()
        .filter(|c| match split {
            SplitFilter::All => true,
            SplitFilter::Dev => c.split == GoldenSplit::Dev,
            SplitFilter::Regression => c.split == GoldenSplit::Regression,
        })
        .cloned()
        .collect();
    if let Some(n) = limit {
        cues.truncate(n);
    }
    cues
}

pub fn parse_mqm_labels(raw: &str) -> Result<Vec<MqmLabel>, String> {
    serde_json::from_str(raw).map_err(|e| format!("invalid MQM labels JSON: {e}"))
}

pub fn load_mqm_labels(path: &std::path::Path) -> Result<Vec<MqmLabel>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read MQM labels {}: {e}", path.display()))?;
    parse_mqm_labels(&raw)
}

/// Parses a frozen-texts file: either a bare `[{cue_id, a, b, c}]` list or
/// an object wrapping it under `per_cue_texts` (the `GoldenReport` shape).
pub fn parse_frozen_texts(raw: &str) -> Result<Vec<PerCueTexts>, String> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Shape {
        List(Vec<PerCueTexts>),
        Object { per_cue_texts: Vec<PerCueTexts> },
    }
    let shape: Shape =
        serde_json::from_str(raw).map_err(|e| format!("invalid frozen texts JSON: {e}"))?;
    let texts = match shape {
        Shape::List(v) => v,
        Shape::Object { per_cue_texts } => per_cue_texts,
    };
    let mut seen = HashSet::new();
    for t in &texts {
        if !seen.insert(t.cue_id.clone()) {
            return Err(format!("duplicate cue_id in frozen texts: {}", t.cue_id));
        }
    }
    Ok(texts)
}

pub fn load_frozen_texts(path: &std::path::Path) -> Result<Vec<PerCueTexts>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read frozen texts {}: {e}", path.display()))?;
    parse_frozen_texts(&raw)
}

pub fn paired_bootstrap_ci_per_100(diffs: &[f64], reps: usize, seed: u64) -> (f64, f64) {
    paired_bootstrap_ci(diffs, reps, seed, 100.0)
}

/// Paired bootstrap over per-unit differences, rescaled by `scale`
/// (100 for per-100-cues MQM rates, 1 for raw soft-signal deltas).
/// Deterministic for a given seed (xorshift64*), so reruns are comparable.
pub fn paired_bootstrap_ci(diffs: &[f64], reps: usize, seed: u64, scale: f64) -> (f64, f64) {
    if diffs.is_empty() {
        return (0.0, 0.0);
    }
    let n = diffs.len();
    let reps = reps.max(1);
    let mut state = if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed };
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.wrapping_mul(0x2545_f491_4f6c_dd1d)
    };
    let mut means = Vec::with_capacity(reps);
    for _ in 0..reps {
        let mut sum = 0.0;
        for _ in 0..n {
            let idx = (next() % n as u64) as usize;
            sum += diffs[idx];
        }
        means.push(sum / n as f64 * scale);
    }
    means.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let lo_idx = ((0.025 * reps as f64) as usize).min(reps - 1);
    let hi_idx = ((0.975 * reps as f64) as usize).min(reps - 1);
    (means[lo_idx], means[hi_idx])
}

fn stage_name(stage: MqmStage) -> &'static str {
    match stage {
        MqmStage::Planner => "planner",
        MqmStage::Translator => "translator",
        MqmStage::Condense => "condense",
        MqmStage::TtsFit => "tts_fit",
        MqmStage::Source => "source",
    }
}

fn guardrail_notes(
    baseline_label: &str,
    candidate_label: &str,
    baseline: &DisplayReport,
    candidate: &DisplayReport,
) -> Vec<String> {
    let mut notes = Vec::new();
    let eps = 1e-9;
    if candidate.cps_pass_rate < baseline.cps_pass_rate - eps {
        notes.push(format!(
            "cps_pass_rate regressed: {baseline_label}={} {candidate_label}={}",
            baseline.cps_pass_rate, candidate.cps_pass_rate
        ));
    }
    if candidate.chars_per_line_pass_rate < baseline.chars_per_line_pass_rate - eps {
        notes.push(format!(
            "chars_per_line_pass_rate regressed: {baseline_label}={} {candidate_label}={}",
            baseline.chars_per_line_pass_rate, candidate.chars_per_line_pass_rate
        ));
    }
    if candidate.lines_per_event_pass_rate < baseline.lines_per_event_pass_rate - eps {
        notes.push(format!(
            "lines_per_event_pass_rate regressed: {baseline_label}={} {candidate_label}={}",
            baseline.lines_per_event_pass_rate, candidate.lines_per_event_pass_rate
        ));
    }
    if candidate.empty_rate > baseline.empty_rate + eps {
        notes.push(format!(
            "empty_rate regressed: {baseline_label}={} {candidate_label}={}",
            baseline.empty_rate, candidate.empty_rate
        ));
    }
    notes
}

pub fn evaluate_mqm_verdict(
    human: Option<&[MqmLabel]>,
    paired_cue_ids: &[String],
    display_a: &DisplayReport,
    display_b: &DisplayReport,
    display_c: &DisplayReport,
    bootstrap_reps: usize,
    bootstrap_seed: u64,
) -> MqmSummary {
    let notes_b = guardrail_notes("A", "B", display_a, display_b);
    let guardrail_regression = !notes_b.is_empty();
    let notes_c_vs_a = guardrail_notes("A", "C", display_a, display_c);
    let notes_c_vs_b = guardrail_notes("B", "C", display_b, display_c);
    let mut notes = notes_b;
    notes.extend(
        notes_c_vs_a
            .iter()
            .map(|n| format!("C vs A: {n}"))
            .collect::<Vec<_>>(),
    );
    notes.extend(
        notes_c_vs_b
            .iter()
            .map(|n| format!("C vs B: {n}"))
            .collect::<Vec<_>>(),
    );
    let Some(human) = human else {
        return MqmSummary {
            verdict: MqmVerdict::BlockedOnHumanLabels,
            cues_paired: 0,
            majors_per_100_a: 0.0,
            majors_per_100_b: 0.0,
            majors_per_100_c: 0.0,
            critical_a: 0,
            critical_b: 0,
            critical_c: 0,
            paired_ci95_per_100: None,
            paired_ci95_c_vs_a_per_100: None,
            paired_ci95_c_vs_b_per_100: None,
            guardrail_regression,
            guardrail_notes: notes,
            spoken_guardrail: "unavailable_no_tts_in_golden_harness".to_string(),
            stage_counts_major_a: BTreeMap::new(),
            stage_counts_major_b: BTreeMap::new(),
            stage_counts_major_c: BTreeMap::new(),
            brief_improvement_claimed: false,
            repair_improvement_claimed: false,
            architecture_improvement_claimed: false,
        };
    };
    let paired_set: HashSet<&str> = paired_cue_ids.iter().map(String::as_str).collect();
    let cues_paired = paired_cue_ids.len();
    let per_100 = |count: usize| -> f64 {
        if cues_paired == 0 {
            0.0
        } else {
            count as f64 * 100.0 / cues_paired as f64
        }
    };
    let mut per_cue_a = HashMap::<String, f64>::new();
    let mut per_cue_b = HashMap::<String, f64>::new();
    let mut per_cue_c = HashMap::<String, f64>::new();
    let (mut major_count_a, mut major_count_b, mut major_count_c) = (0usize, 0usize, 0usize);
    let (mut critical_a, mut critical_b, mut critical_c) = (0usize, 0usize, 0usize);
    let mut stage_a = BTreeMap::<String, usize>::new();
    let mut stage_b = BTreeMap::<String, usize>::new();
    let mut stage_c = BTreeMap::<String, usize>::new();
    for label in human {
        if !paired_set.contains(label.cue_id.as_str()) {
            continue;
        }
        let (per_cue, stage_counts, major_count, criticals) = match label.arm {
            ArmKind::A => (&mut per_cue_a, &mut stage_a, &mut major_count_a, &mut critical_a),
            ArmKind::B => (&mut per_cue_b, &mut stage_b, &mut major_count_b, &mut critical_b),
            ArmKind::C => (&mut per_cue_c, &mut stage_c, &mut major_count_c, &mut critical_c),
        };
        match label.severity {
            MqmSeverity::Major => {
                *per_cue.entry(label.cue_id.clone()).or_insert(0.0) += 1.0;
                *major_count += 1;
                *stage_counts.entry(stage_name(label.stage).to_string()).or_insert(0) += 1;
            }
            MqmSeverity::Critical => *criticals += 1,
            MqmSeverity::Minor => {}
        }
    }
    if critical_c > critical_a {
        notes.push(format!(
            "C vs A: critical_count regressed: A={} C={}",
            critical_a, critical_c
        ));
    }
    if critical_c > critical_b {
        notes.push(format!(
            "C vs B: critical_count regressed: B={} C={}",
            critical_b, critical_c
        ));
    }
    let count_of = |map: &HashMap<String, f64>, id: &str| map.get(id).copied().unwrap_or(0.0);
    let diffs_b: Vec<f64> = paired_cue_ids
        .iter()
        .map(|id| count_of(&per_cue_a, id) - count_of(&per_cue_b, id))
        .collect();
    let diffs_c_vs_a: Vec<f64> = paired_cue_ids
        .iter()
        .map(|id| count_of(&per_cue_a, id) - count_of(&per_cue_c, id))
        .collect();
    let diffs_c_vs_b: Vec<f64> = paired_cue_ids
        .iter()
        .map(|id| count_of(&per_cue_b, id) - count_of(&per_cue_c, id))
        .collect();
    let ci = paired_bootstrap_ci_per_100(&diffs_b, bootstrap_reps, bootstrap_seed);
    let ci_c_vs_a = paired_bootstrap_ci_per_100(&diffs_c_vs_a, bootstrap_reps, bootstrap_seed);
    let ci_c_vs_b = paired_bootstrap_ci_per_100(&diffs_c_vs_b, bootstrap_reps, bootstrap_seed);
    let verdict = if guardrail_regression {
        MqmVerdict::NoClaimGuardrailRegression
    } else if ci.0 > 0.0 {
        MqmVerdict::ImprovementClaimed
    } else {
        MqmVerdict::NoClaimCiIncludesZero
    };
    MqmSummary {
        verdict,
        cues_paired,
        majors_per_100_a: per_100(major_count_a),
        majors_per_100_b: per_100(major_count_b),
        majors_per_100_c: per_100(major_count_c),
        critical_a,
        critical_b,
        critical_c,
        paired_ci95_per_100: Some(ci),
        paired_ci95_c_vs_a_per_100: Some(ci_c_vs_a),
        paired_ci95_c_vs_b_per_100: Some(ci_c_vs_b),
        guardrail_regression,
        guardrail_notes: notes,
        spoken_guardrail: "unavailable_no_tts_in_golden_harness".to_string(),
        stage_counts_major_a: stage_a,
        stage_counts_major_b: stage_b,
        stage_counts_major_c: stage_c,
        brief_improvement_claimed: !guardrail_regression && ci.0 > 0.0 && critical_b <= critical_a,
        repair_improvement_claimed: ci_c_vs_b.0 > 0.0
            && notes_c_vs_b.is_empty()
            && critical_c <= critical_b,
        architecture_improvement_claimed: ci_c_vs_a.0 > 0.0
            && notes_c_vs_a.is_empty()
            && critical_c <= critical_a,
    }
}

pub fn calibrate_judge(judge: &[MqmLabel], human: &[MqmLabel]) -> JudgeCalibration {
    let major_keys = |labels: &[MqmLabel]| -> HashSet<(String, ArmKind)> {
        labels
            .iter()
            .filter(|l| l.severity == MqmSeverity::Major)
            .map(|l| (l.cue_id.clone(), l.arm))
            .collect()
    };
    let judge_set = major_keys(judge);
    let human_set = major_keys(human);
    let true_positives = judge_set.intersection(&human_set).count();
    let false_positives = judge_set.difference(&human_set).count();
    let false_negatives = human_set.difference(&judge_set).count();
    let precision = if true_positives + false_positives == 0 {
        0.0
    } else {
        true_positives as f64 / (true_positives + false_positives) as f64
    };
    let recall = if true_positives + false_negatives == 0 {
        0.0
    } else {
        true_positives as f64 / (true_positives + false_negatives) as f64
    };
    JudgeCalibration {
        true_positives,
        false_positives,
        false_negatives,
        precision,
        recall,
    }
}

/// Parses rendered brief terminology lines of the shape
/// `English term -> displayed form | spoken respelling`.
pub fn brief_terms(brief: &str) -> Vec<(String, String)> {
    let mut terms = Vec::new();
    for line in brief.lines() {
        let Some((term, rest)) = line.split_once("->") else {
            continue;
        };
        let term = term.trim().trim_matches('-').trim();
        let displayed = rest.split('|').next().unwrap_or("").trim();
        if !term.is_empty() && !displayed.is_empty()
            && !term.eq_ignore_ascii_case("terminology")
        {
            terms.push((term.to_string(), displayed.to_string()));
        }
    }
    terms
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn rate_of(hits: usize, checks: usize) -> Option<f64> {
    if checks == 0 {
        None
    } else {
        Some(hits as f64 / checks as f64)
    }
}

fn must_keep_report(cues: &[GoldenCue], translated: &[SrtEntry]) -> MustKeepReport {
    // translated is aligned by position with cues within each lesson batch run;
    // the caller passes the full per-arm output in the same cue order.
    let mut checks = 0usize;
    let mut hits = 0usize;
    for (i, cue) in cues.iter().enumerate() {
        let text = translated.get(i).map(|e| e.text.as_str()).unwrap_or("");
        for keep in &cue.must_keep {
            checks += 1;
            if contains_ci(text, &keep.text) {
                hits += 1;
            }
        }
    }
    MustKeepReport {
        checks,
        hits,
        rate: rate_of(hits, checks),
    }
}

fn glossary_report(
    cues: &[GoldenCue],
    translated: &[SrtEntry],
    terms: &[(String, String)],
) -> GlossaryAdherence {
    let mut checks = 0usize;
    let mut hits = 0usize;
    let mut covered_terms = HashSet::new();
    for (term, _displayed) in terms {
        if cues.iter().any(|c| contains_ci(&c.source_text, term)) {
            covered_terms.insert(term.clone());
        }
    }
    let uncovered_terms = terms
        .iter()
        .filter(|(term, _)| !covered_terms.contains(term))
        .count();
    for (i, cue) in cues.iter().enumerate() {
        let text = translated.get(i).map(|e| e.text.as_str()).unwrap_or("");
        for (term, displayed) in terms {
            if contains_ci(&cue.source_text, term) {
                checks += 1;
                if contains_ci(text, displayed) {
                    hits += 1;
                }
            }
        }
    }
    GlossaryAdherence {
        checks,
        hits,
        rate: rate_of(hits, checks),
        uncovered_terms,
    }
}

fn percentile95_local(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = (0.95 * sorted.len() as f64).ceil() as usize;
    Some(sorted[rank.saturating_sub(1).min(sorted.len() - 1)])
}

fn merge_display(parts: &[DisplayReport]) -> DisplayReport {
    let mut out = DisplayReport::default();
    for p in parts {
        out.events += p.events;
        out.cps_violations += p.cps_violations;
        out.cps_samples.extend(p.cps_samples.iter().copied());
        out.chars_line_violations += p.chars_line_violations;
        out.max_line_chars = out.max_line_chars.max(p.max_line_chars);
        out.chars_per_line_samples
            .extend(p.chars_per_line_samples.iter().copied());
        out.lines_event_violations += p.lines_event_violations;
        out.empty_count += p.empty_count;
        out.unchanged_count += p.unchanged_count;
        out.unchanged_eligible += p.unchanged_eligible;
        out.unchanged_excluded_name_only += p.unchanged_excluded_name_only;
        out.consecutive_duplicate_count += p.consecutive_duplicate_count;
        out.duration_violations_source_inherited += p.duration_violations_source_inherited;
        out.duration_violations_translator_caused += p.duration_violations_translator_caused;
        out.duration_violations_unattributed += p.duration_violations_unattributed;
        out.gap_pairs += p.gap_pairs;
        out.gap_violations_source_inherited += p.gap_violations_source_inherited;
        out.gap_violations_translator_caused += p.gap_violations_translator_caused;
        out.gap_violations_unattributed += p.gap_violations_unattributed;
    }
    let events = out.events;
    let pass = |violations: usize| -> f64 {
        if events == 0 {
            0.0
        } else {
            (events - violations.min(events)) as f64 / events as f64
        }
    };
    out.cps_pass_rate = pass(out.cps_violations);
    out.cps_p95 = percentile95_local(&out.cps_samples);
    out.cps_max = out.cps_samples.iter().copied().fold(None::<f64>, |acc, v| {
        Some(acc.map_or(v, |a: f64| a.max(v)))
    });
    out.chars_per_line_p95 = percentile95_local(&out.chars_per_line_samples);
    out.chars_per_line_pass_rate = pass(out.chars_line_violations);
    out.lines_per_event_pass_rate = pass(out.lines_event_violations);
    out.empty_rate = if events == 0 {
        0.0
    } else {
        out.empty_count as f64 / events as f64
    };
    out.unchanged_rate = if out.unchanged_eligible == 0 {
        0.0
    } else {
        out.unchanged_count as f64 / out.unchanged_eligible as f64
    };
    out
}

pub fn run_paired_experiment(
    translator: &dyn Translator,
    cfg: &AppConfig,
    set: &GoldenSet,
    options: GoldenRunOptions,
    human: Option<&[MqmLabel]>,
    judge: Option<&[MqmLabel]>,
) -> Result<GoldenReport, String> {
    use crate::measurement::measure_display;

    let cues = select_cues(set, options.split, options.limit_cues);
    if cues.is_empty() {
        return Err("no golden cues selected for this split/limit".to_string());
    }
    // Frozen-texts mode (ticket 07): every selected cue must be present in
    // the file — fail loudly instead of silently regenerating its texts.
    let frozen_by_id: Option<HashMap<String, PerCueTexts>> = match &options.frozen_texts {
        None => None,
        Some(texts) => {
            let mut map: HashMap<String, PerCueTexts> = HashMap::with_capacity(texts.len());
            for t in texts {
                if map.insert(t.cue_id.clone(), t.clone()).is_some() {
                    return Err(format!("duplicate cue_id in frozen texts: {}", t.cue_id));
                }
            }
            let missing: Vec<&str> = cues
                .iter()
                .filter(|c| !map.contains_key(&c.id))
                .map(|c| c.id.as_str())
                .collect();
            if !missing.is_empty() {
                return Err(format!(
                    "--golden-texts is missing frozen texts for {} selected cue(s): {}",
                    missing.len(),
                    missing.join(", ")
                ));
            }
            Some(map)
        }
    };
    // Group by lesson, preserving first-appearance order.
    let mut lesson_order: Vec<String> = Vec::new();
    let mut by_lesson: HashMap<String, Vec<GoldenCue>> = HashMap::new();
    for cue in &cues {
        if !by_lesson.contains_key(&cue.lesson_id) {
            lesson_order.push(cue.lesson_id.clone());
        }
        by_lesson.entry(cue.lesson_id.clone()).or_default().push(cue.clone());
    }

    let mut errors: Vec<String> = Vec::new();
    let mut lessons: Vec<LessonBriefReport> = Vec::new();
    let mut translated_a: Vec<SrtEntry> = Vec::new();
    let mut translated_b: Vec<SrtEntry> = Vec::new();
    let mut translated_c: Vec<SrtEntry> = Vec::new();
    // Displayed Texts per arm, keyed by cue id; emitted in selected-cue
    // order below (the translated vecs are lesson-grouped).
    let mut per_cue_by_id: HashMap<String, PerCueTexts> = HashMap::new();
    let mut display_parts_a: Vec<DisplayReport> = Vec::new();
    let mut display_parts_b: Vec<DisplayReport> = Vec::new();
    let mut display_parts_c: Vec<DisplayReport> = Vec::new();
    let mut integrity_parts_a: Vec<CueIntegrityReport> = Vec::new();
    let mut integrity_parts_b: Vec<CueIntegrityReport> = Vec::new();
    let mut integrity_parts_c: Vec<CueIntegrityReport> = Vec::new();
    // Brief terms per lesson, frozen before either arm translates.
    let mut lesson_terms: Vec<Vec<(String, String)>> = Vec::new();

    for lesson_id in &lesson_order {
        let lesson_cues = &by_lesson[lesson_id];
        let entries = cue_entries(lesson_cues);
        let title = lesson_cues
            .first()
            .map(|c| c.lesson_title.clone())
            .unwrap_or_default();

        let mut out_a: Vec<SrtEntry> = Vec::new();
        let mut out_b: Vec<SrtEntry> = Vec::new();
        let mut out_c: Vec<SrtEntry> = Vec::new();
        if let Some(frozen) = &frozen_by_id {
            // Frozen-texts mode (ticket 07): no brief generation, no
            // translation, no repair — measure the recorded candidates.
            lessons.push(LessonBriefReport {
                lesson_id: lesson_id.clone(),
                cue_count: lesson_cues.len(),
                brief_generated: false,
                brief: None,
                brief_sha256: None,
            });
            lesson_terms.push(Vec::new());
            let frozen_entries = |pick: fn(&PerCueTexts) -> &String| -> Vec<SrtEntry> {
                lesson_cues
                    .iter()
                    .enumerate()
                    .map(|(i, cue)| SrtEntry {
                        index: i + 1,
                        start_ms: cue.start_ms,
                        end_ms: cue.end_ms,
                        text: frozen
                            .get(&cue.id)
                            .map(|t| pick(t).clone())
                            .unwrap_or_default(),
                        tts_text: None,
                        speaker: cue.speaker.clone(),
                    })
                    .collect()
            };
            out_a = frozen_entries(|t| &t.a);
            out_b = frozen_entries(|t| &t.b);
            out_c = frozen_entries(|t| &t.c);
        } else {
            let (brief, brief_generated) = match translator.generate_brief(cfg, &title, &entries) {
                Ok(raw) if !raw.trim().is_empty() => (Some(raw.trim().to_string()), true),
                Ok(_) => {
                    errors.push(format!("lesson {lesson_id}: brief generation returned empty brief"));
                    (None, false)
                }
                Err(e) => {
                    errors.push(format!("lesson {lesson_id}: brief generation failed: {e}"));
                    (None, false)
                }
            };
            lesson_terms.push(brief.as_deref().map(brief_terms).unwrap_or_default());
            lessons.push(LessonBriefReport {
                lesson_id: lesson_id.clone(),
                cue_count: lesson_cues.len(),
                brief_generated,
                brief_sha256: brief.as_deref().map(brief_sha256),
                brief,
            });
            let frozen_brief = lessons.last().and_then(|l| l.brief.clone());

            let budgets_all = budgets_for_entries(&entries, DEFAULT_SYLLABLES_PER_SEC);
            let cancel_flag = AtomicBool::new(false);
            for (chunk_idx, chunk) in entries.chunks(GOLDEN_BATCH_SIZE).enumerate() {
                match translator.translate_batch_with_brief(cfg, chunk, None) {
                    Ok(mut v) => out_a.append(&mut v),
                    Err(e) => {
                        errors.push(format!("lesson {lesson_id} arm A batch failed: {e}"));
                        out_a.extend(chunk.iter().cloned());
                    }
                }
                let mut b_chunk: Vec<SrtEntry> =
                    match translator.translate_batch_with_brief(cfg, chunk, frozen_brief.as_deref()) {
                        Ok(v) => v,
                        Err(e) => {
                            errors.push(format!("lesson {lesson_id} arm B batch failed: {e}"));
                            chunk.to_vec()
                        }
                    };
                out_b.extend(b_chunk.iter().cloned());
                // Arm C: the briefed arm B output put through the same
                // deterministic budgets and spoken-overflow repair as the
                // product path. Repair failures keep B's wording (soft-fail).
                let offset = chunk_idx * GOLDEN_BATCH_SIZE;
                let chunk_budgets = &budgets_all[offset..offset + chunk.len()];
                repair_over_budget(
                    &BudgetRepair {
                        translator,
                        cfg,
                        brief: frozen_brief.as_deref(),
                        source: chunk,
                        budgets: chunk_budgets,
                        cancel_flag: &cancel_flag,
                    },
                    &mut b_chunk,
                    &mut |_| {},
                );
                out_c.extend(b_chunk);
            }
        }
        display_parts_a.push(measure_display(&entries, &out_a));
        display_parts_b.push(measure_display(&entries, &out_b));
        display_parts_c.push(measure_display(&entries, &out_c));
        // Listen-first integrity is per lesson (sentence groups must not
        // leak across lessons), then merged per arm below. Frozen mode
        // reaches this same code over the recorded texts.
        let integrity_pairs = |out: &[SrtEntry]| -> Vec<(String, String)> {
            lesson_cues
                .iter()
                .zip(out.iter())
                .map(|(cue, entry)| (cue.id.clone(), entry.text.clone()))
                .collect()
        };
        integrity_parts_a.push(measure_cue_integrity(&integrity_pairs(&out_a)));
        integrity_parts_b.push(measure_cue_integrity(&integrity_pairs(&out_b)));
        integrity_parts_c.push(measure_cue_integrity(&integrity_pairs(&out_c)));
        for (j, cue) in lesson_cues.iter().enumerate() {
            per_cue_by_id.insert(
                cue.id.clone(),
                PerCueTexts {
                    cue_id: cue.id.clone(),
                    a: out_a.get(j).map(|e| e.text.clone()).unwrap_or_default(),
                    b: out_b.get(j).map(|e| e.text.clone()).unwrap_or_default(),
                    c: out_c.get(j).map(|e| e.text.clone()).unwrap_or_default(),
                },
            );
        }
        translated_a.extend(out_a);
        translated_b.extend(out_b);
        translated_c.extend(out_c);
    }

    let display_a = merge_display(&display_parts_a);
    let display_b = merge_display(&display_parts_b);
    let display_c = merge_display(&display_parts_c);

    // Glossary adherence is measured against the frozen briefs, per lesson,
    // with translated output aligned by position inside the lesson.
    let all_terms: Vec<(String, String)> = lesson_terms.iter().flatten().cloned().collect();
    let glossary_for = |translated: &[SrtEntry]| -> GlossaryAdherence {
        let mut checks = 0usize;
        let mut hits = 0usize;
        let mut uncovered = 0usize;
        let mut offset = 0usize;
        for (li, lesson_id) in lesson_order.iter().enumerate() {
            let lc = &by_lesson[lesson_id];
            let end = (offset + lc.len()).min(translated.len());
            let slice = &translated[offset..end];
            let r = glossary_report(lc, slice, &lesson_terms[li]);
            checks += r.checks;
            hits += r.hits;
            uncovered += r.uncovered_terms;
            offset += lc.len();
        }
        GlossaryAdherence {
            checks,
            hits,
            rate: rate_of(hits, checks),
            uncovered_terms: uncovered,
        }
    };
    let glossary_a = glossary_for(&translated_a);
    let glossary_b = glossary_for(&translated_b);
    let glossary_c = glossary_for(&translated_c);
    let _ = &all_terms;

    // Soft signals (reported with CIs, never gating): chrF-style displayed
    // similarity to the reference translation, and brief-term rendering
    // consistency across repeated occurrences/alternatives. Values are built
    // in lesson-grouped order, aligned across arms for paired diffs.
    let similarity_values = |translated: &[SrtEntry]| -> Vec<f64> {
        let mut values = Vec::new();
        let mut offset = 0usize;
        for lesson_id in &lesson_order {
            for (j, cue) in by_lesson[lesson_id].iter().enumerate() {
                let text = translated
                    .get(offset + j)
                    .map(|e| e.text.as_str())
                    .unwrap_or("");
                values.push(display_chrf_similarity(text, &cue.reference_vi));
            }
            offset += by_lesson[lesson_id].len();
        }
        values
    };
    let similarity = Some(soft_signal_summary(
        &similarity_values(&translated_a),
        &similarity_values(&translated_b),
        &similarity_values(&translated_c),
        options.bootstrap_reps,
        options.bootstrap_seed,
    ));

    let mut term_checks: Vec<(String, Vec<usize>)> = Vec::new();
    {
        let mut offset = 0usize;
        for (li, lesson_id) in lesson_order.iter().enumerate() {
            let lc = &by_lesson[lesson_id];
            for (term, displayed) in &lesson_terms[li] {
                let positions: Vec<usize> = lc
                    .iter()
                    .enumerate()
                    .filter(|(_, cue)| contains_ci(&cue.source_text, term))
                    .map(|(j, _)| offset + j)
                    .collect();
                if positions.len() >= 2 {
                    term_checks.push((displayed.clone(), positions));
                }
            }
            offset += lc.len();
        }
    }
    let consistency_values = |translated: &[SrtEntry]| -> Vec<f64> {
        term_checks
            .iter()
            .map(|(displayed, positions)| {
                let mut renderings: Vec<bool> = Vec::new();
                for &pos in positions {
                    let hit = contains_ci(
                        translated.get(pos).map(|e| e.text.as_str()).unwrap_or(""),
                        displayed,
                    );
                    if !renderings.contains(&hit) {
                        renderings.push(hit);
                    }
                }
                if renderings.len() <= 1 {
                    1.0
                } else {
                    0.0
                }
            })
            .collect()
    };
    let term_consistency = Some(soft_signal_summary(
        &consistency_values(&translated_a),
        &consistency_values(&translated_b),
        &consistency_values(&translated_c),
        options.bootstrap_reps,
        options.bootstrap_seed,
    ));

    let paired_ids: Vec<String> = cues.iter().map(|c| c.id.clone()).collect();
    // Always emit the verdict object: without human labels it is
    // blocked_on_human_labels, never a silent null.
    let mqm = Some(evaluate_mqm_verdict(
        human,
        &paired_ids,
        &display_a,
        &display_b,
        &display_c,
        options.bootstrap_reps,
        options.bootstrap_seed,
    ));
    let judge_summary = judge.map(|judge_labels| {
        let calibration = human.map(|human_labels| calibrate_judge(judge_labels, human_labels));
        let may_gate = calibration
            .as_ref()
            .is_some_and(|c| c.precision >= 0.8 && c.recall >= 0.8);
        let majors = |arm: ArmKind| -> f64 {
            let count = judge_labels
                .iter()
                .filter(|l| l.arm == arm && l.severity == MqmSeverity::Major)
                .count();
            if cues.is_empty() {
                0.0
            } else {
                count as f64 * 100.0 / cues.len() as f64
            }
        };
        let judge_counts = |arm: ArmKind| -> HashMap<String, f64> {
            let mut counts: HashMap<String, f64> = HashMap::new();
            for l in judge_labels
                .iter()
                .filter(|l| l.arm == arm && l.severity == MqmSeverity::Major)
            {
                *counts.entry(l.cue_id.clone()).or_insert(0.0) += 1.0;
            }
            counts
        };
        let counts_a = judge_counts(ArmKind::A);
        let counts_b = judge_counts(ArmKind::B);
        let counts_c = judge_counts(ArmKind::C);
        let improvement_ci = |x: &HashMap<String, f64>, y: &HashMap<String, f64>| {
            if paired_ids.is_empty() {
                None
            } else {
                let diffs: Vec<f64> = paired_ids
                    .iter()
                    .map(|id| {
                        x.get(id).copied().unwrap_or(0.0) - y.get(id).copied().unwrap_or(0.0)
                    })
                    .collect();
                Some(paired_bootstrap_ci_per_100(
                    &diffs,
                    options.bootstrap_reps,
                    options.bootstrap_seed,
                ))
            }
        };
        JudgeSummary {
            soft_only: !may_gate,
            may_gate,
            calibration,
            majors_per_100_a: majors(ArmKind::A),
            majors_per_100_b: majors(ArmKind::B),
            majors_per_100_c: majors(ArmKind::C),
            improvement_ci95_b_vs_a_per_100: improvement_ci(&counts_a, &counts_b),
            improvement_ci95_c_vs_a_per_100: improvement_ci(&counts_a, &counts_c),
            improvement_ci95_c_vs_b_per_100: improvement_ci(&counts_b, &counts_c),
        }
    });

    let cues_per_arm = cues.len();
    let smoke_gross_breakage = if cues_per_arm <= 100 {
        let gross = cues_per_arm == 0
            || display_a.empty_rate > 0.5
            || display_b.empty_rate > 0.5
            || display_c.empty_rate > 0.5
            || display_a.cps_pass_rate < 0.5
            || display_b.cps_pass_rate < 0.5
            || display_c.cps_pass_rate < 0.5;
        Some(gross)
    } else {
        None
    };

    Ok(GoldenReport {
        schema_version: SCHEMA_VERSION,
        dataset_name: set.dataset.name.clone(),
        split: match options.split {
            SplitFilter::All => "all".to_string(),
            SplitFilter::Dev => "dev".to_string(),
            SplitFilter::Regression => "regression".to_string(),
        },
        cues_per_arm,
        per_cue_texts: cues
            .iter()
            .map(|cue| {
                per_cue_by_id.get(&cue.id).cloned().unwrap_or_else(|| PerCueTexts {
                    cue_id: cue.id.clone(),
                    a: String::new(),
                    b: String::new(),
                    c: String::new(),
                })
            })
            .collect(),
        lessons,
        arm_a: ArmReport {
            display: display_a,
            glossary: glossary_a,
            must_keep: must_keep_report(&cues, &translated_a),
            integrity: merge_cue_integrity(&integrity_parts_a),
        },
        arm_b: ArmReport {
            display: display_b,
            glossary: glossary_b,
            must_keep: must_keep_report(&cues, &translated_b),
            integrity: merge_cue_integrity(&integrity_parts_b),
        },
        arm_c: ArmReport {
            display: display_c,
            glossary: glossary_c,
            must_keep: must_keep_report(&cues, &translated_c),
            integrity: merge_cue_integrity(&integrity_parts_c),
        },
        similarity,
        term_consistency,
        mqm,
        judge: judge_summary,
        smoke_gross_breakage,
        errors,
    })
}

pub fn brief_sha256(brief: &str) -> String {
    let digest = Sha256::digest(brief.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn cue_entries(cues: &[GoldenCue]) -> Vec<SrtEntry> {
    cues.iter()
        .enumerate()
        .map(|(i, c)| SrtEntry {
            index: i + 1,
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            text: c.source_text.clone(),
            tts_text: None,
            speaker: c.speaker.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    pub const FIXTURE: &str = r#"{
      "schema_version": 1,
      "dataset": {"name": "fixture", "source_url": "https://example.invalid/x.zip", "license": "MIT", "builder_seed": 7},
      "cues": [
        {"id": "l1-1", "lesson_id": "l1", "lesson_title": "Lesson One", "split": "dev", "stratum": "terms_numbers_names",
         "source_text": "I ate the marshmallow 42 times", "reference_vi": "Tôi ăn marshmallow 42 lần",
         "start_ms": 0, "end_ms": 5000,
         "must_keep": [{"text": "42", "kind": "number"}, {"text": "marshmallow", "kind": "name"}],
         "context_prev": "", "context_next": "Then I waited."},
        {"id": "l1-2", "lesson_id": "l1", "lesson_title": "Lesson One", "split": "dev", "stratum": "general",
         "source_text": "Then I waited quietly in the room", "reference_vi": "Rồi tôi chờ lặng lẽ trong phòng",
         "start_ms": 5250, "end_ms": 10250, "must_keep": [], "context_prev": "I ate the marshmallow 42 times", "context_next": ""},
        {"id": "l2-1", "lesson_id": "l2", "lesson_title": "Lesson Two", "split": "regression", "stratum": "fast_speech",
         "source_text": "The marshmallow experiment changed psychology", "reference_vi": "Thí nghiệm marshmallow đã thay đổi tâm lý học",
         "start_ms": 0, "end_ms": 5000, "must_keep": [{"text": "marshmallow", "kind": "name"}],
         "context_prev": "", "context_next": ""}
      ]
    }"#;

    fn display_with(cps_pass_rate: f64, empty_rate: f64) -> DisplayReport {
        DisplayReport {
            events: 10,
            cps_pass_rate,
            empty_rate,
            ..DisplayReport::default()
        }
    }

    fn label(cue: &str, arm: ArmKind, severity: MqmSeverity) -> MqmLabel {
        MqmLabel {
            cue_id: cue.to_string(),
            arm,
            category: "Accuracy".to_string(),
            severity,
            stage: MqmStage::Translator,
            evidence: "fixture".to_string(),
        }
    }

    #[test]
    fn parse_rejects_duplicate_cue_ids() {
        let bad = FIXTURE.replace("\"l1-2\"", "\"l1-1\"");
        let err = parse_golden_set(&bad).unwrap_err();
        assert!(err.contains("duplicate"), "unexpected error: {err}");
    }

    #[test]
    fn bootstrap_ci_excludes_zero_when_b_always_better() {
        let diffs = vec![1.0; 20];
        let (lo, hi) = paired_bootstrap_ci_per_100(&diffs, 2000, 42);
        assert!(lo > 0.0, "lo={lo} hi={hi}");
        assert!((hi - 100.0).abs() < 1e-9, "hi={hi}");
    }

    #[test]
    fn bootstrap_ci_contains_zero_when_arms_identical() {
        let diffs = vec![0.0; 20];
        let (lo, hi) = paired_bootstrap_ci_per_100(&diffs, 2000, 42);
        assert!(lo <= 0.0 && hi >= 0.0, "lo={lo} hi={hi}");
    }

    #[test]
    fn verdict_blocked_without_human_labels() {
        let ids = vec!["l1-1".to_string()];
        let s = evaluate_mqm_verdict(
            None,
            &ids,
            &display_with(1.0, 0.0),
            &display_with(1.0, 0.0),
            &display_with(1.0, 0.0),
            2000,
            42,
        );
        assert_eq!(s.verdict, MqmVerdict::BlockedOnHumanLabels);
        assert_eq!(s.majors_per_100_c, 0.0);
        assert!(!s.architecture_improvement_claimed);
    }

    #[test]
    fn verdict_claims_improvement_when_ci_excludes_zero_and_guardrails_hold() {
        let ids: Vec<String> = (0..20).map(|i| format!("c{i}")).collect();
        let labels: Vec<MqmLabel> = ids
            .iter()
            .map(|id| label(id, ArmKind::A, MqmSeverity::Major))
            .collect();
        let s = evaluate_mqm_verdict(
            Some(&labels),
            &ids,
            &display_with(1.0, 0.0),
            &display_with(1.0, 0.0),
            &display_with(1.0, 0.0),
            2000,
            42,
        );
        assert_eq!(s.verdict, MqmVerdict::ImprovementClaimed, "{s:?}");
        assert_eq!(s.majors_per_100_a, 100.0);
        assert_eq!(s.majors_per_100_b, 0.0);
        assert!(s.brief_improvement_claimed && s.architecture_improvement_claimed);
    }

    #[test]
    fn verdict_no_claim_when_guardrail_regresses() {
        let ids: Vec<String> = (0..20).map(|i| format!("c{i}")).collect();
        let labels: Vec<MqmLabel> = ids
            .iter()
            .map(|id| label(id, ArmKind::A, MqmSeverity::Major))
            .collect();
        let s = evaluate_mqm_verdict(
            Some(&labels),
            &ids,
            &display_with(1.0, 0.0),
            &display_with(0.5, 0.0),
            &display_with(0.5, 0.0),
            2000,
            42,
        );
        assert_eq!(s.verdict, MqmVerdict::NoClaimGuardrailRegression, "{s:?}");
        assert!(s.guardrail_regression);
    }

    #[test]
    fn judge_calibration_counts_major_agreement() {
        let human = vec![
            label("c1", ArmKind::A, MqmSeverity::Major),
            label("c2", ArmKind::A, MqmSeverity::Major),
        ];
        let judge = vec![
            label("c1", ArmKind::A, MqmSeverity::Major),
            label("c3", ArmKind::A, MqmSeverity::Major),
            label("c2", ArmKind::A, MqmSeverity::Minor),
        ];
        let cal = calibrate_judge(&judge, &human);
        assert_eq!(cal.true_positives, 1);
        assert_eq!(cal.false_positives, 1);
        assert_eq!(cal.false_negatives, 1);
        assert_eq!(cal.precision, 0.5);
        assert_eq!(cal.recall, 0.5);
    }

    #[test]
    fn mqm_label_without_stage_is_rejected() {
        let raw = r#"[{"cue_id":"c1","arm":"a","category":"Accuracy","severity":"major","evidence":"x"}]"#;
        assert!(parse_mqm_labels(raw).is_err());
    }

    struct FakeTranslator {
        brief_calls: Mutex<usize>,
        seen_briefs: Mutex<Vec<Option<String>>>,
    }

    impl FakeTranslator {
        fn new() -> Self {
            Self {
                brief_calls: Mutex::new(0),
                seen_briefs: Mutex::new(Vec::new()),
            }
        }
    }

    impl Translator for FakeTranslator {
        fn translate_batch(
            &self,
            _cfg: &AppConfig,
            cues: &[SrtEntry],
        ) -> Result<Vec<SrtEntry>, String> {
            self.translate_batch_with_brief(_cfg, cues, None)
        }

        fn translate_batch_with_brief(
            &self,
            _cfg: &AppConfig,
            cues: &[SrtEntry],
            brief: Option<&str>,
        ) -> Result<Vec<SrtEntry>, String> {
            self.seen_briefs.lock().unwrap().push(brief.map(str::to_string));
            Ok(cues
                .iter()
                .map(|c| {
                    let text = if brief.is_some() {
                        "Tôi ăn marshmallow 42 lần rồi chờ lặng lẽ".to_string()
                    } else {
                        "Tôi ăn kẹo rồi chờ".to_string()
                    };
                    SrtEntry {
                        index: c.index,
                        start_ms: c.start_ms,
                        end_ms: c.end_ms,
                        text,
                        tts_text: None,
                        speaker: None,
                    }
                })
                .collect())
        }

        fn generate_brief(
            &self,
            _cfg: &AppConfig,
            _title: &str,
            _opening: &[SrtEntry],
        ) -> Result<String, String> {
            *self.brief_calls.lock().unwrap() += 1;
            Ok("Style: plain.\nTerminology:\nmarshmallow -> marshmallow | mát-sờ-me-lâu\nNever drop: numbers".to_string())
        }
    }

    #[test]
    fn paired_run_generates_one_brief_per_lesson_and_uses_it_only_for_arm_b() {
        let set = parse_golden_set(FIXTURE).unwrap();
        let fake = FakeTranslator::new();
        let cfg = AppConfig::default();
        let report = run_paired_experiment(
            &fake,
            &cfg,
            &set,
            GoldenRunOptions::default(),
            None,
            None,
        )
        .unwrap();

        assert_eq!(*fake.brief_calls.lock().unwrap(), 2, "one brief per lesson");
        assert_eq!(report.cues_per_arm, 3);
        assert_eq!(report.lessons.len(), 2);
        assert!(report.lessons.iter().all(|l| l.brief_generated));
        assert!(report
            .lessons
            .iter()
            .all(|l| l.brief_sha256.as_deref() == Some(brief_sha256(l.brief.as_deref().unwrap_or("")).as_str()) || l.brief_sha256.is_some()));

        let seen = fake.seen_briefs.lock().unwrap().clone();
        let with_brief = seen.iter().filter(|b| b.is_some()).count();
        let without = seen.iter().filter(|b| b.is_none()).count();
        assert_eq!(with_brief, 2, "arm B batches: {seen:?}");
        assert_eq!(without, 2, "arm A batches: {seen:?}");

        assert_eq!(report.arm_b.must_keep.rate, Some(1.0), "{:?}", report.arm_b.must_keep);
        assert_eq!(report.arm_a.must_keep.checks, 3, "{:?}", report.arm_a.must_keep);
        assert_eq!(report.arm_a.must_keep.hits, 0, "{:?}", report.arm_a.must_keep);
        assert_eq!(report.arm_a.must_keep.rate, Some(0.0), "{:?}", report.arm_a.must_keep);
        assert_eq!(report.arm_b.glossary.rate, Some(1.0), "{:?}", report.arm_b.glossary);
        assert_eq!(report.arm_a.glossary.rate, Some(0.0), "{:?}", report.arm_a.glossary);
        assert_eq!(
            report.mqm.as_ref().map(|m| m.verdict),
            Some(MqmVerdict::BlockedOnHumanLabels),
            "no human labels must still emit the blocked verdict, got {:?}",
            report.mqm
        );
    }

    #[test]
    fn paired_run_populates_per_cue_texts_in_cue_order() {
        let set = parse_golden_set(FIXTURE).unwrap();
        let fake = FakeTranslator::new();
        let cfg = AppConfig::default();
        let report = run_paired_experiment(
            &fake,
            &cfg,
            &set,
            GoldenRunOptions::default(),
            None,
            None,
        )
        .unwrap();

        assert_eq!(report.per_cue_texts.len(), 3, "{:?}", report.per_cue_texts);
        let ids: Vec<&str> = report
            .per_cue_texts
            .iter()
            .map(|t| t.cue_id.as_str())
            .collect();
        assert_eq!(ids, vec!["l1-1", "l1-2", "l2-1"]);
        // Arm A ran without a brief, arm B with one (fake translator wording).
        assert_eq!(report.per_cue_texts[0].a, "Tôi ăn kẹo rồi chờ");
        assert_eq!(
            report.per_cue_texts[0].b,
            "Tôi ăn marshmallow 42 lần rồi chờ lặng lẽ"
        );
        // Arm C repair preserves the displayed text, so C matches B here.
        assert_eq!(report.per_cue_texts[0].c, report.per_cue_texts[0].b);
        // The exposed texts are the ones the metrics measured: arm B hits
        // both must-keep items on l1-1, arm A hits none.
        assert_eq!(report.arm_b.must_keep.hits, 3);
        assert_eq!(report.arm_a.must_keep.hits, 0);
    }

    fn frozen_row(cue: &str, a: &str, b: &str, c: &str) -> PerCueTexts {
        PerCueTexts {
            cue_id: cue.to_string(),
            a: a.to_string(),
            b: b.to_string(),
            c: c.to_string(),
        }
    }

    #[test]
    fn frozen_texts_mode_makes_zero_translator_calls_and_measures_frozen_texts() {
        let set = parse_golden_set(FIXTURE).unwrap();
        let fake = FakeTranslator::new();
        let cfg = AppConfig::default();
        let frozen = vec![
            frozen_row(
                "l1-1",
                "Tôi ăn kẹo marshmallow 42 lần",
                "",
                "Tôi ăn marshmallow 42 lần rồi",
            ),
            frozen_row(
                "l1-2",
                "Rồi tôi chờ lặng lẽ",
                "Rồi tôi đứng chờ yên lặng",
                "Rồi tôi chờ",
            ),
        ];
        let human = vec![label("l1-1", ArmKind::A, MqmSeverity::Major)];
        let report = run_paired_experiment(
            &fake,
            &cfg,
            &set,
            GoldenRunOptions {
                split: SplitFilter::Dev,
                frozen_texts: Some(frozen.clone()),
                ..GoldenRunOptions::default()
            },
            Some(&human),
            None,
        )
        .unwrap();

        // Zero translator calls: no briefs, no translation batches.
        assert_eq!(*fake.brief_calls.lock().unwrap(), 0);
        assert!(fake.seen_briefs.lock().unwrap().is_empty());
        assert!(report.lessons.iter().all(|l| !l.brief_generated && l.brief.is_none()));
        // The report echoes the frozen texts it measured.
        assert_eq!(report.per_cue_texts, frozen);
        // Metrics come from the frozen texts, not the fake translator:
        // frozen arm A hits both must-keeps on l1-1 (fake A hits none).
        assert_eq!(report.arm_a.must_keep.checks, 2);
        assert_eq!(report.arm_a.must_keep.hits, 2);
        // Frozen arm B has one empty displayed text.
        assert_eq!(report.arm_b.display.empty_count, 1);
        // The MQM verdict path also runs over the frozen cue set.
        let mqm = report.mqm.as_ref().unwrap();
        assert_eq!(mqm.cues_paired, 2);
        assert_eq!(mqm.majors_per_100_a, 50.0);
        assert_ne!(mqm.verdict, MqmVerdict::BlockedOnHumanLabels);
    }

    #[test]
    fn frozen_texts_missing_selected_cue_errors_loudly() {
        let set = parse_golden_set(FIXTURE).unwrap();
        let fake = FakeTranslator::new();
        let cfg = AppConfig::default();
        let frozen = vec![frozen_row("l1-1", "x", "y", "z")];
        let err = run_paired_experiment(
            &fake,
            &cfg,
            &set,
            GoldenRunOptions {
                split: SplitFilter::Dev,
                frozen_texts: Some(frozen),
                ..GoldenRunOptions::default()
            },
            None,
            None,
        )
        .unwrap_err();
        assert!(err.contains("missing frozen texts"), "unexpected error: {err}");
        assert!(err.contains("l1-2"), "error must name the missing cue: {err}");
        // No silent regeneration: the translator was never called.
        assert_eq!(*fake.brief_calls.lock().unwrap(), 0);
        assert!(fake.seen_briefs.lock().unwrap().is_empty());
    }

    #[test]
    fn parse_frozen_texts_accepts_bare_list_and_wrapped_object() {
        let list = r#"[{"cue_id":"c1","a":"một","b":"hai","c":"ba"}]"#;
        let wrapped = r#"{"per_cue_texts":[{"cue_id":"c1","a":"một","b":"hai","c":"ba"}]}"#;
        let from_list = parse_frozen_texts(list).unwrap();
        let from_wrapped = parse_frozen_texts(wrapped).unwrap();
        assert_eq!(from_list, from_wrapped);
        assert_eq!(from_list[0].b, "hai");

        let dup = r#"[{"cue_id":"c1","a":"x","b":"y","c":"z"},{"cue_id":"c1","a":"x","b":"y","c":"z"}]"#;
        let err = parse_frozen_texts(dup).unwrap_err();
        assert!(err.contains("duplicate"), "unexpected error: {err}");
        assert!(parse_frozen_texts(r#"[{"cue_id":"c1","a":"x"}]"#).is_err());
    }

    #[test]
    fn select_cues_filters_split_and_limit() {
        let set = parse_golden_set(FIXTURE).unwrap();
        assert_eq!(select_cues(&set, SplitFilter::Dev, None).len(), 2);
        assert_eq!(select_cues(&set, SplitFilter::Regression, None).len(), 1);
        assert_eq!(select_cues(&set, SplitFilter::All, Some(1)).len(), 1);
    }
}
