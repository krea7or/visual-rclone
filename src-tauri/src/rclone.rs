//! Lifecycle of the `rclone rcd` child process and the HTTP client that talks to it.

use base64::Engine;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::guard::Guard;
use crate::settings::Settings;

const MAX_LOG_LINES: usize = 5000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub seq: u64,
    pub time: String,
    pub level: String,
    pub text: String,
}

pub struct LogBuffer {
    lines: VecDeque<LogLine>,
    next_seq: u64,
    /// Changes every time the app starts, so a UI that outlived the backend can tell.
    pub epoch: String,
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self { lines: VecDeque::new(), next_seq: 0, epoch: random_hex(6) }
    }
}

impl LogBuffer {
    pub fn push(&mut self, level: &str, time: String, text: String) {
        self.next_seq += 1;
        self.lines.push_back(LogLine { seq: self.next_seq, time, level: level.to_string(), text });
        while self.lines.len() > MAX_LOG_LINES {
            self.lines.pop_front();
        }
    }

    pub fn since(&self, seq: u64) -> Vec<LogLine> {
        self.lines.iter().filter(|l| l.seq > seq).cloned().collect()
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }
}

pub type Logs = Arc<Mutex<LogBuffer>>;

/// Adds a line written by the app itself (not by rclone).
pub fn app_log(logs: &Logs, level: &str, text: impl Into<String>) {
    let time = now_hms();
    if let Ok(mut l) = logs.lock() {
        l.push(level, time, text.into());
    }
}

fn now_hms() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

/// Parses `2026/12/03 12:42:59 NOTICE: msg` (rclone's default log format).
fn parse_rclone_line(line: &str) -> (String, String, String) {
    let bytes = line.as_bytes();
    if line.len() > 21 && bytes[4] == b'/' && bytes[7] == b'/' && bytes[13] == b':' {
        let time = line[11..19].to_string();
        let rest = &line[20..];
        if let Some(idx) = rest.find(':') {
            let level = rest[..idx].trim();
            if !level.is_empty() && level.chars().all(|c| c.is_ascii_uppercase()) {
                return (time, level.to_string(), rest[idx + 1..].trim_start().to_string());
            }
        }
        return (time, "INFO".into(), rest.to_string());
    }
    (now_hms(), "INFO".into(), line.to_string())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum DaemonState {
    Stopped,
    Starting,
    Running,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonStatus {
    pub state: DaemonState,
    pub binary: Option<String>,
    pub version: Option<String>,
    pub config_path: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone)]
struct Conn {
    base_url: String,
    auth_header: String,
}

pub struct Daemon {
    child: Mutex<Option<Child>>,
    conn: Mutex<Option<Conn>>,
    status: Mutex<DaemonStatus>,
    guard: Mutex<Guard>,
    pub logs: Logs,
}

impl Daemon {
    pub fn new(logs: Logs, pidfile: PathBuf) -> Self {
        Self {
            guard: Mutex::new(Guard::new(pidfile)),
            child: Mutex::new(None),
            conn: Mutex::new(None),
            status: Mutex::new(DaemonStatus {
                state: DaemonState::Stopped,
                binary: None,
                version: None,
                config_path: None,
                error: None,
            }),
            logs,
        }
    }

    pub fn status(&self) -> DaemonStatus {
        // Detect an rcd that died behind our back.
        let mut child = self.child.lock().unwrap();
        if let Some(c) = child.as_mut() {
            if let Ok(Some(exit)) = c.try_wait() {
                *child = None;
                *self.conn.lock().unwrap() = None;
                let mut st = self.status.lock().unwrap();
                st.state = DaemonState::Error;
                st.error = Some(format!(
                    "rclone se detuvo inesperadamente ({exit}). Revisa el registro para ver la causa."
                ));
                app_log(&self.logs, "ERROR", st.error.clone().unwrap());
            }
        }
        self.status.lock().unwrap().clone()
    }

    pub fn is_running(&self) -> bool {
        self.status().state == DaemonState::Running
    }

    fn set_error(&self, msg: String) -> String {
        app_log(&self.logs, "ERROR", msg.clone());
        let mut st = self.status.lock().unwrap();
        st.state = DaemonState::Error;
        st.error = Some(msg.clone());
        msg
    }

    /// Starts `rclone rcd` and waits until it answers. Stops any previous instance first.
    pub fn start(&self, settings: &Settings) -> Result<DaemonStatus, String> {
        self.stop();
        if let Some(pid) = self.guard.lock().unwrap().kill_stale() {
            app_log(&self.logs, "APP", format!("Detenido un rclone anterior que había quedado en marcha (PID {pid})"));
        }
        {
            let mut st = self.status.lock().unwrap();
            st.state = DaemonState::Starting;
            st.error = None;
            st.version = None;
        }

        let Some(binary) = find_rclone(&settings.rclone_path) else {
            return Err(self.set_error(
                "No se encontró rclone. Instálalo (https://rclone.org/downloads/) o indica la ruta del ejecutable en Ajustes."
                    .into(),
            ));
        };
        self.status.lock().unwrap().binary = Some(binary.display().to_string());

        let port = free_port().map_err(|e| self.set_error(format!("No hay puertos locales libres: {e}")))?;
        let user = random_hex(12);
        let pass = random_hex(24);

        let mut cmd = Command::new(&binary);
        cmd.arg("rcd")
            .arg("--rc-addr")
            .arg(format!("127.0.0.1:{port}"))
            .arg("--rc-job-expire-duration")
            .arg("24h")
            .arg("--log-level")
            .arg("INFO")
            // Credentials go through the environment so they don't show up in process listings.
            .env("RCLONE_RC_USER", &user)
            .env("RCLONE_RC_PASS", &pass)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !settings.config_path.trim().is_empty() {
            cmd.arg("--config").arg(settings.config_path.trim());
        }
        for flag in settings.extra_flags.split_whitespace() {
            cmd.arg(flag);
        }
        hide_console(&mut cmd);

        app_log(&self.logs, "APP", format!("Iniciando {} en 127.0.0.1:{port}", binary.display()));
        let mut child = cmd
            .spawn()
            .map_err(|e| self.set_error(format!("No se pudo ejecutar {}: {e}", binary.display())))?;

        for stream in [
            child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
            child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let logs = self.logs.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let (time, level, text) = parse_rclone_line(&line);
                    if let Ok(mut l) = logs.lock() {
                        l.push(&level, time, text);
                    }
                }
            });
        }

        self.guard.lock().unwrap().protect(&child);
        *self.child.lock().unwrap() = Some(child);
        let auth = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
        *self.conn.lock().unwrap() =
            Some(Conn { base_url: format!("http://127.0.0.1:{port}"), auth_header: format!("Basic {auth}") });

        // Wait for the HTTP server to come up.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match self.call_timeout("core/version", json!({}), Duration::from_secs(2)) {
                Ok(v) => {
                    let paths = self.call_timeout("config/paths", json!({}), Duration::from_secs(5)).ok();
                    let mut st = self.status.lock().unwrap();
                    st.state = DaemonState::Running;
                    st.version = v.get("version").and_then(Value::as_str).map(String::from);
                    st.config_path = paths
                        .as_ref()
                        .and_then(|p| p.get("config"))
                        .and_then(Value::as_str)
                        .map(String::from);
                    app_log(
                        &self.logs,
                        "APP",
                        format!("rclone {} listo", st.version.clone().unwrap_or_default()),
                    );
                    return Ok(st.clone());
                }
                Err(_) if Instant::now() < deadline => {
                    let exited =
                        self.child.lock().unwrap().as_mut().and_then(|c| c.try_wait().ok().flatten());
                    if let Some(exit) = exited {
                        *self.child.lock().unwrap() = None;
                        *self.conn.lock().unwrap() = None;
                        return Err(self.set_error(format!(
                            "rclone terminó al arrancar ({exit}). Revisa la ruta del config y los flags extra en Ajustes."
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                Err(e) => {
                    self.stop();
                    return Err(self.set_error(format!("rclone no respondió a tiempo: {e}")));
                }
            }
        }
    }

    pub fn stop(&self) {
        let conn = self.conn.lock().unwrap().take();
        let child = self.child.lock().unwrap().take();
        if let Some(mut child) = child {
            // Ask politely first so mounts get unmounted, then make sure.
            if let Some(conn) = conn {
                let _ = raw_call(&conn, "core/quit", json!({}), Duration::from_secs(2));
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    if let Ok(Some(_)) = child.try_wait() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            self.guard.lock().unwrap().release();
            app_log(&self.logs, "APP", "rclone detenido");
        }
        let mut st = self.status.lock().unwrap();
        st.state = DaemonState::Stopped;
    }

    /// Calls an rc method. Long-running methods are fine: the timeout is generous.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.call_timeout(method, params, Duration::from_secs(60 * 60))
    }

    pub fn call_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let conn = self
            .conn
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "rclone no está en marcha".to_string())?;
        raw_call(&conn, method, params, timeout)
    }
}

fn raw_call(conn: &Conn, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    let method = method.trim_start_matches('/');
    let resp = ureq::post(&format!("{}/{}", conn.base_url, method))
        .timeout(timeout)
        .set("Authorization", &conn.auth_header)
        .send_json(params);
    match resp {
        Ok(r) => r.into_json::<Value>().map_err(|e| format!("Respuesta inválida de rclone: {e}")),
        Err(ureq::Error::Status(code, r)) => {
            let body: Value = r.into_json().unwrap_or(Value::Null);
            let msg = body
                .get("error")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| format!("rclone devolvió HTTP {code}"));
            Err(msg)
        }
        Err(e) => Err(format!("No se pudo contactar con rclone: {e}")),
    }
}

fn exe_name() -> &'static str {
    if cfg!(windows) { "rclone.exe" } else { "rclone" }
}

/// Finds rclone: explicit setting, then the copy bundled with the app, then PATH and common locations.
pub fn find_rclone(explicit: &str) -> Option<PathBuf> {
    let explicit = explicit.trim();
    if !explicit.is_empty() {
        let p = PathBuf::from(explicit);
        return p.is_file().then_some(p);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(exe_name()));
        }
    }
    if let Ok(p) = which::which("rclone") {
        candidates.push(p);
    }
    // GUI apps on macOS don't inherit the shell PATH, so check the usual places explicitly.
    #[cfg(not(windows))]
    for p in ["/opt/homebrew/bin/rclone", "/usr/local/bin/rclone", "/usr/bin/rclone"] {
        candidates.push(PathBuf::from(p));
    }
    #[cfg(not(windows))]
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(Path::new(&home).join("bin/rclone"));
        candidates.push(Path::new(&home).join(".local/bin/rclone"));
    }
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            candidates.push(Path::new(&local).join("Microsoft\\WinGet\\Links\\rclone.exe"));
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            candidates.push(Path::new(&home).join("scoop\\shims\\rclone.exe"));
        }
        candidates.push(PathBuf::from("C:\\ProgramData\\chocolatey\\bin\\rclone.exe"));
        candidates.push(PathBuf::from("C:\\Program Files\\rclone\\rclone.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn free_port() -> std::io::Result<u16> {
    let l = TcpListener::bind("127.0.0.1:0")?;
    Ok(l.local_addr()?.port())
}

pub fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    if getrandom::fill(&mut buf).is_err() {
        // Extremely unlikely; fall back to time-based entropy rather than failing to start.
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ((t.as_nanos() >> (i % 16)) & 0xff) as u8 ^ (i as u8).wrapping_mul(31);
        }
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// A one-off rclone command (not the rcd daemon) with the user's config file and extra flags.
pub fn cli_command(binary: &str, settings: &Settings, args: &[String]) -> Command {
    let mut cmd = Command::new(binary);
    cmd.args(args);
    if !settings.config_path.trim().is_empty() {
        cmd.arg("--config").arg(settings.config_path.trim());
    }
    for flag in settings.extra_flags.split_whitespace().filter(|f| !f.starts_with("--rc")) {
        cmd.arg(flag);
    }
    hide_console(&mut cmd);
    cmd
}

/// Keeps Windows from flashing a console window for child processes.
pub fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rclone_log_lines() {
        let (t, l, m) = parse_rclone_line("2026/12/03 12:42:59 ERROR : z.txt: file not in Local");
        assert_eq!((t.as_str(), l.as_str(), m.as_str()), ("12:42:59", "ERROR", "z.txt: file not in Local"));
        let (_, l, m) = parse_rclone_line("2026/12/03 12:42:57 NOTICE: Serving remote control");
        assert_eq!((l.as_str(), m.as_str()), ("NOTICE", "Serving remote control"));
        let (_, l, m) = parse_rclone_line("plain output");
        assert_eq!((l.as_str(), m.as_str()), ("INFO", "plain output"));
    }
}
