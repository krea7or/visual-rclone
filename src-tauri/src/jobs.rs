//! Registry of the rclone jobs started by the app (explorer, tasks, scheduler).
//! Explorer operations are async rc jobs in the shared `rclone rcd`: rclone numbers
//! them, so we keep our own list with labels, and a background monitor refreshes
//! progress and final results. Tasks run as their own `rclone` process instead, so
//! each one can write its own log; a thread per process reads its progress.
//! A copy or move that asks before overwriting also runs a second process that
//! looks for conflicts while it copies (see conflicts.rs). Every copy or move keeps
//! the files that failed, to retry or verify them later (see issues.rs): a process
//! from its log, an rcd job from `core/transferred` while the monitor polls it.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::compare;
use crate::conflicts::{self, ConflictInfo, ConflictSet, Conflicts, Detector};
use crate::issues::{self, Collector, FixOf, IssueInfo, IssueSet, Issues, RunEnd};
use crate::rclone::{Daemon, app_log, cli_command, random_hex};
use crate::settings::{Settings, read_json, write_json};
use crate::sharepoint;
use crate::tasklog::{LogTarget, LogWriter};
use crate::tasks::{Loc, Task};

const MAX_HISTORY: usize = 200;
/// Compare results kept in memory (they can hold thousands of paths, so they are not persisted).
const MAX_RESULTS: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct JobRecord {
    /// Our own id (rclone job ids restart at 1 with every rcd).
    pub uid: String,
    pub jobid: u64,
    pub label: String,
    pub kind: String,
    pub origin: String,
    pub task_id: Option<String>,
    pub src: Option<String>,
    pub dst: Option<String>,
    pub dry_run: bool,
    /// Runs as its own rclone process (tasks) rather than as a job of the rcd.
    pub process: bool,
    /// Log file written by this run, if any.
    pub log_path: Option<String>,
    /// A compare result can be fetched with `result` (only until the app quits).
    pub has_result: bool,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub finished: bool,
    pub success: bool,
    pub error: String,
    /// Latest `core/stats` for this job's group.
    pub stats: Option<Value>,
    /// Files that already existed in the destination and wait for a decision.
    /// Output only: filled from `Conflicts` whenever the list is read.
    #[serde(skip_deserializing)]
    pub conflicts: Option<ConflictInfo>,
    /// Files that failed in this run. Output only: filled from `Issues`.
    #[serde(skip_deserializing)]
    pub issues: Option<IssueInfo>,
    /// For a run that applies conflict decisions, or retries or verifies files with
    /// errors: the run they came from.
    pub parent_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct JobsSummary {
    pub running: usize,
    pub speed: f64,
    pub bytes: f64,
    pub total_bytes: f64,
    pub eta: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartJob {
    pub label: String,
    pub kind: String,
    pub method: String,
    pub params: Value,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub src: Option<String>,
    #[serde(default)]
    pub dst: Option<String>,
}

/// A task run as a separate `rclone` process.
#[derive(Debug, Clone)]
pub struct ProcessJob {
    pub label: String,
    pub kind: String,
    pub origin: String,
    pub task_id: Option<String>,
    pub src: Option<String>,
    pub dst: Option<String>,
    /// rclone arguments, which must include `--use-json-log` and `--stats`.
    pub args: Vec<String>,
    pub log: Option<LogTarget>,
    /// Set for comparisons (`rclone check --combined -`): whether it is one-way.
    pub compare: Option<bool>,
    /// Look for conflicts alongside the run (policy "ask").
    pub detect: Option<Detect>,
    pub parent_uid: Option<String>,
    /// A temporary file to delete when the run ends.
    pub cleanup: Option<PathBuf>,
    /// Retries or verifies files with errors of another run, where its result goes.
    pub fix: Option<FixOf>,
    /// The task copies its Office files in a second pass, without checking their
    /// size or hash, once this run ends (see `Task::office_pass`).
    pub office: Option<Task>,
}

/// The progress of a second pass, added to what the first one did.
fn add_stats(before: &Value, now: &Value) -> Value {
    let mut out = now.clone();
    let (Some(b), Some(o)) = (before.as_object(), out.as_object_mut()) else { return out };
    for (k, bv) in b {
        // What is happening now, not totals.
        if matches!(k.as_str(), "speed" | "eta" | "transferring" | "checking") {
            continue;
        }
        let sum = match (bv, o.get(k)) {
            (Value::Number(x), Some(Value::Number(y))) => match (x.as_u64(), y.as_u64()) {
                (Some(x), Some(y)) => json!(x + y),
                _ => json!(x.as_f64().unwrap_or(0.0) + y.as_f64().unwrap_or(0.0)),
            },
            (Value::Bool(x), Some(Value::Bool(y))) => json!(*x || *y),
            (_, Some(Value::String(y))) if !y.is_empty() => continue,
            (bv, _) => bv.clone(),
        };
        o.insert(k.clone(), sum);
    }
    out
}

/// The dry run that finds conflicts, and when to tell the user about them.
#[derive(Debug, Clone)]
pub struct Detect {
    pub args: Vec<String>,
    pub ask_when: String,
}

/// How the conflict search of a run ended.
enum Detection {
    Done,
    Failed(String),
    Stopped,
}

/// A copy or move of the explorer in the rcd, whose files with errors are kept.
struct RcWatch {
    base: IssueSet,
    /// Taken off the names rclone reports: a single file is named from its remote's root.
    prefix: String,
    collector: Collector,
}

impl RcWatch {
    /// What to watch for an rc job, if it copies or moves. The set's folders are the
    /// ones a retry copies between: the item's own for a folder, its parent's for a file.
    fn of(method: &str, params: &Value, base: IssueSet) -> Option<Self> {
        let p = |k: &str| params.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let full = |fs: String, path: &str| Loc { fs, path: path.into() }.full();
        let parent = |path: &str| path.trim_matches('/').rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
        let (src, dst, key_src, key_dst, prefix) = match method {
            "sync/copy" | "sync/move" => (p("srcFs"), p("dstFs"), p("srcFs"), p("dstFs"), String::new()),
            "operations/copyfile" | "operations/movefile" => {
                let (src_dir, dst_dir) = (parent(&p("srcRemote")), parent(&p("dstRemote")));
                (
                    full(p("srcFs"), &src_dir),
                    full(p("dstFs"), &dst_dir),
                    full(p("srcFs"), &p("srcRemote")),
                    full(p("dstFs"), &p("dstRemote")),
                    if src_dir.is_empty() { String::new() } else { format!("{src_dir}/") },
                )
            }
            _ => return None,
        };
        if src.is_empty() || dst.is_empty() || !matches!(base.kind.as_str(), "copy" | "move") {
            return None;
        }
        let key = format!("{}|{key_src}|{key_dst}", base.kind);
        Some(Self { base: IssueSet { key, src, dst, ..base }, prefix, collector: Collector::default() })
    }

    /// Reads a `core/transferred` answer.
    fn feed(&mut self, transferred: &Value) {
        let Some(list) = transferred.get("transferred").and_then(Value::as_array) else { return };
        for t in list {
            let s = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or("");
            let name = s("name");
            let path = name.strip_prefix(self.prefix.as_str()).unwrap_or(name);
            if !path.is_empty() {
                self.collector.transferred(path, s("error"), t.get("checked").and_then(Value::as_bool).unwrap_or(false));
            }
        }
    }

    /// The set of a finished job. `errors` is what rclone counted, to tell about files
    /// it no longer lists (it keeps only the latest transfers).
    fn finish(self, success: bool, error: &str, errors: usize) -> (IssueSet, bool) {
        // job/stop cancels the transfers under way: those did not fail.
        let stopped = error.contains("context canceled");
        let mut set = self.collector.into_set(self.base, success);
        if stopped {
            set.items.retain(|i| !i.message.contains("context canceled"));
        } else if !success && !error.is_empty() && !set.items.iter().any(|i| i.message == error) {
            set.general.push(error.to_string());
        }
        if !stopped {
            set.more += errors.saturating_sub(set.items.len() + set.more + set.general.len());
        }
        (set, stopped)
    }
}

/// Key of a run's conflict search in `procs`.
fn detect_key(uid: &str) -> String {
    format!("{uid}#conflicts")
}

pub struct Jobs {
    list: Arc<Mutex<Vec<JobRecord>>>,
    file: PathBuf,
    /// Running task processes by job uid.
    procs: Arc<Mutex<HashMap<String, Child>>>,
    /// Process jobs that ended since the last `poll`.
    ended: Arc<Mutex<Vec<JobRecord>>>,
    /// Latest compare results by job uid, newest last.
    results: Arc<Mutex<VecDeque<(String, Value)>>>,
    pub conflicts: Arc<Conflicts>,
    pub issues: Arc<Issues>,
    /// Running rcd jobs whose files with errors are kept, by job uid.
    watches: Mutex<HashMap<String, RcWatch>>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Jobs {
    pub fn load(file: PathBuf) -> Self {
        let mut list: Vec<JobRecord> = read_json(&file);
        // Anything still "running" from a previous session died with that rclone.
        for j in list.iter_mut().filter(|j| !j.finished) {
            j.finished = true;
            j.success = false;
            j.error = "La app se cerró antes de que terminara".into();
        }
        // Results lived in memory and are gone.
        for j in list.iter_mut() {
            j.has_result = false;
        }
        let conflicts = Conflicts::load(file.with_file_name("conflicts.json"));
        conflicts.retain(|uid| list.iter().any(|j| j.uid == uid));
        let issues = Issues::load(file.with_file_name("issues.json"));
        issues.retain(|uid| list.iter().any(|j| j.uid == uid));
        Self {
            conflicts: Arc::new(conflicts),
            issues: Arc::new(issues),
            list: Arc::new(Mutex::new(list)),
            file,
            procs: Arc::new(Mutex::new(HashMap::new())),
            ended: Arc::new(Mutex::new(Vec::new())),
            results: Arc::new(Mutex::new(VecDeque::new())),
            watches: Mutex::new(HashMap::new()),
        }
    }

    fn persist(&self, list: &[JobRecord]) {
        let finished: Vec<&JobRecord> = list.iter().filter(|j| j.finished).collect();
        let _ = write_json(&self.file, &finished);
        self.conflicts.retain(|uid| list.iter().any(|j| j.uid == uid));
        self.issues.retain(|uid| list.iter().any(|j| j.uid == uid));
    }

    fn with_conflicts(&self, mut rec: JobRecord) -> JobRecord {
        rec.conflicts = self.conflicts.info(&rec.uid);
        rec.issues = self.issues.info(&rec.uid);
        rec
    }

    pub fn start(&self, daemon: &Daemon, req: StartJob) -> Result<JobRecord, String> {
        let mut params = req.params.clone();
        let obj = params.as_object_mut().ok_or("params debe ser un objeto")?;
        obj.insert("_async".into(), json!(true));
        let dry_run = obj
            .get("_config")
            .and_then(|c| c.get("DryRun"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let res = daemon.call(&req.method, params)?;
        let jobid = res.get("jobid").and_then(Value::as_u64).ok_or("rclone no devolvió un jobid")?;
        let rec = JobRecord {
            uid: random_hex(8),
            jobid,
            label: req.label,
            kind: req.kind,
            origin: req.origin.unwrap_or_else(|| "explorer".into()),
            task_id: req.task_id,
            src: req.src,
            dst: req.dst,
            dry_run,
            started_at: now_ms(),
            ..Default::default()
        };
        app_log(&daemon.logs, "APP", format!("Trabajo iniciado: {} (job/{jobid})", rec.label));
        let base = IssueSet {
            uid: rec.uid.clone(),
            label: rec.label.clone(),
            kind: rec.kind.clone(),
            origin: rec.origin.clone(),
            ..Default::default()
        };
        if let Some(mut w) = RcWatch::of(&req.method, &req.params, base).filter(|_| !dry_run) {
            w.base.sharepoint = sharepoint::involved(&sharepoint::remotes(daemon, "", &Settings::default()), &w.base.src, &w.base.dst);
            self.watches.lock().unwrap().insert(rec.uid.clone(), w);
        }
        let mut list = self.list.lock().unwrap();
        list.insert(0, rec.clone());
        list.truncate(MAX_HISTORY);
        Ok(rec)
    }

    /// Starts a task as its own rclone process. Progress comes from the JSON stats
    /// lines on stderr; everything else goes to the task's log file.
    pub fn start_process(&self, daemon: &Daemon, binary: &str, settings: &Settings, req: ProcessJob) -> Result<JobRecord, String> {
        let on_sharepoint = match (&req.src, &req.dst) {
            (Some(src), Some(dst)) => sharepoint::involved(&sharepoint::remotes(daemon, binary, settings), src, dst),
            _ => false,
        };
        let mut log = LogWriter::open(req.log.as_ref(), &format!("{} ({})", req.label, req.kind))?;
        let mut cmd = cli_command(binary, settings, &req.args);
        let compare_one_way = req.compare;
        cmd.stdin(Stdio::null())
            .stdout(if compare_one_way.is_some() { Stdio::piped() } else { Stdio::null() })
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("No se pudo ejecutar rclone: {e}"))?;
        let stderr = child.stderr.take().ok_or("Sin salida de rclone")?;
        let stdout = child.stdout.take();
        let rec = JobRecord {
            uid: random_hex(8),
            label: req.label,
            kind: req.kind,
            origin: req.origin,
            task_id: req.task_id,
            src: req.src,
            dst: req.dst,
            process: true,
            log_path: req.log.as_ref().map(|l| l.path.display().to_string()),
            parent_uid: req.parent_uid.clone(),
            started_at: now_ms(),
            ..Default::default()
        };
        // The conflict search starts with the run; if it can't, the run doesn't either.
        let detector = match &req.detect {
            Some(d) => {
                let mut dcmd = cli_command(binary, settings, &d.args);
                dcmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
                match dcmd.spawn() {
                    Ok(mut dchild) => {
                        let derr = dchild.stderr.take();
                        self.conflicts.begin(ConflictSet {
                            uid: rec.uid.clone(),
                            label: rec.label.clone(),
                            kind: rec.kind.clone(),
                            origin: rec.origin.clone(),
                            src: rec.src.clone().unwrap_or_default(),
                            dst: rec.dst.clone().unwrap_or_default(),
                            log_path: rec.log_path.clone(),
                            ask_when: d.ask_when.clone(),
                            detecting: true,
                            ..Default::default()
                        });
                        self.procs.lock().unwrap().insert(detect_key(&rec.uid), dchild);
                        derr
                    }
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!("No se pudo ejecutar rclone para buscar conflictos: {e}"));
                    }
                }
            }
            None => None,
        };
        app_log(&daemon.logs, "APP", format!("Tarea iniciada: {}", rec.label));
        {
            let mut list = self.list.lock().unwrap();
            list.insert(0, rec.clone());
            list.truncate(MAX_HISTORY);
        }
        self.procs.lock().unwrap().insert(rec.uid.clone(), child);

        let (list, procs, ended, results, uid) =
            (self.list.clone(), self.procs.clone(), self.ended.clone(), self.results.clone(), rec.uid.clone());
        let conflicts = self.conflicts.clone();
        let issue_sets = self.issues.clone();
        let cleanup = req.cleanup.clone();
        let fix = req.fix.clone();
        let mut office = req.office.clone();
        let (binary, settings) = (binary.to_string(), settings.clone());
        // Office files that SharePoint rewrote are listed apart, except when verifying some files.
        let compare_sharepoint = on_sharepoint && fix.is_none();
        // Where this run's files with errors go, and which earlier runs it replaces.
        let base = IssueSet {
            uid: rec.uid.clone(),
            key: match &rec.task_id {
                Some(t) => format!("task:{t}"),
                None => format!("{}|{}|{}", rec.kind, rec.src.as_deref().unwrap_or(""), rec.dst.as_deref().unwrap_or("")),
            },
            label: rec.label.clone(),
            kind: rec.kind.clone(),
            origin: rec.origin.clone(),
            src: rec.src.clone().unwrap_or_default(),
            dst: rec.dst.clone().unwrap_or_default(),
            log_path: rec.log_path.clone(),
            sharepoint: on_sharepoint,
            ..Default::default()
        };
        // A run that applies conflict decisions only touches a few files: it replaces nothing.
        let complete_run = req.parent_uid.is_none();
        std::thread::spawn(move || {
            // Conflicts are found while the run copies everything else.
            let detection = detector.map(|derr| {
                let (procs, conflicts, uid) = (procs.clone(), conflicts.clone(), uid.clone());
                std::thread::spawn(move || {
                    let mut d = Detector::default();
                    let mut last_error: Option<String> = None;
                    for line in BufReader::new(derr).lines().map_while(Result::ok) {
                        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                        if let Some(c) = d.line(&v) {
                            conflicts.add(&uid, c);
                        } else if matches!(v.get("level").and_then(Value::as_str), Some("error" | "critical")) {
                            last_error = v.get("msg").and_then(Value::as_str).map(String::from);
                        }
                    }
                    let outcome = match procs.lock().unwrap().remove(&detect_key(&uid)).map(|mut c| c.wait()) {
                        None => Detection::Stopped,
                        Some(Ok(st)) if st.success() => Detection::Done,
                        Some(Ok(st)) => Detection::Failed(last_error.unwrap_or_else(|| format!("rclone terminó con {st}"))),
                        Some(Err(e)) => Detection::Failed(e.to_string()),
                    };
                    conflicts.end(
                        &uid,
                        match &outcome {
                            Detection::Done => None,
                            Detection::Failed(e) => Some(format!("No se pudieron buscar todos los conflictos: {e}")),
                            Detection::Stopped => Some("Se detuvo antes de terminar de buscar conflictos.".into()),
                        },
                    );
                    outcome
                })
            });
            // A comparison lists every file on stdout; read it alongside stderr so neither pipe fills up.
            let combined_reader = stdout.map(|out| {
                std::thread::spawn(move || {
                    let mut c = compare::Combined::new(compare_sharepoint);
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        c.add_line(&line);
                    }
                    c
                })
            });
            let mut check_log = compare::Log::default();
            let mut collector = if fix.is_some() { Collector::tracking_done() } else { Collector::default() };
            let mut summary: Option<String> = None;
            let mut last_error: Option<String> = None;
            let mut last_plain: Option<String> = None;
            // How the run ended: None if it was stopped.
            let mut status: Option<std::io::Result<std::process::ExitStatus>> = None;
            // The first pass, when the Office files go in a second one.
            let mut first: Option<(std::process::ExitStatus, Option<Value>)> = None;
            let mut stderr = Some(stderr);
            while let Some(err) = stderr.take() {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let v = serde_json::from_str::<Value>(&line).ok();
                log.line(&line, v.as_ref());
                if compare_one_way.is_some() {
                    check_log.add_line(&line, v.as_ref());
                }
                let Some(v) = v else {
                    if !line.trim().is_empty() {
                        last_plain = Some(line);
                    }
                    continue;
                };
                if let Some(stats) = v.get("stats") {
                    if let Some(rec) = list.lock().unwrap().iter_mut().find(|j| j.uid == uid) {
                        rec.stats = Some(match first.as_ref().and_then(|f| f.1.as_ref()) {
                            Some(before) => add_stats(before, stats),
                            None => stats.clone(),
                        });
                    }
                    continue;
                }
                if compare_one_way.is_none() {
                    collector.line(&v);
                }
                let msg = v.get("msg").and_then(Value::as_str).unwrap_or("").to_string();
                let level = v.get("level").and_then(Value::as_str).unwrap_or("");
                if msg.starts_with("Failed to") {
                    summary = Some(msg);
                } else if level == "error" || level == "critical" {
                    let object = v.get("object").and_then(Value::as_str).unwrap_or("");
                    last_error = Some(if object.is_empty() { msg } else { format!("{object}: {msg}") });
                }
            }
            let Some(task) = office.take() else {
                // Stopped from the app: `stop` already took the child out of the map.
                let last = procs.lock().unwrap().remove(&uid).map(|mut c| c.wait());
                status = match (&first, last) {
                    // A first pass that failed says more than a second one that went well.
                    (Some((st, ..)), Some(Ok(_))) if !st.success() => Some(Ok(*st)),
                    (_, last) => last,
                };
                break;
            };
            // The first pass's progress is complete: the second one adds to it.
            let before = list.lock().unwrap().iter().find(|j| j.uid == uid).and_then(|j| j.stats.clone());
            // The Office files next, under the same lock as `stop`, so that a stop
            // between the two passes is not missed.
            let mut running = procs.lock().unwrap();
            let Some(st) = running.get_mut(&uid).map(Child::wait) else { break };
            let st = match st {
                Ok(st) => st,
                Err(e) => {
                    running.remove(&uid);
                    status = Some(Err(e));
                    break;
                }
            };
            let mut cmd = cli_command(&binary, &settings, &task.office_run_args());
            cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
            match cmd.spawn() {
                Ok(mut second) => {
                    log.note("Segunda pasada: los archivos de Office, sin comprobar el tamaño ni el hash (SharePoint los modifica al recibirlos).");
                    stderr = second.stderr.take();
                    running.insert(uid.clone(), second);
                    first = Some((st, before));
                }
                Err(e) => {
                    running.remove(&uid);
                    summary = Some(format!("No se pudieron copiar los archivos de Office: {e}"));
                    status = Some(Err(std::io::Error::other(summary.clone().unwrap_or_default())));
                }
            }
            }
            let combined = combined_reader.and_then(|h| h.join().ok());
            // The run ends when the conflict search does too.
            match detection.and_then(|h| h.join().ok()) {
                Some(Detection::Stopped) => status = None,
                Some(Detection::Failed(e)) if status.as_ref().is_some_and(|s| s.as_ref().is_ok_and(|st| st.success())) => {
                    summary = Some(format!("No se pudieron buscar los conflictos: {e}"));
                    status = Some(Err(std::io::Error::other(summary.clone().unwrap_or_default())));
                }
                _ => {}
            }
            if let Some(f) = &cleanup {
                let _ = std::fs::remove_file(f);
            }
            let mut result: Option<Value> = None;
            let stopped = status.is_none();
            let (success, error) = match (status, compare_one_way, &combined) {
                (None, ..) => (false, "Detenido".to_string()),
                (Some(Ok(st)), Some(one_way), Some(c)) => match compare::finish(c, &check_log, one_way, st.success()) {
                    Ok((ok, problem, r)) => {
                        result = Some(r);
                        (ok, problem)
                    }
                    Err(detail) => (false, summary.or(last_error).unwrap_or(detail)),
                },
                (Some(Ok(st)), ..) if st.success() => (true, String::new()),
                (Some(Ok(st)), ..) => (false, summary.or(last_error).or(last_plain).unwrap_or_else(|| format!("rclone terminó con {st}"))),
                (Some(Err(e)), ..) => (false, e.to_string()),
            };
            let rewritten = combined.as_ref().map_or(0, compare::Combined::rewritten_count);
            let mut outcome = match (&result, success) {
                (Some(_), true) if rewritten > 0 => format!("Todo coincide ({rewritten} archivos de Office modificados por SharePoint)"),
                (Some(_), true) => "Todo coincide".to_string(),
                (Some(_), false) => format!("Diferencias: {error}"),
                (None, true) => "Terminado correctamente".to_string(),
                (None, false) => format!("Error: {error}"),
            };
            if let Some(c) = conflicts.get(&uid).filter(|c| !c.items.is_empty()) {
                for item in &c.items {
                    let reason = if item.reason.is_empty() { "distinto" } else { &item.reason };
                    log.note(&format!("Conflicto, ya existe en el destino: {} ({reason})", item.path));
                }
                outcome.push_str(&format!(". {} en conflicto, esperando una decisión", c.items.len()));
            }
            let end = RunEnd { stopped, ok: success, error: error.clone() };
            match &fix {
                Some(f) => {
                    let results = if f.action == "verify" {
                        issues::verify_results(f, combined.as_ref(), &check_log, &end)
                    } else {
                        issues::retry_results(f, &collector, &end)
                    };
                    let fixed = results.iter().filter(|r| r.status == "fixed").count();
                    outcome.push_str(&format!(". {fixed} de {} archivos resueltos", results.len()));
                    issue_sets.finish_fix(&f.parent, results);
                }
                None => {
                    let set = match (compare_one_way, &combined) {
                        (Some(_), Some(c)) if result.is_some() => issues::from_compare(base, c, &check_log),
                        (Some(_), _) => base,
                        (None, _) => collector.into_set(base, success),
                    };
                    let failed = set.items.len() + set.more;
                    if failed > 0 && compare_one_way.is_none() {
                        outcome.push_str(&format!(". {failed} archivos con error"));
                    }
                    issue_sets.record(set, complete_run && !stopped);
                }
            }
            log.finish(&outcome);
            if let Some(r) = &result {
                let mut results = results.lock().unwrap();
                results.push_back((uid.clone(), r.clone()));
                while results.len() > MAX_RESULTS {
                    results.pop_front();
                }
            }
            let mut list = list.lock().unwrap();
            if let Some(rec) = list.iter_mut().find(|j| j.uid == uid) {
                rec.has_result = result.is_some();
                rec.finished = true;
                rec.success = success;
                rec.error = error;
                rec.ended_at = Some(now_ms());
                ended.lock().unwrap().push(rec.clone());
            }
        });
        Ok(self.with_conflicts(rec))
    }

    /// Applies the user's decisions to pending conflicts of run `uid`. Each action that
    /// changes files becomes its own process, writing to the run's log.
    pub fn resolve(
        &self,
        daemon: &Daemon,
        binary: &str,
        settings: &Settings,
        tmp_dir: &Path,
        uid: &str,
        decisions: Vec<(String, String)>,
    ) -> Result<Vec<JobRecord>, String> {
        let set = self.conflicts.get(uid).ok_or("Esos conflictos ya no están disponibles.")?;
        if let Some((_, a)) = decisions.iter().find(|(_, a)| !conflicts::ACTIONS.contains(&a.as_str())) {
            return Err(format!("Decisión desconocida: {a}"));
        }
        let pending: std::collections::HashSet<&str> =
            set.items.iter().filter(|c| c.decision.is_empty()).map(|c| c.path.as_str()).collect();
        let decisions: Vec<(String, String)> = decisions.into_iter().filter(|(p, _)| pending.contains(p.as_str())).collect();
        std::fs::create_dir_all(tmp_dir).map_err(|e| format!("No se pudo crear {}: {e}", tmp_dir.display()))?;
        let mut started = vec![];
        // Decisions recorded so far: "keep" needs no process.
        let mut applied: Vec<&str> = vec!["keep"];
        for (action, word) in [("overwrite", "sobrescribir"), ("both", "conservar ambos")] {
            let paths: Vec<&str> = decisions.iter().filter(|(_, a)| a == action).map(|(p, _)| p.as_str()).collect();
            if paths.is_empty() {
                continue;
            }
            let list = tmp_dir.join(format!("{uid}-{action}-{}.txt", random_hex(4)));
            std::fs::write(&list, format!("{}\n", paths.join("\n"))).map_err(|e| format!("No se pudo escribir {}: {e}", list.display()))?;
            let suffix = (action == "both").then(conflicts::keep_both_suffix);
            let req = ProcessJob {
                label: format!("{} · {word} {}", set.label, if paths.len() == 1 { "1 archivo".to_string() } else { format!("{} archivos", paths.len()) }),
                kind: set.kind.clone(),
                origin: set.origin.clone(),
                task_id: None,
                src: Some(set.src.clone()),
                dst: Some(set.dst.clone()),
                args: conflicts::resolve_args(&set, &list, suffix.as_deref()),
                log: set.log_path.as_ref().map(|p| LogTarget { path: p.into(), level: "INFO".into(), progress_every: 0 }),
                compare: None,
                detect: None,
                parent_uid: Some(uid.to_string()),
                cleanup: Some(list.clone()),
                fix: None,
                office: None,
            };
            match self.start_process(daemon, binary, settings, req) {
                Ok(rec) => {
                    started.push(rec);
                    applied.push(action);
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&list);
                    let done: Vec<(String, String)> = decisions.iter().filter(|(_, a)| applied.contains(&a.as_str())).cloned().collect();
                    self.conflicts.decide(uid, &done);
                    return Err(e);
                }
            }
        }
        self.conflicts.decide(uid, &decisions);
        Ok(started)
    }

    /// Retries, verifies or ignores files with errors of run `uid`. Retrying and
    /// verifying start a run of their own (returned), which writes to the same log.
    #[allow(clippy::too_many_arguments)]
    pub fn fix(
        &self,
        daemon: &Daemon,
        binary: &str,
        settings: &Settings,
        tmp_dir: &Path,
        uid: &str,
        action: &str,
        paths: Vec<String>,
        download: bool,
    ) -> Result<Option<JobRecord>, String> {
        let set = self.issues.get(uid).ok_or("Esa lista de archivos con error ya no está disponible.")?;
        if !issues::ACTIONS.contains(&action) {
            return Err(format!("Acción desconocida: {action}"));
        }
        let wanted: std::collections::HashSet<&str> = paths.iter().map(String::as_str).collect();
        let chosen: Vec<&issues::Issue> = set
            .items
            .iter()
            .filter(|i| i.status.is_empty() && wanted.contains(i.path.as_str()))
            .filter(|i| action == "ignore" || issues::fixable(&i.category))
            .collect();
        let paths: Vec<String> = chosen.iter().map(|i| i.path.clone()).collect();
        // Office files SharePoint rewrote are checked by existence and copied without
        // size or hash checks; the app sends them apart from the rest.
        let lenient = set.sharepoint && chosen.iter().all(|i| i.category == sharepoint::CATEGORY);
        if paths.is_empty() {
            return Err("Ninguno de esos archivos está pendiente.".into());
        }
        if action == "ignore" {
            self.issues.mark(uid, &paths, "ignored", "Ignorado: se deja como está.", false);
            return Ok(None);
        }
        if binary.is_empty() {
            return Err("rclone no está disponible".into());
        }
        if action == "verify" && paths.len() > issues::MAX_VERIFY {
            return Err(format!("Se pueden verificar como mucho {} archivos a la vez.", issues::MAX_VERIFY));
        }
        std::fs::create_dir_all(tmp_dir).map_err(|e| format!("No se pudo crear {}: {e}", tmp_dir.display()))?;
        let list = tmp_dir.join(format!("{uid}-{action}-{}.txt", random_hex(4)));
        std::fs::write(&list, format!("{}\n", paths.join("\n"))).map_err(|e| format!("No se pudo escribir {}: {e}", list.display()))?;
        let fix = FixOf { parent: uid.to_string(), action: action.to_string(), paths: paths.clone(), download: download && !lenient, lenient };
        let files = if paths.len() == 1 { "1 archivo".to_string() } else { format!("{} archivos", paths.len()) };
        let (word, kind, note) = if action == "verify" {
            ("verificar", "check".to_string(), "Verificando…")
        } else {
            let word = if set.kind == "check" { "copiar del origen" } else { "reintentar" };
            (word, issues::retry_verb(&set).to_string(), "Reintentando…")
        };
        let req = ProcessJob {
            label: format!("{} · {word} {files}", set.label),
            kind,
            origin: set.origin.clone(),
            task_id: None,
            src: Some(set.src.clone()),
            dst: Some(set.dst.clone()),
            args: issues::fix_args(&set, &fix, &list),
            log: set.log_path.as_ref().map(|p| LogTarget { path: p.into(), level: "INFO".into(), progress_every: 0 }),
            compare: (action == "verify").then_some(true),
            detect: None,
            parent_uid: Some(uid.to_string()),
            cleanup: Some(list.clone()),
            fix: Some(fix),
            office: None,
        };
        self.issues.mark(uid, &paths, "fixing", note, false);
        match self.start_process(daemon, binary, settings, req) {
            Ok(rec) => Ok(Some(rec)),
            Err(e) => {
                let _ = std::fs::remove_file(&list);
                self.issues.mark(uid, &paths, "", "", true);
                Err(e)
            }
        }
    }

    pub fn issues_of(&self, uid: &str) -> Option<IssueSet> {
        self.issues.get(uid)
    }

    pub fn conflicts_of(&self, uid: &str) -> Option<ConflictSet> {
        self.conflicts.get(uid)
    }

    /// The result of a finished comparison, while it is still in memory.
    pub fn result(&self, uid: &str) -> Option<Value> {
        self.results.lock().unwrap().iter().find(|(u, _)| u == uid).map(|(_, r)| r.clone())
    }

    /// Stops every task process, e.g. when the app quits.
    pub fn kill_processes(&self) {
        let children: Vec<Child> = self.procs.lock().unwrap().drain().map(|(_, c)| c).collect();
        for mut c in children {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn stop(&self, daemon: &Daemon, uid: &str) -> Result<(), String> {
        let children: Vec<Child> = {
            let mut procs = self.procs.lock().unwrap();
            [procs.remove(uid), procs.remove(&detect_key(uid))].into_iter().flatten().collect()
        };
        if !children.is_empty() {
            for mut c in children {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Ok(());
        }
        let jobid = self
            .list
            .lock()
            .unwrap()
            .iter()
            .find(|j| j.uid == uid && !j.finished && !j.process)
            .map(|j| j.jobid)
            .ok_or("Ese trabajo ya terminó")?;
        daemon.call("job/stop", json!({ "jobid": jobid }))?;
        Ok(())
    }

    pub fn running_for_task(&self, task_id: &str) -> bool {
        self.list.lock().unwrap().iter().any(|j| !j.finished && j.task_id.as_deref() == Some(task_id))
    }

    pub fn get(&self, uid: &str) -> Option<JobRecord> {
        let rec = self.list.lock().unwrap().iter().find(|j| j.uid == uid).cloned();
        rec.map(|r| self.with_conflicts(r))
    }

    pub fn snapshot(&self) -> (Vec<JobRecord>, JobsSummary) {
        let list: Vec<JobRecord> = self.list.lock().unwrap().iter().cloned().map(|j| self.with_conflicts(j)).collect();
        let mut s = JobsSummary::default();
        let mut max_eta: Option<f64> = None;
        for j in list.iter().filter(|j| !j.finished) {
            s.running += 1;
            if let Some(st) = &j.stats {
                s.speed += st.get("speed").and_then(Value::as_f64).unwrap_or(0.0);
                s.bytes += st.get("bytes").and_then(Value::as_f64).unwrap_or(0.0);
                s.total_bytes += st.get("totalBytes").and_then(Value::as_f64).unwrap_or(0.0);
                if let Some(eta) = st.get("eta").and_then(Value::as_f64) {
                    max_eta = Some(max_eta.map_or(eta, |m: f64| m.max(eta)));
                }
            }
        }
        s.eta = max_eta;
        (list, s)
    }

    /// Empties the history, except runs with conflicts or files with errors still waiting for a decision.
    pub fn clear_finished(&self) {
        let mut list = self.list.lock().unwrap();
        list.retain(|j| !j.finished || self.conflicts.has_pending(&j.uid) || self.issues.has_pending(&j.uid));
        self.persist(&list);
    }

    /// Marks running rcd jobs as failed, e.g. when rclone is restarted.
    /// Task processes are independent of the rcd and keep going.
    pub fn abandon_running(&self, reason: &str) {
        let mut list = self.list.lock().unwrap();
        let mut changed = false;
        for j in list.iter_mut().filter(|j| !j.finished && !j.process) {
            self.watches.lock().unwrap().remove(&j.uid);
            j.finished = true;
            j.success = false;
            j.error = reason.into();
            j.ended_at = Some(now_ms());
            changed = true;
        }
        if changed {
            self.persist(&list);
        }
    }

    /// One monitor pass: refresh stats and detect finished jobs. Returns the jobs that just finished.
    pub fn poll(&self, daemon: &Daemon) -> Vec<JobRecord> {
        let mut just_finished: Vec<JobRecord> = std::mem::take(&mut *self.ended.lock().unwrap());
        let running: Vec<(String, u64)> = self
            .list
            .lock()
            .unwrap()
            .iter()
            .filter(|j| !j.finished && !j.process)
            .map(|j| (j.uid.clone(), j.jobid))
            .collect();
        let running = if daemon.is_running() { running } else { vec![] };
        for (uid, jobid) in running {
            let group = json!({ "group": format!("job/{jobid}") });
            let status = daemon.call_timeout("job/status", json!({ "jobid": jobid }), Duration::from_secs(5));
            let stats = daemon.call_timeout("core/stats", group.clone(), Duration::from_secs(5)).ok();
            // Read after the status, so that a finished job's list is complete.
            let watched = self.watches.lock().unwrap().contains_key(&uid);
            if let Some(t) = watched.then(|| daemon.call_timeout("core/transferred", group, Duration::from_secs(5)).ok()).flatten()
                && let Some(w) = self.watches.lock().unwrap().get_mut(&uid)
            {
                w.feed(&t);
            }
            let mut list = self.list.lock().unwrap();
            let Some(rec) = list.iter_mut().find(|j| j.uid == uid) else { continue };
            if stats.is_some() {
                rec.stats = stats;
            }
            match status {
                Ok(st) if st.get("finished").and_then(Value::as_bool) == Some(true) => {
                    rec.finished = true;
                    rec.success = st.get("success").and_then(Value::as_bool).unwrap_or(false);
                    rec.error = st.get("error").and_then(Value::as_str).unwrap_or("").to_string();
                    rec.ended_at = Some(now_ms());
                    just_finished.push(rec.clone());
                }
                Ok(_) => {}
                Err(e) if e.contains("job not found") => {
                    rec.finished = true;
                    rec.success = false;
                    rec.error = "rclone perdió el rastro de este trabajo".into();
                    rec.ended_at = Some(now_ms());
                    just_finished.push(rec.clone());
                }
                Err(_) => {}
            }
        }
        for j in just_finished.iter_mut().filter(|j| !j.process) {
            let Some(w) = self.watches.lock().unwrap().remove(&j.uid) else { continue };
            let errors = j.stats.as_ref().and_then(|s| s.get("errors")).and_then(Value::as_u64).unwrap_or(0) as usize;
            let (set, stopped) = w.finish(j.success, &j.error, errors);
            let failed = set.items.len() + set.more;
            if failed > 0 {
                app_log(&daemon.logs, "ERROR", format!("{}: {failed} archivos con error", j.label));
            }
            self.issues.record(set, !stopped);
        }
        if !just_finished.is_empty() {
            just_finished = just_finished.into_iter().map(|j| self.with_conflicts(j)).collect();
            let list = self.list.lock().unwrap();
            self.persist(&list);
            for j in &just_finished {
                let msg = if j.success {
                    format!("Trabajo terminado: {}", j.label)
                } else {
                    format!("Trabajo con error: {}: {}", j.label, j.error)
                };
                app_log(&daemon.logs, if j.success { "APP" } else { "ERROR" }, msg);
            }
        }
        just_finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rclone::{LogBuffer, Logs};
    use crate::tasks::{Loc, Task};
    use std::fs;

    /// The rclone bundled for this machine, if `npm run fetch-rclone` put one there.
    fn bundled_rclone() -> Option<String> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries");
        fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rclone-"))
        }).map(|p| p.display().to_string())
    }

    fn wait(jobs: &Jobs, uid: &str) -> JobRecord {
        for _ in 0..300 {
            let j = jobs.get(uid).unwrap();
            if j.finished {
                return j;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("el trabajo no terminó");
    }

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// A copy that asks: new files are copied, existing ones are left alone and listed,
    /// and each decision then does what it says.
    #[test]
    fn ask_copies_new_files_and_resolves_conflicts() {
        let Some(binary) = bundled_rclone() else {
            eprintln!("sin rclone en src-tauri/binaries: prueba omitida");
            return;
        };
        let root = std::env::temp_dir().join(format!("vr-ask-{}", random_hex(4)));
        let (src, dst) = (root.join("src"), root.join("dst"));
        write(&src.join("nuevo.txt"), "nuevo");
        write(&src.join("igual.txt"), "igual");
        write(&src.join("a.txt"), "origen a, más largo");
        write(&src.join("sub/b c.txt"), "origen b, más largo");
        write(&src.join("d.txt"), "origen d, más largo");
        write(&dst.join("a.txt"), "destino a");
        write(&dst.join("sub/b c.txt"), "destino b");
        write(&dst.join("d.txt"), "destino d");
        write(&dst.join("solo.txt"), "solo en el destino");
        // Same content and date: not a conflict.
        fs::copy(src.join("igual.txt"), dst.join("igual.txt")).unwrap();
        let t = fs::metadata(src.join("igual.txt")).unwrap().modified().unwrap();
        fs::File::options().write(true).open(dst.join("igual.txt")).unwrap().set_modified(t).unwrap();

        let logs: Logs = Arc::new(Mutex::new(LogBuffer::default()));
        let daemon = Daemon::new(logs, root.join("rcd.pid"));
        let jobs = Jobs::load(root.join("jobs.json"));
        let task = Task {
            name: "prueba".into(),
            mode: "copy".into(),
            src: Loc { fs: src.display().to_string(), path: String::new() },
            dst: Loc { fs: dst.display().to_string(), path: String::new() },
            on_existing: "ask".into(),
            ask_when: "live".into(),
            ..Default::default()
        };
        task.validate().unwrap();
        let rec = jobs.start_process(&daemon, &binary, &Settings::default(), task.process_job("task", &root.join("logs"))).unwrap();
        let rec = wait(&jobs, &rec.uid);
        assert!(rec.success, "{}", rec.error);
        assert_eq!(fs::read_to_string(dst.join("nuevo.txt")).unwrap(), "nuevo");
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "destino a");

        let set = jobs.conflicts_of(&rec.uid).unwrap();
        let mut paths: Vec<&str> = set.items.iter().map(|c| c.path.as_str()).collect();
        paths.sort();
        assert_eq!(paths, ["a.txt", "d.txt", "sub/b c.txt"]);
        assert_eq!(rec.conflicts.as_ref().map(|c| (c.total, c.pending, c.detecting)), Some((3, 3, false)));
        let log = fs::read_to_string(rec.log_path.as_ref().unwrap()).unwrap();
        assert!(log.contains("Conflicto, ya existe en el destino: sub/b c.txt"), "{log}");

        let started = jobs
            .resolve(
                &daemon,
                &binary,
                &Settings::default(),
                &root.join("resolve"),
                &rec.uid,
                vec![("a.txt".into(), "overwrite".into()), ("sub/b c.txt".into(), "both".into()), ("d.txt".into(), "keep".into())],
            )
            .unwrap();
        assert_eq!(started.len(), 2);
        for j in &started {
            let j = wait(&jobs, &j.uid);
            assert!(j.success, "{}", j.error);
            assert_eq!(j.parent_uid.as_deref(), Some(rec.uid.as_str()));
        }
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "origen a, más largo");
        assert_eq!(fs::read_to_string(dst.join("d.txt")).unwrap(), "destino d");
        assert_eq!(fs::read_to_string(dst.join("sub/b c.txt")).unwrap(), "origen b, más largo");
        let renamed: Vec<String> = fs::read_dir(dst.join("sub")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
        let old = renamed.iter().find(|n| n.starts_with("b c (anterior ") && n.ends_with(").txt")).expect("copia anterior");
        assert_eq!(fs::read_to_string(dst.join("sub").join(old)).unwrap(), "destino b");
        assert_eq!(jobs.get(&rec.uid).unwrap().conflicts.map(|c| c.pending), Some(0));
        // Nothing left in the temporary lists.
        assert_eq!(fs::read_dir(root.join("resolve")).unwrap().count(), 0);
        let _ = fs::remove_dir_all(root);
    }

    fn issue<'a>(set: &'a IssueSet, path: &str) -> &'a issues::Issue {
        set.items.iter().find(|i| i.path == path).unwrap_or_else(|| panic!("{path} no está en {:?}", set.items))
    }

    /// Files that fail are kept with their run; once the cause is fixed they can be
    /// verified and retried, each as a run of its own that reports back.
    /// The explorer's copies run in the rcd: their files with errors come from
    /// `core/transferred`, and a retry copies them to the same place.
    #[cfg(unix)]
    #[test]
    fn explorer_copies_keep_their_failed_files() {
        use std::os::unix::fs::PermissionsExt;
        let Some(binary) = bundled_rclone() else {
            eprintln!("sin rclone en src-tauri/binaries: prueba omitida");
            return;
        };
        let root = std::env::temp_dir().join(format!("vr-rcissues-{}", random_hex(4)));
        let (src, dst) = (root.join("src"), root.join("dst"));
        write(&src.join("Fotos/ok.txt"), "bien");
        write(&src.join("Fotos/sub/b.txt"), "sin permiso b");
        write(&src.join("Docs/c.txt"), "sin permiso c");
        let lock = |p: &Path, mode: u32| fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
        lock(&src.join("Fotos/sub/b.txt"), 0o000);
        lock(&src.join("Docs/c.txt"), 0o000);
        write(&root.join("rclone.conf"), "");

        let logs: Logs = Arc::new(Mutex::new(LogBuffer::default()));
        let daemon = Daemon::new(logs, root.join("rcd.pid"));
        let settings = Settings {
            rclone_path: binary.clone(),
            config_path: root.join("rclone.conf").display().to_string(),
            ..Default::default()
        };
        daemon.start(&settings).unwrap();
        let jobs = Jobs::load(root.join("jobs.json"));
        let (s, d) = (src.display().to_string(), dst.display().to_string());
        let start = |label: &str, method: &str, params: Value| {
            jobs.start(&daemon, StartJob {
                label: label.into(),
                kind: "copy".into(),
                method: method.into(),
                params,
                origin: Some("explorer".into()),
                task_id: None,
                src: None,
                dst: None,
            })
            .unwrap()
            .uid
        };
        let folder = start("Copiar Fotos", "sync/copy", json!({ "srcFs": format!("{s}/Fotos"), "dstFs": format!("{d}/Fotos") }));
        let file = start(
            "Copiar c.txt",
            "operations/copyfile",
            json!({ "srcFs": s, "srcRemote": "Docs/c.txt", "dstFs": d, "dstRemote": "otra/c.txt" }),
        );
        let finished = |uid: &str| {
            for _ in 0..100 {
                jobs.poll(&daemon);
                let j = jobs.get(uid).unwrap();
                if j.finished {
                    return j;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            panic!("el trabajo no terminó");
        };
        let rec = finished(&folder);
        assert!(!rec.success);
        assert_eq!(rec.issues.as_ref().map(|i| (i.total, i.pending)), Some((1, 1)));
        let set = jobs.issues_of(&folder).unwrap();
        assert_eq!((set.src.as_str(), set.dst.as_str()), (format!("{s}/Fotos").as_str(), format!("{d}/Fotos").as_str()));
        assert_eq!(issue(&set, "sub/b.txt").attempts, 1);
        assert!(set.general.is_empty(), "{:?}", set.general);

        let rec = finished(&file);
        assert_eq!(rec.issues.as_ref().map(|i| i.pending), Some(1));
        let set = jobs.issues_of(&file).unwrap();
        assert_eq!((set.src.as_str(), set.dst.as_str()), (format!("{s}/Docs").as_str(), format!("{d}/otra").as_str()));
        assert_eq!(set.items[0].path, "c.txt");

        lock(&src.join("Fotos/sub/b.txt"), 0o644);
        lock(&src.join("Docs/c.txt"), 0o644);
        for (uid, path) in [(&folder, "sub/b.txt"), (&file, "c.txt")] {
            let run = jobs
                .fix(&daemon, &binary, &settings, &root.join("tmp"), uid, "retry", vec![path.into()], false)
                .unwrap()
                .unwrap();
            assert!(wait(&jobs, &run.uid).success);
            let set = jobs.issues_of(uid).unwrap();
            assert_eq!(issue(&set, path).status, "fixed", "{:?}", set.items);
        }
        assert_eq!(fs::read_to_string(dst.join("Fotos/sub/b.txt")).unwrap(), "sin permiso b");
        assert_eq!(fs::read_to_string(dst.join("otra/c.txt")).unwrap(), "sin permiso c");
        daemon.stop();
        let _ = fs::remove_dir_all(&root);
    }

    /// A task with `office_lenient` copies its Office files in a second pass: the
    /// user's filters still apply, sync still deletes Office files, the progress adds
    /// up, and the second pass touches nothing else.
    #[cfg(unix)]
    #[test]
    fn office_files_go_in_a_second_pass() {
        use std::os::unix::fs::PermissionsExt;
        let Some(binary) = bundled_rclone() else {
            eprintln!("sin rclone en src-tauri/binaries: prueba omitida");
            return;
        };
        let root = std::env::temp_dir().join(format!("vr-office-{}", random_hex(4)));
        let (src, dst) = (root.join("src"), root.join("dst"));
        write(&src.join("a.txt"), "texto");
        write(&src.join("Informe.DOCX"), "documento");
        write(&src.join("sub/b.xlsx"), "hoja");
        write(&src.join("skip/c.docx"), "excluido");
        write(&src.join("noperm.bin"), "sin permiso");
        fs::set_permissions(src.join("noperm.bin"), fs::Permissions::from_mode(0o000)).unwrap();
        write(&dst.join("viejo.txt"), "borrar");
        write(&dst.join("viejo.docx"), "borrar");
        write(&dst.join("skip/queda.docx"), "excluido, se queda");

        let logs: Logs = Arc::new(Mutex::new(LogBuffer::default()));
        let daemon = Daemon::new(logs, root.join("rcd.pid"));
        let jobs = Jobs::load(root.join("jobs.json"));
        let settings = Settings { extra_flags: "--retries 1".into(), ..Default::default() };
        let task = Task {
            name: "oficina".into(),
            mode: "sync".into(),
            src: Loc { fs: src.display().to_string(), path: String::new() },
            dst: Loc { fs: dst.display().to_string(), path: String::new() },
            filters: vec!["- skip/**".into(), "+ **".into()],
            office_lenient: true,
            ..Default::default()
        };
        task.validate().unwrap();
        let rec = jobs.start_process(&daemon, &binary, &settings, task.process_job("task", &root.join("logs"))).unwrap();
        let rec = wait(&jobs, &rec.uid);
        assert!(!rec.success);

        let exists = |p: &str| dst.join(p).exists();
        assert!(exists("a.txt") && exists("Informe.DOCX") && exists("sub/b.xlsx") && exists("skip/queda.docx"));
        assert!(!exists("skip/c.docx") && !exists("viejo.docx") && !exists("noperm.bin"));
        let stats = rec.stats.as_ref().unwrap();
        assert_eq!((stats["transfers"].as_u64(), stats["deletes"].as_u64()), (Some(3), Some(1)), "{stats}");

        let set = jobs.issues_of(&rec.uid).unwrap();
        assert_eq!(set.items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), ["noperm.bin"]);
        let log = fs::read_to_string(rec.log_path.as_ref().unwrap()).unwrap();
        assert!(log.contains("Segunda pasada"), "{log}");
        // The second pass touched only Office files: not the failed file, nor the
        // destination's other files, which the first pass did not delete because of the error.
        let second: Vec<&str> = log.split("Segunda pasada").nth(1).unwrap().lines().filter(|l| l.contains(" : ")).collect();
        assert!(second.iter().all(|l| l.contains(".DOCX") || l.contains(".xlsx") || l.contains(".docx") || l.contains("Can't figure out") || l.contains("directory modification time")), "{second:?}");
        assert!(exists("viejo.txt"));

        fs::set_permissions(src.join("noperm.bin"), fs::Permissions::from_mode(0o644)).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn failed_files_can_be_verified_and_retried() {
        use std::os::unix::fs::PermissionsExt;
        let Some(binary) = bundled_rclone() else {
            eprintln!("sin rclone en src-tauri/binaries: prueba omitida");
            return;
        };
        let root = std::env::temp_dir().join(format!("vr-issues-{}", random_hex(4)));
        let (src, dst) = (root.join("src"), root.join("dst"));
        write(&src.join("ok.txt"), "bien");
        write(&src.join("a.txt"), "sin permiso a");
        write(&src.join("sub/b.txt"), "sin permiso b");
        let lock = |p: &Path, mode: u32| fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
        lock(&src.join("a.txt"), 0o000);
        lock(&src.join("sub/b.txt"), 0o000);

        let logs: Logs = Arc::new(Mutex::new(LogBuffer::default()));
        let daemon = Daemon::new(logs, root.join("rcd.pid"));
        let jobs = Jobs::load(root.join("jobs.json"));
        let settings = Settings { extra_flags: "--retries 1".into(), ..Default::default() };
        let task = Task {
            id: "t1".into(),
            name: "prueba".into(),
            mode: "copy".into(),
            src: Loc { fs: src.display().to_string(), path: String::new() },
            dst: Loc { fs: dst.display().to_string(), path: String::new() },
            ..Default::default()
        };
        let rec = jobs.start_process(&daemon, &binary, &settings, task.process_job("task", &root.join("logs"))).unwrap();
        let rec = wait(&jobs, &rec.uid);
        assert!(!rec.success);
        assert_eq!(rec.issues.as_ref().map(|i| (i.total, i.pending)), Some((2, 2)));
        let set = jobs.issues_of(&rec.uid).unwrap();
        // On macOS a local copy reports "errno -1" rather than "permission denied".
        assert_eq!(issue(&set, "sub/b.txt").attempts, 1);
        assert!(issue(&set, "a.txt").message.contains("a.txt"));
        let log = fs::read_to_string(rec.log_path.as_ref().unwrap()).unwrap();
        assert!(log.contains("2 archivos con error"), "{log}");

        lock(&src.join("a.txt"), 0o644);
        lock(&src.join("sub/b.txt"), 0o644);
        let fix = |action: &str, path: &str| {
            let j = jobs.fix(&daemon, &binary, &settings, &root.join("resolve"), &rec.uid, action, vec![path.into()], false).unwrap().unwrap();
            assert_eq!(jobs.issues_of(&rec.uid).unwrap().items.iter().filter(|i| i.status == "fixing").count(), 1);
            wait(&jobs, &j.uid)
        };
        // Verifying changes nothing: the file is still missing.
        fix("verify", "a.txt");
        let set = jobs.issues_of(&rec.uid).unwrap();
        assert_eq!((issue(&set, "a.txt").status.as_str(), issue(&set, "a.txt").category.as_str()), ("", "missing"));
        assert!(!dst.join("a.txt").exists());
        // Retrying copies it; verifying then confirms it by hash.
        let j = fix("retry", "a.txt");
        assert!(j.success, "{}", j.error);
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "sin permiso a");
        assert_eq!(issue(&jobs.issues_of(&rec.uid).unwrap(), "a.txt").status, "fixed");
        assert!(jobs.fix(&daemon, &binary, &settings, &root.join("resolve"), &rec.uid, "retry", vec!["a.txt".into()], false).is_err());
        jobs.fix(&daemon, &binary, &settings, &root.join("resolve"), &rec.uid, "ignore", vec!["sub/b.txt".into()], false).unwrap();
        let info = jobs.get(&rec.uid).unwrap().issues.unwrap();
        assert_eq!((info.pending, info.fixed), (0, 1));

        // A comparison turns what differs into files to fix.
        write(&dst.join("ok.txt"), "cambiado en el destino");
        let check = Task { id: "t2".into(), mode: "check".into(), one_way: true, ..task.clone() };
        let c = jobs.start_process(&daemon, &binary, &settings, check.process_job("task", &root.join("logs"))).unwrap();
        let c = wait(&jobs, &c.uid);
        let set = jobs.issues_of(&c.uid).unwrap();
        assert_eq!(issue(&set, "ok.txt").category, "differ");
        assert_eq!(issue(&set, "sub/b.txt").category, "missing");
        let j = jobs.fix(&daemon, &binary, &settings, &root.join("resolve"), &c.uid, "retry", vec!["ok.txt".into(), "sub/b.txt".into()], false).unwrap().unwrap();
        assert!(wait(&jobs, &j.uid).success);
        assert_eq!(fs::read_to_string(dst.join("ok.txt")).unwrap(), "bien");
        assert_eq!(jobs.get(&c.uid).unwrap().issues.map(|i| (i.pending, i.fixed)), Some((0, 2)));

        // Running the copy again replaces what the first run left pending.
        write(&src.join("c.txt"), "nuevo");
        lock(&src.join("c.txt"), 0o000);
        let again = wait(&jobs, &jobs.start_process(&daemon, &binary, &settings, task.process_job("task", &root.join("logs"))).unwrap().uid);
        assert_eq!(again.issues.map(|i| i.pending), Some(1));
        lock(&src.join("c.txt"), 0o644);
        assert_eq!(fs::read_dir(root.join("resolve")).unwrap().count(), 0);
        let _ = fs::remove_dir_all(root);
    }
}
