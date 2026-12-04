//! Registry of the rclone jobs started by the app (explorer, tasks, scheduler).
//! Explorer operations are async rc jobs in the shared `rclone rcd`: rclone numbers
//! them, so we keep our own list with labels, and a background monitor refreshes
//! progress and final results. Tasks run as their own `rclone` process instead, so
//! each one can write its own log; a thread per process reads its progress.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::compare;
use crate::rclone::{Daemon, app_log, cli_command, random_hex};
use crate::settings::{Settings, read_json, write_json};
use crate::tasklog::{LogTarget, LogWriter};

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
        Self {
            list: Arc::new(Mutex::new(list)),
            file,
            procs: Arc::new(Mutex::new(HashMap::new())),
            ended: Arc::new(Mutex::new(Vec::new())),
            results: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    fn persist(&self, list: &[JobRecord]) {
        let finished: Vec<&JobRecord> = list.iter().filter(|j| j.finished).collect();
        let _ = write_json(&self.file, &finished);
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
        let mut list = self.list.lock().unwrap();
        list.insert(0, rec.clone());
        list.truncate(MAX_HISTORY);
        Ok(rec)
    }

    /// Starts a task as its own rclone process. Progress comes from the JSON stats
    /// lines on stderr; everything else goes to the task's log file.
    pub fn start_process(&self, daemon: &Daemon, binary: &str, settings: &Settings, req: ProcessJob) -> Result<JobRecord, String> {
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
            started_at: now_ms(),
            ..Default::default()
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
        std::thread::spawn(move || {
            // A comparison lists every file on stdout; read it alongside stderr so neither pipe fills up.
            let combined_reader = stdout.map(|out| {
                std::thread::spawn(move || {
                    let mut c = compare::Combined::default();
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        c.add_line(&line);
                    }
                    c
                })
            });
            let mut check_log = compare::Log::default();
            let mut summary: Option<String> = None;
            let mut last_error: Option<String> = None;
            let mut last_plain: Option<String> = None;
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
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
                        rec.stats = Some(stats.clone());
                    }
                    continue;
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
            let combined = combined_reader.and_then(|h| h.join().ok());
            // Stopped from the app: `stop` already took the child out of the map.
            let status = procs.lock().unwrap().remove(&uid).map(|mut c| c.wait());
            let mut result: Option<Value> = None;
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
            let outcome = match (&result, success) {
                (Some(_), true) => "Todo coincide".to_string(),
                (Some(_), false) => format!("Diferencias: {error}"),
                (None, true) => "Terminado correctamente".to_string(),
                (None, false) => format!("Error: {error}"),
            };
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
        Ok(rec)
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
        if let Some(mut c) = self.procs.lock().unwrap().remove(uid) {
            let _ = c.kill();
            let _ = c.wait();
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
        self.list.lock().unwrap().iter().find(|j| j.uid == uid).cloned()
    }

    pub fn snapshot(&self) -> (Vec<JobRecord>, JobsSummary) {
        let list = self.list.lock().unwrap().clone();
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

    pub fn clear_finished(&self) {
        let mut list = self.list.lock().unwrap();
        list.retain(|j| !j.finished);
        self.persist(&list);
    }

    /// Marks running rcd jobs as failed, e.g. when rclone is restarted.
    /// Task processes are independent of the rcd and keep going.
    pub fn abandon_running(&self, reason: &str) {
        let mut list = self.list.lock().unwrap();
        let mut changed = false;
        for j in list.iter_mut().filter(|j| !j.finished && !j.process) {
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
            let status = daemon.call_timeout("job/status", json!({ "jobid": jobid }), Duration::from_secs(5));
            let stats = daemon
                .call_timeout("core/stats", json!({ "group": format!("job/{jobid}") }), Duration::from_secs(5))
                .ok();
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
        if !just_finished.is_empty() {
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
