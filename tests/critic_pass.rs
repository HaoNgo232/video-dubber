use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use video_dubber::engine::{
    critic_flags, critic_pass, parse_brief_terminology, BudgetRepair, BriefTerm,
};
use video_dubber::seams::{
    AppConfig, CriticFinding, CriticKind, CriticRequest, GuidedRetranslationRequest, Translator,
    UtteranceBudget,
};
use video_dubber::srt::SrtEntry;

fn timed_entry(index: usize, start_ms: u64, end_ms: u64, text: &str) -> SrtEntry {
    SrtEntry {
        index,
        start_ms,
        end_ms,
        text: text.to_string(),
        tts_text: None,
        speaker: None,
    }
}

fn budget(spoken_syllables: usize) -> UtteranceBudget {
    UtteranceBudget {
        window_ms: 4000,
        display_chars: 200,
        spoken_syllables,
    }
}

struct CriticFake {
    critique_calls: Mutex<usize>,
    guided_calls: Mutex<usize>,
    findings_by_index: HashMap<usize, Vec<(String, String, String)>>,
    guided_by_index: HashMap<usize, (String, Option<String>)>,
}

impl CriticFake {
    fn new() -> Self {
        Self {
            critique_calls: Mutex::new(0),
            guided_calls: Mutex::new(0),
            findings_by_index: HashMap::new(),
            guided_by_index: HashMap::new(),
        }
    }

    fn finding(mut self, index: usize, kind: &str, evidence: &str, hint: &str) -> Self {
        self.findings_by_index
            .entry(index)
            .or_default()
            .push((kind.to_string(), evidence.to_string(), hint.to_string()));
        self
    }

    fn guided(mut self, index: usize, text: &str, tts_text: Option<&str>) -> Self {
        self.guided_by_index
            .insert(index, (text.to_string(), tts_text.map(str::to_string)));
        self
    }
}

impl Translator for CriticFake {
    fn translate_batch(&self, _cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
        Ok(cues.to_vec())
    }

    fn critique_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        requests: &[CriticRequest],
    ) -> Result<Vec<CriticFinding>, String> {
        *self.critique_calls.lock().unwrap() += 1;
        let mut out = Vec::new();
        for (i, req) in requests.iter().enumerate() {
            if let Some(findings) = self.findings_by_index.get(&req.draft.index) {
                for (category, evidence, hint) in findings {
                    out.push(CriticFinding {
                        id: i + 1,
                        category: category.clone(),
                        evidence: evidence.clone(),
                        hint: hint.clone(),
                    });
                }
            }
        }
        Ok(out)
    }

    fn guided_retranslate_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        requests: &[GuidedRetranslationRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        *self.guided_calls.lock().unwrap() += 1;
        let mut out = Vec::new();
        for req in requests {
            let mut cand = req.draft.clone();
            if let Some((text, tts_text)) = self.guided_by_index.get(&req.draft.index) {
                cand.text = text.clone();
                cand.tts_text = tts_text.clone();
            }
            out.push(cand);
        }
        Ok(out)
    }
}

fn run_critic(
    translated: &mut [SrtEntry],
    source_text: &str,
    budget: UtteranceBudget,
    brief: Option<&str>,
    translator: &CriticFake,
) -> Vec<video_dubber::engine::CriticOutcome> {
    let source = vec![timed_entry(1, 0, 4000, source_text)];
    let budgets = vec![budget];
    let cancel = AtomicBool::new(false);
    critic_pass(
        &BudgetRepair {
            translator,
            cfg: &AppConfig::default(),
            brief,
            source: &source,
            budgets: &budgets,
            cancel_flag: &cancel,
        },
        translated,
        &mut |_| {},
    )
}

const DOCKER_BRIEF: &str = "Terminology:\n- Docker -> Docker | Đóc-cơ";

#[test]
fn unflagged_compliant_output_is_never_sent_to_critic() {
    let fake = CriticFake::new();
    let mut translated = vec![timed_entry(1, 0, 4000, "Tôi dùng Docker hôm nay")];
    let outcomes = run_critic(
        &mut translated,
        "I use Docker today",
        budget(50),
        Some(DOCKER_BRIEF),
        &fake,
    );
    assert_eq!(*fake.critique_calls.lock().unwrap(), 0, "critic must audit flagged items only");
    assert_eq!(*fake.guided_calls.lock().unwrap(), 0);
    assert!(outcomes[0].flags.is_empty());
    assert!(!outcomes[0].confirmed && !outcomes[0].rewritten);
    // Derivation still respells the brief term for speech.
    assert_eq!(translated[0].tts_text.as_deref(), Some("Tôi dùng Đóc-cơ hôm nay"));
}

#[test]
fn unknown_mixed_case_term_left_raw_is_flagged_and_fixed_in_one_round_trip() {
    let fake = CriticFake::new()
        .finding(1, "respelling", "Docker", "Respell Docker as Đóc-cơ in the spoken text")
        .guided(1, "Tôi dùng Docker hôm nay", Some("Tôi dùng Đóc-cơ hôm nay"));
    let mut translated = vec![timed_entry(1, 0, 4000, "Tôi dùng Docker hôm nay")];
    let outcomes = run_critic(
        &mut translated,
        "I use Docker today",
        budget(50),
        None,
        &fake,
    );
    assert!(outcomes[0].flags.contains(&CriticKind::Respelling));
    assert!(outcomes[0].confirmed && outcomes[0].rewritten);
    assert_eq!(*fake.critique_calls.lock().unwrap(), 1);
    assert_eq!(*fake.guided_calls.lock().unwrap(), 1, "one hint round-trip per flagged item");
    assert_eq!(translated[0].text, "Tôi dùng Docker hôm nay", "displayed English spelling is kept");
    assert_eq!(translated[0].tts_text.as_deref(), Some("Tôi dùng Đóc-cơ hôm nay"));
}

#[test]
fn finding_without_concrete_offending_text_is_rejected_by_skeptical_verification() {
    let fake = CriticFake::new()
        .finding(1, "respelling", "Workflow", "Respell Workflow")
        .guided(1, "Tôi dùng Docker hôm nay", Some("Tôi dùng Đóc-cơ hôm nay"));
    let mut translated = vec![timed_entry(1, 0, 4000, "Tôi dùng Docker hôm nay")];
    let outcomes = run_critic(&mut translated, "I use Docker today", budget(50), None, &fake);
    assert!(outcomes[0].flags.contains(&CriticKind::Respelling), "item is flagged");
    assert!(!outcomes[0].confirmed, "evidence not in the cue text must not confirm a defect");
    assert!(!outcomes[0].rewritten);
    assert_eq!(*fake.guided_calls.lock().unwrap(), 0, "no rewrite is spent on an unverified claim");
    assert_eq!(translated[0].tts_text, None);
}

#[test]
fn finding_for_a_category_that_was_not_flagged_is_rejected() {
    let fake = CriticFake::new()
        .finding(1, "over_budget", "Docker", "Shorten this line")
        .guided(1, "Ngắn gọn.", Some("Ngắn gọn."));
    let mut translated = vec![timed_entry(1, 0, 4000, "Tôi dùng Docker hôm nay")];
    let outcomes = run_critic(&mut translated, "I use Docker today", budget(50), None, &fake);
    assert!(!outcomes[0].confirmed, "critic may only confirm a flagged category");
    assert_eq!(*fake.guided_calls.lock().unwrap(), 0);
}

#[test]
fn skeptical_no_defect_verdict_spends_no_rewrite() {
    // No findings: the critic defaults to no-defect on a flagged item.
    let fake = CriticFake::new().guided(1, "Ngắn gọn.", Some("Ngắn gọn."));
    let mut translated = vec![timed_entry(1, 0, 4000, "Tôi dùng Docker hôm nay")];
    let outcomes = run_critic(&mut translated, "I use Docker today", budget(50), None, &fake);
    assert_eq!(*fake.critique_calls.lock().unwrap(), 1, "flagged item is audited");
    assert_eq!(*fake.guided_calls.lock().unwrap(), 0);
    assert!(!outcomes[0].confirmed && !outcomes[0].rewritten);
    assert_eq!(translated[0].text, "Tôi dùng Docker hôm nay");
}

#[test]
fn guided_candidate_dropping_a_protected_number_is_rejected() {
    let displayed = "Câu dài này chứa số 42 và không được cắt bỏ phần nào cả";
    let fake = CriticFake::new()
        .finding(1, "over_budget", "42", "Shorten but keep 42 and không")
        .guided(1, displayed, Some("Ngắn gọn."));
    let mut translated = vec![timed_entry(1, 0, 4000, displayed)];
    let outcomes = run_critic(
        &mut translated,
        "This long sentence holds 42 and must not lose anything",
        budget(5),
        None,
        &fake,
    );
    assert!(outcomes[0].confirmed);
    assert!(!outcomes[0].rewritten, "dropping 42/không from spoken text must be rejected");
    assert_eq!(translated[0].text, displayed);
    assert_eq!(translated[0].tts_text, None);
    assert_eq!(*fake.guided_calls.lock().unwrap(), 1, "still exactly one round-trip");
}

#[test]
fn guided_candidate_that_stays_flagged_is_not_adopted_and_round_trip_stays_bounded() {
    let fake = CriticFake::new()
        .finding(1, "respelling", "Docker", "Respell Docker as Đóc-cơ")
        .guided(1, "Tôi dùng Docker hôm nay", Some("Tôi dùng Docker hôm nay"));
    let mut translated = vec![timed_entry(1, 0, 4000, "Tôi dùng Docker hôm nay")];
    let outcomes = run_critic(&mut translated, "I use Docker today", budget(50), None, &fake);
    assert!(!outcomes[0].rewritten, "a candidate with the same flags is not an improvement");
    assert_eq!(*fake.guided_calls.lock().unwrap(), 1, "never a second round-trip");
    assert_eq!(translated[0].tts_text, None);
}

#[test]
fn dropped_number_in_displayed_text_is_flagged_and_restored_by_guided_retranslation() {
    let fake = CriticFake::new()
        .finding(1, "dropped_never_drop", "42", "Restore the number 42 in the translation")
        .guided(1, "Dùng 42 mẫu hôm nay", Some("Dùng 42 mẫu hôm nay"));
    let mut translated = vec![timed_entry(1, 0, 4000, "Dùng mẫu hôm nay")];
    let outcomes = run_critic(
        &mut translated,
        "Use 42 samples today",
        budget(50),
        None,
        &fake,
    );
    assert!(outcomes[0].flags.contains(&CriticKind::DroppedNeverDrop));
    assert!(outcomes[0].rewritten);
    assert_eq!(translated[0].text, "Dùng 42 mẫu hôm nay");
}

#[test]
fn terminology_flag_fires_when_the_briefed_displayed_form_is_missing() {
    let terms: Vec<BriefTerm> = parse_brief_terminology(DOCKER_BRIEF);
    let entry = timed_entry(1, 0, 4000, "Mở bây giờ");
    let flags = critic_flags("Open Docker now", &entry, &budget(50), &terms);
    assert!(flags.contains(&CriticKind::Terminology));
    assert!(!flags.contains(&CriticKind::OverBudget));
}

#[test]
fn soft_fail_indexes_report_cues_still_over_spoken_budget() {
    let entries = vec![
        timed_entry(1, 0, 4000, "Ngắn gọn"),
        timed_entry(2, 0, 4000, "Câu dài này còn quá dài so với cửa sổ thoại ngắn"),
    ];
    let budgets = vec![budget(50), budget(3)];
    let indexes = video_dubber::engine::soft_fail_cue_indexes(&entries, &budgets);
    assert_eq!(indexes, vec![2]);
}
