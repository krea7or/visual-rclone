//! Files that failed in a run ("archivos con error"): a hash that does not match
//! after the transfer, a file that changed while it was copied, a permission, a full
//! destination… and, for comparisons, the files that differ or are missing.
//!
//! Every run reads rclone's JSON log with a `Collector`, which keeps the last error
//! of each file and forgets the files that a later attempt copied. What is left is
//! an `IssueSet`, saved with the run. From there the user can retry files (a copy
//! limited with `--files-from-raw`), verify them (`rclone check` on just those
//! files, by hash or byte by byte) or ignore them; each retry or verification is a
//! run of its own whose result goes back to the set. Nothing happens by itself.
//! Office files that SharePoint rewrote on arrival get a category of their own (see
//! sharepoint.rs): they are verified by existence and retried without size or hash checks.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::compare;
use crate::settings::{read_json, write_json};
use crate::sharepoint;

/// Files kept per run; beyond that only the count (the log has the rest).
pub const MAX_ITEMS: usize = 10_000;
const MAX_GENERAL: usize = 30;
/// Files per verification: a comparison lists only this many paths of each kind.
pub const MAX_VERIFY: usize = compare::LIST_LIMIT;

/// "retry": transfer again from the source. "verify": compare with the source
/// without changing anything. "ignore": leave it as it is.
pub const ACTIONS: [&str; 3] = ["retry", "verify", "ignore"];

/// Kinds of problem, most telling first: when a file fails in several ways, the
/// first one in this list is the one shown.
const CATEGORIES: [&str; 13] =
    ["integrity", "sharepoint", "changed", "delete", "permission", "space", "unsupported", "notfound", "network", "differ", "missing", "unchecked", "other"];

/// Categories that a copy from the source cannot fix (a file the destination could not delete).
pub fn fixable(category: &str) -> bool {
    category != "delete"
}

fn rank(category: &str) -> usize {
    CATEGORIES.iter().position(|c| *c == category).unwrap_or(CATEGORIES.len())
}

/// What kind of problem an rclone error message describes.
pub fn classify(msg: &str) -> &'static str {
    let m = msg.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
    if has(&["corrupted on transfer", "hashes differ", "hash differ"]) {
        "integrity"
    } else if has(&["source file is being updated"]) {
        "changed"
    } else if has(&["couldn't delete", "failed to delete"]) {
        "delete"
    } else if has(&["permission denied", "access denied", "operation not permitted", "forbidden", "insufficientpermissions", "not authorized", "unauthorized"]) {
        "permission"
    } else if has(&["no space left", "quota", "insufficient storage", "storage full", "disk full", "not enough space"]) {
        "space"
    } else if has(&["name too long", "path too long", "invalid name", "illegal", "invalid character", "invalid argument", "file too large", "too large"]) {
        "unsupported"
    } else if has(&["not found", "no such file", "does not exist", "doesn't exist"]) {
        "notfound"
    } else if has(&[
        "timeout", "timed out", "connection reset", "connection refused", "broken pipe", "eof", "rate limit", "ratelimit",
        "too many requests", "429", "internal server error", "bad gateway", "service unavailable", "gateway timeout", "tls",
        "dial tcp", "no route to host", "network", "temporar",
    ]) {
        "network"
    } else {
        "other"
    }
}

/// What rclone logs at INFO when a file arrived: "Copied (new)", "Moved (server-side)"…
fn is_transfer_done(msg: &str) -> bool {
    msg.starts_with("Copied") || msg.starts_with("Moved") || msg.starts_with("Multi-thread Copied")
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Issue {
    /// Relative to the source and destination folders.
    pub path: String,
    /// One of `CATEGORIES`.
    pub category: String,
    /// rclone's last message about it.
    pub message: String,
    /// Transfers that failed: the run itself plus each retry.
    pub attempts: u32,
    /// "" pending, "fixing" (a retry or verification is running), "fixed",
    /// "ignored" or "stale" (a later run of the same task replaced this list).
    pub status: String,
    /// What happened last, in words: "Se reintentó y volvió a fallar"…
    pub note: String,
}

/// The files with errors of one run.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct IssueSet {
    pub uid: String,
    /// Runs with the same key repeat the same work (same task, or same copy from the
    /// explorer): a new full run replaces the pending files of the older ones.
    pub key: String,
    pub label: String,
    /// "copy" | "move" | "sync" | "check"
    pub kind: String,
    pub origin: String,
    pub src: String,
    pub dst: String,
    pub log_path: Option<String>,
    /// The source or the destination is on SharePoint (see sharepoint.rs).
    pub sharepoint: bool,
    /// Errors not tied to one file: a folder that could not be read, a remote that did not answer…
    pub general: Vec<String>,
    /// Files with errors beyond `MAX_ITEMS`, not listed.
    pub more: usize,
    pub items: Vec<Issue>,
}

/// What the job list shows about a run's files with errors.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct IssueInfo {
    pub total: usize,
    pub pending: usize,
    pub fixing: usize,
    pub fixed: usize,
    pub general: usize,
}

impl IssueSet {
    pub fn info(&self) -> IssueInfo {
        let count = |s: &str| self.items.iter().filter(|i| i.status == s).count();
        IssueInfo {
            total: self.items.len() + self.more,
            pending: count(""),
            fixing: count("fixing"),
            fixed: count("fixed"),
            general: self.general.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.general.is_empty() && self.more == 0
    }
}

/// Reads one run's JSON log and keeps what went wrong.
#[derive(Default)]
pub struct Collector {
    /// Last problem of each file, in the order they first failed.
    items: Vec<Issue>,
    index: HashMap<String, usize>,
    general: Vec<String>,
    more: usize,
    /// Files that arrived. Only tracked for retries, which list a few files: a full
    /// run could copy millions.
    done: Option<HashSet<String>>,
    /// Files beyond `MAX_ITEMS` that `transferred` already counted in `more`.
    overflow: HashSet<String>,
}

impl Collector {
    /// A collector that also remembers which files arrived.
    pub fn tracking_done() -> Self {
        Self { done: Some(HashSet::new()), ..Default::default() }
    }

    pub fn line(&mut self, v: &Value) {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        let (level, msg, object) = (s("level"), s("msg").trim(), s("object"));
        let is_file = !object.is_empty() && s("objectType").contains("Object");
        match level {
            "error" | "critical" if is_file => self.file_error(object, msg),
            "error" | "critical" => {
                // "Attempt 1/3 failed with 2 errors and: …" only repeats the last error.
                if msg.starts_with("Attempt ") {
                    return;
                }
                let line = if object.is_empty() { msg.to_string() } else { format!("{object}: {msg}") };
                if self.general.len() < MAX_GENERAL && !self.general.contains(&line) {
                    self.general.push(line);
                }
            }
            "info" if is_file && is_transfer_done(msg) => self.file_done(object),
            _ => {}
        }
    }

    /// One entry of rclone's `core/transferred`, for the explorer's jobs in the rcd,
    /// which have no log of their own. rclone keeps only the latest entries and the
    /// list is read again on every pass, so the same entry can come more than once:
    /// applying it again changes nothing.
    pub fn transferred(&mut self, path: &str, error: &str, checked: bool) {
        if !error.trim().is_empty() {
            if self.items.len() >= MAX_ITEMS && !self.index.contains_key(path) {
                if self.overflow.insert(path.to_string()) {
                    self.more += 1;
                }
                return;
            }
            self.file_error(path, error.trim());
        } else if !checked {
            self.file_done(path);
        }
    }

    fn file_error(&mut self, path: &str, msg: &str) {
        if let Some(done) = &mut self.done {
            done.remove(path);
        }
        let category = classify(msg);
        match self.index.get(path) {
            Some(&k) => {
                let it = &mut self.items[k];
                if it.status == "gone" || rank(category) <= rank(&it.category) {
                    it.category = category.into();
                    it.message = msg.into();
                    it.status.clear();
                }
            }
            None if self.items.len() < MAX_ITEMS => {
                self.index.insert(path.to_string(), self.items.len());
                self.items.push(Issue { path: path.into(), category: category.into(), message: msg.into(), attempts: 1, ..Default::default() });
            }
            None => self.more += 1,
        }
    }

    /// The file arrived: a later attempt copied it after all.
    fn file_done(&mut self, path: &str) {
        if let Some(done) = &mut self.done {
            done.insert(path.to_string());
        }
        if let Some(&k) = self.index.get(path) {
            self.items[k].status = "gone".into();
        }
    }

    fn problem(&self, path: &str) -> Option<&Issue> {
        self.index.get(path).map(|&k| &self.items[k]).filter(|i| i.status != "gone")
    }

    /// The run's set. When rclone finished well, earlier attempts' general errors no longer matter.
    pub fn into_set(self, base: IssueSet, run_ok: bool) -> IssueSet {
        let items: Vec<Issue> = self
            .items
            .into_iter()
            .filter(|i| i.status != "gone")
            .map(|i| Issue { category: sharepoint::category(base.sharepoint, &i.path, &i.category).into(), ..i })
            .collect();
        IssueSet { general: if run_ok { vec![] } else { self.general }, more: self.more, items, ..base }
    }
}

/// The problems a comparison found, as a set to work on.
pub fn from_compare(base: IssueSet, c: &compare::Combined, log: &compare::Log) -> IssueSet {
    let mut items = vec![];
    let mut more = 0;
    for (category, paths, count) in c.problems() {
        more += count - paths.len();
        for p in paths {
            if items.len() >= MAX_ITEMS {
                more += 1;
                continue;
            }
            let message = log.reason(p).map(String::from).unwrap_or_else(|| default_message(category).into());
            let category = sharepoint::category(base.sharepoint, p, category);
            items.push(Issue { path: p.clone(), category: category.into(), message, ..Default::default() });
        }
    }
    IssueSet { general: log.errors().iter().take(MAX_GENERAL).cloned().collect(), more, items, ..base }
}

fn default_message(category: &str) -> &'static str {
    match category {
        "differ" => "Distinto en el origen y en el destino",
        "missing" => "Falta en el destino",
        "unchecked" => "No se pudo comprobar",
        _ => "",
    }
}

/// A retry or verification of some files of run `parent`.
#[derive(Debug, Clone)]
pub struct FixOf {
    pub parent: String,
    pub action: String,
    pub paths: Vec<String>,
    /// Verify by downloading both sides and comparing their bytes.
    pub download: bool,
    /// Office files that SharePoint rewrites: a verification only checks that they
    /// are in the destination, and a retry keeps them whatever their size or hash.
    pub lenient: bool,
}

/// How a retry or verification run ended.
pub struct RunEnd {
    pub stopped: bool,
    pub ok: bool,
    pub error: String,
}

/// What a retry or verification says about one file.
#[derive(Debug, PartialEq)]
pub struct FixResult {
    pub path: String,
    /// "fixed" or "" (still pending).
    pub status: &'static str,
    /// A new problem: (category, message).
    pub problem: Option<(String, String)>,
    /// A transfer was attempted and failed.
    pub failed_attempt: bool,
    pub note: String,
}

impl FixResult {
    fn new(path: &str, status: &'static str, note: impl Into<String>) -> Self {
        Self { path: path.into(), status, problem: None, failed_attempt: false, note: note.into() }
    }
}

/// Retrying copies the listed files again; rclone checks the hash of each one it transfers.
pub fn retry_results(fix: &FixOf, c: &Collector, end: &RunEnd) -> Vec<FixResult> {
    let done = c.done.as_ref();
    fix.paths
        .iter()
        .map(|p| {
            if end.stopped {
                return FixResult::new(p, "", "Se detuvo el reintento.");
            }
            if let Some(i) = c.problem(p) {
                return FixResult {
                    problem: Some((i.category.clone(), i.message.clone())),
                    failed_attempt: true,
                    ..FixResult::new(p, "", "Se reintentó y volvió a fallar.")
                };
            }
            if done.is_some_and(|d| d.contains(p)) {
                return FixResult::new(
                    p,
                    "fixed",
                    if fix.lenient {
                        "Se reintentó y está en el destino. SharePoint lo modificó al recibirlo, así que no se comprobó el tamaño ni el hash."
                    } else {
                        "Se reintentó y llegó bien."
                    },
                );
            }
            if !end.ok {
                return FixResult { failed_attempt: true, ..FixResult::new(p, "", format!("El reintento falló: {}", end.error)) };
            }
            FixResult {
                problem: Some(("notfound".into(), "No está en el origen".into())),
                ..FixResult::new(p, "", "rclone no lo encontró en el origen al reintentar.")
            }
        })
        .collect()
}

/// Verifying compares the listed files with the source, without changing anything.
pub fn verify_results(fix: &FixOf, c: Option<&compare::Combined>, log: &compare::Log, end: &RunEnd) -> Vec<FixResult> {
    let same: HashSet<&str> = c.map(|c| c.matching_paths().iter().map(String::as_str).collect()).unwrap_or_default();
    let mut problems: HashMap<&str, &'static str> = HashMap::new();
    if let Some(c) = c {
        for (category, paths, _) in c.problems() {
            for p in paths {
                problems.insert(p, category);
            }
        }
    }
    fix.paths
        .iter()
        .map(|p| {
            if end.stopped {
                return FixResult::new(p, "", "Se detuvo la verificación.");
            }
            if same.contains(p.as_str()) {
                return if fix.lenient {
                    FixResult::new(p, "fixed", "Está en el destino. SharePoint cambia el tamaño y el hash de los archivos de Office al recibirlos, así que solo se comprobó que exista.")
                } else if fix.download {
                    FixResult::new(p, "fixed", "Verificado byte a byte: es igual al origen.")
                } else if log.size_only() {
                    FixResult::new(p, "", "Tiene el mismo tamaño, pero estas ubicaciones no comparten ningún hash: verifícalo byte a byte para asegurarte.")
                } else {
                    FixResult::new(p, "fixed", "Verificado por hash: es igual al origen.")
                };
            }
            if fix.lenient && problems.get(p.as_str()) == Some(&"missing") {
                return FixResult::new(p, "", "No está en el destino: rclone descartó la copia porque SharePoint la modificó al recibirla. Reinténtalo: se copiará sin comprobar el tamaño ni el hash.");
            }
            if let Some(category) = problems.get(p.as_str()) {
                let message = log.reason(p).map(String::from).unwrap_or_else(|| default_message(category).into());
                return FixResult { problem: Some((category.to_string(), message)), ..FixResult::new(p, "", "Se verificó y sigue sin coincidir.") };
            }
            if c.is_none_or(|c| c.total() == 0) && !end.ok {
                return FixResult::new(p, "", format!("No se pudo verificar: {}", end.error));
            }
            FixResult {
                problem: Some(("notfound".into(), "No está en el origen".into())),
                ..FixResult::new(p, "", "No se encontró en el origen al verificar.")
            }
        })
        .collect()
}

/// The rclone command for a retry or verification of the files listed in `list`.
/// A retry uses `--ignore-times` so the files are transferred even if they look the same.
pub fn fix_args(set: &IssueSet, fix: &FixOf, list: &Path) -> Vec<String> {
    let files = ["--files-from-raw".to_string(), list.display().to_string()];
    let mut a: Vec<String> = if fix.action == "verify" {
        let mut a = vec!["check".into(), set.src.clone(), set.dst.clone()];
        a.extend(files);
        a.extend(["--one-way", "--combined", "-"].map(String::from));
        if fix.lenient {
            a.extend(sharepoint::lenient_flags(true).map(String::from));
        } else if fix.download {
            a.push("--download".into());
        }
        a
    } else {
        let mut a = vec![retry_verb(set).into(), set.src.clone(), set.dst.clone()];
        a.extend(files);
        a.push("--ignore-times".into());
        if fix.lenient {
            a.extend(sharepoint::lenient_flags(false).map(String::from));
        }
        a
    };
    let level = if fix.action == "verify" { "NOTICE" } else { "INFO" };
    a.extend(["--use-json-log", "--log-level", level, "--stats", "1s", "--stats-log-level", "NOTICE"].map(String::from));
    a
}

/// A move is retried as a move, so the file leaves the source once it arrives; the rest as copies.
pub fn retry_verb(set: &IssueSet) -> &'static str {
    if set.kind == "move" { "move" } else { "copy" }
}

/// Issue sets by job uid, saved while their job is in the history.
pub struct Issues {
    sets: Mutex<HashMap<String, IssueSet>>,
    file: PathBuf,
}

impl Issues {
    pub fn load(file: PathBuf) -> Self {
        let mut sets: HashMap<String, IssueSet> = read_json(&file);
        for i in sets.values_mut().flat_map(|s| s.items.iter_mut()).filter(|i| i.status == "fixing") {
            i.status.clear();
            i.note = "Se interrumpió al cerrarse la app.".into();
        }
        Self { sets: Mutex::new(sets), file }
    }

    fn persist(&self, sets: &HashMap<String, IssueSet>) {
        let _ = write_json(&self.file, sets);
    }

    /// Saves a finished run's set. A complete run also replaces the pending files of
    /// earlier runs of the same work: it tried them all again.
    pub fn record(&self, set: IssueSet, supersedes: bool) {
        let mut sets = self.sets.lock().unwrap();
        if supersedes && !set.key.is_empty() {
            for old in sets.values_mut().filter(|s| s.key == set.key && s.uid != set.uid) {
                for i in old.items.iter_mut().filter(|i| i.status.is_empty()) {
                    i.status = "stale".into();
                    i.note = "Una ejecución posterior de la misma tarea volvió a intentarlo.".into();
                }
            }
        }
        if !set.is_empty() {
            sets.insert(set.uid.clone(), set);
        }
        self.persist(&sets);
    }

    pub fn info(&self, uid: &str) -> Option<IssueInfo> {
        self.sets.lock().unwrap().get(uid).map(IssueSet::info)
    }

    pub fn get(&self, uid: &str) -> Option<IssueSet> {
        self.sets.lock().unwrap().get(uid).cloned()
    }

    pub fn has_pending(&self, uid: &str) -> bool {
        self.info(uid).is_some_and(|i| i.pending + i.fixing > 0)
    }

    /// Sets the status of files of run `uid` that are still pending (or, with
    /// `from_fixing`, being fixed). Returns the paths it changed.
    pub fn mark(&self, uid: &str, paths: &[String], status: &str, note: &str, from_fixing: bool) -> Vec<String> {
        let mut sets = self.sets.lock().unwrap();
        let Some(s) = sets.get_mut(uid) else { return vec![] };
        let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let from = if from_fixing { "fixing" } else { "" };
        let mut changed = vec![];
        for i in s.items.iter_mut().filter(|i| i.status == from && wanted.contains(i.path.as_str())) {
            i.status = status.into();
            i.note = note.into();
            changed.push(i.path.clone());
        }
        self.persist(&sets);
        changed
    }

    /// Records what a retry or verification found.
    pub fn finish_fix(&self, uid: &str, results: Vec<FixResult>) {
        let mut sets = self.sets.lock().unwrap();
        let Some(s) = sets.get_mut(uid) else { return };
        let by_path: HashMap<&str, &FixResult> = results.iter().map(|r| (r.path.as_str(), r)).collect();
        for i in s.items.iter_mut().filter(|i| i.status == "fixing") {
            let Some(r) = by_path.get(i.path.as_str()) else { continue };
            i.status = r.status.into();
            i.note = r.note.clone();
            if let Some((category, message)) = &r.problem {
                i.category = sharepoint::category(s.sharepoint, &i.path, category).into();
                i.message = message.clone();
            }
            if r.failed_attempt {
                i.attempts += 1;
            }
        }
        self.persist(&sets);
    }

    /// Drops the sets of jobs that left the history.
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        let mut sets = self.sets.lock().unwrap();
        let before = sets.len();
        sets.retain(|uid, _| keep(uid));
        if sets.len() != before {
            self.persist(&sets);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn collect(c: &mut Collector, lines: &[Value]) {
        for l in lines {
            c.line(l);
        }
    }

    #[test]
    fn classifies_rclone_messages() {
        let cases = [
            ("corrupted on transfer: md5 hashes differ src(Local file system at /a) \"x\" vs dst(drive) \"y\"", "integrity"),
            ("corrupted on transfer: sizes differ src(a) 10 vs dst(b) 12", "integrity"),
            ("Failed to copy: can't copy - source file is being updated (size changed from 10 to 12)", "changed"),
            ("Failed to copy: failed to open source object: open /x/y.txt: permission denied", "permission"),
            ("Couldn't delete: remove /x: permission denied", "delete"),
            ("Failed to copy: googleapi: Error 403: The user's Drive storage quota has been exceeded., storageQuotaExceeded", "space"),
            ("Failed to copy: open /Volumes/USB/a.mov: file too large", "unsupported"),
            ("Failed to copy: object not found", "notfound"),
            ("Failed to copy: Post \"https://x\": dial tcp: i/o timeout", "network"),
            ("Failed to copy: something odd", "other"),
        ];
        for (msg, want) in cases {
            assert_eq!(classify(msg), want, "{msg}");
        }
    }

    /// Lines as rclone v1.72 writes them with `--use-json-log --log-level INFO` and `--retries 2`.
    #[test]
    fn keeps_what_still_failed_at_the_end() {
        let mut c = Collector::default();
        collect(
            &mut c,
            &[
                json!({"level":"error","msg":"Failed to copy: failed to open source object: open /s/sub/noperm.txt: permission denied","object":"sub/noperm.txt","objectType":"*local.Object"}),
                json!({"level":"error","msg":"corrupted on transfer: md5 hashes differ src(a) \"1\" vs dst(b) \"2\"","object":"video.mov","objectType":"*drive.Object"}),
                json!({"level":"error","msg":"Failed to copy: corrupted on transfer: md5 hashes differ","object":"video.mov","objectType":"*local.Object"}),
                json!({"level":"info","msg":"Copied (new)","size":5,"object":"ok.txt","objectType":"*local.Object"}),
                json!({"level":"error","msg":"Failed to update directory timestamp or metadata: chtimes /d/sub: no such file or directory","object":"sub","objectType":"string"}),
                json!({"level":"error","msg":"Attempt 1/2 failed with 3 errors and: failed to set directory modtime"}),
                // The second attempt copies the video after all; the other file fails again.
                json!({"level":"info","msg":"Copied (new)","size":9,"object":"video.mov","objectType":"*local.Object"}),
                json!({"level":"error","msg":"Failed to copy: failed to open source object: open /s/sub/noperm.txt: permission denied","object":"sub/noperm.txt","objectType":"*local.Object"}),
                json!({"level":"error","msg":"Failed to update directory timestamp or metadata: chtimes /d/sub: no such file or directory","object":"sub","objectType":"string"}),
            ],
        );
        let set = c.into_set(IssueSet::default(), false);
        assert_eq!(set.items.len(), 1);
        assert_eq!((set.items[0].path.as_str(), set.items[0].category.as_str()), ("sub/noperm.txt", "permission"));
        assert_eq!(set.general, ["sub: Failed to update directory timestamp or metadata: chtimes /d/sub: no such file or directory"]);
    }

    /// Entries of `core/transferred` for a move run in the rcd, read on two passes.
    #[test]
    fn reads_the_transfers_of_an_rcd_job() {
        let mut c = Collector::default();
        let first = [
            ("a/noperm.txt", "couldn't copy from /s/a/noperm.txt to /d/a/noperm.txt.partial: permission denied", false),
            ("ok.txt", "", false),
            ("same.txt", "", true),
            ("moved.txt", "", false),
        ];
        let second = [("moved.txt", "Couldn't delete: remove /s/moved.txt: permission denied", true), ("late.txt", "", false)];
        for (p, e, checked) in first {
            c.transferred(p, e, checked);
        }
        // The next pass sees the same entries again, and newer ones.
        for (p, e, checked) in first.iter().chain(second.iter()) {
            c.transferred(p, e, *checked);
        }
        let set = c.into_set(IssueSet::default(), false);
        let got: Vec<(&str, &str)> = set.items.iter().map(|i| (i.path.as_str(), i.category.as_str())).collect();
        assert_eq!(got, [("a/noperm.txt", "permission"), ("moved.txt", "delete")]);
        assert!(set.items.iter().all(|i| i.attempts == 1));
        assert!(set.general.is_empty());
    }

    #[test]
    fn the_most_telling_error_wins() {
        let mut c = Collector::default();
        collect(
            &mut c,
            &[
                json!({"level":"error","msg":"corrupted on transfer: md5 hashes differ","object":"a","objectType":"*s3.Object"}),
                json!({"level":"error","msg":"Failed to copy: something odd","object":"a","objectType":"*local.Object"}),
            ],
        );
        let set = c.into_set(IssueSet::default(), true);
        assert_eq!(set.items[0].category, "integrity");
        assert!(set.general.is_empty());
    }

    fn fix(action: &str, paths: &[&str]) -> FixOf {
        FixOf { parent: "u".into(), action: action.into(), paths: paths.iter().map(|p| p.to_string()).collect(), download: false, lenient: false }
    }

    #[test]
    fn retry_results_need_proof_that_the_file_arrived() {
        let mut c = Collector::tracking_done();
        collect(
            &mut c,
            &[
                json!({"level":"info","msg":"Copied (replaced existing)","object":"bien.txt","objectType":"*local.Object"}),
                json!({"level":"error","msg":"corrupted on transfer: sha1 hashes differ","object":"mal.txt","objectType":"*b2.Object"}),
            ],
        );
        let end = RunEnd { stopped: false, ok: false, error: "1 error".into() };
        let r = retry_results(&fix("retry", &["bien.txt", "mal.txt", "borrado.txt"]), &c, &end);
        assert_eq!(r[0].status, "fixed");
        assert_eq!((r[1].status, r[1].problem.as_ref().map(|p| p.0.as_str()), r[1].failed_attempt), ("", Some("integrity"), true));
        assert_eq!(r[2].status, "");
        let ok = RunEnd { stopped: false, ok: true, error: String::new() };
        let r = retry_results(&fix("retry", &["borrado.txt"]), &c, &ok);
        assert_eq!(r[0].problem.as_ref().map(|p| p.0.as_str()), Some("notfound"));
        let stopped = RunEnd { stopped: true, ok: false, error: String::new() };
        assert!(retry_results(&fix("retry", &["bien.txt"]), &c, &stopped)[0].note.contains("detuvo"));
    }

    #[test]
    fn verify_results_by_hash_size_or_bytes() {
        let mut c = compare::Combined::default();
        for l in ["= igual.txt", "* distinto.txt", "+ falta.txt"] {
            c.add_line(l);
        }
        let mut log = compare::Log::default();
        let l = r#"{"level":"error","msg":"md5 differ","object":"distinto.txt","objectType":"*local.Object"}"#;
        log.add_line(l, serde_json::from_str::<Value>(l).ok().as_ref());
        let end = RunEnd { stopped: false, ok: false, error: String::new() };
        let r = verify_results(&fix("verify", &["igual.txt", "distinto.txt", "falta.txt", "fuera.txt"]), Some(&c), &log, &end);
        assert_eq!(r[0].status, "fixed");
        assert_eq!(r[1].problem, Some(("differ".into(), "md5 differ".into())));
        assert_eq!(r[2].problem, Some(("missing".into(), "Falta en el destino".into())));
        assert_eq!(r[3].problem.as_ref().map(|p| p.0.as_str()), Some("notfound"));
        // Without a hash in common, the same size proves nothing.
        let mut size_log = compare::Log::default();
        let l = r#"{"level":"notice","msg":"No common hash found - not using a hash for checks"}"#;
        size_log.add_line(l, serde_json::from_str::<Value>(l).ok().as_ref());
        assert_eq!(verify_results(&fix("verify", &["igual.txt"]), Some(&c), &size_log, &end)[0].status, "");
        let bytes = FixOf { download: true, ..fix("verify", &["igual.txt"]) };
        assert_eq!(verify_results(&bytes, Some(&c), &size_log, &end)[0].status, "fixed");
    }

    #[test]
    fn fix_commands() {
        let set = IssueSet { kind: "move".into(), src: "/a".into(), dst: "r:b".into(), ..Default::default() };
        let a = fix_args(&set, &fix("retry", &["x"]), Path::new("/t/l.txt"));
        assert_eq!(&a[..6], ["move", "/a", "r:b", "--files-from-raw", "/t/l.txt", "--ignore-times"]);
        let set = IssueSet { kind: "sync".into(), ..set };
        assert_eq!(fix_args(&set, &fix("retry", &["x"]), Path::new("/t/l.txt"))[0], "copy");
        let a = fix_args(&set, &FixOf { download: true, ..fix("verify", &["x"]) }, Path::new("/t/l.txt"));
        assert_eq!(&a[..9], ["check", "/a", "r:b", "--files-from-raw", "/t/l.txt", "--one-way", "--combined", "-", "--download"]);
    }

    /// Office files that SharePoint rewrote: their own category, checked by existence
    /// and retried without size or hash checks.
    #[test]
    fn office_files_rewritten_by_sharepoint() {
        let mut c = Collector::default();
        collect(
            &mut c,
            &[
                json!({"level":"error","msg":"corrupted on transfer: sizes differ src(a) 10 vs dst(b) 12","object":"Informe.docx","objectType":"*onedrive.Object"}),
                json!({"level":"error","msg":"corrupted on transfer: sizes differ src(a) 10 vs dst(b) 12","object":"foto.jpg","objectType":"*onedrive.Object"}),
            ],
        );
        let base = IssueSet { sharepoint: true, kind: "copy".into(), src: "a:".into(), dst: "b:".into(), ..Default::default() };
        let set = c.into_set(base.clone(), false);
        let got: Vec<(&str, &str)> = set.items.iter().map(|i| (i.path.as_str(), i.category.as_str())).collect();
        assert_eq!(got, [("Informe.docx", "sharepoint"), ("foto.jpg", "integrity")]);

        let lenient = |action: &str| FixOf { lenient: true, download: false, ..fix(action, &["Informe.docx"]) };
        let a = fix_args(&base, &lenient("verify"), Path::new("/t/l.txt"));
        assert!(a.contains(&"--size-only".into()) && a.contains(&"--ignore-size".into()) && !a.contains(&"--download".into()));
        let a = fix_args(&base, &lenient("retry"), Path::new("/t/l.txt"));
        assert!(a.contains(&"--ignore-size".into()) && a.contains(&"--ignore-checksum".into()));

        let end = RunEnd { stopped: false, ok: true, error: String::new() };
        let mut found = compare::Combined::default();
        found.add_line("= Informe.docx");
        let r = verify_results(&lenient("verify"), Some(&found), &compare::Log::default(), &end);
        assert_eq!(r[0].status, "fixed");
        // rclone discarded the copy: it stays a SharePoint file, to retry.
        let mut gone = compare::Combined::default();
        gone.add_line("+ Informe.docx");
        let r = verify_results(&lenient("verify"), Some(&gone), &compare::Log::default(), &end);
        assert_eq!((r[0].status, r[0].problem.is_none()), ("", true));

        let mut done = Collector::tracking_done();
        done.line(&json!({"level":"info","msg":"Copied (new)","object":"Informe.docx","objectType":"*onedrive.Object"}));
        let r = retry_results(&lenient("retry"), &done, &end);
        assert!(r[0].status == "fixed" && r[0].note.contains("SharePoint"));

        // A plain retry that fails the same way keeps the file in the SharePoint group.
        let dir = std::env::temp_dir().join(format!("vr-sp-{}", crate::rclone::random_hex(4)));
        let issues = Issues::load(dir.join("issues.json"));
        issues.record(IssueSet { uid: "u".into(), ..set }, true);
        issues.mark("u", &["Informe.docx".into()], "fixing", "", false);
        issues.finish_fix(
            "u",
            vec![FixResult { problem: Some(("integrity".into(), "sizes differ".into())), ..FixResult::new("Informe.docx", "", "otra vez") }],
        );
        assert_eq!(issues.get("u").unwrap().items[0].category, "sharepoint");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_run_replaces_pending_files_of_older_ones() {
        let dir = std::env::temp_dir().join(format!("vr-issues-{}", crate::rclone::random_hex(4)));
        let issues = Issues::load(dir.join("issues.json"));
        let item = |p: &str| Issue { path: p.into(), category: "network".into(), attempts: 1, ..Default::default() };
        issues.record(IssueSet { uid: "u1".into(), key: "task:t".into(), items: vec![item("a"), item("b")], ..Default::default() }, true);
        assert_eq!(issues.mark("u1", &["a".into()], "ignored", "Ignorado", false), ["a"]);
        assert_eq!(issues.mark("u1", &["b".into()], "fixing", "", false), ["b"]);
        issues.finish_fix("u1", vec![FixResult { failed_attempt: true, ..FixResult::new("b", "", "otra vez") }]);
        let s = issues.get("u1").unwrap();
        assert_eq!((s.items[1].status.as_str(), s.items[1].attempts), ("", 2));
        // A clean new run of the same task: nothing left pending in the old one, nothing saved for the new one.
        issues.record(IssueSet { uid: "u2".into(), key: "task:t".into(), ..Default::default() }, true);
        assert_eq!(issues.get("u1").unwrap().items.iter().map(|i| i.status.as_str()).collect::<Vec<_>>(), ["ignored", "stale"]);
        assert!(!issues.has_pending("u1") && issues.get("u2").is_none());
        let reloaded = Issues::load(dir.join("issues.json"));
        assert_eq!(reloaded.info("u1").map(|i| i.total), Some(2));
        let _ = std::fs::remove_dir_all(dir);
    }
}
