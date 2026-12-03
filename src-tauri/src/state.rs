use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use crate::jobs::Jobs;
use crate::mounts::Mounts;
use crate::rclone::{Daemon, LogBuffer, Logs};
use crate::settings::Settings;
use crate::tasks::Tasks;

pub struct AppState {
    pub daemon: Daemon,
    pub jobs: Jobs,
    pub tasks: Tasks,
    pub mounts: Mounts,
    pub settings: RwLock<Settings>,
    pub config_dir: PathBuf,
}

impl AppState {
    pub fn new(config_dir: PathBuf) -> Self {
        let logs: Logs = Arc::new(Mutex::new(LogBuffer::default()));
        let settings = Settings::load(&config_dir.join("settings.json"));
        Self {
            daemon: Daemon::new(logs, config_dir.join("rclone-rcd.pid")),
            jobs: Jobs::load(config_dir.join("jobs.json")),
            tasks: Tasks::load(config_dir.join("tasks.json")),
            mounts: Mounts::load(config_dir.join("mounts.json")),
            settings: RwLock::new(settings),
            config_dir,
        }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.config_dir.join(name)
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    /// (Re)starts rclone. Jobs that were running in the old process are lost.
    pub fn restart_daemon(&self) -> Result<crate::rclone::DaemonStatus, String> {
        self.jobs.abandon_running("Se interrumpió al reiniciar rclone");
        self.daemon.start(&self.settings())
    }
}
