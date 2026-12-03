//! Saved mounts (a remote shown as a folder or drive letter) and FUSE/NFS prerequisites.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::rclone::{Daemon, app_log, random_hex};
use crate::settings::{read_json, write_json};
use crate::tasks::Loc;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedMount {
    pub id: String,
    pub src: Loc,
    /// Folder (macOS/Linux/Windows) or drive letter like "X:" / "*" (Windows).
    pub mount_point: String,
    /// "" = automatic, or one of rclone's mount types (cmount, nfsmount, mount…).
    pub mount_type: String,
    /// rclone VFS cache mode: off | minimal | writes | full.
    pub cache_mode: String,
    pub read_only: bool,
    /// Mount automatically when the app starts.
    pub auto_mount: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prereqs {
    /// Mount types this rclone build offers.
    pub types: Vec<String>,
    /// The type "automatic" resolves to on this machine, if any works.
    pub auto_type: Option<String>,
    pub fuse_installed: bool,
    pub os: String,
    pub message: Option<String>,
    pub link: Option<String>,
}

pub struct Mounts {
    list: Mutex<Vec<SavedMount>>,
    file: PathBuf,
}

fn fuse_installed() -> bool {
    if cfg!(target_os = "macos") {
        [
            "/Library/Filesystems/macfuse.fs",
            "/usr/local/lib/libfuse-t.dylib",
            "/Library/Application Support/fuse-t",
            "/opt/homebrew/lib/libfuse-t.dylib",
        ]
        .iter()
        .any(|p| Path::new(p).exists())
    } else if cfg!(windows) {
        [
            "C:\\Program Files (x86)\\WinFsp\\bin\\winfsp-x64.dll",
            "C:\\Program Files\\WinFsp\\bin\\winfsp-x64.dll",
            "C:\\Program Files (x86)\\WinFsp\\bin\\winfsp-a64.dll",
        ]
        .iter()
        .any(|p| Path::new(p).exists())
    } else {
        Path::new("/dev/fuse").exists()
    }
}

pub fn prereqs(daemon: &Daemon) -> Prereqs {
    let types: Vec<String> = daemon
        .call("mount/types", json!({}))
        .ok()
        .and_then(|v| v.get("mountTypes").cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let fuse = fuse_installed();
    let has = |t: &str| types.iter().any(|x| x == t);
    let os = std::env::consts::OS.to_string();

    let (auto_type, message, link) = if types.is_empty() {
        (
            None,
            Some("Este rclone no incluye soporte para montar unidades. Usa el ejecutable oficial de rclone.org.".to_string()),
            Some("https://rclone.org/downloads/".to_string()),
        )
    } else if cfg!(target_os = "macos") {
        if fuse && has("cmount") {
            (Some("cmount".into()), None, None)
        } else if has("nfsmount") {
            (
                Some("nfsmount".into()),
                Some("Se montará por NFS, que no necesita instalar nada. Para el modo FUSE (cmount), instala macFUSE o FUSE-T.".into()),
                Some("https://www.fuse-t.org/".into()),
            )
        } else {
            (
                None,
                Some("Para montar remotos en macOS instala FUSE-T o macFUSE y reinicia la app.".into()),
                Some("https://www.fuse-t.org/".into()),
            )
        }
    } else if cfg!(windows) {
        if fuse {
            (Some(if has("cmount") { "cmount" } else { "mount" }.into()), None, None)
        } else {
            (
                None,
                Some("Para montar remotos como unidades en Windows instala WinFsp y reinicia la app.".into()),
                Some("https://winfsp.dev/rel/".into()),
            )
        }
    } else if fuse {
        (Some("mount".into()), None, None)
    } else {
        (None, Some("Instala FUSE (paquete fuse3) para montar remotos.".into()), None)
    };

    Prereqs { types, auto_type, fuse_installed: fuse, os, message, link }
}

impl Mounts {
    pub fn load(file: PathBuf) -> Self {
        Self { list: Mutex::new(read_json(&file)), file }
    }

    pub fn all(&self) -> Vec<SavedMount> {
        self.list.lock().unwrap().clone()
    }

    fn get(&self, id: &str) -> Result<SavedMount, String> {
        self.list.lock().unwrap().iter().find(|m| m.id == id).cloned().ok_or_else(|| "Ese montaje ya no existe".into())
    }

    pub fn save(&self, mut m: SavedMount) -> Result<SavedMount, String> {
        if m.src.fs.is_empty() {
            return Err("Elige qué remoto montar.".into());
        }
        m.mount_point = m.mount_point.trim().to_string();
        if m.mount_point.is_empty() {
            return Err("Indica dónde montarlo.".into());
        }
        if !matches!(m.cache_mode.as_str(), "off" | "minimal" | "writes" | "full") {
            m.cache_mode = "writes".into();
        }
        let mut list = self.list.lock().unwrap();
        if list.iter().any(|x| x.mount_point == m.mount_point && x.id != m.id) {
            return Err(format!("Ya hay otro montaje en {}.", m.mount_point));
        }
        if m.id.is_empty() {
            m.id = random_hex(6);
            list.push(m.clone());
        } else if let Some(x) = list.iter_mut().find(|x| x.id == m.id) {
            *x = m.clone();
        } else {
            return Err("Ese montaje ya no existe".into());
        }
        write_json(&self.file, &*list)?;
        Ok(m)
    }

    pub fn delete(&self, daemon: &Daemon, id: &str) -> Result<(), String> {
        if let Ok(m) = self.get(id) {
            if active_points(daemon).contains(&m.mount_point) {
                self.unmount(daemon, id)?;
            }
        }
        let mut list = self.list.lock().unwrap();
        list.retain(|m| m.id != id);
        write_json(&self.file, &*list)
    }

    pub fn mount(&self, daemon: &Daemon, id: &str) -> Result<(), String> {
        let m = self.get(id)?;
        let p = prereqs(daemon);
        let mount_type = if m.mount_type.is_empty() {
            p.auto_type.clone().ok_or_else(|| p.message.clone().unwrap_or_else(|| "No se puede montar en este equipo.".into()))?
        } else {
            m.mount_type.clone()
        };
        // FUSE and NFS need an existing folder; on Windows the target must NOT exist.
        if !cfg!(windows) {
            std::fs::create_dir_all(&m.mount_point)
                .map_err(|e| format!("No se pudo crear la carpeta {}: {e}", m.mount_point))?;
        }
        let mut vfs = json!({ "CacheMode": m.cache_mode });
        if m.read_only {
            vfs["ReadOnly"] = json!(true);
        }
        let volume = m.src.full().replace(':', " ").trim().to_string();
        daemon.call(
            "mount/mount",
            json!({
                "fs": m.src.full(),
                "mountPoint": m.mount_point,
                "mountType": mount_type,
                "vfsOpt": vfs,
                "mountOpt": { "VolumeName": volume },
            }),
        )?;
        app_log(&daemon.logs, "APP", format!("Montado {} en {} ({mount_type})", m.src.full(), m.mount_point));
        Ok(())
    }

    pub fn unmount(&self, daemon: &Daemon, id: &str) -> Result<(), String> {
        let m = self.get(id)?;
        daemon.call("mount/unmount", json!({ "mountPoint": m.mount_point }))?;
        app_log(&daemon.logs, "APP", format!("Desmontado {}", m.mount_point));
        Ok(())
    }

    pub fn mount_all_auto(&self, daemon: &Daemon) {
        for m in self.all().into_iter().filter(|m| m.auto_mount) {
            if let Err(e) = self.mount(daemon, &m.id) {
                app_log(&daemon.logs, "ERROR", format!("No se pudo montar {} automáticamente: {e}", m.mount_point));
            }
        }
    }

    pub fn status(&self, daemon: &Daemon) -> Value {
        let active = active_points(daemon);
        let list: Vec<Value> = self
            .all()
            .into_iter()
            .map(|m| {
                let mut v = serde_json::to_value(&m).unwrap_or_default();
                v["active"] = json!(active.contains(&m.mount_point));
                v
            })
            .collect();
        json!({ "mounts": list, "prereqs": prereqs(daemon) })
    }
}

fn active_points(daemon: &Daemon) -> Vec<String> {
    daemon
        .call("mount/listmounts", json!({}))
        .ok()
        .and_then(|v| v.get("mountPoints").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| m.get("MountPoint").and_then(Value::as_str).map(String::from))
        .collect()
}

/// Suggested mount point for a remote, e.g. ~/rclone/drive or the first free drive letter.
pub fn suggest_point(remote: &str) -> String {
    let name: String = remote
        .trim_end_matches(':')
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if cfg!(windows) {
        for letter in (b'M'..=b'Z').rev() {
            let p = format!("{}:", letter as char);
            if !Path::new(&format!("{p}\\")).exists() {
                return p;
            }
        }
        return "*".into();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("rclone").join(if name.is_empty() { "remoto".into() } else { name }).display().to_string()
}
