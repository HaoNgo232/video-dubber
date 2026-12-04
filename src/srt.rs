use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SrtEntry {
    pub index: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Mirrors `extension/src/lib/subtitleStyle.ts`; served by `/api/style`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleStyle {
    pub font_size_px: u32,
    pub max_chars_per_cue: usize,
    pub max_lines: usize,
    pub text_color: String,
    pub background_color: String,
    pub position: String,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            font_size_px: 18,
            max_chars_per_cue: 42,
            max_lines: 2,
            text_color: "#ffffff".to_string(),
            background_color: "#000000".to_string(),
            position: "bottom".to_string(),
        }
    }
}

fn normalize_color(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    let hex = trimmed.strip_prefix('#');
    if let Some(hex) = hex {
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return trimmed.to_string();
        }
    }
    fallback.to_string()
}

impl SubtitleStyle {
    /// Same clamps as the extension's `coerceSubtitleStyle`.
    pub fn normalized(mut self) -> Self {
        self.font_size_px = self.font_size_px.clamp(12, 48);
        self.max_chars_per_cue = self.max_chars_per_cue.clamp(20, 120);
        self.max_lines = self.max_lines.clamp(1, 4);
        self.text_color = normalize_color(&self.text_color, "#ffffff");
        self.background_color = normalize_color(&self.background_color, "#000000");
        if self.position != "top" {
            self.position = "bottom".to_string();
        }
        self
    }
}

/// Word-boundary wrap, ported from the extension's `wrapCueText`.
pub fn wrap_cue_text(text: &str, max_chars: usize) -> Vec<String> {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return Vec::new();
    }
    if max_chars == 0 || normalized.chars().count() <= max_chars {
        return vec![normalized];
    }

    let chars: Vec<char> = normalized.chars().collect();
    let mut lines = Vec::new();
    let mut start = 0;
    while chars.len() - start > max_chars {
        let limit = start + max_chars;
        let split = (start + 1..=limit)
            .rev()
            .find(|&i| chars[i] == ' ')
            .unwrap_or(limit);
        let chunk: String = chars[start..split].iter().collect();
        let chunk = chunk.trim();
        if !chunk.is_empty() {
            lines.push(chunk.to_string());
        }
        start = split;
        while start < chars.len() && chars[start] == ' ' {
            start += 1;
        }
    }
    let last: String = chars[start..].iter().collect();
    let last = last.trim();
    if !last.is_empty() {
        lines.push(last.to_string());
    }
    lines
}

/// Renders export cues with the shared style; timestamps are copied untouched.
pub fn wrap_entries_with_style(entries: &[SrtEntry], style: &SubtitleStyle) -> Vec<SrtEntry> {
    entries
        .iter()
        .map(|entry| {
            let mut lines = wrap_cue_text(&entry.text, style.max_chars_per_cue);
            if lines.len() > style.max_lines {
                // shortcut: never drop words; the merged last line may exceed max-chars.
                let merged = lines.split_off(style.max_lines - 1).join(" ");
                lines.push(merged);
            }
            SrtEntry {
                index: entry.index,
                start_ms: entry.start_ms,
                end_ms: entry.end_ms,
                text: lines.join("\n"),
            }
        })
        .collect()
}

pub fn parse_timestamp_ms(ts: &str) -> Option<u64> {
    let ts = ts.trim().replace('.', ",");
    let parts: Vec<&str> = ts.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: u64 = parts[0].trim().parse().ok()?;
    let m: u64 = parts[1].trim().parse().ok()?;
    let sec_parts: Vec<&str> = parts[2].split(',').collect();
    if sec_parts.len() != 2 {
        return None;
    }
    let s: u64 = sec_parts[0].trim().parse().ok()?;
    let ms: u64 = sec_parts[1].trim().parse().ok()?;
    Some((h * 3600 + m * 60 + s) * 1000 + ms)
}

pub fn format_timestamp_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let rem_ms = ms % 1000;
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    format!("{:02}:{:02}:{:02},{:03}", h, m, s, rem_ms)
}

pub fn parse_srt_str(raw: &str) -> Vec<SrtEntry> {
    let content = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut entries = Vec::new();

    let mut blocks: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                blocks.push(std::mem::take(&mut current));
            }
        } else {
            current.push(trimmed);
        }
    }
    if !current.is_empty() {
        blocks.push(current);
    }

    for lines in blocks {
        if lines.len() < 3 {
            continue;
        }
        let Some((start_str, end_str)) = lines[1].split_once("-->") else {
            continue;
        };
        let (Some(start_ms), Some(end_ms)) =
            (parse_timestamp_ms(start_str), parse_timestamp_ms(end_str))
        else {
            continue;
        };
        let text = lines[2..].join(" ").trim().to_string();
        if !text.is_empty() {
            entries.push(SrtEntry {
                index: entries.len() + 1,
                start_ms,
                end_ms,
                text,
            });
        }
    }
    entries
}

pub fn parse_srt_file(path: &Path) -> Result<Vec<SrtEntry>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    Ok(parse_srt_str(&raw))
}

pub const MIN_VALID_AUDIO_BYTES: u64 = 512;

pub fn is_valid_srt_artifact(path: &Path) -> bool {
    path.is_file()
        && matches!(parse_srt_file(path), Ok(entries) if !entries.is_empty())
}

pub fn is_valid_audio_artifact(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > MIN_VALID_AUDIO_BYTES)
        .unwrap_or(false)
}

pub fn write_srt_file(path: &Path, entries: &[SrtEntry]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create dir {}: {}", parent.display(), e))?;
    }
    let mut out = String::new();
    for (i, e) in entries.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            format_timestamp_ms(e.start_ms),
            format_timestamp_ms(e.end_ms),
            e.text.trim()
        ));
    }
    let tmp_path = std::path::PathBuf::from(format!("{}.tmp", path.display()));
    if let Err(e) = fs::write(&tmp_path, out) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write {}: {}", tmp_path.display(), e));
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to rename {} to {}: {}", tmp_path.display(), path.display(), e));
    }
    Ok(())
}
