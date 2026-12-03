//! Makes sure `rclone rcd` never outlives the app, even after a crash or a force quit:
//! - a watchdog stops rclone as soon as the app process disappears
//!   (a tiny `sh` loop on macOS/Linux, a kill-on-close Job Object on Windows);
//! - a PID file lets the next launch stop an rclone left behind by an older session.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::rclone::hide_console;

pub struct Guard {
    pidfile: PathBuf,
    #[cfg(unix)]
    watchdog: Option<Child>,
    #[cfg(windows)]
    job: Option<isize>,
}

impl Guard {
    pub fn new(pidfile: PathBuf) -> Self {
        Self {
            pidfile,
            #[cfg(unix)]
            watchdog: None,
            #[cfg(windows)]
            job: None,
        }
    }

    /// Stops an rclone rcd recorded by a previous run, if it is still alive.
    pub fn kill_stale(&self) -> Option<u32> {
        let pid: u32 = std::fs::read_to_string(&self.pidfile).ok()?.trim().parse().ok()?;
        let _ = std::fs::remove_file(&self.pidfile);
        if pid == std::process::id() || !is_rclone_rcd(pid) {
            return None;
        }
        terminate(pid);
        Some(pid)
    }

    /// Records and protects a freshly started rclone.
    pub fn protect(&mut self, child: &Child) {
        let _ = std::fs::write(&self.pidfile, child.id().to_string());
        self.release_watchdog();
        #[cfg(unix)]
        {
            let script = format!(
                "while kill -0 {parent} 2>/dev/null && kill -0 {pid} 2>/dev/null; do sleep 2; done; kill {pid} 2>/dev/null",
                parent = std::process::id(),
                pid = child.id()
            );
            self.watchdog = Command::new("/bin/sh")
                .arg("-c")
                .arg(script)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
        }
        #[cfg(windows)]
        {
            self.job = windows_job::assign_kill_on_close(child);
        }
    }

    /// The rclone we started has been stopped on purpose.
    pub fn release(&mut self) {
        let _ = std::fs::remove_file(&self.pidfile);
        self.release_watchdog();
    }

    fn release_watchdog(&mut self) {
        #[cfg(unix)]
        if let Some(mut w) = self.watchdog.take() {
            let _ = w.kill();
            let _ = w.wait();
        }
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            windows_job::close(job);
        }
    }
}

fn output(cmd: &mut Command) -> String {
    hide_console(cmd);
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn is_rclone_rcd(pid: u32) -> bool {
    if cfg!(windows) {
        let out = output(Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]));
        out.to_lowercase().contains("rclone")
    } else {
        let out = output(Command::new("ps").args(["-p", &pid.to_string(), "-o", "command="]));
        out.contains("rclone") && out.contains(" rcd")
    }
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        is_rclone_rcd(pid)
    } else {
        Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }
}

fn terminate(pid: u32) {
    if cfg!(windows) {
        let _ = output(Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]));
        return;
    }
    // SIGTERM lets rclone unmount cleanly; insist after a few seconds.
    let _ = Command::new("kill").arg(pid.to_string()).status();
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline && alive(pid) {
        std::thread::sleep(Duration::from_millis(150));
    }
    if alive(pid) {
        let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
    }
}

#[cfg(windows)]
mod windows_job {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    /// Puts the child in a job that Windows kills when the last handle to it closes,
    /// which happens automatically if the app dies.
    pub fn assign_kill_on_close(child: &Child) -> Option<isize> {
        unsafe {
            let job: HANDLE = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 || AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
                CloseHandle(job);
                return None;
            }
            Some(job as isize)
        }
    }

    /// Closing the job kills whatever is still in it.
    pub fn close(job: isize) {
        unsafe {
            CloseHandle(job as HANDLE);
        }
    }
}
