use crate::engine::protected_tokens;
use crate::seams::{
    normalized_base_url, AppConfig, AudioProcessor, CriticFinding, CriticRequest, EnvCheckReport,
    GuidedRetranslationRequest, HttpError, LessonItem, MediaAudioDownloader, RepairRequest,
    RepairStage, Transcriber, Translator, TtsEngine, TtsProviderMode, UtteranceBudget,
};
use crate::srt::{is_valid_audio_artifact, is_valid_srt_artifact, parse_srt_str, SrtEntry};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::Message;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub(crate) fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
}
use walkdir::WalkDir;

#[derive(Debug, Serialize)]
struct BatchInputLine {
    id: usize,
    text: String,
}

#[derive(Debug, Deserialize)]
struct BatchOutputLine {
    id: usize,
    text: String,
    #[serde(default)]
    tts_text: Option<String>,
}

#[derive(Debug, Serialize)]
struct BudgetBatchInputLine {
    id: usize,
    text: String,
    window_ms: u64,
    display_chars: usize,
    spoken_syllables: usize,
}

#[derive(Debug, Serialize)]
struct RepairInputLine {
    id: usize,
    source: String,
    draft_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft_tts_text: Option<String>,
    window_ms: u64,
    spoken_syllables: usize,
    must_keep: Vec<String>,
}

#[derive(Debug, Serialize)]
struct CriticInputLine {
    id: usize,
    source: String,
    draft_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft_tts_text: Option<String>,
    flags: Vec<String>,
    window_ms: u64,
    spoken_syllables: usize,
}

#[derive(Debug, Serialize)]
struct GuidedInputLine {
    id: usize,
    source: String,
    draft_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft_tts_text: Option<String>,
    hint: String,
    must_keep: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CriticOutputLine {
    id: usize,
    category: String,
    evidence: String,
    hint: String,
}

fn brief_block(brief: Option<&str>) -> String {
    match brief {
        Some(b) if !b.trim().is_empty() => {
            format!("\nTRANSLATION BRIEF (apply to every line below):\n{}\n", b.trim())
        }
        _ => String::new(),
    }
}

fn build_critic_prompt(brief: Option<&str>, requests: &[CriticRequest]) -> String {
    let lines: Vec<CriticInputLine> = requests
        .iter()
        .enumerate()
        .map(|(i, req)| CriticInputLine {
            id: i + 1,
            source: req.source_text.clone(),
            draft_text: req.draft.text.clone(),
            draft_tts_text: req
                .draft
                .tts_text
                .clone()
                .filter(|s| !s.trim().is_empty()),
            flags: req.flags.iter().map(|f| f.as_str().to_string()).collect(),
            window_ms: req.budget.window_ms,
            spoken_syllables: req.budget.spoken_syllables,
        })
        .collect();
    format!(
        "You are a skeptical critic auditing flagged Vietnamese dub lines against their English source. Audit ONLY the lines below and ONLY the categories listed in each line's \"flags\" (over_budget, dropped_never_drop, terminology, respelling).\nRules:\n- Default to no defect. Report a defect only when you can quote the exact offending text: \"evidence\" must copy a verbatim substring of that line's source, draft_text, or draft_tts_text.\n- \"hint\" is a single one-line correction hint for the translator (no line breaks).\n- Return ONLY a valid JSON array of objects with keys \"id\", \"category\", \"evidence\", and \"hint\", matching the exact count ({}) and order. Return [] when no flagged line has a confirmed defect.\n{}\nLines to audit:\n{}",
        requests.len(),
        brief_block(brief),
        serde_json::to_string(&lines).unwrap()
    )
}

fn build_guided_prompt(brief: Option<&str>, requests: &[GuidedRetranslationRequest]) -> String {
    let lines: Vec<GuidedInputLine> = requests
        .iter()
        .enumerate()
        .map(|(i, req)| GuidedInputLine {
            id: i + 1,
            source: req.source_text.clone(),
            draft_text: req.draft.text.clone(),
            draft_tts_text: req
                .draft
                .tts_text
                .clone()
                .filter(|s| !s.trim().is_empty()),
            hint: req.hint.clone(),
            must_keep: protected_tokens(&req.source_text, &req.draft),
        })
        .collect();
    format!(
        "Rewrite each Vietnamese dub line below, applying its one-line \"hint\" exactly once.\nRules:\n- \"text\" is the displayed subtitle: keep every meaning in full, keep English technical terms, product names, and acronyms in their original English spelling, and never drop any \"must_keep\" item (negations, numbers, names).\n- \"tts_text\" is the same sentence for speech: phonetically respell every English word left in the draft (e.g. Docker -> Đóc-cơ, workflow -> uốc-phờ-lâu, API -> ây-pi-ai) so a Vietnamese-only TTS voice reads it naturally. Omit \"tts_text\" only when the line needs no respelling and no shortening.\n- Return ONLY a valid JSON array of objects with keys \"id\", \"text\", and \"tts_text\", matching the exact count ({}) and order.\n{}\nLines to rewrite:\n{}",
        requests.len(),
        brief_block(brief),
        serde_json::to_string(&lines).unwrap()
    )
}

fn parse_critic_output(content: &str, count: usize) -> Result<Vec<CriticFinding>, String> {
    let cleaned = strip_code_fences(content);
    let json_slice = match (cleaned.find('['), cleaned.rfind(']')) {
        (Some(start), Some(end)) if start < end => &cleaned[start..=end],
        _ => cleaned,
    };
    let parsed: Vec<CriticOutputLine> = serde_json::from_str(json_slice)
        .map_err(|e| format!("Failed to parse critic JSON: {e}"))?;
    let mut out = Vec::with_capacity(parsed.len());
    for item in parsed {
        if item.id < 1 || item.id > count {
            return Err(format!(
                "Out-of-range critic id {} in response (expected 1..={count})",
                item.id
            ));
        }
        out.push(CriticFinding {
            id: item.id,
            category: item.category,
            evidence: item.evidence,
            hint: item.hint,
        });
    }
    Ok(out)
}

fn build_batch_prompt(
    cfg: &AppConfig,
    cues: &[SrtEntry],
    brief: Option<&str>,
    budgets: Option<&[UtteranceBudget]>,
) -> String {
    let batch_input_json = match budgets {
        Some(budgets) if budgets.len() == cues.len() => {
            let lines: Vec<BudgetBatchInputLine> = cues
                .iter()
                .enumerate()
                .map(|(i, e)| BudgetBatchInputLine {
                    id: i + 1,
                    text: e.text.clone(),
                    window_ms: budgets[i].window_ms,
                    display_chars: budgets[i].display_chars,
                    spoken_syllables: budgets[i].spoken_syllables,
                })
                .collect();
            serde_json::to_string(&lines).unwrap()
        }
        _ => {
            let lines: Vec<BatchInputLine> = cues
                .iter()
                .enumerate()
                .map(|(i, e)| BatchInputLine {
                    id: i + 1,
                    text: e.text.clone(),
                })
                .collect();
            serde_json::to_string(&lines).unwrap()
        }
    };

    let edge_voice = cfg
        .tts_model
        .strip_prefix("edge-tts/")
        .unwrap_or("vi-VN-NamMinhNeural");
    let needs_vi_phonetic = AppConfig::tts_mode(&cfg.tts_model) == TtsProviderMode::EdgeTts
        && edge_voice.to_ascii_lowercase().starts_with("vi-vn");

    let budget_section = if budgets.is_some() {
        "\nLength budgets: \"display_chars\" is a soft reading-speed signal for the displayed text — never cut meaning to meet it; the displayed text must preserve every meaning in full. \"spoken_syllables\" is the speaking budget for the spoken text (what gets read aloud in \"window_ms\" milliseconds); keep the spoken wording the same as the displayed text except for respelling foreign terms — a later repair step shortens it only if it overflows. Never drop negations, numbers, names, or anything the lesson hinges on; tighten phrasing instead of dropping meaning."
    } else {
        ""
    };

    let base_prompt = if needs_vi_phonetic {
        format!(
            "Translate the following video subtitle lines into natural Vietnamese suitable for voiceover dubbing, preserving every meaning in full. Return ONLY a valid JSON array of objects matching the exact count ({}) and order, with keys:\n- \"id\": integer line id\n- \"text\": Vietnamese subtitle for display, keeping English technical terms, product names, and acronyms in their original English spelling (e.g. Claude, API, Docker, workflow)\n- \"tts_text\": (only when \"text\" contains English words, product names, or acronyms) the same Vietnamese sentence where those English words/acronyms are phonetically respelled into Vietnamese syllables with hyphens so a Vietnamese-only TTS voice reads them naturally (e.g. Claude -> Clo-đờ, workflow -> uốc-phờ-lâu, API -> ây-pi-ai, AI -> ây-ai, Docker -> Đóc-cơ). Omit \"tts_text\" if there are no English terms.{}\n\n{}",
            cues.len(),
            budget_section,
            batch_input_json
        )
    } else {
        format!(
            "Translate the following video subtitle lines into natural Vietnamese suitable for voiceover dubbing, preserving every meaning in full (keep domain-specific and technical terms clear and natural). Return ONLY a valid JSON array of objects with keys \"id\" and \"text\", matching the exact count ({}) and order.{}\n\n{}",
            cues.len(),
            budget_section,
            batch_input_json
        )
    };

    match brief {
        Some(b) if !b.trim().is_empty() => format!(
            "TRANSLATION BRIEF (apply to every line below):\n{}\n\n{}",
            b.trim(),
            base_prompt
        ),
        _ => base_prompt,
    }
}

fn parse_batch_output(content: &str, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
    let cleaned = strip_code_fences(content);
    let json_slice = match (cleaned.find('['), cleaned.rfind(']')) {
        (Some(start), Some(end)) if start < end => &cleaned[start..=end],
        _ => cleaned,
    };
    let parsed: Vec<BatchOutputLine> = serde_json::from_str(json_slice).map_err(|e| {
        let mut end = cleaned.len().min(200);
        while !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        format!(
            "Failed to parse translated JSON: {} | raw: {}",
            e,
            &cleaned[..end]
        )
    })?;

    let mut seen = vec![false; cues.len()];
    let mut out = cues.to_vec();
    for item in parsed {
        if item.id < 1 || item.id > cues.len() {
            return Err(format!(
                "Out-of-range cue id {} in translation response (expected 1..={})",
                item.id,
                cues.len()
            ));
        }
        if seen[item.id - 1] {
            return Err(format!(
                "Duplicate cue id {} in translation response",
                item.id
            ));
        }
        seen[item.id - 1] = true;
        out[item.id - 1].text = item.text;
        out[item.id - 1].tts_text = item
            .tts_text
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    if let Some(missing_idx) = seen.iter().position(|&s| !s) {
        return Err(format!(
            "Missing cue id {} in translation response",
            missing_idx + 1
        ));
    }
    Ok(out)
}

fn strip_code_fences(s: &str) -> &str {
    let s = s.trim();
    let s = s
        .strip_prefix("```json")
        .or_else(|| s.strip_prefix("```"))
        .unwrap_or(s);
    let s = s.strip_suffix("```").unwrap_or(s);
    s.trim()
}

pub struct HttpTranslator {
    pub client: Client,
}

impl HttpTranslator {
    pub fn new() -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client })
    }
}

impl HttpTranslator {
    fn chat_text(&self, cfg: &AppConfig, system: &str, user: &str) -> Result<String, String> {
        let url = format!(
            "{}/v1/chat/completions",
            normalized_base_url(&cfg.ninerouter_url)
        );
        let send = |disable_reasoning: bool| -> Result<reqwest::blocking::Response, String> {
            let mut body = json!({
                "model": cfg.chat_model,
                "messages": [
                    {"role": "system", "content": system},
                    {"role": "user", "content": user}
                ],
                "temperature": 0.2,
                "stream": false
            });
            if disable_reasoning {
                body["reasoning_effort"] = json!("none");
            }
            let mut req = self.client.post(&url).json(&body);
            if !cfg.ninerouter_key.trim().is_empty() {
                req = req.bearer_auth(cfg.ninerouter_key.trim());
            }
            req.send()
                .map_err(|e| format!("LLM chat request failed: {:#}", e))
        };

        let mut resp = send(true)?;
        if resp.status().as_u16() == 400 {
            let err_txt = resp.text().unwrap_or_default();
            let retry_resp = send(false)?;
            if retry_resp.status().is_success() {
                resp = retry_resp;
            } else {
                let status = retry_resp.status();
                let retry_err = retry_resp.text().unwrap_or_default();
                return Err(format!(
                    "LLM chat HTTP {}: {} (initial 400: {})",
                    status, retry_err, err_txt
                ));
            }
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let err_txt = resp.text().unwrap_or_default();
            return Err(format!("LLM chat HTTP {}: {}", status, err_txt));
        }
        let resp_json: serde_json::Value = resp
            .json()
            .map_err(|e| format!("Invalid chat JSON response: {:#}", e))?;
        resp_json["choices"][0]["message"]["content"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| "Missing choices[0].message.content in chat response".to_string())
    }
}

impl Translator for HttpTranslator {
    fn translate_batch(&self, cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
        self.translate_batch_with_brief(cfg, cues, None)
    }

    fn generate_brief(
        &self,
        cfg: &AppConfig,
        title: &str,
        opening_cues: &[SrtEntry],
    ) -> Result<String, String> {
        if title.trim().is_empty() && opening_cues.is_empty() {
            return Err("Translation Brief needs a title or opening cues".to_string());
        }
        let mut opening = String::new();
        for (i, cue) in opening_cues.iter().enumerate() {
            let _ = writeln!(opening, "{}. {}", i + 1, cue.text.trim());
        }
        let prompt = format!(
            "Write a Translation Brief for dubbing this video into natural Vietnamese voice-over.\nTitle: {}\nOpening subtitle lines (English):\n{}\nReturn ONLY the brief as plain text with exactly these sections:\nStyle: register, tone, and audience in one or two sentences.\nTerminology: one line per recurring English term or name, formatted as \"English term -> displayed form | spoken respelling\" where the displayed form keeps the term readable on screen and the spoken respelling is how a Vietnamese-only TTS voice should pronounce it (hyphenated Vietnamese syllables). Only include terms that actually appear in the title or opening lines.\nNever drop: the meanings that must survive in every line (negations, numbers, names, and anything the lesson hinges on), as a short comma-separated list.",
            title.trim(),
            opening.trim_end()
        );
        let raw = self.chat_text(
            cfg,
            "You write short translation briefs for a Vietnamese dubbing translator. Output the brief only.",
            &prompt,
        )?;
        let brief = strip_code_fences(&raw).trim().to_string();
        if brief.is_empty() {
            return Err("LLM returned an empty Translation Brief".to_string());
        }
        Ok(brief)
    }

    fn translate_batch_with_brief(
        &self,
        cfg: &AppConfig,
        cues: &[SrtEntry],
        brief: Option<&str>,
    ) -> Result<Vec<SrtEntry>, String> {
        let prompt = build_batch_prompt(cfg, cues, brief, None);
        let raw = self.chat_text(
            cfg,
            "You are a professional Vietnamese subtitle translator. Output valid JSON array only.",
            &prompt,
        )?;
        parse_batch_output(&raw, cues)
    }

    fn translate_batch_with_budgets(
        &self,
        cfg: &AppConfig,
        cues: &[SrtEntry],
        brief: Option<&str>,
        budgets: &[UtteranceBudget],
    ) -> Result<Vec<SrtEntry>, String> {
        let prompt = build_batch_prompt(cfg, cues, brief, Some(budgets));
        let raw = self.chat_text(
            cfg,
            "You are a professional Vietnamese subtitle translator. Output valid JSON array only.",
            &prompt,
        )?;
        parse_batch_output(&raw, cues)
    }

    fn repair_batch(
        &self,
        cfg: &AppConfig,
        brief: Option<&str>,
        requests: &[RepairRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        let stage_instruction = match requests[0].stage {
            RepairStage::MinimalEdit => {
                "Make the smallest edit that fits the budget: delete filler words and tighten phrasing, keeping the draft's sentence structure and wording as much as possible."
            }
            RepairStage::Rewrite => {
                "You may rephrase the Vietnamese sentence from the source meaning, as long as every must_keep item survives and the line fits its budget."
            }
        };
        let brief_block = match brief {
            Some(b) if !b.trim().is_empty() => {
                format!("\nTRANSLATION BRIEF (apply to every line below):\n{}\n", b.trim())
            }
            _ => String::new(),
        };
        let lines: Vec<RepairInputLine> = requests
            .iter()
            .enumerate()
            .map(|(i, req)| RepairInputLine {
                id: i + 1,
                source: req.source_text.clone(),
                draft_text: req.draft.text.clone(),
                draft_tts_text: req
                    .draft
                    .tts_text
                    .clone()
                    .filter(|s| !s.trim().is_empty()),
                window_ms: req.budget.window_ms,
                spoken_syllables: req.budget.spoken_syllables,
                must_keep: protected_tokens(&req.source_text, &req.draft),
            })
            .collect();
        let prompt = format!(
            "These Vietnamese dub lines are too long to speak inside their time window. Shorten only the spoken text of each line so it fits its \"spoken_syllables\" budget.\nRules:\n- {}\n- The displayed \"text\" is canonical: return it exactly unchanged. Put the shortened wording only in \"tts_text\", with foreign terms phonetically respelled as in \"draft_tts_text\" when present.\n- Never drop meaning in the spoken text: keep every item listed in \"must_keep\" (negations, numbers, names) and anything the lesson hinges on.\n- Return ONLY a valid JSON array of objects with keys \"id\", \"text\" (unchanged), and \"tts_text\" (the shortened spoken text), matching the exact count ({}) and order.\n{}\nLines to repair:\n{}",
            stage_instruction,
            requests.len(),
            brief_block,
            serde_json::to_string(&lines).unwrap()
        );
        let raw = self.chat_text(
            cfg,
            "You shorten Vietnamese dub lines to fit speaking time. Output valid JSON array only.",
            &prompt,
        )?;
        let drafts: Vec<SrtEntry> = requests.iter().map(|r| r.draft.clone()).collect();
        parse_batch_output(&raw, &drafts)
    }

    fn critique_batch(
        &self,
        cfg: &AppConfig,
        brief: Option<&str>,
        requests: &[CriticRequest],
    ) -> Result<Vec<CriticFinding>, String> {
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        let prompt = build_critic_prompt(brief, requests);
        let raw = self.chat_text(
            cfg,
            "You are a skeptical critic of Vietnamese dub lines. Output valid JSON array only.",
            &prompt,
        )?;
        parse_critic_output(&raw, requests.len())
    }

    fn guided_retranslate_batch(
        &self,
        cfg: &AppConfig,
        brief: Option<&str>,
        requests: &[GuidedRetranslationRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        let prompt = build_guided_prompt(brief, requests);
        let raw = self.chat_text(
            cfg,
            "You rewrite Vietnamese dub lines from one-line correction hints. Output valid JSON array only.",
            &prompt,
        )?;
        let drafts: Vec<SrtEntry> = requests.iter().map(|r| r.draft.clone()).collect();
        parse_batch_output(&raw, &drafts)
    }

}

const EDGE_TTS_TRUSTED_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const EDGE_TTS_SEC_MS_GEC_VERSION: &str = "1-130.0.2849.68";

fn generate_sec_ms_gec() -> String {
    const WIN_EPOCH: u64 = 11_644_473_600;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut ticks = now_secs + WIN_EPOCH;
    ticks -= ticks % 300;
    let ticks_100ns = (ticks as u128) * 10_000_000;
    let input = format!("{}{}", ticks_100ns, EDGE_TTS_TRUSTED_TOKEN);
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{:02X}", b);
    }
    hex
}

fn edge_iso_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    // Howard Hinnant's civil_from_days algorithm (days since 1970-01-01)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z",
        y, m, d, hour, min, sec
    )
}

fn xml_escape_edge(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn edge_xml_lang(voice: &str) -> String {
    let mut parts = voice.split('-');
    match (parts.next(), parts.next()) {
        (Some(lang), Some(region)) if !lang.is_empty() && !region.is_empty() => {
            format!("{}-{}", lang, region)
        }
        _ => "en-US".to_string(),
    }
}

pub struct HttpTtsEngine {
    pub client: Client,
}

impl HttpTtsEngine {
    pub fn new() -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client })
    }

    pub fn synthesize_edge_tts_ws(
        &self,
        ws_url: &str,
        voice: &str,
        text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        let mut req = ws_url.into_client_request().map_err(|e| HttpError {
            status_code: 0,
            message: format!("Edge TTS invalid WebSocket URL: {}", e),
        })?;
        let headers = req.headers_mut();
        headers.insert("Pragma", "no-cache".parse().unwrap());
        headers.insert("Cache-Control", "no-cache".parse().unwrap());
        headers.insert(
            "Origin",
            "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold"
                .parse()
                .unwrap(),
        );
        headers.insert(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 Edg/130.0.0.0"
                .parse()
                .unwrap(),
        );
        headers.insert("Accept-Encoding", "gzip, deflate, br".parse().unwrap());
        headers.insert("Accept-Language", "en-US,en;q=0.9".parse().unwrap());
        let muid = uuid::Uuid::new_v4().simple().to_string().to_uppercase();
        if let Ok(cookie_val) = format!("muid={};", muid).parse() {
            headers.insert("Cookie", cookie_val);
        }

        let (mut socket, _) = tungstenite::connect(req).map_err(|e| HttpError {
            status_code: 0,
            message: format!("Edge TTS WebSocket connect failed: {}", e),
        })?;

        let timeout = Some(Duration::from_secs(30));
        match socket.get_mut() {
            MaybeTlsStream::Plain(s) => {
                let _ = s.set_read_timeout(timeout);
                let _ = s.set_write_timeout(timeout);
            }
            MaybeTlsStream::Rustls(s) => {
                let _ = s.get_mut().set_read_timeout(timeout);
                let _ = s.get_mut().set_write_timeout(timeout);
            }
            _ => {}
        }

        let ts = edge_iso_timestamp();
        let config_msg = format!(
            "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n{{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}",
            ts
        );
        socket
            .send(Message::Text(config_msg.into()))
            .map_err(|e| HttpError {
                status_code: 0,
                message: format!("Edge TTS send config failed: {}", e),
            })?;

        let req_id = uuid::Uuid::new_v4().simple().to_string();
        let lang = edge_xml_lang(voice);
        let escaped = xml_escape_edge(text);
        let ssml = format!(
            "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='{}'><voice name='{}'><prosody pitch='+0Hz' rate='+0%' volume='+0%'>{}</prosody></voice></speak>",
            lang, voice, escaped
        );
        let ssml_msg = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}\r\nPath:ssml\r\n\r\n{}",
            req_id, ts, ssml
        );
        socket
            .send(Message::Text(ssml_msg.into()))
            .map_err(|e| HttpError {
                status_code: 0,
                message: format!("Edge TTS send SSML failed: {}", e),
            })?;

        let mut audio_bytes = Vec::new();
        loop {
            match socket.read() {
                Ok(Message::Text(txt)) => {
                    let header_part = txt.split("\r\n\r\n").next().unwrap_or("");
                    if header_part.contains("Path:turn.end") {
                        break;
                    }
                }
                Ok(Message::Binary(data)) => {
                    if data.len() >= 2 {
                        let header_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                        if data.len() >= 2 + header_len {
                            let header = &data[2..2 + header_len];
                            if header.windows(10).any(|w| w == b"Path:audio") {
                                audio_bytes.extend_from_slice(&data[2 + header_len..]);
                            }
                        }
                    }
                }
                Ok(Message::Ping(p)) => {
                    let _ = socket.send(Message::Pong(p));
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(e) => {
                    return Err(HttpError {
                        status_code: 0,
                        message: format!("Edge TTS WebSocket read failed: {}", e),
                    });
                }
            }
        }
        let _ = socket.close(None);

        if audio_bytes.is_empty() {
            return Err(HttpError {
                status_code: 0,
                message: "Edge TTS returned empty audio".to_string(),
            });
        }
        Ok(audio_bytes)
    }

    fn synthesize_edge_tts_direct(&self, voice: &str, text: &str) -> Result<Vec<u8>, HttpError> {
        let sec_ms_gec = generate_sec_ms_gec();
        let conn_id = uuid::Uuid::new_v4().simple().to_string();
        let ws_url = format!(
            "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken={}&Sec-MS-GEC={}&Sec-MS-GEC-Version={}&ConnectionId={}",
            EDGE_TTS_TRUSTED_TOKEN, sec_ms_gec, EDGE_TTS_SEC_MS_GEC_VERSION, conn_id
        );
        self.synthesize_edge_tts_ws(&ws_url, voice, text)
    }

    fn synthesize_openai_speech(
        &self,
        cfg: &AppConfig,
        model: &str,
        voice: &str,
        text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        let url = format!(
            "{}/v1/audio/speech",
            normalized_base_url(cfg.effective_tts_url())
        );
        let body = json!({
            "model": model,
            "voice": voice,
            "input": text
        });
        let mut req = self.client.post(&url).json(&body);
        let key = cfg.effective_tts_key();
        if !key.is_empty() {
            req = req.bearer_auth(key);
        }
        let resp = req.send().map_err(|e| HttpError {
            status_code: 0,
            message: format!("TTS API request failed: {}", e),
        })?;
        let status = resp.status();
        if !status.is_success() {
            let err_txt = resp.text().unwrap_or_default();
            return Err(HttpError {
                status_code: status.as_u16(),
                message: format!("TTS API HTTP {}: {}", status, err_txt),
            });
        }
        resp.bytes().map(|b| b.to_vec()).map_err(|e| HttpError {
            status_code: 0,
            message: format!("TTS API read bytes failed: {}", e),
        })
    }
}

impl TtsEngine for HttpTtsEngine {
    fn synthesize(&self, cfg: &AppConfig, model: &str, text: &str) -> Result<Vec<u8>, HttpError> {
        match AppConfig::tts_mode(model) {
            TtsProviderMode::VieNeuTts => {
                let voice = model.strip_prefix("vieneu:").unwrap_or("Hải Đăng");
                let body = json!({
                    "model": "vieneu-v3-turbo",
                    "input": text,
                    "voice": voice,
                    "response_format": "wav"
                });
                let vieneu_endpoint = format!(
                    "{}/v1/audio/speech",
                    cfg.vieneu_url.trim_end_matches('/')
                );
                let resp = self
                    .client
                    .post(&vieneu_endpoint)
                    .json(&body)
                    .send()
                    .map_err(|e| HttpError {
                        status_code: 0,
                        message: format!(
                            "VieNeu-TTS không phản hồi tại {} ({}). Hãy bật Docker VieNeu-TTS hoặc đổi sang Edge TTS trong Cài đặt.",
                            cfg.vieneu_url, e
                        ),
                    })?;
                let status = resp.status();
                if !status.is_success() {
                    return Err(HttpError {
                        status_code: status.as_u16(),
                        message: format!("VieNeu-TTS HTTP {}", status),
                    });
                }
                resp.bytes().map(|b| b.to_vec()).map_err(|e| HttpError {
                    status_code: 0,
                    message: format!("VieNeu-TTS read bytes failed: {}", e),
                })
            }
            TtsProviderMode::EdgeTts => {
                let voice = model
                    .strip_prefix("edge-tts/")
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| {
                        let v = cfg.tts_voice.trim();
                        if v.is_empty() {
                            "vi-VN-NamMinhNeural"
                        } else {
                            v
                        }
                    });
                if !cfg.tts_api_url.trim().is_empty() {
                    return self.synthesize_openai_speech(cfg, model, voice, text);
                }
                match self.synthesize_edge_tts_direct(voice, text) {
                    Ok(bytes) => Ok(bytes),
                    Err(direct_err) => {
                        match self.synthesize_openai_speech(cfg, model, voice, text) {
                            Ok(bytes) => Ok(bytes),
                            Err(gw_err) => Err(HttpError {
                                status_code: if gw_err.status_code != 0 {
                                    gw_err.status_code
                                } else {
                                    direct_err.status_code
                                },
                                message: format!(
                                    "Edge TTS direct failed ({}); gateway fallback failed ({})",
                                    direct_err.message, gw_err.message
                                ),
                            }),
                        }
                    }
                }
            }
            TtsProviderMode::OpenAiCompatible => {
                let voice = cfg.effective_tts_voice();
                self.synthesize_openai_speech(cfg, model, voice, text)
            }
        }
    }
}

fn run_ffmpeg_with_stdin(
    mut child: std::process::Child,
    input: &[u8],
    op_name: &str,
) -> Result<std::process::Output, String> {
    let stdin = child.stdin.take();
    let (write_res, output) = std::thread::scope(|s| {
        let writer = s.spawn(move || -> std::io::Result<()> {
            if let Some(mut stdin) = stdin {
                stdin.write_all(input)?;
            }
            Ok(())
        });
        let output = child.wait_with_output();
        let write_res = match writer.join() {
            Ok(r) => r,
            Err(_) => Err(std::io::Error::other("stdin writer thread panicked")),
        };
        (write_res, output)
    });
    let output = output.map_err(|e| format!("Failed waiting for {}: {}", op_name, e))?;
    if !output.status.success() {
        return Err(format!(
            "{} failed: {}",
            op_name,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if let Err(e) = write_res {
        return Err(format!("Failed to write stdin for {}: {}", op_name, e));
    }
    Ok(output)
}

pub struct FfmpegAudioProcessor;

impl AudioProcessor for FfmpegAudioProcessor {
    fn decode_pcm_s16le(&self, raw_bytes: &[u8], atempo: Option<f32>) -> Result<Vec<i16>, String> {
        let mut cmd = Command::new("ffmpeg");
        apply_no_window(&mut cmd);
        cmd.args(["-y", "-loglevel", "error", "-i", "pipe:0"]);
        if let Some(factor) = atempo {
            if factor > 1.02 {
                let mut filters = Vec::new();
                let mut rem = factor;
                while rem > 2.0 {
                    filters.push("atempo=2.0".to_string());
                    rem /= 2.0;
                }
                filters.push(format!("atempo={:.4}", rem));
                cmd.args(["-filter:a", &filters.join(",")]);
            }
        }
        cmd.args(["-f", "s16le", "-acodec", "pcm_s16le", "-ac", "1", "-ar", "48000", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg: {}", e))?;
        let output = run_ffmpeg_with_stdin(child, raw_bytes, "ffmpeg decode")?;

        let mut samples = Vec::with_capacity(output.stdout.len() / 2);
        for &[b0, b1] in output.stdout.as_chunks::<2>().0 {
            samples.push(i16::from_le_bytes([b0, b1]));
        }
        Ok(samples)
    }

    fn encode_m4a(&self, pcm_samples: &[i16], out_path: &Path) -> Result<(), String> {
        let tmp_path = PathBuf::from(format!("{}.tmp", out_path.display()));
        let mut cmd = Command::new("ffmpeg");
        apply_no_window(&mut cmd);
        let child = cmd
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "s16le",
                "-acodec",
                "pcm_s16le",
                "-ac",
                "1",
                "-ar",
                "48000",
                "-i",
                "pipe:0",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-f",
                "mp4",
            ])
            .arg(&tmp_path)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg encoder: {}", e))?;

        let mut bytes = Vec::with_capacity(pcm_samples.len() * 2);
        for s in pcm_samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        if let Err(e) = run_ffmpeg_with_stdin(child, &bytes, "ffmpeg m4a encode") {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        let non_empty = std::fs::metadata(&tmp_path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
        if !non_empty {
            let _ = std::fs::remove_file(&tmp_path);
            return Err("ffmpeg produced empty m4a output".to_string());
        }
        if let Err(e) = std::fs::rename(&tmp_path, out_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("Failed to finalize {}: {}", out_path.display(), e));
        }
        Ok(())
    }

    fn probe_duration_ms(&self, video_path: Option<&Path>, fallback_ms: u64) -> u64 {
        if let Some(vp) = video_path {
            let mut cmd = Command::new("ffprobe");
            apply_no_window(&mut cmd);
            if let Ok(out) = cmd
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format=duration",
                    "-of",
                    "default=noprint_wrappers=1:nokey=1",
                ])
                .arg(vp)
                .output()
            {
                if out.status.success() {
                    if let Ok(s) = String::from_utf8(out.stdout) {
                        if let Ok(secs) = s.trim().parse::<f64>() {
                            return (secs * 1000.0) as u64;
                        }
                    }
                }
            }
        }
        fallback_ms
    }
}

fn leading_numeric_prefix(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy();
    let prefix = stem.split_whitespace().next()?;
    if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
        Some(format!("{} ", prefix))
    } else {
        None
    }
}

fn find_matching_video(srt_path: &Path) -> Option<PathBuf> {
    let parent = srt_path.parent()?;
    let stem = srt_path.file_stem()?.to_string_lossy().to_string();
    let exts = ["mp4", "mkv", "webm"];

    for ext in &exts {
        let candidate = parent.join(format!("{}.{}", stem, ext));
        if candidate.exists() {
            return Some(candidate);
        }
    }

    if let Some(prefix_space) = leading_numeric_prefix(srt_path) {
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                let p = entry.path();
                if is_video_ext(&p) {
                    if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                        if name.starts_with(&prefix_space) {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    None
}

fn find_matching_srt(video_path: &Path) -> Option<PathBuf> {
    let exact = video_path.with_extension("srt");
    if exact.is_file() {
        return Some(exact);
    }
    let parent = video_path.parent()?;
    let prefix_space = leading_numeric_prefix(video_path)?;
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("srt"))
                    .unwrap_or(false)
            {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if !name.to_ascii_lowercase().ends_with(".vi.srt")
                        && name.starts_with(&prefix_space)
                    {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn is_video_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            e.eq_ignore_ascii_case("mp4")
                || e.eq_ignore_ascii_case("mkv")
                || e.eq_ignore_ascii_case("webm")
        })
        .unwrap_or(false)
}

pub fn scan_course(input_dir: &Path, output_dir: &Path) -> Vec<LessonItem> {
    let mut items = Vec::new();
    if !input_dir.exists() {
        return items;
    }

    let beside_source = output_dir
        .to_str()
        .map(|s| s.trim().is_empty())
        .unwrap_or_else(|| output_dir.as_os_str().is_empty());

    let mut seen_titles = HashSet::new();
    let mut seen_srt_paths = HashSet::new();
    let mut standalone_srts = Vec::new();

    for entry in WalkDir::new(input_dir)
        .sort_by_file_name()
        .into_iter()
        .flatten()
    {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if is_video_ext(path) {
            let matched_srt = find_matching_srt(path);
            let rel_no_ext = if let Some(ref msrt) = matched_srt {
                seen_srt_paths.insert(msrt.clone());
                msrt.strip_prefix(input_dir).unwrap_or(msrt).with_extension("")
            } else {
                path.strip_prefix(input_dir).unwrap_or(path).with_extension("")
            };
            let rel_title = rel_no_ext.to_string_lossy().replace('\\', "/");
            if !seen_titles.insert(rel_title.clone()) {
                continue;
            }

            let out_base = if beside_source {
                matched_srt
                    .as_deref()
                    .unwrap_or(path)
                    .with_extension("")
            } else {
                output_dir.join(&rel_no_ext)
            };
            let out_source_srt = PathBuf::from(format!("{}.srt", out_base.display()));
            let out_srt_path = PathBuf::from(format!("{}.vi.srt", out_base.display()));
            let out_audio_path = PathBuf::from(format!("{}.vi.m4a", out_base.display()));

            let (srt_path, has_source_srt) = if let Some(msrt) = matched_srt.filter(|p| is_valid_srt_artifact(p)) {
                (msrt, true)
            } else if is_valid_srt_artifact(&out_source_srt) {
                (out_source_srt, true)
            } else {
                (out_source_srt, false)
            };

            let has_srt_vi = is_valid_srt_artifact(&out_srt_path);
            let has_audio_vi = is_valid_audio_artifact(&out_audio_path);

            items.push(LessonItem {
                rel_title,
                srt_path,
                video_path: Some(path.to_path_buf()),
                out_srt_path,
                out_audio_path,
                has_source_srt,
                has_srt_vi,
                has_audio_vi,
                last_error: None,
            });
            continue;
        }

        let is_srt = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("srt"))
            .unwrap_or(false);
        if is_srt {
            let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !fname.to_ascii_lowercase().ends_with(".vi.srt") {
                standalone_srts.push(path.to_path_buf());
            }
        }
    }

    // Standalone .srt compatibility when no matching video exists
    for path in standalone_srts {
        if seen_srt_paths.contains(&path) {
            continue;
        }
        let rel = path.strip_prefix(input_dir).unwrap_or(&path);
        let rel_no_ext = rel.with_extension("");
        let rel_title = rel_no_ext.to_string_lossy().replace('\\', "/");
        if !seen_titles.insert(rel_title.clone()) {
            continue;
        }

        let out_base = if beside_source {
            path.with_extension("")
        } else {
            output_dir.join(&rel_no_ext)
        };
        let out_srt_path = PathBuf::from(format!("{}.vi.srt", out_base.display()));
        let out_audio_path = PathBuf::from(format!("{}.vi.m4a", out_base.display()));

        let video_path = find_matching_video(&path);
        let has_source_srt = is_valid_srt_artifact(&path);
        let has_srt_vi = is_valid_srt_artifact(&out_srt_path);
        let has_audio_vi = is_valid_audio_artifact(&out_audio_path);

        items.push(LessonItem {
            rel_title,
            srt_path: path,
            video_path,
            out_srt_path,
            out_audio_path,
            has_source_srt,
            has_srt_vi,
            has_audio_vi,
            last_error: None,
        });
    }

    items.sort_by(|a, b| a.rel_title.cmp(&b.rel_title));
    items
}

pub fn find_vlc_exe() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\VideoLAN\VLC\vlc.exe",
        r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe",
    ];
    for c in &candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    let mut cmd = Command::new("where");
    apply_no_window(&mut cmd);
    if let Ok(out) = cmd.arg("vlc").output() {
        if out.status.success() {
            if let Ok(s) = String::from_utf8(out.stdout) {
                if let Some(first) = s.lines().map(str::trim).find(|l| !l.is_empty()) {
                    return Some(PathBuf::from(first));
                }
            }
        }
    }
    None
}

fn check_cmd_ok(bin: &str, arg: &str) -> bool {
    let mut cmd = Command::new(bin);
    apply_no_window(&mut cmd);
    cmd.arg(arg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn check_http_endpoint_ok(url: &str, key: Option<&str>) -> bool {
    let Ok(client) = Client::builder().timeout(Duration::from_millis(1500)).build() else {
        return false;
    };
    let mut req = client.get(url);
    if let Some(k) = key {
        if !k.trim().is_empty() {
            req = req.bearer_auth(k.trim());
        }
    }
    req.send().map(|r| r.status().is_success()).unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalWhisperBin {
    WhisperCli(PathBuf),
    FasterWhisper(PathBuf),
}

pub fn find_local_whisper_in(managed_dir: Option<&Path>) -> Option<LocalWhisperBin> {
    if check_cmd_ok("whisper-cli", "--help") {
        return Some(LocalWhisperBin::WhisperCli(PathBuf::from("whisper-cli")));
    }
    if let Some(dir) = managed_dir {
        if let Some(cli_path) = crate::whisper_installer::find_managed_whisper_cli_in(dir) {
            return Some(LocalWhisperBin::WhisperCli(cli_path));
        }
    }
    if check_cmd_ok("faster-whisper", "--help") {
        return Some(LocalWhisperBin::FasterWhisper(PathBuf::from("faster-whisper")));
    }
    None
}

pub fn find_local_whisper() -> Option<LocalWhisperBin> {
    find_local_whisper_in(crate::whisper_installer::managed_whisper_dir().as_deref())
}

pub fn resolve_whisper_model_path(cfg: &AppConfig, managed_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = cfg.stt_model.trim();
    if !trimmed.is_empty() {
        let explicit = Path::new(trimmed);
        if explicit.is_file() {
            return Some(explicit.to_path_buf());
        }
    }
    managed_dir.and_then(|dir| {
        crate::whisper_installer::find_managed_ggml_model_in(dir, Some(trimmed))
    })
}

pub fn check_environment_with_probes<F>(
    cfg: &AppConfig,
    has_ffmpeg: bool,
    has_ffprobe: bool,
    has_vlc: bool,
    has_local_whisper: bool,
    mut probe_http: F,
) -> EnvCheckReport
where
    F: FnMut(&str, Option<&str>) -> bool,
{
    let llm_base = normalized_base_url(cfg.ninerouter_url.trim());
    let llm_models_url = format!("{}/v1/models", llm_base);
    let ninerouter_ok = probe_http(&llm_models_url, Some(&cfg.ninerouter_key));

    let tts_mode = AppConfig::tts_mode(&cfg.tts_model);
    let vieneu_ok = if tts_mode == crate::seams::TtsProviderMode::VieNeuTts {
        let vieneu_models_url = format!("{}/v1/models", cfg.vieneu_url.trim().trim_end_matches('/'));
        probe_http(&vieneu_models_url, None)
    } else {
        true
    };

    let mut warnings = Vec::new();
    if !has_ffmpeg || !has_ffprobe {
        warnings.push("Thiếu FFmpeg/FFprobe trong PATH — không thể xử lý âm thanh lồng tiếng. Hãy cài đặt FFmpeg trước khi chạy.".to_string());
    }
    if !has_vlc {
        warnings.push("Không tìm thấy VLC Media Player trên máy — vẫn dịch & tạo audio được, nhưng nút Mở VLC sẽ không hoạt động.".to_string());
    }

    let stt_provider = cfg.stt_provider.trim().to_ascii_lowercase();
    if !has_local_whisper && stt_provider != "api" {
        warnings.push("Không tìm thấy Local Whisper (whisper-cli / faster-whisper) — sẽ tự động dùng API Fallback khi video chưa có phụ đề.".to_string());
    }
    if !ninerouter_ok {
        warnings.push(format!(
            "Không kết nối được API tại {} — hãy kiểm tra lại URL/API Key.",
            cfg.ninerouter_url
        ));
    }

    match tts_mode {
        crate::seams::TtsProviderMode::EdgeTts => {}
        crate::seams::TtsProviderMode::VieNeuTts => {
            if !vieneu_ok {
                warnings.push(format!(
                    "VieNeu-TTS chưa chạy trên máy này ({}). Hãy bật Docker VieNeu-TTS hoặc đổi sang Giọng Nam/Nữ (Edge TTS) trong Cài đặt.",
                    cfg.vieneu_url
                ));
            }
        }
        crate::seams::TtsProviderMode::OpenAiCompatible => {
            let tts_base = cfg.effective_tts_url().trim_end_matches('/');
            let tts_key = cfg.effective_tts_key();
            if tts_base != llm_base || tts_key != cfg.ninerouter_key.trim() {
                let tts_models_url = format!("{}/v1/models", tts_base);
                if !probe_http(&tts_models_url, Some(tts_key)) {
                    warnings.push(format!(
                        "Không kết nối được TTS API tại {} — hãy kiểm tra lại TTS API URL/Key.",
                        cfg.effective_tts_url()
                    ));
                }
            }
        }
    }

    let stt_needs_api = stt_provider == "api" || (stt_provider != "local" && !has_local_whisper);
    if stt_needs_api {
        let stt_base = if cfg.stt_api_url.trim().is_empty() {
            llm_base
        } else {
            cfg.stt_api_url.trim().trim_end_matches('/')
        };
        let stt_key = if cfg.stt_api_key.trim().is_empty() {
            cfg.ninerouter_key.trim()
        } else {
            cfg.stt_api_key.trim()
        };
        if stt_base != llm_base || stt_key != cfg.ninerouter_key.trim() {
            let stt_models_url = format!("{}/v1/models", stt_base);
            if !probe_http(&stt_models_url, Some(stt_key)) {
                warnings.push(format!(
                    "Không kết nối được STT API tại {} — hãy kiểm tra lại STT API URL/Key.",
                    stt_base
                ));
            }
        }
    }

    EnvCheckReport {
        has_ffmpeg,
        has_ffprobe,
        has_vlc,
        has_local_whisper,
        ninerouter_ok,
        vieneu_ok,
        warnings,
    }
}

/// True when the LLM API probe failed and an automatic retry makes sense.
/// Only the LLM endpoint is retried; missing FFmpeg/VLC/Whisper never triggers it.
pub fn needs_api_retry(report: &EnvCheckReport) -> bool {
    !report.ninerouter_ok
}

pub fn check_environment_with_managed_dir(
    cfg: &AppConfig,
    managed_dir: Option<&Path>,
) -> EnvCheckReport {
    let has_ffmpeg = check_cmd_ok("ffmpeg", "-version");
    let has_ffprobe = check_cmd_ok("ffprobe", "-version");
    let has_vlc = find_vlc_exe().is_some();
    let has_local_whisper = find_local_whisper_in(managed_dir).is_some();
    check_environment_with_probes(
        cfg,
        has_ffmpeg,
        has_ffprobe,
        has_vlc,
        has_local_whisper,
        check_http_endpoint_ok,
    )
}

pub fn check_environment(cfg: &AppConfig) -> EnvCheckReport {
    check_environment_with_managed_dir(
        cfg,
        crate::whisper_installer::managed_whisper_dir().as_deref(),
    )
}

pub struct HybridTranscriber {
    pub client: Client,
}

impl HybridTranscriber {
    pub fn new() -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client })
    }

    fn extract_wav_16k_mono(video_path: &Path, wav_path: &Path) -> Result<(), String> {
        let mut cmd = Command::new("ffmpeg");
        apply_no_window(&mut cmd);
        let out = cmd
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(video_path)
            .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "wav"])
            .arg(wav_path)
            .output()
            .map_err(|e| format!("Failed to spawn ffmpeg for STT audio extraction: {}", e))?;
        if !out.status.success() {
            return Err(format!(
                "ffmpeg STT audio extraction failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(())
    }

    fn try_local_whisper(
        bin: &LocalWhisperBin,
        model_path: Option<&Path>,
        wav_path: &Path,
        out_dir: &Path,
        cancel_flag: &AtomicBool,
    ) -> Result<Vec<SrtEntry>, String> {
        let mut last_err = String::new();
        let bin_label = match bin {
            LocalWhisperBin::WhisperCli(_) => "whisper-cli",
            LocalWhisperBin::FasterWhisper(_) => "faster-whisper",
        };
        for attempt in 0..2 {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err("Đã dừng theo yêu cầu".to_string());
            }
            let out_base = out_dir.join(format!("stt_{}", attempt));
            let expected_srt = PathBuf::from(format!("{}.srt", out_base.display()));
            let _ = fs::remove_file(&expected_srt);

            let mut cmd = match bin {
                LocalWhisperBin::WhisperCli(exe_path) => {
                    let mut c = Command::new(exe_path);
                    c.args(["-f"]).arg(wav_path);
                    if let Some(m) = model_path {
                        c.arg("-m").arg(m);
                    }
                    c.args(["-osrt", "-of"]).arg(&out_base);
                    c
                }
                LocalWhisperBin::FasterWhisper(exe_path) => {
                    let mut c = Command::new(exe_path);
                    c.arg(wav_path)
                        .args(["--output_format", "srt", "--output_dir"])
                        .arg(out_dir);
                    c
                }
            };
            apply_no_window(&mut cmd);
            match cmd.output() {
                Ok(out) if out.status.success() => {
                    let srt_candidate = if expected_srt.exists() {
                        expected_srt.clone()
                    } else {
                        let stem = wav_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("audio");
                        out_dir.join(format!("{}.srt", stem))
                    };
                    if let Ok(raw) = fs::read_to_string(&srt_candidate) {
                        let entries = parse_srt_str(&raw);
                        if !entries.is_empty() {
                            return Ok(entries);
                        }
                    }
                    last_err = format!("{} produced empty SRT output", bin_label);
                }
                Ok(out) => {
                    last_err = format!(
                        "{} failed: {}",
                        bin_label,
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
                Err(e) => {
                    last_err = format!("Failed to run {}: {}", bin_label, e);
                }
            }
        }
        Err(last_err)
    }

    fn transcribe_via_api(
        &self,
        cfg: &AppConfig,
        wav_path: &Path,
        cancel_flag: &AtomicBool,
    ) -> Result<Vec<SrtEntry>, String> {
        let base_url = if cfg.stt_api_url.trim().is_empty() {
            cfg.ninerouter_url.trim()
        } else {
            cfg.stt_api_url.trim()
        };
        let api_key = if cfg.stt_api_key.trim().is_empty() {
            cfg.ninerouter_key.trim()
        } else {
            cfg.stt_api_key.trim()
        };
        let model = if cfg.stt_model.trim().is_empty() {
            "whisper-large-v3-turbo"
        } else {
            cfg.stt_model.trim()
        };
        let endpoint = format!("{}/v1/audio/transcriptions", normalized_base_url(base_url));

        let mut last_err = String::new();
        for attempt in 0..3 {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err("Đã dừng theo yêu cầu".to_string());
            }
            if attempt > 0 {
                let mut remaining = 1000u64 * (1 << (attempt - 1));
                while remaining > 0 {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return Err("Đã dừng theo yêu cầu".to_string());
                    }
                    let step = remaining.min(50);
                    std::thread::sleep(Duration::from_millis(step));
                    remaining -= step;
                }
            }

            let form = reqwest::blocking::multipart::Form::new()
                .text("model", model.to_string())
                .text("response_format", "srt".to_string())
                .file("file", wav_path)
                .map_err(|e| format!("Failed to attach WAV for STT API: {}", e))?;

            let mut req = self.client.post(&endpoint).multipart(form);
            if !api_key.is_empty() {
                req = req.bearer_auth(api_key);
            }
            match req.send() {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        let raw = resp
                            .text()
                            .map_err(|e| format!("Failed reading STT API response: {}", e))?;
                        let entries = parse_srt_str(&raw);
                        if entries.is_empty() {
                            return Err("STT API returned empty SRT".to_string());
                        }
                        return Ok(entries);
                    }
                    let err_txt = resp.text().unwrap_or_default();
                    last_err = format!("STT API HTTP {}: {}", status, err_txt);
                    let code = status.as_u16();
                    if code != 429 && code < 500 {
                        return Err(last_err);
                    }
                }
                Err(e) => {
                    last_err = format!("STT API request failed: {}", e);
                }
            }
        }
        Err(last_err)
    }
}

impl Transcriber for HybridTranscriber {
    fn is_available(&self, cfg: &AppConfig) -> bool {
        transcriber_available(cfg)
    }

    fn transcribe(
        &self,
        cfg: &AppConfig,
        video_path: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<Vec<SrtEntry>, String> {
        static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let work_dir = std::env::temp_dir().join(format!("video_dubber_stt_{}_{}", std::process::id(), seq));
        fs::create_dir_all(&work_dir)
            .map_err(|e| format!("Failed to create STT temp dir: {}", e))?;
        struct TempDirCleanup(PathBuf);
        impl Drop for TempDirCleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = TempDirCleanup(work_dir.clone());

        let wav_path = work_dir.join("audio_16k.wav");
        Self::extract_wav_16k_mono(video_path, &wav_path)?;

        let provider = cfg.stt_provider.trim().to_ascii_lowercase();
        if provider == "api" {
            return self.transcribe_via_api(cfg, &wav_path, cancel_flag);
        }

        if let Some(bin) = find_local_whisper() {
            let model_path = resolve_whisper_model_path(
                cfg,
                crate::whisper_installer::managed_whisper_dir().as_deref(),
            );
            match Self::try_local_whisper(
                &bin,
                model_path.as_deref(),
                &wav_path,
                &work_dir,
                cancel_flag,
            ) {
                Ok(entries) => return Ok(entries),
                Err(local_err) => {
                    if provider == "local" || cancel_flag.load(Ordering::Relaxed) {
                        return Err(local_err);
                    }
                }
            }
        } else if provider == "local" {
            return Err("Không tìm thấy Local Whisper (whisper-cli / faster-whisper) trong PATH hoặc thư mục cài đặt".to_string());
        }

        self.transcribe_via_api(cfg, &wav_path, cancel_flag)
    }
}

fn has_stt_api_config(cfg: &AppConfig) -> bool {
    let base_url = if cfg.stt_api_url.trim().is_empty() {
        cfg.ninerouter_url.trim()
    } else {
        cfg.stt_api_url.trim()
    };
    if base_url.is_empty() {
        return false;
    }
    let lower = base_url.to_ascii_lowercase();
    let is_localhost = lower.contains("localhost") || lower.contains("127.0.0.1");
    let api_key = if cfg.stt_api_key.trim().is_empty() {
        cfg.ninerouter_key.trim()
    } else {
        cfg.stt_api_key.trim()
    };
    is_localhost || !api_key.is_empty()
}

pub fn transcriber_available(cfg: &AppConfig) -> bool {
    let provider = cfg.stt_provider.trim().to_ascii_lowercase();
    if provider == "local" {
        return find_local_whisper().is_some();
    }
    if provider == "api" {
        return has_stt_api_config(cfg);
    }
    find_local_whisper().is_some() || has_stt_api_config(cfg)
}

pub fn yt_dlp_available() -> bool {
    check_cmd_ok("yt-dlp", "--version")
}

pub struct YtDlpDownloader;

impl MediaAudioDownloader for YtDlpDownloader {
    fn is_available(&self) -> bool {
        yt_dlp_available()
    }

    fn download_subtitles(
        &self,
        url: &str,
        out_dir: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Option<PathBuf> {
        let trimmed_url = url.trim();
        if trimmed_url.is_empty() || cancel_flag.load(Ordering::Relaxed) {
            return None;
        }
        if fs::create_dir_all(out_dir).is_err() {
            return None;
        }
        let out_template = out_dir.join("subs.%(ext)s");
        let mut cmd = Command::new("yt-dlp");
        apply_no_window(&mut cmd);
        cmd.args([
            "--skip-download",
            "--write-subs",
            "--write-auto-subs",
            "--sub-format",
            "srt",
            "--convert-subs",
            "srt",
            "--no-playlist",
            "--no-warnings",
            "-o",
        ])
        .arg(&out_template)
        .arg(trimmed_url)
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        let mut child = cmd.spawn().ok()?;
        loop {
            if cancel_flag.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => std::thread::sleep(Duration::from_millis(80)),
                Err(_) => return None,
            }
        }
        fs::read_dir(out_dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("srt"))
    }

    fn download_audio(
        &self,
        url: &str,
        out_dir: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<PathBuf, String> {
        let trimmed_url = url.trim();
        if trimmed_url.is_empty() {
            return Err("URL must not be empty".to_string());
        }
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("Cancelled".to_string());
        }
        fs::create_dir_all(out_dir)
            .map_err(|e| format!("Failed to create yt-dlp temp dir: {}", e))?;

        let out_template = out_dir.join("audio.%(ext)s");
        let stderr_path = out_dir.join("yt-dlp.stderr.log");
        let stderr_file = fs::File::create(&stderr_path)
            .map_err(|e| format!("Failed to create yt-dlp stderr log: {}", e))?;

        let mut cmd = Command::new("yt-dlp");
        apply_no_window(&mut cmd);
        cmd.args(["-f", "bestaudio/best", "--no-playlist", "--no-warnings", "-o"])
            .arg(&out_template)
            .arg(trimmed_url)
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_file));

        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "yt-dlp is not installed or not found in PATH. Install yt-dlp to transcribe videos without captions.".to_string()
            } else {
                format!("Failed to start yt-dlp: {}", e)
            }
        })?;

        loop {
            if cancel_flag.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Cancelled".to_string());
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let stderr_msg = fs::read_to_string(&stderr_path).unwrap_or_default();
                        let detail = stderr_msg.trim();
                        if detail.is_empty() {
                            return Err(format!("yt-dlp exited with status {}", status));
                        }
                        return Err(format!("yt-dlp failed: {}", detail));
                    }
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(e) => return Err(format!("Failed waiting for yt-dlp: {}", e)),
            }
        }

        let entries = fs::read_dir(out_dir)
            .map_err(|e| format!("Failed to read yt-dlp output dir: {}", e))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name == "yt-dlp.stderr.log" || name.ends_with(".part") || name.ends_with(".ytdl")
                {
                    continue;
                }
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if !stem.starts_with("audio") || ext.eq_ignore_ascii_case("srt") {
                    continue;
                }
                return Ok(path);
            }
        }

        Err("yt-dlp completed but no audio file was produced".to_string())
    }
}

pub fn launch_vlc(lesson: &LessonItem) -> Result<(), String> {
    let Some(video) = &lesson.video_path else {
        return Err("Không tìm thấy file video gốc tương ứng".to_string());
    };
    let vlc = find_vlc_exe().ok_or_else(|| {
        "Không tìm thấy VLC Media Player trên máy. Hãy cài đặt VLC tại videolan.org để phát video kèm lồng tiếng & phụ đề.".to_string()
    })?;
    let mut cmd = Command::new(vlc);
    cmd.arg(video);
    if lesson.out_audio_path.exists() {
        cmd.arg(format!("--input-slave={}", lesson.out_audio_path.display()));
        cmd.arg("--audio-track=1");
    }
    if lesson.out_srt_path.exists() {
        cmd.arg("--no-sub-autodetect-file");
        cmd.arg(format!("--sub-file={}", lesson.out_srt_path.display()));
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Không thể mở VLC: {}", e))
}

pub fn open_folder_in_explorer(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| e.to_string())?;
    Command::new("explorer")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Không thể mở Explorer: {}", e))
}

pub fn fetch_ninerouter_models(url: &str, key: &str) -> Result<Vec<String>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let endpoint = format!("{}/v1/models", normalized_base_url(url));
    let mut req = client.get(&endpoint);
    if !key.trim().is_empty() {
        req = req.bearer_auth(key.trim());
    }
    let resp = req
        .send()
        .map_err(|e| format!("Không thể kết nối /v1/models: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("/v1/models HTTP {}", resp.status()));
    }
    let json: serde_json::Value = resp
        .json()
        .map_err(|e| format!("Lỗi đọc JSON /v1/models: {}", e))?;
    let mut ids: Vec<String> = json["data"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item["id"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Err("Danh sách model từ /v1/models đang trống".to_string());
    }
    ids.dedup();
    Ok(ids)
}

/// Shared startup-race retry budget: the app often launches before the local
/// API server (e.g. 9Router) is listening, so both the environment probe and
/// the model fetch poll with the same window (~3 minutes) instead of giving
/// up after a few seconds.
pub const API_RETRY_MAX_ATTEMPTS: usize = 40;
pub const API_RETRY_DELAY: Duration = Duration::from_secs(3);

/// Fetch models, retrying while the API server is still coming up.
/// Returns the models and how many retries were needed (0 = first try).
pub fn fetch_ninerouter_models_with_retry(
    url: &str,
    key: &str,
    max_attempts: usize,
    delay: Duration,
) -> Result<(Vec<String>, usize), String> {
    let max_attempts = max_attempts.max(1);
    let mut last_err = String::new();
    for attempt in 0..max_attempts {
        match fetch_ninerouter_models(url, key) {
            Ok(models) => return Ok((models, attempt)),
            Err(e) => {
                last_err = e;
                if attempt + 1 < max_attempts {
                    std::thread::sleep(delay);
                }
            }
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seams::{CriticKind, GuidedRetranslationRequest, UtteranceBudget};

    fn draft(text: &str) -> SrtEntry {
        SrtEntry {
            index: 1,
            start_ms: 0,
            end_ms: 4000,
            text: text.to_string(),
            tts_text: None,
            speaker: None,
        }
    }

    #[test]
    fn critic_prompt_defaults_to_no_defect_and_demands_quoted_evidence() {
        let requests = vec![CriticRequest {
            source_text: "I use Docker today".to_string(),
            draft: draft("Tôi dùng Docker hôm nay"),
            budget: UtteranceBudget {
                window_ms: 4000,
                display_chars: 84,
                spoken_syllables: 18,
            },
            flags: vec![CriticKind::Respelling],
        }];
        let prompt = build_critic_prompt(None, &requests);
        assert!(prompt.contains("Default to no defect"), "{prompt}");
        assert!(prompt.contains("verbatim substring"), "{prompt}");
        assert!(prompt.contains("respelling"), "{prompt}");
    }

    #[test]
    fn critic_output_parses_findings_and_rejects_out_of_range_ids() {
        let raw = r#"[{"id":1,"category":"respelling","evidence":"Docker","hint":"Respell Docker as Đóc-cơ"}]"#;
        let findings = parse_critic_output(raw, 1).expect("valid critic output");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].evidence, "Docker");
        let bad = r#"[{"id":2,"category":"respelling","evidence":"Docker","hint":"x"}]"#;
        assert!(parse_critic_output(bad, 1).is_err());
    }

    #[test]
    fn guided_prompt_carries_hint_and_must_keep_items() {
        let requests = vec![GuidedRetranslationRequest {
            source_text: "Use 42 samples, do not drop Docker".to_string(),
            draft: draft("Dùng mẫu hôm nay"),
            hint: "Restore the number 42".to_string(),
            flags: vec![CriticKind::DroppedNeverDrop],
        }];
        let prompt = build_guided_prompt(None, &requests);
        assert!(prompt.contains("Restore the number 42"), "{prompt}");
        assert!(prompt.contains("\"must_keep\""), "{prompt}");
        assert!(prompt.contains("42"), "{prompt}");
    }
}
