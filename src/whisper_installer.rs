use reqwest::blocking::Client;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use zip::ZipArchive;

pub const WHISPER_RELEASES_API_URL: &str =
    "https://api.github.com/repos/ggml-org/whisper.cpp/releases?per_page=10";
pub const WHISPER_BIN_ZIP_URL: &str =
    "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip";
pub const GGML_SMALL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin";
pub const GGML_BASE_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
}

pub fn managed_whisper_dir_from(local_app_data: Option<&Path>) -> Option<PathBuf> {
    local_app_data.map(|p| p.join("video-dubber").join("whisper"))
}

pub fn managed_whisper_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    managed_whisper_dir_from(base.as_deref())
}

pub fn find_managed_whisper_cli_in(dir: &Path) -> Option<PathBuf> {
    let cli = dir.join("whisper-cli.exe");
    if cli.is_file() {
        Some(cli)
    } else {
        None
    }
}

pub fn find_managed_ggml_model_in(dir: &Path, preferred_model: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = preferred_model {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let explicit = Path::new(trimmed);
            if explicit.is_file() {
                return Some(explicit.to_path_buf());
            }
            let normalized = match trimmed.to_ascii_lowercase().as_str() {
                "small" => Some("ggml-small.bin"),
                "base" => Some("ggml-base.bin"),
                s if s.starts_with("ggml-") && s.ends_with(".bin") => Some(trimmed),
                _ => None,
            };
            if let Some(name) = normalized {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    for default_name in ["ggml-small.bin", "ggml-base.bin"] {
        let candidate = dir.join(default_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let entries = fs::read_dir(dir).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| {
                        let lower = n.to_ascii_lowercase();
                        lower.starts_with("ggml-") && lower.ends_with(".bin")
                    })
                    .unwrap_or(false)
        })
        .collect();
    matches.sort();
    matches.into_iter().next()
}

pub fn model_spec(model_variant: &str) -> Result<(&'static str, &'static str), String> {
    match model_variant.trim().to_ascii_lowercase().as_str() {
        "" | "small" => Ok(("ggml-small.bin", GGML_SMALL_URL)),
        "base" => Ok(("ggml-base.bin", GGML_BASE_URL)),
        other => Err(format!(
            "Model Whisper không hỗ trợ: '{}' (chọn 'small' hoặc 'base')",
            other
        )),
    }
}

fn tmp_path_for(dest_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.tmp", dest_path.display()))
}

pub fn download_file_atomic<F>(
    client: &Client,
    url: &str,
    dest_path: &Path,
    stage: &str,
    on_progress: &mut F,
    cancel_flag: &AtomicBool,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    if cancel_flag.load(Ordering::Relaxed) {
        return Err("Đã hủy cài đặt Local Whisper".to_string());
    }

    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Không tạo được thư mục cài đặt: {}", e))?;
    }

    let tmp_path = tmp_path_for(dest_path);
    let _ = fs::remove_file(&tmp_path);

    let mut resp = client
        .get(url)
        .send()
        .map_err(|e| format!("Lỗi tải {}: {}", stage, e))?;
    if !resp.status().is_success() {
        return Err(format!("Lỗi tải {} (HTTP {})", stage, resp.status()));
    }

    let total_bytes = resp.content_length();
    on_progress(InstallProgress {
        stage: stage.to_string(),
        downloaded_bytes: 0,
        total_bytes,
        percent: total_bytes.map(|_| 0),
    });

    let mut out = File::create(&tmp_path)
        .map_err(|e| format!("Không tạo được file tạm {}: {}", tmp_path.display(), e))?;
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;

    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            drop(out);
            let _ = fs::remove_file(&tmp_path);
            return Err("Đã hủy cài đặt Local Whisper".to_string());
        }

        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(out);
                let _ = fs::remove_file(&tmp_path);
                return Err(format!("Lỗi đọc dữ liệu {}: {}", stage, e));
            }
        };

        if let Err(e) = out.write_all(&buf[..n]) {
            drop(out);
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Lỗi ghi file tạm {}: {}", tmp_path.display(), e));
        }

        downloaded += n as u64;
        let percent = total_bytes.and_then(|total| {
            downloaded
                .saturating_mul(100)
                .checked_div(total)
                .map(|p| p.min(100) as u8)
        });
        on_progress(InstallProgress {
            stage: stage.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            percent,
        });
    }

    if let Err(e) = out.flush() {
        drop(out);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Lỗi flush file tạm {}: {}", tmp_path.display(), e));
    }
    drop(out);

    if cancel_flag.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&tmp_path);
        return Err("Đã hủy cài đặt Local Whisper".to_string());
    }

    if let Err(e) = fs::rename(&tmp_path, dest_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Không thể hoàn tất file {}: {}",
            dest_path.display(),
            e
        ));
    }

    Ok(())
}

pub fn extract_whisper_zip_atomic(
    zip_path: &Path,
    install_dir: &Path,
    cancel_flag: &AtomicBool,
) -> Result<PathBuf, String> {
    fs::create_dir_all(install_dir)
        .map_err(|e| format!("Không tạo được thư mục cài đặt: {}", e))?;

    let zip_file =
        File::open(zip_path).map_err(|e| format!("Không mở được file nén Whisper: {}", e))?;
    let mut archive =
        ZipArchive::new(zip_file).map_err(|e| format!("File nén Whisper không hợp lệ: {}", e))?;

    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    let cleanup_staged = |pairs: &[(PathBuf, PathBuf)]| {
        for (tmp, _) in pairs {
            let _ = fs::remove_file(tmp);
        }
    };

    for i in 0..archive.len() {
        if cancel_flag.load(Ordering::Relaxed) {
            cleanup_staged(&staged);
            return Err("Đã hủy cài đặt Local Whisper".to_string());
        }

        let mut entry = match archive.by_index(i) {
            Ok(e) => e,
            Err(e) => {
                cleanup_staged(&staged);
                return Err(format!("Lỗi đọc mục trong file nén: {}", e));
            }
        };

        if entry.is_dir() {
            continue;
        }

        let Some(file_name) = Path::new(entry.name())
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
        else {
            continue;
        };

        let lower = file_name.to_ascii_lowercase();
        let should_extract = lower == "whisper-cli.exe" || lower.ends_with(".dll");
        if !should_extract {
            continue;
        }

        let final_path = install_dir.join(&file_name);
        let tmp_path = tmp_path_for(&final_path);
        let _ = fs::remove_file(&tmp_path);

        let mut out = match File::create(&tmp_path) {
            Ok(f) => f,
            Err(e) => {
                cleanup_staged(&staged);
                return Err(format!("Không tạo được file tạm {}: {}", file_name, e));
            }
        };
        staged.push((tmp_path, final_path));

        if let Err(e) = std::io::copy(&mut entry, &mut out) {
            drop(out);
            cleanup_staged(&staged);
            return Err(format!("Lỗi giải nén {}: {}", file_name, e));
        }
        if let Err(e) = out.flush() {
            drop(out);
            cleanup_staged(&staged);
            return Err(format!("Lỗi flush {}: {}", file_name, e));
        }
    }

    if cancel_flag.load(Ordering::Relaxed) {
        cleanup_staged(&staged);
        return Err("Đã hủy cài đặt Local Whisper".to_string());
    }

    for (tmp_path, final_path) in &staged {
        if let Err(e) = fs::rename(tmp_path, final_path) {
            cleanup_staged(&staged);
            return Err(format!(
                "Không thể lưu file {}: {}",
                final_path.display(),
                e
            ));
        }
    }

    find_managed_whisper_cli_in(install_dir).ok_or_else(|| {
        "Không tìm thấy whisper-cli.exe trong gói Whisper đã tải về".to_string()
    })
}

pub fn install_local_whisper_with_urls<F>(
    install_dir: &Path,
    model_variant: &str,
    zip_url: &str,
    model_url: &str,
    mut on_progress: F,
    cancel_flag: &AtomicBool,
) -> Result<PathBuf, String>
where
    F: FnMut(InstallProgress),
{
    let (model_filename, _) = model_spec(model_variant)?;
    fs::create_dir_all(install_dir)
        .map_err(|e| format!("Không tạo được thư mục cài đặt: {}", e))?;

    let client = Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("Không khởi tạo được HTTP client: {}", e))?;

    let zip_path = install_dir.join("whisper-bin-x64.zip");
    download_file_atomic(
        &client,
        zip_url,
        &zip_path,
        "whisper.cpp",
        &mut on_progress,
        cancel_flag,
    )?;

    let extract_res = extract_whisper_zip_atomic(&zip_path, install_dir, cancel_flag);
    let _ = fs::remove_file(&zip_path);
    let cli_path = extract_res?;

    let model_path = install_dir.join(model_filename);
    download_file_atomic(
        &client,
        model_url,
        &model_path,
        model_filename,
        &mut on_progress,
        cancel_flag,
    )?;

    Ok(cli_path)
}

pub fn resolve_whisper_bin_zip_url_from_releases_json(json: &str) -> Option<String> {
    let releases: serde_json::Value = serde_json::from_str(json).ok()?;
    for release in releases.as_array()? {
        let Some(assets) = release.get("assets").and_then(|a| a.as_array()) else {
            continue;
        };
        for asset in assets {
            let name = asset.get("name").and_then(|n| n.as_str()).unwrap_or("");
            if name.eq_ignore_ascii_case("whisper-bin-x64.zip") {
                if let Some(url) = asset.get("browser_download_url").and_then(|u| u.as_str()) {
                    if !url.trim().is_empty() {
                        return Some(url.to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn resolve_whisper_bin_zip_url(client: &Client) -> String {
    if let Ok(resp) = client
        .get(WHISPER_RELEASES_API_URL)
        .header("User-Agent", "video-dubber")
        .timeout(Duration::from_secs(10))
        .send()
    {
        if resp.status().is_success() {
            if let Ok(body) = resp.text() {
                if let Some(url) = resolve_whisper_bin_zip_url_from_releases_json(&body) {
                    return url;
                }
            }
        }
    }
    WHISPER_BIN_ZIP_URL.to_string()
}

pub fn install_local_whisper<F>(
    model_variant: &str,
    on_progress: F,
    cancel_flag: &AtomicBool,
) -> Result<PathBuf, String>
where
    F: FnMut(InstallProgress),
{
    let install_dir = managed_whisper_dir()
        .ok_or_else(|| "Không xác định được thư mục %LOCALAPPDATA% trên máy".to_string())?;
    let (_, model_url) = model_spec(model_variant)?;
    let probe_client = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Không khởi tạo được HTTP client: {}", e))?;
    let zip_url = resolve_whisper_bin_zip_url(&probe_client);
    install_local_whisper_with_urls(
        &install_dir,
        model_variant,
        &zip_url,
        model_url,
        on_progress,
        cancel_flag,
    )
}
