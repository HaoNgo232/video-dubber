use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use video_dubber::engine::{
    apply_spoken_derivation, derive_spoken_text, merge_short_entries_for_tts,
    parse_brief_terminology, repair_over_budget, unrespoken_english_terms, BudgetRepair,
    BriefTerm,
};
use video_dubber::seams::{AppConfig, RepairRequest, RepairStage, Translator, UtteranceBudget};
use video_dubber::srt::SrtEntry;

const BRIEF: &str = "\
Style: neutral classroom tone.\n\
Terminology:\n\
- Claude -> Claude | Clo-đờ\n\
- Docker -> Docker | Đóc-cơ\n\
- API -> API | ây-pi-ai\n\
Never drop: negations, numbers, names.";

fn term(displayed: &str, spoken: &str) -> BriefTerm {
    BriefTerm {
        displayed: displayed.to_string(),
        spoken: spoken.to_string(),
    }
}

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

fn entry(text: &str, tts_text: Option<&str>) -> SrtEntry {
    SrtEntry {
        index: 1,
        start_ms: 0,
        end_ms: 1000,
        text: text.to_string(),
        tts_text: tts_text.map(str::to_string),
        speaker: None,
    }
}

#[test]
fn brief_terminology_table_parses_display_and_spoken_forms() {
    let terms = parse_brief_terminology(BRIEF);
    assert_eq!(
        terms,
        vec![
            term("Claude", "Clo-đờ"),
            term("Docker", "Đóc-cơ"),
            term("API", "ây-pi-ai"),
        ]
    );
    assert!(parse_brief_terminology("Style: plain prose, no table.").is_empty());
    assert!(parse_brief_terminology("").is_empty());
}

#[test]
fn derivation_respells_brief_terms_when_model_gives_no_tts_text() {
    let terms = parse_brief_terminology(BRIEF);
    let spoken = derive_spoken_text("Tôi dùng Claude và Docker.", None, &terms);
    assert_eq!(spoken, "Tôi dùng Clo-đờ và Đóc-cơ.");
}

#[test]
fn derivation_repairs_english_term_left_in_model_tts_text() {
    let terms = parse_brief_terminology(BRIEF);
    // AC: a term left in English spelling is caught deterministically...
    assert_eq!(
        unrespoken_english_terms("Dùng API ngay", &terms),
        vec!["API".to_string()]
    );
    // ...and repaired from the brief table instead of being voiced raw.
    let spoken = derive_spoken_text("Dùng API ngay", Some("Dùng API ngay"), &terms);
    assert_eq!(spoken, "Dùng ây-pi-ai ngay");
    assert!(unrespoken_english_terms(&spoken, &terms).is_empty());
}

#[test]
fn derivation_preserves_model_respelling_for_terms_outside_the_brief() {
    let spoken = derive_spoken_text("Tôi dùng Docker", Some("Tôi dùng Đóc-cơ"), &[]);
    assert_eq!(spoken, "Tôi dùng Đóc-cơ");
}

#[test]
fn derivation_resppells_acronyms_left_in_english_without_a_brief_term() {
    let spoken = derive_spoken_text("Bật API và CPU lên", None, &[]);
    assert_eq!(spoken, "Bật ây-pi-ai và xi-pi-u lên");
    assert!(unrespoken_english_terms(&spoken, &[]).is_empty());
}

#[test]
fn derivation_handles_multiword_terms_and_punctuation() {
    let terms = vec![term("machine learning", "mơ-sin lơ-ninh"), term("Claude", "Clo-đờ")];
    assert_eq!(
        derive_spoken_text("Tôi học machine learning hôm nay", None, &terms),
        "Tôi học mơ-sin lơ-ninh hôm nay"
    );
    assert_eq!(
        derive_spoken_text("Dùng Claude, ngay!", None, &terms),
        "Dùng Clo-đờ, ngay!"
    );
}

#[test]
fn derivation_leaves_plain_vietnamese_unchanged() {
    assert_eq!(
        derive_spoken_text("Câu này tiếng Việt thuần.", None, &[]),
        "Câu này tiếng Việt thuần."
    );
    assert_eq!(
        derive_spoken_text("Câu này, tiếng Việt thuần.", None, &[]),
        "Câu này, tiếng Việt thuần."
    );
}

#[test]
fn derivation_turns_trailing_ellipsis_into_trailing_comma() {
    assert_eq!(
        derive_spoken_text("gửi tiền vào ngân hàng...", None, &[]),
        "gửi tiền vào ngân hàng,"
    );
    assert_eq!(
        derive_spoken_text("gửi tiền vào ngân hàng…", None, &[]),
        "gửi tiền vào ngân hàng,"
    );
}

#[test]
fn derivation_turns_mid_sentence_ellipsis_before_lowercase_into_comma() {
    assert_eq!(
        derive_spoken_text("và bạn... là cả ba", None, &[]),
        "và bạn, là cả ba"
    );
    assert_eq!(
        derive_spoken_text("và bạn … là cả ba", None, &[]),
        "và bạn, là cả ba"
    );
}

#[test]
fn derivation_collapses_ellipsis_next_to_existing_comma_to_one_comma() {
    assert_eq!(
        derive_spoken_text("và bạn,... là cả ba", None, &[]),
        "và bạn, là cả ba"
    );
    assert_eq!(
        derive_spoken_text("và bạn, ... là cả ba", None, &[]),
        "và bạn, là cả ba"
    );
    assert_eq!(
        derive_spoken_text("và bạn... , là cả ba", None, &[]),
        "và bạn, là cả ba"
    );
}

#[test]
fn derivation_drops_leading_ellipsis_and_keeps_displayed_text_unchanged() {
    let mut e = entry("... và bạn là cả ba ...", None);
    apply_spoken_derivation(&mut e, &[]);
    assert_eq!(e.text, "... và bạn là cả ba ...", "displayed text untouched");
    assert_eq!(e.tts_text.as_deref(), Some("và bạn là cả ba,"));
}

const LONG_DISPLAY: &str = "đây là câu dịch chứa số 42 và không nên cắt bỏ phần nào cả trong câu dịch này hôm nay thêm một chút nữa cho đủ dài hơn hẳn";
const CONDENSED_SPOKEN: &str = "Số 42 không đổi.";

struct ScriptedRepair {
    minimal: String,
    rewrite: String,
    requests: Mutex<Vec<(usize, RepairStage)>>,
}

impl ScriptedRepair {
    fn new(minimal: &str, rewrite: &str) -> Self {
        Self {
            minimal: minimal.to_string(),
            rewrite: rewrite.to_string(),
            requests: Mutex::new(Vec::new()),
        }
    }
}

impl Translator for ScriptedRepair {
    fn translate_batch(&self, _cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
        Ok(cues.to_vec())
    }

    fn repair_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        requests: &[RepairRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        let mut out = Vec::with_capacity(requests.len());
        for req in requests {
            self.requests
                .lock()
                .unwrap()
                .push((req.draft.index, req.stage));
            let mut cand = req.draft.clone();
            cand.text = match req.stage {
                RepairStage::MinimalEdit => self.minimal.clone(),
                RepairStage::Rewrite => self.rewrite.clone(),
            };
            cand.tts_text = None;
            out.push(cand);
        }
        Ok(out)
    }
}

fn run_repair(
    translated: &mut [SrtEntry],
    source_text: &str,
    budget: UtteranceBudget,
    brief: Option<&str>,
    translator: &ScriptedRepair,
) -> Vec<video_dubber::engine::RepairOutcome> {
    let source = vec![timed_entry(1, 0, 1000, source_text)];
    let budgets = vec![budget];
    let cancel = AtomicBool::new(false);
    repair_over_budget(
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

#[test]
fn repair_condenses_spoken_text_only_and_keeps_displayed_full() {
    let translator = ScriptedRepair::new(CONDENSED_SPOKEN, CONDENSED_SPOKEN);
    let mut translated = vec![timed_entry(1, 0, 4000, LONG_DISPLAY)];
    let outcomes = run_repair(
        &mut translated,
        "Never cut 42 samples",
        UtteranceBudget { window_ms: 4000, display_chars: 68, spoken_syllables: 5 },
        None,
        &translator,
    );
    assert!(outcomes[0].repaired, "overflow past margin must be repaired");
    assert_eq!(
        translated[0].text, LONG_DISPLAY,
        "displayed text is canonical: repair must not shorten it"
    );
    assert_eq!(
        translated[0].tts_text.as_deref(),
        Some(CONDENSED_SPOKEN),
        "condensation lands on Spoken Text only"
    );
}

#[test]
fn display_over_alone_never_triggers_repair_or_cuts_meaning() {
    let translator = ScriptedRepair::new(CONDENSED_SPOKEN, CONDENSED_SPOKEN);
    let brief = "Terminology:\n- Docker -> Docker | Đóc-cơ";
    let mut translated = vec![timed_entry(1, 0, 4000, "Tôi dùng Docker hôm nay")];
    let outcomes = run_repair(
        &mut translated,
        "I use Docker today",
        // Display budget blown (10 chars) but spoken budget fits easily.
        UtteranceBudget { window_ms: 4000, display_chars: 10, spoken_syllables: 50 },
        Some(brief),
        &translator,
    );
    assert!(translator.requests.lock().unwrap().is_empty(), "no repair on display-over alone");
    assert!(!outcomes[0].repaired && !outcomes[0].soft_fail);
    assert_eq!(translated[0].text, "Tôi dùng Docker hôm nay");
    assert_eq!(
        translated[0].tts_text.as_deref(),
        Some("Tôi dùng Đóc-cơ hôm nay"),
        "spoken carries the brief respelling, same wording"
    );
}

#[test]
fn repair_candidate_dropping_protected_item_from_spoken_is_rejected() {
    let translator = ScriptedRepair::new(
        "Không đổi thêm một chút nữa cho đủ dài hơn hôm nay.",
        CONDENSED_SPOKEN,
    );
    let mut translated = vec![timed_entry(1, 0, 4000, LONG_DISPLAY)];
    let outcomes = run_repair(
        &mut translated,
        "Never cut 42 samples",
        UtteranceBudget { window_ms: 4000, display_chars: 68, spoken_syllables: 5 },
        None,
        &translator,
    );
    assert_eq!(
        translator.requests.lock().unwrap().clone(),
        vec![(1, RepairStage::MinimalEdit), (1, RepairStage::Rewrite)]
    );
    assert!(outcomes[0].repaired);
    assert_eq!(translated[0].text, LONG_DISPLAY);
    assert_eq!(translated[0].tts_text.as_deref(), Some(CONDENSED_SPOKEN));
}

#[test]
fn soft_fail_keeps_full_displayed_and_full_derived_spoken() {
    let always_long = format!("{LONG_DISPLAY} thêm nữa hôm nay");
    let translator = ScriptedRepair::new(&always_long, &always_long);
    let brief = "Terminology:\n- Docker -> Docker | Đóc-cơ";
    let displayed = "Tôi dùng Docker và đây là câu rất dài không thể vừa trong cửa sổ thoại ngắn này hôm nay thêm nữa";
    let mut translated = vec![timed_entry(1, 0, 4000, displayed)];
    let outcomes = run_repair(
        &mut translated,
        "I use Docker in a very long sentence today",
        UtteranceBudget { window_ms: 4000, display_chars: 200, spoken_syllables: 5 },
        Some(brief),
        &translator,
    );
    assert!(outcomes[0].soft_fail);
    assert_eq!(translated[0].text, displayed, "final overflow keeps full displayed wording");
    assert_eq!(
        translated[0].tts_text.as_deref(),
        Some("Tôi dùng Đóc-cơ và đây là câu rất dài không thể vừa trong cửa sổ thoại ngắn này hôm nay thêm nữa"),
        "final overflow keeps full spoken wording (respelling only, no truncation)"
    );
}

#[test]
fn budget_check_runs_on_derived_spoken_text() {
    // Displayed counts "API" as 1 syllable (8 total, within budget+margin);
    // derived spoken counts ây-pi-ai as 3 each (16 total) and must trigger repair.
    let translator = ScriptedRepair::new("Ngắn gọn.", "Ngắn gọn.");
    let mut translated = vec![timed_entry(1, 0, 4000, "API API API API một hai ba bốn")];
    let outcomes = run_repair(
        &mut translated,
        "API API API API one two three four",
        UtteranceBudget { window_ms: 4000, display_chars: 200, spoken_syllables: 10 },
        None,
        &translator,
    );
    assert_eq!(
        translator.requests.lock().unwrap().clone(),
        vec![(1, RepairStage::MinimalEdit)],
        "repair must trigger on the derived spoken syllable count"
    );
    assert!(outcomes[0].repaired);
    assert_eq!(translated[0].text, "API API API API một hai ba bốn");
    assert_eq!(translated[0].tts_text.as_deref(), Some("Ngắn gọn."));
}

#[test]
fn merged_utterance_keeps_every_parts_spoken_text() {
    let mut e1 = timed_entry(1, 0, 1500, "Tôi dùng Claude");
    e1.tts_text = Some("Tôi dùng Clo-đờ".to_string());
    let mut e2 = timed_entry(2, 2500, 3500, "và Docker");
    e2.tts_text = Some("và Đóc-cơ".to_string());
    let merged = merge_short_entries_for_tts(&[e1, e2]);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].text, "Tôi dùng Claude, và Docker");
    assert_eq!(
        merged[0].tts_text.as_deref(),
        Some("Tôi dùng Clo-đờ, và Đóc-cơ"),
        "merged utterance must voice every part's respelled spoken text, not raw displayed words"
    );
}

#[test]
fn apply_derivation_sets_spoken_text_only_when_it_differs() {
    let terms = parse_brief_terminology(BRIEF);
    let mut with_term = entry("Tôi dùng Claude", None);
    apply_spoken_derivation(&mut with_term, &terms);
    assert_eq!(with_term.tts_text.as_deref(), Some("Tôi dùng Clo-đờ"));
    assert_eq!(with_term.text, "Tôi dùng Claude", "displayed text untouched");

    let mut plain = entry("Câu tiếng Việt thuần.", None);
    apply_spoken_derivation(&mut plain, &terms);
    assert_eq!(plain.tts_text, None);
}
