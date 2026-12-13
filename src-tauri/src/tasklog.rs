//! Per-task log files. Tasks run rclone with `--use-json-log`; this turns each JSON
//! line back into rclone's usual text format and appends it to the task's file,
//! keeping only the lines at or above the level the user chose.

use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// rclone log levels, least to most severe, as the UI and rclone name them.
pub const LEVELS: [&str; 4] = ["DEBUG", "INFO", "NOTICE", "ERROR"];


fn rank(level: &str) -> usize {
    match level.to_ascii_uppercase().as_str() {
        "DEBUG" => 0,
        "INFO" => 1,
        "NOTICE" | "WARNING" => 2,
        "ERROR" => 3,
        "CRITICAL" | "FATAL" | "EMERGENCY" | "ALERT" => 4,
        _ => 2,
    }
}

/// The `--log-level` to run rclone with: what the user asked for, but never quieter
/// than INFO, because the app reads notices (summaries, "no common hash"…) and the
/// "Copied" lines that tell a file failed once but arrived on a later attempt.
/// The log file still keeps only the level the user chose.
pub fn run_level(level: &str) -> &'static str {
    if rank(level) == 0 { "DEBUG" } else { "INFO" }
}

#[derive(Debug, Clone)]
pub struct LogTarget {
    pub path: PathBuf,
    pub level: String,
    /// Seconds between progress blocks while the task runs, like rclone's `--stats`.
    /// 0 writes only the final one.
    pub progress_every: u64,
}

pub struct LogWriter {
    file: Option<File>,
    min: usize,
    progress_every: Option<Duration>,
    pending_stats: Option<String>,
    stats_written: Option<Instant>,
}

impl LogWriter {
    /// Opens (appending) the task's log and writes a header for this run.
    /// Without a target, every call is a no-op.
    pub fn open(target: Option<&LogTarget>, header: &str) -> Result<Self, String> {
        let mut w = Self { file: None, min: 0, progress_every: None, pending_stats: None, stats_written: None };
        let Some(t) = target else { return Ok(w) };
        if let Some(dir) = t.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("No se pudo crear la carpeta del registro {}: {e}", dir.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&t.path)
            .map_err(|e| format!("No se pudo abrir el registro {}: {e}", t.path.display()))?;
        w.file = Some(file);
        w.min = rank(&t.level);
        w.progress_every = (t.progress_every > 0).then(|| Duration::from_secs(t.progress_every));
        // The first block comes one interval after the start, not right away.
        w.stats_written = Some(Instant::now());
        w.write(&format!("{} ===== {header} =====\n", now_text()));
        Ok(w)
    }

    fn write(&mut self, text: &str) {
        if let Some(f) = &mut self.file {
            let _ = f.write_all(text.as_bytes());
        }
    }

    /// Writes one rclone stderr line (JSON or plain text).
    pub fn line(&mut self, raw: &str, v: Option<&Value>) {
        let Some(v) = v else {
            if !raw.trim().is_empty() {
                self.write(&format!("{raw}\n"));
            }
            return;
        };
        let msg = v.get("msg").and_then(Value::as_str).unwrap_or("");
        if v.get("stats").is_some() {
            // Progress arrives every second; the log keeps one block per interval plus the last one.
            self.pending_stats = Some(format_line(v, "NOTICE", msg));
            let due = match (self.progress_every, self.stats_written) {
                (Some(every), Some(t)) => t.elapsed() >= every,
                (Some(_), None) => true,
                (None, _) => false,
            };
            if due {
                self.flush_stats();
            }
            return;
        }
        let level = v.get("level").and_then(Value::as_str).unwrap_or("notice");
        if rank(level) >= self.min {
            self.write(&format_line(v, level, msg));
        }
    }

    fn flush_stats(&mut self) {
        if let Some(s) = self.pending_stats.take() {
            self.write(&s);
            self.stats_written = Some(Instant::now());
        }
    }

    /// Writes a line of the app's own, whatever the chosen level.
    pub fn note(&mut self, text: &str) {
        self.write(&format!("{} NOTICE: {text}\n", now_text()));
    }

    /// Writes the final progress block and how the run ended.
    pub fn finish(&mut self, outcome: &str) {
        self.flush_stats();
        self.write(&format!("{} ===== {outcome} =====\n\n", now_text()));
    }
}

fn now_text() -> String {
    chrono::Local::now().format("%Y/%m/%d %H:%M:%S").to_string()
}

/// rclone's text format: `2024/05/01 10:00:00 ERROR : path/file.txt: md5 differ`.
fn format_line(v: &Value, level: &str, msg: &str) -> String {
    let t = v.get("time").and_then(Value::as_str).unwrap_or("");
    let time = if t.len() >= 19 {
        format!("{}/{}/{} {}", &t[0..4], &t[5..7], &t[8..10], &t[11..19])
    } else {
        now_text()
    };
    let level = level.to_ascii_uppercase();
    let object = v.get("object").and_then(Value::as_str).unwrap_or("");
    if object.is_empty() {
        format!("{time} {level:<6}: {msg}\n")
    } else {
        format!("{time} {level:<6}: {object}: {msg}\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn run_level_never_hides_transfers() {
        assert_eq!(run_level("DEBUG"), "DEBUG");
        assert_eq!(run_level("INFO"), "INFO");
        assert_eq!(run_level("NOTICE"), "INFO");
        assert_eq!(run_level("ERROR"), "INFO");
    }

    #[test]
    fn formats_like_rclone() {
        let v = json!({"time":"2026-12-03T18:04:26.131587-06:00","level":"error","msg":"md5 differ","object":"a/b.txt"});
        assert_eq!(format_line(&v, "error", "md5 differ"), "2026/12/03 18:04:26 ERROR : a/b.txt: md5 differ\n");
        let v = json!({"time":"2026-12-03T18:04:26.13-06:00","level":"notice","msg":"3 differences found"});
        assert_eq!(format_line(&v, "notice", "3 differences found"), "2026/12/03 18:04:26 NOTICE: 3 differences found\n");
    }

    #[test]
    fn filters_by_level_and_appends() {
        let dir = std::env::temp_dir().join(format!("vr-log-{}", crate::rclone::random_hex(4)));
        let target = LogTarget { path: dir.join("sub/t.log"), level: "ERROR".into(), progress_every: 0 };
        for run in 0..2 {
            let mut w = LogWriter::open(Some(&target), &format!("run {run}")).unwrap();
            let info = json!({"time":"2026-12-03T18:04:26Z","level":"info","msg":"Copied","object":"x"});
            let err = json!({"time":"2026-12-03T18:04:26Z","level":"error","msg":"boom","object":"y"});
            let stats = json!({"time":"2026-12-03T18:04:27Z","level":"notice","msg":"\nTransferred: 1 / 2\n","stats":{"bytes":1}});
            w.line("", Some(&info));
            w.line("", Some(&stats));
            w.line("", Some(&err));
            w.line("", Some(&stats));
            w.finish("fin");
        }
        let text = std::fs::read_to_string(&target.path).unwrap();
        assert!(!text.contains("Copied"));
        assert_eq!(text.matches("y: boom").count(), 2);
        // Only the final progress block of each run, since progress_every is 0.
        assert_eq!(text.matches("Transferred: 1 / 2").count(), 2);
        assert!(text.contains("===== run 0 =====") && text.contains("===== run 1 ====="));
        let _ = std::fs::remove_dir_all(dir);
    }
}
