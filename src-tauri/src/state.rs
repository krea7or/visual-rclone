use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use crate::rclone::{Daemon, LogBuffer, Logs};
use crate::settings::Settings;

pub struct AppState {
    pub daemon: Daemon,
    pub settings: RwLock<Settings>,
    pub config_dir: PathBuf,
}

impl AppState {
    pub fn new(config_dir: PathBuf) -> Self {
        let logs: Logs = Arc::new(Mutex::new(LogBuffer::default()));
        let settings = Settings::load(&config_dir.join("settings.json"));
        Self { daemon: Daemon::new(logs), settings: RwLock::new(settings), config_dir }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.config_dir.join(name)
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }
}
