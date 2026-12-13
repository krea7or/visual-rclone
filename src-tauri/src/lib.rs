mod commands;
mod compare;
mod conflicts;
mod guard;
mod issues;
mod jobs;
mod mounts;
mod rclone;
mod scheduler;
mod settings;
mod sharepoint;
mod state;
mod tasklog;
mod tasks;
mod tray;

#[cfg(debug_assertions)]
mod bridge;

use serde_json::Value;
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};
use tauri_plugin_notification::NotificationExt;

use jobs::JobRecord;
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

/// Starts rclone and then the mounts marked as automatic.
pub fn start_daemon(app: &AppHandle) -> Result<rclone::DaemonStatus, String> {
    let state = app.state::<AppState>();
    let st = state.restart_daemon()?;
    state.mounts.mount_all_auto(&state.daemon);
    Ok(st)
}

fn notify_finished(app: &AppHandle, job: &JobRecord) {
    let state = app.state::<AppState>();
    if !state.settings().notify_on_finish || job.dry_run {
        return;
    }
    // Scheduled jobs always notify; the rest only when the window isn't in front
    // (where the window itself shows the conflicts).
    if job.origin != "schedule" && window_in_front(app) {
        return;
    }
    let pending = job.conflicts.as_ref().map_or(0, |c| c.pending);
    let failed = job.issues.as_ref().filter(|_| job.kind != "check").map_or(0, |i| i.pending);
    let (title, body) = if failed > 0 {
        (
            format!("Archivos con error en {}", job.label),
            format!("{} no se pudieron transferir bien. Revísalos en Transferencias para reintentarlos o verificarlos.", files(failed)),
        )
    } else if pending > 0 {
        (
            format!("Conflictos en {}", job.label),
            format!("{} ya existían en el destino y son distintos. Decide qué hacer con ellos en Transferencias.", files(pending)),
        )
    } else if job.success {
        (format!("Terminado: {}", job.label), "La transferencia se completó correctamente.".to_string())
    } else {
        (format!("Error en {}", job.label), job.error.clone())
    };
    let _ = app.notification().builder().title(title).body(body).show();
}

fn files(n: usize) -> String {
    if n == 1 { "1 archivo".into() } else { format!("{n} archivos") }
}

fn window_in_front(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .map(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false))
        .unwrap_or(false)
}

/// "Preguntarme en cuanto aparezca": the first conflict of a run is announced at once.
/// With the window in front, the window itself opens the conflicts.
fn notify_conflicts(app: &AppHandle) {
    let state = app.state::<AppState>();
    for (label, pending) in state.jobs.conflicts.take_live_alerts() {
        if !state.settings().notify_on_finish || window_in_front(app) {
            continue;
        }
        let _ = app
            .notification()
            .builder()
            .title(format!("Conflictos en {label}"))
            .body(format!("{} ya existen en el destino y son distintos. La copia sigue con el resto mientras decides.", files(pending)))
            .show();
    }
}

/// Refreshes job progress once per second, records results and keeps the tray current.
fn job_monitor(app: AppHandle) {
    let mut last_running = usize::MAX;
    loop {
        std::thread::sleep(Duration::from_millis(1000));
        let state = app.state::<AppState>();
        let finished = state.jobs.poll(&state.daemon);
        for job in &finished {
            state.tasks.record_result(job);
            notify_finished(&app, job);
        }
        notify_conflicts(&app);
        let running = state.jobs.snapshot().1.running;
        if running != last_running || !finished.is_empty() {
            last_running = running;
            tray::refresh(&app);
        }
    }
}

/// Starts scheduled tasks when they are due. Runs every 20 seconds.
fn task_scheduler(app: AppHandle) {
    loop {
        std::thread::sleep(Duration::from_secs(20));
        let state = app.state::<AppState>();
        if !state.daemon.is_running() {
            continue;
        }
        let now = chrono::Local::now();
        for task in state.tasks.all() {
            let Some(sched) = &task.schedule else { continue };
            if !scheduler::is_due(sched, now, task.last_triggered) || state.jobs.running_for_task(&task.id) {
                continue;
            }
            state.tasks.update(&task.id, |t| t.last_triggered = jobs::now_ms());
            match state.start_task(&task, "schedule") {
                Ok(_) => rclone::app_log(&state.daemon.logs, "APP", format!("Tarea programada iniciada: {}", task.name)),
                Err(e) => {
                    rclone::app_log(&state.daemon.logs, "ERROR", format!("No se pudo iniciar «{}»: {e}", task.name));
                    state.tasks.update(&task.id, |t| {
                        t.last_run = Some(tasks::LastRun { at: jobs::now_ms(), success: false, error: e.clone(), job_uid: String::new() })
                    });
                }
            }
        }
        tray::refresh(&app);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        // Must be first: a second launch just brings the running window forward.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| tray::show_main(app)))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .invoke_handler(tauri::generate_handler![call])
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            // Task logs default to ~/Library/Logs/com.visualrclone.app or %LOCALAPPDATA%\com.visualrclone.app\logs.
            let log_dir = app.path().app_log_dir().unwrap_or_else(|_| config_dir.join("logs"));
            app.manage(AppState::new(config_dir, log_dir));

            // Opened at login: stay in the tray.
            if std::env::args().any(|a| a == "--hidden") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }

            tray::create(app.handle())?;

            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let _ = start_daemon(&handle);
            });
            let handle = app.handle().clone();
            std::thread::spawn(move || job_monitor(handle));
            let handle = app.handle().clone();
            std::thread::spawn(move || task_scheduler(handle));

            #[cfg(debug_assertions)]
            bridge::start(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                if app.state::<AppState>().settings().close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error al iniciar Visual Rclone");

    app.run(|app, event| match event {
        RunEvent::Exit => {
            if let Some(state) = app.try_state::<AppState>() {
                state.jobs.kill_processes();
                state.daemon.stop();
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => tray::show_main(app),
        _ => {}
    });
}
