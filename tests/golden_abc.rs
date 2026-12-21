use std::sync::atomic::AtomicBool;
use video_dubber::golden::{
    run_paired_experiment, ArmKind, GoldenCue, GoldenDatasetMeta, GoldenRunOptions, GoldenSet,
    GoldenSplit, GoldenStratum, MqmLabel, MqmSeverity, MqmStage,
};
use video_dubber::seams::{AppConfig, RepairRequest, Translator};
use video_dubber::srt::SrtEntry;

const REFERENCE: &str = "Mở workflow ngay bây giờ";

struct AbcFake;

impl Translator for AbcFake {
    fn translate_batch(&self, _cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
        Ok(cues.to_vec())
    }

    fn generate_brief(
        &self,
        _cfg: &AppConfig,
        _title: &str,
        _opening_cues: &[SrtEntry],
    ) -> Result<String, String> {
        Ok("Style: neutral classroom tone.\nTerminology:\n- workflow -> workflow | uốc-phờ-lâu\n".to_string())
    }

    fn translate_batch_with_brief(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
        brief: Option<&str>,
    ) -> Result<Vec<SrtEntry>, String> {
        Ok(cues
            .iter()
            .map(|c| {
                let mut out = c.clone();
                out.text = if brief.is_some() {
                    REFERENCE.to_string()
                } else if c.index % 2 == 0 {
                    // Arm A renders the term inconsistently across cues.
                    REFERENCE.to_string()
                } else {
                    "Mở bảng điều khiển ngay bây giờ hoàn toàn".to_string()
                };
                out
            })
            .collect())
    }

    fn repair_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        requests: &[RepairRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        Ok(requests
            .iter()
            .map(|r| {
                let mut cand = r.draft.clone();
                cand.tts_text = Some("Mở workflow ngay".to_string());
                cand
            })
            .collect())
    }
}

fn cue(n: usize) -> GoldenCue {
    GoldenCue {
        id: format!("c{n}"),
        lesson_id: "lesson-1".to_string(),
        lesson_title: "Lesson One".to_string(),
        split: GoldenSplit::Dev,
        stratum: GoldenStratum::General,
        source_text: "Open the workflow panel now".to_string(),
        reference_vi: REFERENCE.to_string(),
        start_ms: (n as u64 - 1) * 1000,
        end_ms: n as u64 * 1000,
        must_keep: Vec::new(),
        context_prev: String::new(),
        context_next: String::new(),
    }
}

fn dataset() -> GoldenSet {
    GoldenSet {
        schema_version: 1,
        dataset: GoldenDatasetMeta {
            name: "abc-fixture".to_string(),
            source_url: "fixture".to_string(),
            license: "fixture".to_string(),
            builder_seed: 7,
        },
        cues: (1..=4).map(cue).collect(),
    }
}

fn label(cue_id: &str, arm: ArmKind) -> MqmLabel {
    MqmLabel {
        cue_id: cue_id.to_string(),
        arm,
        category: "accuracy".to_string(),
        severity: MqmSeverity::Major,
        stage: MqmStage::Translator,
        evidence: String::new(),
    }
}

fn run(
    human: Option<&[MqmLabel]>,
    judge: Option<&[MqmLabel]>,
) -> video_dubber::golden::GoldenReport {
    let cancel = AtomicBool::new(false);
    let _ = cancel;
    run_paired_experiment(
        &AbcFake,
        &AppConfig::default(),
        &dataset(),
        GoldenRunOptions::default(),
        human,
        judge,
    )
    .expect("paired experiment runs")
}

#[test]
fn abc_report_carries_arm_c_soft_signals_and_human_verdict() {
    let human: Vec<MqmLabel> = (1..=4)
        .map(|n| label(&format!("c{n}"), ArmKind::A))
        .chain((1..=2).map(|n| label(&format!("c{n}"), ArmKind::B)))
        .collect();
    let judge = vec![
        label("c1", ArmKind::A),
        label("c1", ArmKind::B),
        label("c1", ArmKind::C),
    ];
    let report = run(Some(&human), Some(&judge));

    // Arm C (brief + repair) exists alongside A and B.
    assert_eq!(report.arm_c.must_keep.checks, report.arm_a.must_keep.checks);

    let mqm = report.mqm.expect("mqm summary always emitted");
    assert_eq!(mqm.majors_per_100_a, 100.0);
    assert_eq!(mqm.majors_per_100_b, 50.0);
    assert_eq!(mqm.majors_per_100_c, 0.0);
    assert_eq!(mqm.critical_c, 0);
    let c_vs_a = mqm.paired_ci95_c_vs_a_per_100.expect("C vs A CI");
    assert!(c_vs_a.0 > 0.0, "C beats A on every cue, CI must exclude zero: {c_vs_a:?}");
    assert!(mqm.paired_ci95_c_vs_b_per_100.is_some());
    assert!(mqm.architecture_improvement_claimed, "C vs A improvement with clean guardrails");
    assert!(!mqm.repair_improvement_claimed, "C vs B CI includes zero in this fixture");

    // Soft signals are reported with CIs and never gate: judge is uncalibrated.
    let similarity = report.similarity.expect("similarity summary");
    assert!(similarity.soft_only);
    assert_eq!(similarity.arm_b, Some(1.0));
    assert!(similarity.ci95_b_vs_a.is_some());
    assert!(similarity.ci95_c_vs_a.is_some());
    let consistency = report.term_consistency.expect("term consistency summary");
    assert!(consistency.soft_only);
    assert_eq!(consistency.arm_a, Some(0.0));
    assert_eq!(consistency.arm_b, Some(1.0));
    assert_eq!(consistency.arm_c, Some(1.0));
    assert!(consistency.ci95_b_vs_a.is_some());

    let judge_summary = report.judge.expect("judge summary");
    assert!(judge_summary.soft_only && !judge_summary.may_gate);
    assert_eq!(judge_summary.majors_per_100_c, 25.0);
    assert!(judge_summary.improvement_ci95_c_vs_a_per_100.is_some());
}

#[test]
fn abc_verdict_stays_blocked_without_human_labels_and_no_soft_signal_claims() {
    let judge = vec![label("c1", ArmKind::C), label("c2", ArmKind::C)];
    let report = run(None, Some(&judge));
    let mqm = report.mqm.expect("mqm summary always emitted");
    assert_eq!(
        mqm.verdict,
        video_dubber::golden::MqmVerdict::BlockedOnHumanLabels
    );
    assert!(!mqm.brief_improvement_claimed);
    assert!(!mqm.repair_improvement_claimed);
    assert!(!mqm.architecture_improvement_claimed);
    assert!(report.similarity.is_some(), "soft signals still reported, never gating");
}
