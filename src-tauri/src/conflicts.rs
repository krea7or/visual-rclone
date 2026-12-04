//! Conflicts of copies and moves that ask before overwriting ("Preguntarme").
//!
//! The real run uses `--ignore-existing`, so it never touches a file that already
//! exists in the destination. Next to it runs a dry run of the same copy, logging at
//! DEBUG: every "Skipped copy" for a file that rclone did not first report as
//! "File not found at Destination" is a file it would replace, i.e. a conflict.
//! Conflicts wait here until the user decides, during the run or after it; each
//! batch of decisions runs as its own rclone process limited with `--files-from-raw`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::settings::{read_json, write_json};

/// "overwrite": the source replaces the destination. "keep": nothing changes (when
/// moving, the file stays in the source). "both": the destination's file is renamed
/// with `--suffix` and the source's takes its name.
pub const ACTIONS: [&str; 3] = ["overwrite", "keep", "both"];

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Conflict {
    /// Relative to the source and destination folders.
    pub path: String,
    /// Why rclone would replace it: "Tamaño distinto", "Fecha distinta"…
    pub reason: String,
    /// Empty while pending; then one of `ACTIONS`.
    pub decision: String,
}

/// The conflicts of one run.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ConflictSet {
    pub uid: String,
    pub label: String,
    /// "copy" | "move"
    pub kind: String,
    pub origin: String,
    pub src: String,
    pub dst: String,
    /// The run's log, where the resolutions also write.
    pub log_path: Option<String>,
    /// "live": tell the user at the first conflict. "end": when the run finishes.
    pub ask_when: String,
    pub detecting: bool,
    /// Why the search could not finish, if it didn't.
    pub error: String,
    pub items: Vec<Conflict>,
}

/// What the job list shows about a run's conflicts.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ConflictInfo {
    pub total: usize,
    pub pending: usize,
    pub detecting: bool,
    pub ask_when: String,
    pub error: String,
}

impl ConflictSet {
    pub fn info(&self) -> ConflictInfo {
        ConflictInfo {
            total: self.items.len(),
            pending: self.items.iter().filter(|c| c.decision.is_empty()).count(),
            detecting: self.detecting,
            ask_when: self.ask_when.clone(),
            error: self.error.clone(),
        }
    }
}

/// Reads the JSON log of the dry run and picks out the conflicts.
#[derive(Default)]
pub struct Detector {
    /// Files rclone reported as missing in the destination, until their "Skipped copy".
    new_files: HashSet<String>,
    /// The latest reason rclone gave for a file that differs.
    reasons: HashMap<String, String>,
}

impl Detector {
    pub fn line(&mut self, v: &Value) -> Option<Conflict> {
        let object = v.get("object").and_then(Value::as_str).filter(|o| !o.is_empty())?;
        match v.get("skipped").and_then(Value::as_str) {
            Some("copy") | Some("server-side copy") => {
                let reason = self.reasons.remove(object);
                if self.new_files.remove(object) {
                    return None;
                }
                Some(Conflict { path: object.to_string(), reason: reason.unwrap_or_default(), decision: String::new() })
            }
            // e.g. "update modification time": same content, only the date is fixed.
            Some(_) => {
                self.reasons.remove(object);
                None
            }
            None => {
                let msg = v.get("msg").and_then(Value::as_str).unwrap_or("").trim();
                if msg.starts_with("Need to transfer - File not found at Destination") {
                    self.new_files.insert(object.to_string());
                } else if msg == "Unchanged skipping" {
                    self.reasons.remove(object);
                } else if let Some(r) = reason_of(msg) {
                    self.reasons.insert(object.to_string(), r.to_string());
                }
                None
            }
        }
    }
}

fn reason_of(msg: &str) -> Option<&'static str> {
    if msg.starts_with("Sizes differ") {
        Some("Tamaño distinto")
    } else if msg.starts_with("Modification times differ") {
        Some("Fecha distinta")
    } else if msg.ends_with(" differ") {
        // "md5 differ", "sha1 differ"…
        Some("Contenido distinto")
    } else {
        None
    }
}

/// The dry run that finds conflicts: the same copy, with the same filters.
/// A move is searched as a copy: what would be replaced is the same.
pub fn detect_args(src: &str, dst: &str, filters: &[String], checksum: bool) -> Vec<String> {
    let mut a = vec!["copy".to_string(), src.to_string(), dst.to_string()];
    for f in filters {
        a.push("--filter".into());
        a.push(f.clone());
    }
    if checksum {
        a.push("--checksum".into());
    }
    a.extend(["--dry-run", "--use-json-log", "--log-level", "DEBUG", "--stats", "0"].map(String::from));
    a
}

/// The rclone command that applies one decision to the files listed in `list`.
/// `--ignore-times` makes it transfer them even if they look unchanged by then.
pub fn resolve_args(set: &ConflictSet, list: &Path, keep_both_suffix: Option<&str>) -> Vec<String> {
    let verb = if set.kind == "move" { "move" } else { "copy" };
    let mut a = vec![
        verb.to_string(),
        set.src.clone(),
        set.dst.clone(),
        "--files-from-raw".into(),
        list.display().to_string(),
        "--ignore-times".into(),
    ];
    if let Some(s) = keep_both_suffix {
        a.extend(["--suffix".to_string(), s.to_string(), "--suffix-keep-extension".to_string()]);
    }
    a.extend(["--use-json-log", "--log-level", "INFO", "--stats", "1s", "--stats-log-level", "NOTICE"].map(String::from));
    a
}

/// " (anterior 2026-12-04 1530)": what "keep both" appends to the destination's file
/// name, before the extension. No ":" so it is valid on Windows.
pub fn keep_both_suffix() -> String {
    chrono::Local::now().format(" (anterior %Y-%m-%d %H%M)").to_string()
}

/// Conflict sets by job uid, saved while they matter (until their job leaves the history).
pub struct Conflicts {
    sets: Mutex<HashMap<String, ConflictSet>>,
    file: PathBuf,
    /// Runs whose first conflict has already been announced.
    alerted: Mutex<HashSet<String>>,
}

impl Conflicts {
    pub fn load(file: PathBuf) -> Self {
        let mut sets: HashMap<String, ConflictSet> = read_json(&file);
        for s in sets.values_mut().filter(|s| s.detecting) {
            s.detecting = false;
            s.error = "La búsqueda de conflictos se interrumpió al cerrarse la app.".into();
        }
        let alerted = sets.keys().cloned().collect();
        Self { sets: Mutex::new(sets), file, alerted: Mutex::new(alerted) }
    }

    fn persist(&self, sets: &HashMap<String, ConflictSet>) {
        let _ = write_json(&self.file, sets);
    }

    pub fn begin(&self, set: ConflictSet) {
        self.sets.lock().unwrap().insert(set.uid.clone(), set);
    }

    pub fn add(&self, uid: &str, c: Conflict) {
        if let Some(s) = self.sets.lock().unwrap().get_mut(uid) {
            s.items.push(c);
        }
    }

    /// The search ended. A run without conflicts or errors leaves nothing behind.
    pub fn end(&self, uid: &str, error: Option<String>) {
        let mut sets = self.sets.lock().unwrap();
        if let Some(s) = sets.get_mut(uid) {
            s.detecting = false;
            s.error = error.unwrap_or_default();
            if s.items.is_empty() && s.error.is_empty() {
                sets.remove(uid);
            }
        }
        self.persist(&sets);
    }

    pub fn info(&self, uid: &str) -> Option<ConflictInfo> {
        self.sets.lock().unwrap().get(uid).map(ConflictSet::info)
    }

    pub fn get(&self, uid: &str) -> Option<ConflictSet> {
        self.sets.lock().unwrap().get(uid).cloned()
    }

    pub fn has_pending(&self, uid: &str) -> bool {
        self.info(uid).is_some_and(|i| i.pending > 0)
    }

    /// Records decisions for conflicts that were still pending.
    pub fn decide(&self, uid: &str, decisions: &[(String, String)]) {
        let mut sets = self.sets.lock().unwrap();
        let Some(s) = sets.get_mut(uid) else { return };
        let by_path: HashMap<&str, &str> = decisions.iter().map(|(p, a)| (p.as_str(), a.as_str())).collect();
        for c in s.items.iter_mut().filter(|c| c.decision.is_empty()) {
            if let Some(a) = by_path.get(c.path.as_str()) {
                c.decision = a.to_string();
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

    /// Runs set to "live" that have just found their first pending conflict: (label, pending).
    pub fn take_live_alerts(&self) -> Vec<(String, usize)> {
        let sets = self.sets.lock().unwrap();
        let mut alerted = self.alerted.lock().unwrap();
        let mut out = vec![];
        for s in sets.values().filter(|s| s.ask_when == "live") {
            let pending = s.info().pending;
            if pending > 0 && alerted.insert(s.uid.clone()) {
                out.push((s.label.clone(), pending));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn feed(lines: &[Value]) -> Vec<Conflict> {
        let mut d = Detector::default();
        lines.iter().filter_map(|l| d.line(l)).collect()
    }

    /// Lines as rclone v1.72 writes them with `copy --dry-run --use-json-log --log-level DEBUG`.
    #[test]
    fn finds_files_that_would_be_replaced() {
        let found = feed(&[
            json!({"level":"debug","msg":"size = 5 OK","object":"igual.txt"}),
            json!({"level":"debug","msg":"Need to transfer - File not found at Destination","object":"nuevo.txt"}),
            json!({"level":"debug","msg":"Size and modification time the same (differ by 0s, within tolerance 1ns)","object":"igual.txt"}),
            json!({"level":"debug","msg":"Unchanged skipping","object":"igual.txt"}),
            json!({"level":"debug","msg":"Sizes differ","object":"cambiado.txt"}),
            json!({"level":"notice","msg":"Skipped copy as --dry-run is set (size 6)","object":"nuevo.txt","skipped":"copy"}),
            json!({"level":"notice","msg":"Skipped copy as --dry-run is set (size 13)","object":"cambiado.txt","skipped":"copy"}),
            json!({"level":"debug","msg":"Modification times differ by -60708h: x, y","object":"sub/fecha.txt"}),
            json!({"level":"notice","msg":"Skipped update modification time as --dry-run is set (size 2)","object":"sub/fecha.txt","skipped":"update modification time"}),
            json!({"level":"debug","msg":"Unchanged skipping","object":"sub/fecha.txt"}),
            json!({"level":"debug","msg":"md5 differ","object":"sub/hash.txt"}),
            json!({"level":"notice","msg":"Skipped copy as --dry-run is set (size 2)","object":"sub/hash.txt","skipped":"copy"}),
            json!({"level":"notice","msg":"Skipped set directory modification time as --dry-run is set","object":"sub","skipped":"set directory modification time"}),
        ]);
        assert_eq!(
            found,
            vec![
                Conflict { path: "cambiado.txt".into(), reason: "Tamaño distinto".into(), decision: "".into() },
                Conflict { path: "sub/hash.txt".into(), reason: "Contenido distinto".into(), decision: "".into() },
            ]
        );
    }

    #[test]
    fn resolution_commands() {
        let set = ConflictSet { kind: "move".into(), src: "/a".into(), dst: "r:b".into(), ..Default::default() };
        let a = resolve_args(&set, Path::new("/tmp/l.txt"), None);
        assert_eq!(&a[..6], ["move", "/a", "r:b", "--files-from-raw", "/tmp/l.txt", "--ignore-times"]);
        let a = resolve_args(&ConflictSet { kind: "copy".into(), ..set }, Path::new("/tmp/l.txt"), Some(" (anterior)"));
        assert_eq!(a[0], "copy");
        assert_eq!(&a[6..9], ["--suffix", " (anterior)", "--suffix-keep-extension"]);
        assert!(!keep_both_suffix().contains(':'));
    }

    #[test]
    fn decisions_only_touch_pending_conflicts() {
        let dir = std::env::temp_dir().join(format!("vr-conflicts-{}", std::process::id()));
        let c = Conflicts::load(dir.join("conflicts.json"));
        let item = |p: &str, d: &str| Conflict { path: p.into(), reason: String::new(), decision: d.into() };
        c.begin(ConflictSet { uid: "u".into(), ask_when: "live".into(), detecting: true, items: vec![item("a", "keep")], ..Default::default() });
        c.add("u", item("b", ""));
        c.add("u", item("c", ""));
        assert_eq!(c.take_live_alerts().len(), 1);
        assert!(c.take_live_alerts().is_empty());
        c.decide("u", &[("a".into(), "overwrite".into()), ("b".into(), "both".into())]);
        let s = c.get("u").unwrap();
        assert_eq!(s.items.iter().map(|i| i.decision.as_str()).collect::<Vec<_>>(), ["keep", "both", ""]);
        c.end("u", None);
        assert_eq!(c.info("u").map(|i| (i.pending, i.detecting)), Some((1, false)));
        c.retain(|_| false);
        assert!(c.get("u").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
