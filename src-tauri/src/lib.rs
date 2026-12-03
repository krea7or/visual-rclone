mod commands;
mod jobs;
mod rclone;
mod settings;
mod state;
mod tasks;

#[cfg(debug_assertions)]
mod bridge;

use serde_json::Value;
use tauri::{AppHandle, Manager, RunEvent};

use state::AppState;

/// Single entry point from the UI: `invoke("call", { cmd, args })`.
#[tauri::command]
async fn call(app: AppHandle, cmd: String, args: Option<Value>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        commands::dispatch(&app, &state, &cmd, args.unwrap_or(Value::Null))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![call])
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            app.manage(AppState::new(config_dir));

            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let state = handle.state::<AppState>();
                let _ = state.daemon.start(&state.settings());
            });

            // Job monitor: refreshes progress and records results once per second.
            let handle = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_millis(1000));
                let state = handle.state::<AppState>();
                for job in state.jobs.poll(&state.daemon) {
                    state.tasks.record_result(&job);
                }
            });

            #[cfg(debug_assertions)]
            bridge::start(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error al iniciar Visual Rclone");

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app.try_state::<AppState>() {
                state.daemon.stop();
            }
        }
    });
}
