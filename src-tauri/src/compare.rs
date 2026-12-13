//! Results of compare tasks (`rclone check --combined -`): what is missing,
//! different or extra on each side. The task runs as a background job (jobs.rs),
//! which feeds rclone's output here; nothing is changed on either side.

use serde_json::{Value, json};
use std::collections::HashMap;

use crate::sharepoint;

/// At most this many paths per list reach the UI; the counts are always complete.
pub const LIST_LIMIT: usize = 5000;
/// Per-file reasons ("md5 differ", "sizes differ"…) kept to label the lists.
const REASON_LIMIT: usize = 4 * LIST_LIMIT;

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
pub struct Combined {
    missing_on_dst: Bucket,
    missing_on_src: Bucket,
    differ: Bucket,
    failed: Bucket,
    /// Only the first paths are kept: verifications of a few files need them (issues.rs).
    matching: Bucket,
    /// One side is on SharePoint: Office files that differ go to `rewritten`.
    sharepoint: bool,
    /// Office files that SharePoint rewrote: in both places, not a difference to fix.
    rewritten: Bucket,
}

impl Combined {
    /// A comparison between locations of which one is on SharePoint (or not).
    pub fn new(sharepoint: bool) -> Self {
        Self { sharepoint, ..Default::default() }
    }

    pub fn add_line(&mut self, line: &str) {
        // "= path", "+ path"… Note that rclone's "+" means only in the source.
        let Some((sym, path)) = line.split_once(' ') else { return };
        match sym {
            "=" => self.matching.push(path),
            "+" => self.missing_on_dst.push(path),
            "-" => self.missing_on_src.push(path),
            "*" if self.sharepoint && sharepoint::is_office(path) => self.rewritten.push(path),
            "*" => self.differ.push(path),
            "!" => self.failed.push(path),
            _ => {}
        }
    }

    pub fn total(&self) -> usize {
        self.matching.count + self.missing_on_dst.count + self.missing_on_src.count + self.differ.count + self.failed.count + self.rewritten.count
    }

    /// Office files that SharePoint rewrote, found in both places.
    pub fn rewritten_count(&self) -> usize {
        self.rewritten.count
    }

    /// Files found the same on both sides (the first `LIST_LIMIT`).
    pub fn matching_paths(&self) -> &[String] {
        &self.matching.paths
    }

    /// What is wrong with the destination, as (kind, path, how many in all):
    /// "differ", "missing" (only in the source) and "unchecked". Files only in the
    /// destination are not a problem to fix.
    pub fn problems(&self) -> Vec<(&'static str, &[String], usize)> {
        vec![
            ("differ", &self.differ.paths, self.differ.count),
            ("missing", &self.missing_on_dst.paths, self.missing_on_dst.count),
            ("unchecked", &self.failed.paths, self.failed.count),
        ]
    }
}

/// What `rclone check` logged on stderr.
#[derive(Default)]
pub struct Log {
    /// Why a given file differs or could not be checked.
    reasons: HashMap<String, String>,
    /// Errors about a whole folder or remote ("directory not found"…).
    errors: Vec<String>,
    /// No hash in common: only sizes were compared.
    size_only: bool,
    other_lines: Vec<String>,
}

impl Log {
    /// Why rclone says this file differs or could not be checked.
    pub fn reason(&self, path: &str) -> Option<&str> {
        self.reasons.get(path).map(String::as_str)
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    pub fn size_only(&self) -> bool {
        self.size_only
    }

    pub fn add_line(&mut self, line: &str, v: Option<&Value>) {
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

/// How a finished comparison went: (success, error for the task's last run, result for the UI).
/// `exited_ok` is rclone's exit status; it exits with 1 when it finds differences.
pub fn finish(c: &Combined, log: &Log, one_way: bool, exited_ok: bool) -> Result<(bool, String, Value), String> {
    if !exited_ok && c.total() == 0 && log.errors.is_empty() {
        // rclone failed before comparing anything: no result to show.
        return Err(log.other_lines.last().cloned().unwrap_or_else(|| "rclone no pudo hacer la comparación".into()));
    }
    let problem = problem_summary(c, log, one_way);
    let r = &log.reasons;
    let result = json!({
        "oneWay": one_way,
        "matchCount": c.matching.count,
        "missingOnDst": c.missing_on_dst.to_json(r),
        "missingOnSrc": c.missing_on_src.to_json(r),
        "differ": c.differ.to_json(r),
        "failed": c.failed.to_json(r),
        "sharepoint": c.rewritten.to_json(r),
        "errors": log.errors,
        "sizeOnly": log.size_only,
    });
    Ok((problem.is_none(), problem.unwrap_or_default(), result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_way_ignores_extra_files_in_the_summary() {
        let mut c = Combined::default();
        c.add_line("- solo-destino.txt");
        c.add_line("= igual.txt");
        assert_eq!(problem_summary(&c, &Log::default(), true), None);
        assert_eq!(problem_summary(&c, &Log::default(), false).as_deref(), Some("1 solo en el destino"));
    }

    #[test]
    fn finish_reports_differences_or_failure() {
        let mut c = Combined::default();
        let log = Log::default();
        assert!(finish(&c, &log, false, false).is_err());
        c.add_line("= a.txt");
        let (ok, err, r) = finish(&c, &log, true, true).unwrap();
        assert!(ok && err.is_empty() && r["matchCount"] == 1);
        c.add_line("+ b.txt");
        let (ok, err, r) = finish(&c, &log, true, false).unwrap();
        assert!(!ok);
        assert_eq!(err, "1 faltan en el destino");
        assert_eq!(r["missingOnDst"]["items"][0]["path"], "b.txt");
    }

    #[test]
    fn sorts_combined_lines() {
        let mut c = Combined::default();
        for l in ["= igual.txt", "+ sub/falta.txt", "- solo destino.txt", "* distinto.txt", "! roto.txt", ""] {
            c.add_line(l);
        }
        assert_eq!(c.matching.count, 1);
        assert_eq!(c.matching_paths(), ["igual.txt"]);
        assert_eq!(c.missing_on_dst.paths, ["sub/falta.txt"]);
        assert_eq!(c.missing_on_src.paths, ["solo destino.txt"]);
        assert_eq!(c.differ.paths, ["distinto.txt"]);
        assert_eq!(c.failed.paths, ["roto.txt"]);
        assert_eq!(c.total(), 5);
    }

    /// With SharePoint on one side, Office files that differ are not differences.
    #[test]
    fn office_files_rewritten_by_sharepoint_are_apart() {
        let lines = ["= a.txt", "* informe.docx", "* datos.txt", "+ falta.xlsx"];
        let mut c = Combined::new(true);
        for l in lines {
            c.add_line(l);
        }
        assert_eq!((c.differ.paths.as_slice(), c.rewritten.paths.as_slice()), (["datos.txt".to_string()].as_slice(), ["informe.docx".to_string()].as_slice()));
        assert_eq!(c.missing_on_dst.paths, ["falta.xlsx"]);
        assert_eq!(c.total(), 4);
        assert!(c.problems().iter().all(|(_, paths, _)| !paths.iter().any(|p| p == "informe.docx")));
        let (ok, err, r) = finish(&c, &Log::default(), true, false).unwrap();
        assert!(!ok);
        assert_eq!(err, "1 faltan en el destino, 1 distintos");
        assert_eq!(r["sharepoint"]["count"], 1);

        let mut only = Combined::new(true);
        for l in ["= a.txt", "* informe.docx"] {
            only.add_line(l);
        }
        assert!(finish(&only, &Log::default(), true, false).unwrap().0);
        let mut off = Combined::new(false);
        off.add_line("* informe.docx");
        assert_eq!(off.differ.count, 1);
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
