use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use video_dubber::golden::{
    run_paired_experiment, ArmKind, GoldenCue, GoldenDatasetMeta, GoldenRunOptions, GoldenSet,
    GoldenSplit, GoldenStratum, MqmLabel, MqmSeverity, MqmStage, PerCueTexts,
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
        speaker: None,
    }
}

#[test]
fn golden_cue_without_speaker_key_deserializes_as_unknown() {
    let legacy = r#"{"id":"c1","lesson_id":"l1","lesson_title":"L1","split":"dev",
        "stratum":"general","source_text":"Hello","reference_vi":"Xin chao",
        "start_ms":0,"end_ms":1000}"#;
    let cue: GoldenCue = serde_json::from_str(legacy).expect("legacy golden cue must deserialize");
    assert_eq!(cue.speaker, None);

    let labeled = r#"{"id":"c1","lesson_id":"l1","lesson_title":"L1","split":"dev",
        "stratum":"general","source_text":"Hello","reference_vi":"Xin chao",
        "start_ms":0,"end_ms":1000,"speaker":"alice"}"#;
    let cue: GoldenCue = serde_json::from_str(labeled).expect("labeled golden cue must deserialize");
    assert_eq!(cue.speaker, Some("alice".to_string()));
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

struct CountingTranslator {
    calls: Arc<AtomicUsize>,
}

impl Translator for CountingTranslator {
    fn translate_batch(&self, _cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(cues.to_vec())
    }

    fn generate_brief(
        &self,
        _cfg: &AppConfig,
        _title: &str,
        _opening_cues: &[SrtEntry],
    ) -> Result<String, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok("brief".to_string())
    }

    fn translate_batch_with_brief(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
        _brief: Option<&str>,
    ) -> Result<Vec<SrtEntry>, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(cues.to_vec())
    }

    fn repair_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        requests: &[video_dubber::seams::RepairRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(requests.iter().map(|r| r.draft.clone()).collect())
    }
}

#[test]
fn golden_arm_integrity_populated_under_live_fakes() {
    let report = run(None, None);
    // The ABC fake emits unpunctuated texts, so every boundary is an open
    // tail and the single lesson sentence group never closes.
    assert_eq!(report.arm_a.integrity.cues, 4);
    assert_eq!(report.arm_a.integrity.open_count, 4);
    assert_eq!(report.arm_a.integrity.terminal_count, 0);
    assert_eq!(report.arm_a.integrity.unclosed_groups, 1);
    assert_eq!(report.arm_b.integrity.cues, 4);
    assert_eq!(report.arm_b.integrity.open_count, 4);
    assert_eq!(report.arm_c.integrity.cues, 4);
}

#[test]
fn golden_frozen_texts_report_integrity_with_zero_translator_calls() {
    let frozen = vec![
        PerCueTexts {
            cue_id: "c1".to_string(),
            a: "Tôi nhìn thấy cái".to_string(),
            b: "Tôi nhìn thấy quyển sách trên bàn.".to_string(),
            c: "Tôi thấy cái".to_string(),
        },
        PerCueTexts {
            cue_id: "c2".to_string(),
            a: "sách ở trên bàn.".to_string(),
            b: "Trời hôm nay rất đẹp.".to_string(),
            c: "sách.".to_string(),
        },
        PerCueTexts {
            cue_id: "c3".to_string(),
            a: "Trời hôm nay đẹp.".to_string(),
            b: "Tôi đi học mỗi ngày.".to_string(),
            c: "Trời đẹp.".to_string(),
        },
        PerCueTexts {
            cue_id: "c4".to_string(),
            a: "Tôi đi chợ, và".to_string(),
            b: "Chúng tôi ăn cơm tối.".to_string(),
            c: "Tôi đi chợ, và".to_string(),
        },
    ];
    let calls = Arc::new(AtomicUsize::new(0));
    let translator = CountingTranslator {
        calls: Arc::clone(&calls),
    };
    let options = GoldenRunOptions {
        frozen_texts: Some(frozen),
        ..GoldenRunOptions::default()
    };
    let report = run_paired_experiment(
        &translator,
        &AppConfig::default(),
        &dataset(),
        options,
        None,
        None,
    )
    .expect("frozen paired experiment runs");
    assert_eq!(calls.load(Ordering::Relaxed), 0, "frozen mode calls no translator");

    let a = &report.arm_a.integrity;
    assert_eq!(a.cues, 4);
    assert_eq!(a.terminal_count, 2);
    assert_eq!(a.open_count, 1);
    assert_eq!(a.cut_count, 1);
    assert_eq!(a.cut_cue_ids, vec!["c1".to_string()]);
    assert_eq!(
        a.boundaries.iter().find(|b| b.cue_id == "c1").map(|b| b.rule.as_str()),
        Some("dangling_classifier")
    );
    assert_eq!(a.sentence_groups, 2);
    assert_eq!(a.unclosed_groups, 1);
    assert_eq!(a.unclosed_group_cue_ids, vec!["c4".to_string()]);

    let b = &report.arm_b.integrity;
    assert_eq!(b.terminal_count, 4);
    assert_eq!(b.cut_count, 0);
    assert_eq!(b.sentence_groups, 4);
    assert_eq!(b.unclosed_groups, 0);

    let c = &report.arm_c.integrity;
    assert_eq!(c.terminal_count, 2);
    assert_eq!(c.cut_count, 1);
    assert_eq!(c.cut_cue_ids, vec!["c1".to_string()]);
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
