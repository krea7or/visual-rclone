use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use crate::compare::Compares;
use crate::jobs::{JobRecord, Jobs};
use crate::mounts::Mounts;
use crate::rclone::{Daemon, LogBuffer, Logs};
use crate::settings::Settings;
use crate::tasks::{Task, Tasks};

pub struct AppState {
    pub daemon: Daemon,
    pub jobs: Jobs,
    pub tasks: Tasks,
    pub mounts: Mounts,
    pub compares: Compares,
    pub settings: RwLock<Settings>,
    pub config_dir: PathBuf,
    /// Default folder for task logs.
    pub log_dir: PathBuf,
}

impl AppState {
    pub fn new(config_dir: PathBuf, log_dir: PathBuf) -> Self {
        let logs: Logs = Arc::new(Mutex::new(LogBuffer::default()));
        let settings = Settings::load(&config_dir.join("settings.json"));
        Self {
            daemon: Daemon::new(logs, config_dir.join("rclone-rcd.pid")),
            jobs: Jobs::load(config_dir.join("jobs.json")),
            tasks: Tasks::load(config_dir.join("tasks.json")),
            mounts: Mounts::load(config_dir.join("mounts.json")),
            compares: Compares::new(),
            settings: RwLock::new(settings),
            config_dir,
            log_dir,
        }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.config_dir.join(name)
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    /// Runs a saved task in the background as its own rclone process, writing its log.
    pub fn start_task(&self, task: &Task, origin: &str) -> Result<JobRecord, String> {
        task.validate()?;
        let binary = self.daemon.status().binary.ok_or("rclone no está disponible")?;
        self.jobs.start_process(&self.daemon, &binary, &self.settings(), task.process_job(origin, &self.log_dir))
    }

    /// (Re)starts rclone. Jobs that were running in the old process are lost.
    pub fn restart_daemon(&self) -> Result<crate::rclone::DaemonStatus, String> {
        self.jobs.abandon_running("Se interrumpió al reiniciar rclone");
        self.daemon.start(&self.settings())
    }
}
