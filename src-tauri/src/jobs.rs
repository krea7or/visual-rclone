//! Registry of the async rclone jobs started by the app (explorer, tasks, scheduler).
//! rclone numbers every rc call as a job, so we keep our own list with labels,
//! and a background monitor refreshes progress and final results.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use crate::rclone::{Daemon, app_log, random_hex};
use crate::settings::{read_json, write_json};

const MAX_HISTORY: usize = 200;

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

pub struct Jobs {
    list: Mutex<Vec<JobRecord>>,
    file: PathBuf,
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
        Self { list: Mutex::new(list), file }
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

    pub fn stop(&self, daemon: &Daemon, uid: &str) -> Result<(), String> {
        let jobid = self
            .list
            .lock()
            .unwrap()
            .iter()
            .find(|j| j.uid == uid && !j.finished)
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

    /// Marks running jobs as failed, e.g. when rclone is restarted.
    pub fn abandon_running(&self, reason: &str) {
        let mut list = self.list.lock().unwrap();
        let mut changed = false;
        for j in list.iter_mut().filter(|j| !j.finished) {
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
        let running: Vec<(String, u64)> = self
            .list
            .lock()
            .unwrap()
            .iter()
            .filter(|j| !j.finished)
            .map(|j| (j.uid.clone(), j.jobid))
            .collect();
        if running.is_empty() || !daemon.is_running() {
            return vec![];
        }
        let mut just_finished = vec![];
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
