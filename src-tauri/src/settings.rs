use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// User preferences, persisted as JSON in the app config directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Explicit path to the rclone binary. Empty = auto-detect.
    pub rclone_path: String,
    /// Explicit path to rclone.conf. Empty = rclone's default location.
    pub config_path: String,
    /// Extra global flags passed to `rclone rcd` (one per line or space separated).
    pub extra_flags: String,
    /// Keep running in the tray/menu bar when the window is closed.
    pub close_to_tray: bool,
    /// Show a system notification when a job finishes.
    pub notify_on_finish: bool,
    /// Explorer copies and moves: what to do with files that already exist in the
    /// destination and differ (same values as `Task::on_existing`).
    pub explorer_on_existing: String,
    /// With "ask": "live" or "end", as in `Task::ask_when`.
    pub explorer_ask_when: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            rclone_path: String::new(),
            config_path: String::new(),
            extra_flags: String::new(),
            close_to_tray: true,
            notify_on_finish: true,
            explorer_on_existing: "overwrite".into(),
            explorer_ask_when: "end".into(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        write_json(path, self)
    }
}

/// Writes JSON atomically (temp file + rename) so a crash never leaves a half-written file.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("No se pudo crear {}: {e}", dir.display()))?;
    }
    let tmp: PathBuf = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| format!("No se pudo escribir {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("No se pudo guardar {}: {e}", path.display()))
}

pub fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}
