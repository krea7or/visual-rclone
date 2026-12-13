//! Saved transfer tasks ("Fotos → Backblaze (sync)") and their dry-run preview.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Mutex;

use crate::conflicts;
use crate::jobs::{Detect, JobRecord, ProcessJob, now_ms};
use crate::scheduler::{self, Schedule};
use crate::sharepoint;
use crate::rclone::{cli_command, random_hex};
use crate::settings::{Settings, read_json, write_json};
use crate::tasklog::{LEVELS, LogTarget, run_level};

const PREVIEW_LIMIT: usize = 5000;

/// Policies for files that already exist in the destination and differ:
/// "overwrite" (rclone's default), "skip" (`--ignore-existing`), "newer"
/// (`--update`: only when the source is more recent) and "ask" (`--ignore-existing`
/// plus a search for conflicts that wait for the user's decision, see conflicts.rs).
pub const ON_EXISTING: [&str; 4] = ["overwrite", "skip", "newer", "ask"];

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

/// Where each run of a task writes its log. Empty `dir` or `file` mean the defaults:
/// the app's log folder and a name made from the source folder and the task type.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskLog {
    pub dir: String,
    pub file: String,
    /// "DEBUG" | "INFO" | "NOTICE" | "ERROR"
    pub level: String,
    /// Seconds between progress blocks in the log while the task runs; 0 = only at the end.
    pub progress_every: u64,
}

impl Default for TaskLog {
    fn default() -> Self {
        Self { dir: String::new(), file: String::new(), level: "INFO".into(), progress_every: 60 }
    }
}

/// The verb used in log file names: "Fotos-sincronizar.log".
fn mode_word(mode: &str) -> &'static str {
    match mode {
        "sync" => "sincronizar",
        "move" => "mover",
        "check" => "comparar",
        _ => "copiar",
    }
}

/// Makes a string safe as a file name on macOS and Windows.
fn safe_file_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    cleaned.trim().trim_matches('.').trim().to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Task {
    pub id: String,
    pub name: String,
    /// "copy" | "sync" | "move" | "check"
    pub mode: String,
    pub src: Loc,
    pub dst: Loc,
    /// rclone filter rules, one per entry: "+ *.jpg", "- .DS_Store", "- **".
    pub filters: Vec<String>,
    pub checksum: bool,
    pub create_empty_dirs: bool,
    /// Copy and move only: what to do with a file that already exists in the
    /// destination and is different. See `ON_EXISTING`; empty means "overwrite".
    pub on_existing: String,
    /// With "ask": "live" tells the user at the first conflict, "end" (or empty) when the run finishes.
    pub ask_when: String,
    /// Compare only: just check that everything in the source is in the destination.
    pub one_way: bool,
    /// Copy, sync and move: copy Office files without checking their size or hash,
    /// for SharePoint, which rewrites them on arrival (see sharepoint.rs). The task
    /// then runs in two passes: the rest with every check, then the Office files.
    pub office_lenient: bool,
    pub log: TaskLog,
    pub schedule: Option<Schedule>,
    pub last_run: Option<LastRun>,
    /// When the scheduler last started it (ms). Also set when a schedule is created,
    /// so a new schedule never fires for a slot that is already in the past.
    pub last_triggered: u64,
    /// Output only: next scheduled start (ms).
    #[serde(skip_deserializing)]
    pub next_run: Option<u64>,
    /// Output only: full path of the log file.
    #[serde(skip_deserializing)]
    pub log_path: Option<String>,
}

impl Task {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("La tarea necesita un nombre.".into());
        }
        if !matches!(self.mode.as_str(), "copy" | "sync" | "move" | "check") {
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
        if !LEVELS.contains(&self.log.level.as_str()) {
            return Err(format!("Nivel de registro desconocido: {}", self.log.level));
        }
        let file = self.log.file.trim();
        if file.contains('/') || file.contains('\\') || (!file.is_empty() && safe_file_name(file).is_empty()) {
            return Err("El nombre del archivo de registro no puede llevar carpetas: elige la carpeta aparte.".into());
        }
        let policy = self.on_existing.trim();
        if !policy.is_empty() && !ON_EXISTING.contains(&policy) {
            return Err(format!("Opción desconocida para archivos existentes: {policy}"));
        }
        // `rclone move --update` deletes the source when the destination is newer.
        if self.mode == "move" && self.existing_policy() == "newer" {
            return Err("Al mover no se puede usar «Solo si el origen es más reciente»: rclone borraría del origen los archivos que no copia. Elige «No sobrescribir»: lo que ya existe se queda en el origen.".into());
        }
        for f in &self.filters {
            let f = f.trim();
            if !f.is_empty() && !(f.starts_with("+ ") || f.starts_with("- ")) {
                return Err(format!("Filtro no válido: «{f}». Cada línea empieza por «+ » (incluir) o «- » (excluir)."));
            }
        }
        Ok(())
    }

    /// The policy for files that already exist in the destination. Only copy and
    /// move have one: sync must leave the destination identical to the source.
    pub fn existing_policy(&self) -> &str {
        match (self.mode.as_str(), self.on_existing.trim()) {
            ("copy" | "move", p) if !p.is_empty() => p,
            _ => "overwrite",
        }
    }

    fn rules(&self) -> Vec<String> {
        self.filters.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect()
    }

    /// Whether the Office files go in a second pass of their own.
    pub fn office_pass(&self) -> bool {
        self.office_lenient && self.mode != "check"
    }

    /// The first pass leaves the Office files out; otherwise these are the user's rules.
    fn first_pass_rules(&self) -> Vec<String> {
        let mut rules = vec![];
        if self.office_pass() {
            rules.push(format!("- {}", sharepoint::office_pattern()));
        }
        rules.extend(self.rules());
        rules
    }

    /// The filter rules of the second pass: every other file out first, so that it
    /// touches nothing the first pass did (not even what the user's rules include),
    /// then the user's rules for the Office files.
    fn office_rules(&self) -> Vec<String> {
        let mut rules = vec![format!("- {}", sharepoint::not_office_pattern())];
        rules.extend(self.rules());
        rules
    }

    /// The second pass, without logging flags: the Office files, compared by date only
    /// and kept whatever their size or hash afterwards.
    fn office_cli_args(&self) -> Vec<String> {
        let mut a = vec![self.mode.clone(), self.src.full(), self.dst.full()];
        for r in self.office_rules() {
            a.extend(["--filter".to_string(), r]);
        }
        // No `--checksum`: SharePoint changes the hash, so it would copy them every time.
        self.policy_args(&mut a);
        if self.mode == "move" {
            a.push("--delete-empty-src-dirs".into());
        }
        a.extend(sharepoint::lenient_flags(false).map(String::from));
        a
    }

    /// The second pass of a real run.
    pub fn office_run_args(&self) -> Vec<String> {
        let mut a = self.office_cli_args();
        a.extend(self.log_args());
        a
    }

    fn policy_args(&self, a: &mut Vec<String>) {
        match self.existing_policy() {
            "skip" | "ask" => a.push("--ignore-existing".into()),
            "newer" => a.push("--update".into()),
            _ => {}
        }
    }

    fn log_args(&self) -> [String; 7] {
        ["--use-json-log", "--log-level", run_level(&self.log.level), "--stats", "1s", "--stats-log-level", "NOTICE"].map(String::from)
    }

    /// Default log file name: source folder + task type, e.g. "Fotos-sincronizar.log".
    pub fn default_log_name(&self) -> String {
        let path = self.src.path.trim_matches('/');
        let folder = if path.is_empty() {
            let fs = self.src.fs.trim_end_matches([':', '/', '\\']);
            fs.rsplit(['/', '\\']).next().unwrap_or("").to_string()
        } else {
            path.rsplit('/').next().unwrap_or("").to_string()
        };
        let folder = safe_file_name(&folder);
        let folder = if folder.is_empty() { "disco".to_string() } else { folder };
        format!("{folder}-{}.log", mode_word(&self.mode))
    }

    pub fn log_path(&self, default_dir: &Path) -> PathBuf {
        let dir = self.log.dir.trim();
        let dir = if dir.is_empty() { default_dir.to_path_buf() } else { PathBuf::from(dir) };
        let file = safe_file_name(self.log.file.trim());
        dir.join(if file.is_empty() { self.default_log_name() } else { file })
    }

    pub fn log_target(&self, default_dir: &Path) -> LogTarget {
        LogTarget { path: self.log_path(default_dir), level: self.log.level.clone(), progress_every: self.log.progress_every }
    }

    /// Arguments for a real run: the command plus JSON logs and progress once a second
    /// (what `--progress` shows, in a form the app can read). Comparisons also list
    /// every file on stdout so the app can show the result.
    pub fn run_args(&self) -> Vec<String> {
        let mut a = self.cli_args();
        if self.mode == "check" {
            a.extend(["--combined", "-"].map(String::from));
        }
        a.extend(self.log_args());
        a
    }

    /// The background rclone process that runs this task and writes its log.
    pub fn process_job(&self, origin: &str, default_log_dir: &Path) -> ProcessJob {
        ProcessJob {
            label: self.name.clone(),
            kind: self.mode.clone(),
            origin: origin.into(),
            task_id: Some(self.id.clone()),
            src: Some(self.src.full()),
            dst: Some(self.dst.full()),
            args: self.run_args(),
            log: Some(self.log_target(default_log_dir)),
            compare: (self.mode == "check").then_some(self.one_way),
            detect: self.detect(),
            parent_uid: None,
            cleanup: None,
            fix: None,
            office: self.office_pass().then(|| self.clone()),
        }
    }

    /// A copy or move from the explorer that asks about existing files: it runs as
    /// its own process, like a task, so that its conflicts can be found. No log file.
    pub fn explorer_transfer(kind: &str, src: &str, dst: &str, label: &str, ask_when: &str) -> Result<ProcessJob, String> {
        let t = Task {
            name: label.to_string(),
            mode: kind.to_string(),
            src: Loc { fs: src.to_string(), path: String::new() },
            dst: Loc { fs: dst.to_string(), path: String::new() },
            create_empty_dirs: true,
            on_existing: "ask".into(),
            ask_when: ask_when.to_string(),
            ..Default::default()
        };
        if !matches!(kind, "copy" | "move") {
            return Err(format!("Operación desconocida: {kind}"));
        }
        t.validate()?;
        let mut job = t.process_job("explorer", Path::new(""));
        job.log = None;
        Ok(job)
    }

    /// With "ask", the dry run that finds conflicts while the task copies the rest.
    /// Office files of a second pass are left out: SharePoint changes every one of them,
    /// so they would always look different. The ones that exist are kept.
    pub fn detect(&self) -> Option<Detect> {
        (self.existing_policy() == "ask").then(|| Detect {
            args: conflicts::detect_args(&self.src.full(), &self.dst.full(), &self.first_pass_rules(), self.checksum),
            ask_when: if self.ask_when == "live" { "live".into() } else { "end".into() },
        })
    }

    /// The rclone command for this task, without logging flags.
    pub fn cli_args(&self) -> Vec<String> {
        let mut a = vec![self.mode.clone(), self.src.full(), self.dst.full()];
        for r in self.first_pass_rules() {
            a.push("--filter".into());
            a.push(r);
        }
        if self.mode == "check" {
            if self.one_way {
                a.push("--one-way".into());
            }
            return a;
        }
        if self.checksum {
            a.push("--checksum".into());
        }
        self.policy_args(&mut a);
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

    /// Tasks with `next_run` and `log_path` filled in, for the UI.
    pub fn all_with_next_run(&self, default_log_dir: &Path) -> Vec<Task> {
        let now = chrono::Local::now();
        let mut list = self.all();
        for t in &mut list {
            t.next_run = t.schedule.as_ref().and_then(|s| scheduler::next_run(s, now, t.last_triggered));
            t.log_path = Some(t.log_path(default_log_dir).display().to_string());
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
        task.log_path = None;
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
        if task.mode == "check" {
            return Err("Una comparación no cambia nada, así que no necesita vista previa.".into());
        }
        // With a second pass for the Office files, both dry runs: a file can show up in both.
        let mut passes = vec![task.cli_args()];
        if task.office_pass() {
            passes.push(task.office_cli_args());
        }
        let mut copy = vec![];
        let mut delete = vec![];
        let mut moved = vec![];
        let mut errors: Vec<String> = vec![];
        let (mut copy_bytes, mut delete_bytes, mut move_bytes) = (0i64, 0i64, 0i64);
        let (mut copy_n, mut delete_n, mut move_n) = (0usize, 0usize, 0usize);
        let mut seen: std::collections::HashSet<(&'static str, String)> = std::collections::HashSet::new();

        for mut args in passes {
            args.extend(["--dry-run", "--use-json-log", "--log-level", "NOTICE", "--stats", "0"].map(String::from));
            let mut cmd = cli_command(binary, settings, &args);
            cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());

            let mut child = cmd.spawn().map_err(|e| format!("No se pudo ejecutar rclone: {e}"))?;
            let stderr = child.stderr.take().ok_or("Sin salida de rclone")?;
            self.previews.lock().unwrap().insert(token.to_string(), child);
            let (before_copy, before_delete, before_move) = (copy_n, delete_n, move_n);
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
                let kind = match v.get("skipped").and_then(Value::as_str) {
                    Some("copy") | Some("server-side copy") => "copy",
                    Some("move") | Some("server-side move") => "move",
                    Some("delete") | Some("remove directory") => "delete",
                    Some(_) => continue,
                    None if level == "error" || level == "critical" => {
                        let msg = v.get("msg").and_then(Value::as_str).unwrap_or("");
                        let e = if object.is_empty() { msg.to_string() } else { format!("{object}: {msg}") };
                        if !errors.contains(&e) {
                            errors.push(e);
                        }
                        continue;
                    }
                    None => continue,
                };
                if !seen.insert((kind, object)) {
                    continue;
                }
                let (n, bytes, list) = match kind {
                    "copy" => (&mut copy_n, &mut copy_bytes, &mut copy),
                    "move" => (&mut move_n, &mut move_bytes, &mut moved),
                    _ => (&mut delete_n, &mut delete_bytes, &mut delete),
                };
                *n += 1;
                *bytes += size.unwrap_or(0);
                if list.len() < PREVIEW_LIMIT {
                    list.push(item);
                }
            }

            let child = self.previews.lock().unwrap().remove(token);
            let status = match child {
                Some(mut c) => c.wait().ok(),
                None => return Err("Vista previa cancelada".into()),
            };
            if let Some(st) = status
                && !st.success()
                && (copy_n, delete_n, move_n) == (before_copy, before_delete, before_move)
                && errors.is_empty()
            {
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

    /// With `office_lenient`, the first pass leaves the Office files out and the second
    /// copies only them, by date, keeping them whatever their size or hash afterwards.
    #[test]
    fn office_files_in_a_second_pass() {
        let mut t = task("sync", "/Users/ana", "Docs");
        t.filters = vec!["- tmp/**".into()];
        t.checksum = true;
        t.create_empty_dirs = true;
        assert!(!t.office_pass());
        assert_eq!(t.cli_args()[3..5], ["--filter", "- tmp/**"]);
        t.office_lenient = true;
        let office = format!("- {}", sharepoint::office_pattern());
        assert_eq!(t.cli_args()[3..7], ["--filter", office.as_str(), "--filter", "- tmp/**"]);
        let a = t.office_run_args();
        let not_office = format!("- {}", sharepoint::not_office_pattern());
        assert_eq!(a[..7], ["sync", "/Users/ana/Docs", "b:", "--filter", not_office.as_str(), "--filter", "- tmp/**"]);
        assert!(a.contains(&"--ignore-size".into()) && a.contains(&"--ignore-checksum".into()));
        assert!(!a.contains(&"--checksum".into()) && !a.contains(&"--create-empty-src-dirs".into()));
        assert!(t.process_job("task", Path::new("/l")).office.is_some());
        // Asking about existing files leaves the Office files out of the search.
        t.mode = "copy".into();
        t.on_existing = "ask".into();
        assert_eq!(t.detect().unwrap().args[3..5], ["--filter", office.as_str()]);
        assert!(a.iter().all(|x| x != "--ignore-existing"));
        assert!(t.office_run_args().contains(&"--ignore-existing".into()));
        // A comparison has no second pass.
        t.mode = "check".into();
        assert!(!t.office_pass() && t.process_job("task", Path::new("/l")).office.is_none());
    }

    #[test]
    fn full_paths() {
        let l = |fs: &str, path: &str| Loc { fs: fs.into(), path: path.into() }.full();
        assert_eq!(l("drive:", ""), "drive:");
        assert_eq!(l("drive:", "Fotos/2024"), "drive:Fotos/2024");
        assert_eq!(l("/Users/ana", "Fotos"), "/Users/ana/Fotos");
        assert_eq!(l("/", "tmp"), "/tmp");
        assert_eq!(l("C:\\", "Datos"), "C:\\Datos");
    }

    fn task(mode: &str, fs: &str, path: &str) -> Task {
        Task {
            name: "x".into(),
            mode: mode.into(),
            src: Loc { fs: fs.into(), path: path.into() },
            dst: Loc { fs: "b:".into(), path: "".into() },
            ..Default::default()
        }
    }

    #[test]
    fn default_log_names() {
        assert_eq!(task("sync", "/Users/ana", "Fotos/2024").default_log_name(), "2024-sincronizar.log");
        assert_eq!(task("copy", "/Users/ana", "").default_log_name(), "ana-copiar.log");
        assert_eq!(task("check", "R2:", "").default_log_name(), "R2-comparar.log");
        assert_eq!(task("move", "/", "").default_log_name(), "disco-mover.log");
        assert_eq!(task("move", "C:\\", "").default_log_name(), "C-mover.log");
        assert_eq!(task("copy", "drive:", "a:b*c").default_log_name(), "a_b_c-copiar.log");
    }

    #[test]
    fn log_path_uses_defaults_only_when_empty() {
        let mut t = task("sync", "/Users/ana", "Fotos");
        let def = Path::new("/logs");
        assert_eq!(t.log_path(def), Path::new("/logs/Fotos-sincronizar.log"));
        t.log = TaskLog { dir: "/tmp/x".into(), file: "mio.log".into(), level: "DEBUG".into(), progress_every: 10 };
        assert_eq!(t.log_path(def), Path::new("/tmp/x/mio.log"));
        assert!(t.validate().is_ok());
        t.log.file = "sub/mio.log".into();
        assert!(t.validate().is_err());
        t.log.file = "mio.log".into();
        t.log.level = "LOUD".into();
        assert!(t.validate().is_err());
    }

    #[test]
    fn check_args() {
        let mut t = task("check", "/Users/ana", "Fotos");
        t.checksum = true;
        t.create_empty_dirs = true;
        assert_eq!(t.cli_args(), ["check", "/Users/ana/Fotos", "b:"]);
        t.one_way = true;
        assert_eq!(t.cli_args(), ["check", "/Users/ana/Fotos", "b:", "--one-way"]);
        t.log.level = "ERROR".into();
        let a = t.run_args();
        assert_eq!(&a[4..6], ["--combined", "-"]);
        let i = a.iter().position(|x| x == "--log-level").unwrap();
        assert_eq!(a[i + 1], "INFO");
    }

    #[test]
    fn existing_file_policies() {
        let mut t = task("copy", "/Users/ana", "Fotos");
        assert_eq!(t.cli_args(), ["copy", "/Users/ana/Fotos", "b:"]);
        t.on_existing = "skip".into();
        assert_eq!(t.cli_args(), ["copy", "/Users/ana/Fotos", "b:", "--ignore-existing"]);
        t.on_existing = "newer".into();
        assert_eq!(t.cli_args(), ["copy", "/Users/ana/Fotos", "b:", "--update"]);
        assert!(t.validate().is_ok());
        // Sync ignores the policy: it must leave the destination identical.
        t.mode = "sync".into();
        assert_eq!(t.cli_args(), ["sync", "/Users/ana/Fotos", "b:"]);
        // Move with --update would delete sources it didn't copy.
        t.mode = "move".into();
        assert!(t.validate().is_err());
        t.on_existing = "skip".into();
        assert!(t.validate().is_ok());
        assert_eq!(t.cli_args(), ["move", "/Users/ana/Fotos", "b:", "--ignore-existing", "--delete-empty-src-dirs"]);
        assert!(t.detect().is_none());
        t.on_existing = "ask".into();
        t.filters = vec!["- *.tmp".into()];
        assert_eq!(t.cli_args(), ["move", "/Users/ana/Fotos", "b:", "--filter", "- *.tmp", "--ignore-existing", "--delete-empty-src-dirs"]);
        let d = t.detect().unwrap();
        assert_eq!(&d.args[..5], ["copy", "/Users/ana/Fotos", "b:", "--filter", "- *.tmp"]);
        assert_eq!(d.ask_when, "end");
        t.on_existing = "whatever".into();
        assert!(t.validate().is_err());
    }

    #[test]
    fn explorer_transfers_ask_without_a_log() {
        let j = Task::explorer_transfer("move", "/Users/ana/Fotos", "drive:Fotos", "Mover Fotos", "live").unwrap();
        assert_eq!(j.args[..5], ["move", "/Users/ana/Fotos", "drive:Fotos", "--ignore-existing", "--create-empty-src-dirs"]);
        assert!(j.log.is_none());
        assert_eq!(j.origin, "explorer");
        assert_eq!(j.detect.unwrap().ask_when, "live");
        assert!(Task::explorer_transfer("sync", "/a", "/b", "x", "end").is_err());
        assert!(Task::explorer_transfer("copy", "/a", "/a", "x", "end").is_err());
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
