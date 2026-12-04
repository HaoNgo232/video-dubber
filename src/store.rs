use crate::seams::AppConfig;
use crate::srt::SubtitleStyle;
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const SCHEMA_VERSION: i64 = 1;
const APP_CONFIG_KEY: &str = "app_config";
const SUBTITLE_STYLE_KEY: &str = "subtitle_style";

/// Returns the default SQLite database path: `%APPDATA%\video-dubber\video-dubber.db`.
pub fn default_db_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .or_else(|| std::env::var_os("HOME"))
    {
        if !appdata.is_empty() {
            return PathBuf::from(appdata)
                .join("video-dubber")
                .join("video-dubber.db");
        }
    }
    PathBuf::from("video-dubber.db")
}

fn unix_timestamp_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Persistent SQLite store for `AppConfig` and recently opened folders.
/// Live lesson status is never stored here; the filesystem remains the SSOT.
pub struct SettingsStore {
    conn: Connection,
}

impl SettingsStore {
    /// Opens (or creates) the SQLite database at `path`, ensuring parent directories,
    /// WAL journal mode, and versioned schema exist.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create DB directory {}: {}", parent.display(), e))?;
            }
        }

        let conn = Connection::open(path)
            .map_err(|e| format!("failed to open SQLite DB {}: {}", path.display(), e))?;

        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| format!("failed to enable WAL mode: {}", e))?;
        conn.pragma_update(None, "busy_timeout", 5000_i64)
            .map_err(|e| format!("failed to set busy_timeout: {}", e))?;

        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), String> {
        let current_version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|e| format!("failed to read user_version: {}", e))?;

        if current_version < SCHEMA_VERSION {
            self.conn
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS app_settings (
                        key TEXT PRIMARY KEY,
                        value_json TEXT NOT NULL,
                        updated_at INTEGER NOT NULL
                    );
                    CREATE TABLE IF NOT EXISTS recent_folders (
                        path TEXT PRIMARY KEY,
                        last_opened_at INTEGER NOT NULL
                    );",
                )
                .map_err(|e| format!("failed to initialize SQLite schema: {}", e))?;

            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(|e| format!("failed to update user_version: {}", e))?;
        }

        Ok(())
    }

    /// Saves `AppConfig` into `app_settings` as JSON.
    pub fn save_config(&self, cfg: &AppConfig) -> Result<(), String> {
        let json = serde_json::to_string_pretty(cfg)
            .map_err(|e| format!("failed to serialize AppConfig: {}", e))?;
        let now = unix_timestamp_ms();
        self.conn
            .execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET
                     value_json = excluded.value_json,
                     updated_at = excluded.updated_at",
                params![APP_CONFIG_KEY, json, now],
            )
            .map_err(|e| format!("failed to save AppConfig: {}", e))?;
        Ok(())
    }

    /// Loads `AppConfig` from `app_settings`, returning `Ok(None)` if not yet stored.
    pub fn load_config(&self) -> Result<Option<AppConfig>, String> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                params![APP_CONFIG_KEY],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("failed to query AppConfig: {}", e))?;

        match raw {
            Some(json) => {
                let cfg = serde_json::from_str::<AppConfig>(&json)
                    .map_err(|e| format!("failed to deserialize AppConfig: {}", e))?;
                Ok(Some(cfg))
            }
            None => Ok(None),
        }
    }

    /// Saves the shared Subtitle Style used by the extension and the SRT export.
    pub fn save_style(&self, style: &SubtitleStyle) -> Result<(), String> {
        let json = serde_json::to_string(style)
            .map_err(|e| format!("failed to serialize SubtitleStyle: {}", e))?;
        self.conn
            .execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET
                     value_json = excluded.value_json,
                     updated_at = excluded.updated_at",
                params![SUBTITLE_STYLE_KEY, json, unix_timestamp_ms()],
            )
            .map_err(|e| format!("failed to save SubtitleStyle: {}", e))?;
        Ok(())
    }

    /// Loads the shared Subtitle Style, falling back to defaults when absent or malformed.
    pub fn load_style(&self) -> Result<SubtitleStyle, String> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                params![SUBTITLE_STYLE_KEY],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("failed to query SubtitleStyle: {}", e))?;

        Ok(raw
            .and_then(|json| serde_json::from_str::<SubtitleStyle>(&json).ok())
            .unwrap_or_default()
            .normalized())
    }

    fn has_any_settings(&self) -> Result<bool, String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM app_settings", [], |row| row.get(0))
            .map_err(|e| format!("failed to count app_settings: {}", e))?;
        Ok(count > 0)
    }

    /// Loads `AppConfig` from SQLite, or performs a one-time migration from `legacy_json_path`
    /// if `app_settings` is empty and the legacy JSON file exists and is valid.
    pub fn load_or_migrate_config(
        &self,
        legacy_json_path: Option<&Path>,
    ) -> Result<Option<AppConfig>, String> {
        if let Some(cfg) = self.load_config()? {
            return Ok(Some(cfg));
        }

        if !self.has_any_settings()? {
            if let Some(legacy_path) = legacy_json_path {
                if let Ok(data) = fs::read_to_string(legacy_path) {
                    if let Ok(loaded) = serde_json::from_str::<AppConfig>(&data) {
                        self.save_config(&loaded)?;
                        return Ok(Some(loaded));
                    }
                }
            }
        }

        Ok(None)
    }

    /// Records an opened folder path in `recent_folders` with the current timestamp.
    /// Empty or whitespace-only paths are ignored.
    pub fn record_recent_folder(&self, path: &str) -> Result<(), String> {
        self.record_recent_folder_at(path, unix_timestamp_ms())
    }

    /// Records an opened folder path with an explicit timestamp (milliseconds since epoch).
    pub fn record_recent_folder_at(&self, path: &str, timestamp_ms: i64) -> Result<(), String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Ok(());
        }

        self.conn
            .execute(
                "INSERT INTO recent_folders (path, last_opened_at)
                 VALUES (?1, ?2)
                 ON CONFLICT(path) DO UPDATE SET
                     last_opened_at = excluded.last_opened_at",
                params![trimmed, timestamp_ms],
            )
            .map_err(|e| format!("failed to record recent folder: {}", e))?;
        Ok(())
    }

    /// Returns up to `limit` recently opened folder paths, ordered most-recent first.
    pub fn list_recent_folders(&self, limit: usize) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT path FROM recent_folders
                 ORDER BY last_opened_at DESC, path ASC
                 LIMIT ?1",
            )
            .map_err(|e| format!("failed to prepare recent_folders query: {}", e))?;

        let rows = stmt
            .query_map(params![limit as i64], |row| row.get::<_, String>(0))
            .map_err(|e| format!("failed to query recent_folders: {}", e))?;

        let mut folders = Vec::new();
        for row in rows {
            folders.push(row.map_err(|e| format!("failed to read recent folder row: {}", e))?);
        }
        Ok(folders)
    }

    /// Exposes a reference to the underlying SQLite connection for inspection/tests.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// Reads the shared Subtitle Style from the default store, defaulting on any failure.
pub fn load_style_or_default() -> SubtitleStyle {
    SettingsStore::open(&default_db_path())
        .and_then(|store| store.load_style())
        .unwrap_or_default()
}
