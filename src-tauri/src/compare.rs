//! Compare tasks run from the window: `rclone check` reports what is missing,
//! different or extra on each side, and the run is also written to the task's log.
//! Nothing is changed on either side.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::process::{Child, Stdio};
use std::sync::Mutex;

use crate::rclone::cli_command;
use crate::settings::Settings;
use crate::tasklog::{LogTarget, LogWriter, run_level};
use crate::tasks::Task;

/// At most this many paths per list reach the UI; the counts are always complete.
const LIST_LIMIT: usize = 5000;
/// Per-file reasons ("md5 differ", "sizes differ"…) kept to label the lists.
const REASON_LIMIT: usize = 4 * LIST_LIMIT;

fn check_args(task: &Task) -> Vec<String> {
    let mut a = task.cli_args();
    a.extend(["--combined", "-", "--use-json-log", "--log-level", run_level(&task.log.level), "--stats", "0"].map(String::from));
    a
}

pub const CANCELLED: &str = "Comparación cancelada";

/// What a finished comparison found.
pub struct Outcome {
    pub result: Value,
    /// None when everything matched; otherwise a short summary for the task's last run.
    pub problem: Option<String>,
}

/// One list of the result: the first `LIST_LIMIT` paths and the real total.
#[derive(Default)]
struct Bucket {
    paths: Vec<String>,
    count: usize,
}

impl Bucket {
    fn push(&mut self, path: &str) {
        self.count += 1;
        if self.paths.len() < LIST_LIMIT {
            self.paths.push(path.to_string());
        }
    }

    fn to_json(&self, reasons: &HashMap<String, String>) -> Value {
        let items: Vec<Value> = self
            .paths
            .iter()
            .map(|p| json!({ "path": p, "reason": reasons.get(p) }))
            .collect();
        json!({ "items": items, "count": self.count })
    }
}

/// What `rclone check` wrote to stdout (`--combined -`), one line per file.
#[derive(Default)]
struct Combined {
    missing_on_dst: Bucket,
    missing_on_src: Bucket,
    differ: Bucket,
    failed: Bucket,
    matching: usize,
}

impl Combined {
    fn add_line(&mut self, line: &str) {
        // "= path", "+ path"… Note that rclone's "+" means only in the source.
        let Some((sym, path)) = line.split_once(' ') else { return };
        match sym {
            "=" => self.matching += 1,
            "+" => self.missing_on_dst.push(path),
            "-" => self.missing_on_src.push(path),
            "*" => self.differ.push(path),
            "!" => self.failed.push(path),
            _ => {}
        }
    }

    fn total(&self) -> usize {
        self.matching + self.missing_on_dst.count + self.missing_on_src.count + self.differ.count + self.failed.count
    }
}

/// What `rclone check` logged on stderr.
#[derive(Default)]
struct Log {
    /// Why a given file differs or could not be checked.
    reasons: HashMap<String, String>,
    /// Errors about a whole folder or remote ("directory not found"…).
    errors: Vec<String>,
    /// No hash in common: only sizes were compared.
    size_only: bool,
    other_lines: Vec<String>,
}

impl Log {
    fn add_line(&mut self, line: &str, v: Option<&Value>) {
        let Some(v) = v else {
            if !line.trim().is_empty() {
                self.other_lines.push(line.to_string());
            }
            return;
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        let (level, msg, object) = (s("level"), s("msg"), s("object"));
        if msg.contains("No common hash") {
            self.size_only = true;
        }
        if level != "error" && level != "critical" {
            return;
        }
        if s("objectType").ends_with("Object") {
            // "file not in …" just restates which list the file is in.
            if !msg.starts_with("file not in") && self.reasons.len() < REASON_LIMIT {
                self.reasons.insert(object.to_string(), msg.to_string());
            }
        } else if self.errors.len() < 50 {
            self.errors.push(msg.to_string());
        }
    }
}

fn problem_summary(c: &Combined, log: &Log, one_way: bool) -> Option<String> {
    let mut parts = vec![];
    if c.missing_on_dst.count > 0 {
        parts.push(format!("{} faltan en el destino", c.missing_on_dst.count));
    }
    if c.differ.count > 0 {
        parts.push(format!("{} distintos", c.differ.count));
    }
    if !one_way && c.missing_on_src.count > 0 {
        parts.push(format!("{} solo en el destino", c.missing_on_src.count));
    }
    if c.failed.count > 0 {
        parts.push(format!("{} no comprobados", c.failed.count));
    }
    if let Some(e) = log.errors.first() {
        parts.push(e.clone());
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

pub struct Compares {
    /// Running comparisons by caller token, so each one can be cancelled on its own.
    running: Mutex<HashMap<String, Child>>,
    /// Tokens cancelled before their comparison had started: closing the
    /// window right away can send the cancel ahead of the run itself.
    cancelled: Mutex<HashSet<String>>,
}

impl Compares {
    pub fn new() -> Self {
        Self { running: Mutex::new(HashMap::new()), cancelled: Mutex::new(HashSet::new()) }
    }

    pub fn run(&self, task: &Task, log: Option<&LogTarget>, token: &str, binary: &str, settings: &Settings) -> Result<Outcome, String> {
        task.validate()?;
        if task.mode != "check" {
            return Err("Esta tarea no es una comparación.".into());
        }
        if self.cancelled.lock().unwrap().remove(token) {
            return Err(CANCELLED.into());
        }
        let mut writer = LogWriter::open(log, &format!("{} (check)", task.name))?;
        let mut cmd = cli_command(binary, settings, &check_args(task));
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("No se pudo ejecutar rclone: {e}"))?;
        let stdout = child.stdout.take().ok_or("Sin salida de rclone")?;
        let stderr = child.stderr.take().ok_or("Sin salida de rclone")?;
        {
            // Checked under the same lock `cancel` takes, so a cancel can't slip in between.
            let mut running = self.running.lock().unwrap();
            if self.cancelled.lock().unwrap().remove(token) {
                drop(running);
                let _ = child.kill();
                let _ = child.wait();
                writer.finish("Cancelada");
                return Err(CANCELLED.into());
            }
            running.insert(token.to_string(), child);
        }

        // Both pipes must be drained at once or rclone can block on a full one.
        let log_reader = std::thread::spawn(move || {
            let mut log = Log::default();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let v = serde_json::from_str::<Value>(&line).ok();
                writer.line(&line, v.as_ref());
                log.add_line(&line, v.as_ref());
            }
            (log, writer)
        });
        let mut combined = Combined::default();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            combined.add_line(&line);
        }
        let (log, mut writer) = log_reader.join().map_err(|_| "Error leyendo la salida de rclone")?;

        let child = self.running.lock().unwrap().remove(token);
        let status = match child {
            Some(mut c) => c.wait().ok(),
            None => {
                writer.finish("Cancelada");
                return Err(CANCELLED.into());
            }
        };
        if let Some(st) = status {
            // Exit code 1 just means "differences found"; anything else with no output is a failure.
            if !st.success() && combined.total() == 0 && log.errors.is_empty() {
                let detail = log.other_lines.last().cloned().unwrap_or_else(|| format!("rclone terminó con {st}"));
                writer.finish(&format!("Error: {detail}"));
                return Err(detail);
            }
        }

        let problem = problem_summary(&combined, &log, task.one_way);
        writer.finish(problem.as_deref().map_or("Todo coincide".to_string(), |p| format!("Diferencias: {p}")).as_str());
        let r = &log.reasons;
        let result = json!({
            "oneWay": task.one_way,
            "matchCount": combined.matching,
            "missingOnDst": combined.missing_on_dst.to_json(r),
            "missingOnSrc": combined.missing_on_src.to_json(r),
            "differ": combined.differ.to_json(r),
            "failed": combined.failed.to_json(r),
            "errors": log.errors,
            "sizeOnly": log.size_only,
        });
        Ok(Outcome { result, problem })
    }

    pub fn cancel(&self, token: &str) {
        let mut running = self.running.lock().unwrap();
        match running.remove(token) {
            Some(mut c) => {
                drop(running);
                let _ = c.kill();
                let _ = c.wait();
            }
            None => {
                let mut cancelled = self.cancelled.lock().unwrap();
                // Tokens are random and used once; keep the set from growing without end.
                if cancelled.len() > 100 {
                    cancelled.clear();
                }
                cancelled.insert(token.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tasks::Loc;

    fn task(one_way: bool) -> Task {
        Task {
            name: "x".into(),
            mode: "check".into(),
            src: Loc { fs: "/Users/ana".into(), path: "Fotos".into() },
            dst: Loc { fs: "drive:".into(), path: "Fotos".into() },
            one_way,
            ..Default::default()
        }
    }

    #[test]
    fn one_way_adds_the_flag() {
        assert!(!check_args(&task(false)).contains(&"--one-way".to_string()));
        let a = check_args(&task(true));
        assert_eq!(&a[..3], ["check", "/Users/ana/Fotos", "drive:Fotos"]);
        assert!(a.contains(&"--one-way".to_string()) && a.contains(&"--combined".to_string()));
    }

    #[test]
    fn one_way_ignores_extra_files_in_the_summary() {
        let mut c = Combined::default();
        c.add_line("- solo-destino.txt");
        c.add_line("= igual.txt");
        assert_eq!(problem_summary(&c, &Log::default(), true), None);
        assert_eq!(problem_summary(&c, &Log::default(), false).as_deref(), Some("1 solo en el destino"));
    }

    #[test]
    fn cancel_before_start_wins() {
        let c = Compares::new();
        c.cancel("tok");
        let err = c.run(&task(false), None, "tok", "/nonexistent/rclone", &Settings::default()).err();
        assert_eq!(err.as_deref(), Some(CANCELLED));
        assert!(c.cancelled.lock().unwrap().is_empty());
    }

    #[test]
    fn sorts_combined_lines() {
        let mut c = Combined::default();
        for l in ["= igual.txt", "+ sub/falta.txt", "- solo destino.txt", "* distinto.txt", "! roto.txt", ""] {
            c.add_line(l);
        }
        assert_eq!(c.matching, 1);
        assert_eq!(c.missing_on_dst.paths, ["sub/falta.txt"]);
        assert_eq!(c.missing_on_src.paths, ["solo destino.txt"]);
        assert_eq!(c.differ.paths, ["distinto.txt"]);
        assert_eq!(c.failed.paths, ["roto.txt"]);
        assert_eq!(c.total(), 5);
    }

    #[test]
    fn splits_file_reasons_from_folder_errors() {
        let mut log = Log::default();
        let add = |log: &mut Log, l: &str| log.add_line(l, serde_json::from_str::<Value>(l).ok().as_ref());
        add(&mut log, r#"{"level":"error","msg":"md5 differ","object":"distinto.txt","objectType":"*local.Object"}"#);
        add(&mut log, r#"{"level":"error","msg":"file not in Local file system at b","object":"falta.txt","objectType":"*local.Object"}"#);
        add(&mut log, r#"{"level":"error","msg":"error reading source root directory: directory not found","object":"Local file system at x","objectType":"*local.Fs"}"#);
        add(&mut log, r#"{"level":"notice","msg":"No common hash found - not using a hash for checks","object":"b"}"#);
        assert_eq!(log.reasons.get("distinto.txt").map(String::as_str), Some("md5 differ"));
        assert!(!log.reasons.contains_key("falta.txt"));
        assert_eq!(log.errors, ["error reading source root directory: directory not found"]);
        assert!(log.size_only);
    }
}
