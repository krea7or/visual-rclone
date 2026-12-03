//! Saved transfer tasks ("Fotos → Backblaze (sync)") and their dry-run preview.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use crate::jobs::{JobRecord, StartJob, now_ms};
use crate::scheduler::{self, Schedule};
use crate::rclone::{hide_console, random_hex};
use crate::settings::{Settings, read_json, write_json};

const PREVIEW_LIMIT: usize = 5000;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Loc {
    pub fs: String,
    pub path: String,
}

impl Loc {
    /// Full rclone path: "drive:Fotos", "/Users/ana/Fotos", "C:\\Datos".
    pub fn full(&self) -> String {
        let path = self.path.trim_matches('/');
        if path.is_empty() {
            return self.fs.clone();
        }
        if self.fs.ends_with(':') || self.fs.ends_with('/') || self.fs.ends_with('\\') {
            format!("{}{}", self.fs, path)
        } else {
            format!("{}/{}", self.fs, path)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LastRun {
    pub at: u64,
    pub success: bool,
    pub error: String,
    pub job_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Task {
    pub id: String,
    pub name: String,
    /// "copy" | "sync" | "move"
    pub mode: String,
    pub src: Loc,
    pub dst: Loc,
    /// rclone filter rules, one per entry: "+ *.jpg", "- .DS_Store", "- **".
    pub filters: Vec<String>,
    pub checksum: bool,
    pub create_empty_dirs: bool,
    pub schedule: Option<Schedule>,
    pub last_run: Option<LastRun>,
    /// When the scheduler last started it (ms). Also set when a schedule is created,
    /// so a new schedule never fires for a slot that is already in the past.
    pub last_triggered: u64,
    /// Output only: next scheduled start (ms).
    #[serde(skip_deserializing)]
    pub next_run: Option<u64>,
}

impl Task {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("La tarea necesita un nombre.".into());
        }
        if !matches!(self.mode.as_str(), "copy" | "sync" | "move") {
            return Err(format!("Modo desconocido: {}", self.mode));
        }
        if self.src.fs.is_empty() || self.dst.fs.is_empty() {
            return Err("Elige el origen y el destino.".into());
        }
        if self.src.full() == self.dst.full() {
            return Err("El origen y el destino son la misma carpeta.".into());
        }
        if let Some(s) = &self.schedule {
            s.validate()?;
        }
        for f in &self.filters {
            let f = f.trim();
            if !f.is_empty() && !(f.starts_with("+ ") || f.starts_with("- ")) {
                return Err(format!("Filtro no válido: «{f}». Cada línea empieza por «+ » (incluir) o «- » (excluir)."));
            }
        }
        Ok(())
    }

    fn rules(&self) -> Vec<String> {
        self.filters.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect()
    }

    /// The rc call that runs this task.
    pub fn start_request(&self, origin: &str) -> StartJob {
        let mut params = json!({
            "srcFs": self.src.full(),
            "dstFs": self.dst.full(),
            "createEmptySrcDirs": self.create_empty_dirs,
        });
        if self.mode == "move" {
            params["deleteEmptySrcDirs"] = json!(true);
        }
        let rules = self.rules();
        if !rules.is_empty() {
            params["_filter"] = json!({ "FilterRule": rules });
        }
        if self.checksum {
            params["_config"] = json!({ "CheckSum": true });
        }
        StartJob {
            label: self.name.clone(),
            kind: self.mode.clone(),
            method: format!("sync/{}", self.mode),
            params,
            origin: Some(origin.into()),
            task_id: Some(self.id.clone()),
            src: Some(self.src.full()),
            dst: Some(self.dst.full()),
        }
    }

    /// Equivalent command-line arguments, used for the dry-run preview.
    fn cli_args(&self) -> Vec<String> {
        let mut a = vec![self.mode.clone(), self.src.full(), self.dst.full()];
        for r in self.rules() {
            a.push("--filter".into());
            a.push(r);
        }
        if self.checksum {
            a.push("--checksum".into());
        }
        if self.create_empty_dirs {
            a.push("--create-empty-src-dirs".into());
        }
        if self.mode == "move" {
            a.push("--delete-empty-src-dirs".into());
        }
        a
    }
}

pub struct Tasks {
    list: Mutex<Vec<Task>>,
    file: PathBuf,
    /// Running previews by caller token, so each one can be cancelled on its own.
    previews: Mutex<HashMap<String, Child>>,
}

impl Tasks {
    pub fn load(file: PathBuf) -> Self {
        Self { list: Mutex::new(read_json(&file)), file, previews: Mutex::new(HashMap::new()) }
    }

    pub fn all(&self) -> Vec<Task> {
        self.list.lock().unwrap().clone()
    }

    /// Tasks with `next_run` filled in, for the UI.
    pub fn all_with_next_run(&self) -> Vec<Task> {
        let now = chrono::Local::now();
        let mut list = self.all();
        for t in &mut list {
            t.next_run = t.schedule.as_ref().and_then(|s| scheduler::next_run(s, now, t.last_triggered));
        }
        list
    }

    pub fn get(&self, id: &str) -> Result<Task, String> {
        self.list.lock().unwrap().iter().find(|t| t.id == id).cloned().ok_or_else(|| "La tarea ya no existe".into())
    }

    pub fn save(&self, mut task: Task) -> Result<Task, String> {
        task.validate()?;
        task.name = task.name.trim().to_string();
        let mut list = self.list.lock().unwrap();
        task.next_run = None;
        if task.id.is_empty() {
            task.id = random_hex(6);
            task.last_run = None;
            task.last_triggered = now_ms();
            list.push(task.clone());
        } else if let Some(t) = list.iter_mut().find(|t| t.id == task.id) {
            task.last_run = t.last_run.clone();
            task.last_triggered = if t.schedule != task.schedule { now_ms() } else { t.last_triggered };
            *t = task.clone();
        } else {
            return Err("La tarea ya no existe".into());
        }
        write_json(&self.file, &*list)?;
        Ok(task)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let mut list = self.list.lock().unwrap();
        list.retain(|t| t.id != id);
        write_json(&self.file, &*list)
    }

    pub fn update<F: FnOnce(&mut Task)>(&self, id: &str, f: F) {
        let mut list = self.list.lock().unwrap();
        if let Some(t) = list.iter_mut().find(|t| t.id == id) {
            f(t);
            let _ = write_json(&self.file, &*list);
        }
    }

    pub fn record_result(&self, job: &JobRecord) {
        if let Some(id) = &job.task_id {
            if job.dry_run {
                return;
            }
            self.update(id, |t| {
                t.last_run = Some(LastRun {
                    at: job.ended_at.unwrap_or(job.started_at),
                    success: job.success,
                    error: job.error.clone(),
                    job_uid: job.uid.clone(),
                })
            });
        }
    }

    /// Runs `rclone <mode> --dry-run` and reports what would be copied, moved and deleted.
    pub fn preview(&self, task: &Task, token: &str, binary: &str, settings: &Settings) -> Result<Value, String> {
        task.validate()?;
        let mut cmd = Command::new(binary);
        cmd.args(task.cli_args())
            .args(["--dry-run", "--use-json-log", "--log-level", "NOTICE", "--stats", "0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if !settings.config_path.trim().is_empty() {
            cmd.arg("--config").arg(settings.config_path.trim());
        }
        for flag in settings.extra_flags.split_whitespace().filter(|f| !f.starts_with("--rc")) {
            cmd.arg(flag);
        }
        hide_console(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| format!("No se pudo ejecutar rclone: {e}"))?;
        let stderr = child.stderr.take().ok_or("Sin salida de rclone")?;
        self.previews.lock().unwrap().insert(token.to_string(), child);

        let mut copy = vec![];
        let mut delete = vec![];
        let mut moved = vec![];
        let mut errors: Vec<String> = vec![];
        let (mut copy_bytes, mut delete_bytes, mut move_bytes) = (0i64, 0i64, 0i64);
        let (mut copy_n, mut delete_n, mut move_n) = (0usize, 0usize, 0usize);
        let mut other_lines: Vec<String> = vec![];

        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                if !line.trim().is_empty() {
                    other_lines.push(line);
                }
                continue;
            };
            let level = v.get("level").and_then(Value::as_str).unwrap_or("");
            let object = v.get("object").and_then(Value::as_str).unwrap_or("").to_string();
            let size = v.get("size").and_then(Value::as_i64);
            let item = json!({ "path": object, "size": size });
            match v.get("skipped").and_then(Value::as_str) {
                Some("copy") | Some("server-side copy") => {
                    copy_n += 1;
                    copy_bytes += size.unwrap_or(0);
                    if copy.len() < PREVIEW_LIMIT {
                        copy.push(item);
                    }
                }
                Some("move") | Some("server-side move") => {
                    move_n += 1;
                    move_bytes += size.unwrap_or(0);
                    if moved.len() < PREVIEW_LIMIT {
                        moved.push(item);
                    }
                }
                Some("delete") | Some("remove directory") => {
                    delete_n += 1;
                    delete_bytes += size.unwrap_or(0);
                    if delete.len() < PREVIEW_LIMIT {
                        delete.push(item);
                    }
                }
                Some(_) => {}
                None if level == "error" || level == "critical" => {
                    let msg = v.get("msg").and_then(Value::as_str).unwrap_or("");
                    errors.push(if object.is_empty() { msg.to_string() } else { format!("{object}: {msg}") });
                }
                None => {}
            }
        }

        let child = self.previews.lock().unwrap().remove(token);
        let status = match child {
            Some(mut c) => c.wait().ok(),
            None => return Err("Vista previa cancelada".into()),
        };
        if let Some(st) = status {
            if !st.success() && copy_n + delete_n + move_n == 0 && errors.is_empty() {
                let detail = other_lines.last().cloned().unwrap_or_else(|| format!("rclone terminó con {st}"));
                return Err(detail);
            }
        }
        Ok(json!({
            "copy": copy, "delete": delete, "move": moved,
            "copyCount": copy_n, "deleteCount": delete_n, "moveCount": move_n,
            "copyBytes": copy_bytes, "deleteBytes": delete_bytes, "moveBytes": move_bytes,
            "errors": errors,
            "truncated": copy_n.max(delete_n).max(move_n) > PREVIEW_LIMIT,
        }))
    }

    pub fn cancel_preview(&self, token: &str) {
        if let Some(mut c) = self.previews.lock().unwrap().remove(token) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_paths() {
        let l = |fs: &str, path: &str| Loc { fs: fs.into(), path: path.into() }.full();
        assert_eq!(l("drive:", ""), "drive:");
        assert_eq!(l("drive:", "Fotos/2024"), "drive:Fotos/2024");
        assert_eq!(l("/Users/ana", "Fotos"), "/Users/ana/Fotos");
        assert_eq!(l("/", "tmp"), "/tmp");
        assert_eq!(l("C:\\", "Datos"), "C:\\Datos");
    }

    #[test]
    fn rejects_bad_filters_and_same_paths() {
        let mut t = Task {
            name: "x".into(),
            mode: "sync".into(),
            src: Loc { fs: "a:".into(), path: "".into() },
            dst: Loc { fs: "b:".into(), path: "".into() },
            ..Default::default()
        };
        assert!(t.validate().is_ok());
        t.filters = vec!["*.jpg".into()];
        assert!(t.validate().is_err());
        t.filters = vec!["- *.tmp".into()];
        t.dst = t.src.clone();
        assert!(t.validate().is_err());
    }
}
