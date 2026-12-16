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

/// Files SharePoint rewrites: it writes the library's columns into the document's
/// own properties (property demotion) when it stores it and when it serves it. That
/// covers the Office Open XML formats and also the old binary ones (.doc, .xls,
/// .ppt…, OLE compound documents), whose size then changes as much as a .docx's.
/// Outlook's .msg messages are OLE compound documents too, and change the same way.
const OFFICE: [&str; 40] = [
    // Word
    "docx", "docm", "dotx", "dotm", "doc", "dot",
    // Excel
    "xlsx", "xlsm", "xlsb", "xltx", "xltm", "xlam", "xls", "xlt", "xla",
    // PowerPoint
    "pptx", "pptm", "ppsx", "ppsm", "potx", "potm", "ppam", "sldx", "sldm", "ppt", "pps", "pot",
    // Visio, Publisher and Project
    "vsdx", "vsdm", "vssx", "vssm", "vstx", "vstm", "vsd", "vss", "vst", "pub", "mpp", "mpt",
    // Outlook
    "msg",
];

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
        // The old binary formats too: SharePoint changes their size just the same.
        assert!(is_office("Excel/0580-JV_Tabla Resumen.xls") && is_office("a.DOC") && is_office("a.ppt") && is_office("a.xlsb"));
        assert!(!is_office("a.xl") && !is_office("a.xlsxx") && !is_office("a.docs") && !is_office("a.msgx"));
        assert!(is_office("Correos/Re: oferta.MSG"));
        assert_eq!(category(true, "Memoria Pluvial.xls", "integrity"), CATEGORY);
        assert_eq!(category(true, "a.xlsx", "integrity"), CATEGORY);
        assert_eq!(category(true, "a.xlsx", "differ"), CATEGORY);
        assert_eq!(category(true, "a.xlsx", "network"), "network");
        assert_eq!(category(true, "a.txt", "differ"), "differ");
        assert_eq!(category(false, "a.xlsx", "differ"), "differ");

        assert!(office_pattern().starts_with("*.{{(?i)(docx|docm|") && office_pattern().ends_with("|mpt|msg)}}"));
        let not = not_office_pattern();
        assert!(not.starts_with(r"{{(?i)[^./]*|[^/]*\.(?:|[^./dmpsvx][^./]*|d(?:|[^./o][^./]*|o(?:") && not.ends_with(")}}"), "{not}");
    }

    /// rclone itself splits files with the two patterns: each file goes in exactly one
    /// pass, whatever the case of its extension, and only the Office files in the second.
    #[test]
    fn rclone_splits_office_files_from_the_rest() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries");
        let Some(binary) = std::fs::read_dir(dir).ok().and_then(|d| {
            d.flatten().map(|e| e.path()).find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rclone-")))
        }) else {
            eprintln!("sin rclone en src-tauri/binaries: prueba omitida");
            return;
        };
        let root = std::env::temp_dir().join(format!("vr-sp-{}", std::process::id()));
        let office = ["a.docx", "b.XLS", "c.doc", "d.ppt", "e.xlsb", "f.Pps", "g.vsd", "h.xlsm", "sub/i.pptx", "x.y/j.xlt", "g.msg"];
        let rest = ["a.txt", "b.xl", "c.xlsxx", "d.docs", "e.pdf", "f", "g.msgx", "h.xlsx.bak", "sub/i.p", "x.docx/k", "l.xla.zip"];
        for f in office.iter().chain(&rest) {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let list = |rule: String| {
            let out = std::process::Command::new(&binary)
                .args(["lsf", "-R", "--files-only", "--filter", &rule])
                .arg(&root)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let mut v: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect();
            v.sort();
            v
        };
        let sorted = |l: &[&str]| {
            let mut v: Vec<String> = l.iter().map(|s| s.to_string()).collect();
            v.sort();
            v
        };
        // The first pass leaves the Office files out; the second leaves everything else out.
        assert_eq!(list(format!("- {}", office_pattern())), sorted(&rest));
        assert_eq!(list(format!("- {}", not_office_pattern())), sorted(&office));
        assert!(office.iter().all(|f| is_office(f)) && rest.iter().all(|f| !is_office(f)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
