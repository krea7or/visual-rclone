//! SharePoint (and OneDrive for Business, which is SharePoint underneath) rewrites
//! Office files when it receives them: it adds the library's own metadata, so the
//! stored file no longer has the size or hash of the one sent. rclone then reports
//! them as "corrupted on transfer" (and discards the copy) or, in a comparison, as
//! different, every time, though the document is the same. rclone's documentation
//! suggests `--ignore-size --ignore-checksum` for them.
//!
//! When either side of a run is such a remote, Office files that fail only that way
//! get a category of their own, "sharepoint": a comparison lists them apart, without
//! counting them as differences; a verification only checks that they are in the
//! destination, and a retry copies them without checking size or hash.
//!
//! A task can also avoid the problem: with `office_lenient` it runs in two passes,
//! everything but the Office files with every check, then only the Office files
//! without checking size or hash (see tasks.rs).

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::process::Stdio;
use std::time::Duration;

use crate::rclone::{Daemon, cli_command};
use crate::settings::Settings;

pub const CATEGORY: &str = "sharepoint";

/// Files SharePoint rewrites on upload: Office Open XML documents, templates and macros.
const OFFICE: [&str; 13] = ["docx", "docm", "dotx", "dotm", "xlsx", "xlsm", "xltx", "xltm", "pptx", "pptm", "potx", "potm", "vsdx"];

pub fn is_office(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| OFFICE.iter().any(|o| o.eq_ignore_ascii_case(ext)))
}

/// An rclone filter pattern for the Office files, in any case: `*.{{(?i)(docx|…)}}`.
pub fn office_pattern() -> String {
    format!("*.{{{{(?i)({})}}}}", OFFICE.join("|"))
}

/// An rclone filter pattern for every file that is not an Office file: exactly the
/// ones `office_pattern` leaves out. rclone's regular expressions (Go's) have no
/// lookahead, so "an extension other than these" is spelled out letter by letter.
pub fn not_office_pattern() -> String {
    #[derive(Default)]
    struct Node {
        end: bool,
        next: BTreeMap<char, Node>,
    }
    // Extensions (letters, no dot) that are not in the trie below `n`.
    fn other(n: &Node) -> String {
        let letters: String = n.next.keys().collect();
        let mut alts = vec![];
        if !n.end {
            alts.push(String::new());
        }
        alts.push(format!("[^./{letters}][^./]*"));
        for (c, child) in &n.next {
            alts.push(format!("{c}(?:{})", other(child)));
        }
        alts.join("|")
    }
    let mut root = Node::default();
    for ext in OFFICE {
        ext.chars().fold(&mut root, |n, c| n.next.entry(c).or_default()).end = true;
    }
    // No extension at all, or a last extension that is not an Office one.
    format!("{{{{(?i)[^./]*|[^/]*\\.(?:{})}}}}", other(&root))
}

/// The category to show for a file: SharePoint's own rewrite instead of a size or
/// hash mismatch, for Office files of a run that touches SharePoint.
pub fn category<'a>(sharepoint: bool, path: &str, category: &'a str) -> &'a str {
    if sharepoint && matches!(category, "integrity" | "differ") && is_office(path) { CATEGORY } else { category }
}

/// The rclone flags that check only that a file exists (for `check`) or that keep a
/// transferred file whatever its size or hash afterwards (for a copy).
pub fn lenient_flags(verify: bool) -> [&'static str; 2] {
    if verify { ["--size-only", "--ignore-size"] } else { ["--ignore-size", "--ignore-checksum"] }
}

/// Whether a remote's configuration is on SharePoint: OneDrive that is not a personal OneDrive.
pub fn is_sharepoint(conf: &Value) -> bool {
    let s = |k: &str| conf.get(k).and_then(Value::as_str).unwrap_or("");
    s("type") == "onedrive" && s("drive_type") != "personal"
}

/// Names of the remotes on SharePoint.
fn from_dump(dump: &Value) -> HashSet<String> {
    let Some(remotes) = dump.as_object() else { return HashSet::new() };
    remotes.iter().filter(|(_, conf)| is_sharepoint(conf)).map(|(name, _)| name.clone()).collect()
}

/// The remote a location is on: "tenantA" for "tenantA:Docs/x", nothing for a local path.
fn remote_of(location: &str) -> Option<&str> {
    let (name, _) = location.split_once(':')?;
    // "name,option=value:" is the same remote with an option.
    let name = name.split(',').next().unwrap_or(name);
    (!name.is_empty() && !name.contains(['/', '\\'])).then_some(name)
}

/// The remotes on SharePoint, from the running rcd or, without it, from `rclone config dump`.
/// Only names and types are read; nothing else from the configuration is kept.
pub fn remotes(daemon: &Daemon, binary: &str, settings: &Settings) -> HashSet<String> {
    if daemon.is_running()
        && let Ok(dump) = daemon.call_timeout("config/dump", json!({}), Duration::from_secs(5))
    {
        return from_dump(&dump);
    }
    if binary.is_empty() {
        return HashSet::new();
    }
    let mut cmd = cli_command(binary, settings, &["config".into(), "dump".into()]);
    cmd.stdin(Stdio::null()).stderr(Stdio::null());
    match cmd.output() {
        Ok(out) if out.status.success() => serde_json::from_slice(&out.stdout).map(|d| from_dump(&d)).unwrap_or_default(),
        _ => HashSet::new(),
    }
}

/// Whether a run between these two locations touches SharePoint.
pub fn involved(remotes: &HashSet<String>, src: &str, dst: &str) -> bool {
    [src, dst].iter().any(|l| remote_of(l).is_some_and(|r| remotes.contains(r)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_sharepoint_remotes_and_office_files() {
        let dump = json!({
            "tenantA": {"type": "onedrive", "drive_type": "documentLibrary", "token": "secreto"},
            "tenantB": {"type": "onedrive", "drive_type": "business"},
            "casa": {"type": "onedrive", "drive_type": "personal"},
            "drive": {"type": "drive"},
        });
        let r = from_dump(&dump);
        assert_eq!(r, HashSet::from(["tenantA".to_string(), "tenantB".to_string()]));
        assert!(involved(&r, "tenantA:Docs", "/Users/ana/Docs"));
        assert!(involved(&r, "/Users/ana", "tenantB,drive_id=x:"));
        assert!(!involved(&r, "casa:Docs", "drive:Docs"));
        assert!(!involved(&r, "/Users/ana/tenantA:x", "C:\\Docs"));

        assert!(is_office("Informes/Q3.DOCX") && is_office("a.xlsm") && !is_office("a.pdf") && !is_office("docx"));
        assert_eq!(category(true, "a.xlsx", "integrity"), CATEGORY);
        assert_eq!(category(true, "a.xlsx", "differ"), CATEGORY);
        assert_eq!(category(true, "a.xlsx", "network"), "network");
        assert_eq!(category(true, "a.txt", "differ"), "differ");
        assert_eq!(category(false, "a.xlsx", "differ"), "differ");

        assert!(office_pattern().starts_with("*.{{(?i)(docx|docm|") && office_pattern().ends_with("|vsdx)}}"));
        let not = not_office_pattern();
        assert!(not.starts_with(r"{{(?i)[^./]*|[^/]*\.(?:|[^./dpvx][^./]*|d(?:|[^./o][^./]*|o(?:") && not.ends_with(")}}"), "{not}");
    }
}
