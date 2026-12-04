//! Menu-bar (macOS) / system-tray (Windows) icon: open the window, run a task, quit.

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::state::AppState;

const TRAY_ID: &str = "main";

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let state = app.state::<AppState>();
    let tasks = state.tasks.all();
    let running = state.jobs.snapshot().1.running;

    let task_menu = Submenu::with_id(app, "tasks", "Ejecutar tarea", !tasks.is_empty())?;
    for t in &tasks {
        let label = if t.mode == "copy" { t.name.clone() } else { format!("{}…", t.name) };
        task_menu.append(&MenuItem::with_id(app, format!("task:{}", t.id), label, true, None::<&str>)?)?;
    }
    let status = MenuItem::with_id(
        app,
        "status",
        if running == 0 { "Sin transferencias".to_string() } else { format!("{running} transferencias en curso") },
        false,
        None::<&str>,
    )?;
    Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "show", "Abrir Visual Rclone", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &status,
            &MenuItem::with_id(app, "stop_all", "Detener todas las transferencias", running > 0, None::<&str>)?,
            &task_menu,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "Salir de Visual Rclone", true, None::<&str>)?,
        ],
    )
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_menu(app)?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .tooltip("Visual Rclone")
        .menu(&menu)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            // On Windows a left click opens the window; the right click shows the menu.
            if cfg!(not(target_os = "macos")) {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                    show_main(tray.app_handle());
                }
            }
        })
        .build(app)?;
    Ok(())
}

/// Rebuilds the menu (task list, running count) and tooltip.
pub fn refresh(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else { return };
    if let Ok(menu) = build_menu(app) {
        let _ = tray.set_menu(Some(menu));
    }
    let running = app.state::<AppState>().jobs.snapshot().1.running;
    let tip = if running == 0 { "Visual Rclone".to_string() } else { format!("Visual Rclone: {running} transferencias") };
    let _ = tray.set_tooltip(Some(tip));
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn on_menu(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    match id {
        "show" => show_main(app),
        "quit" => app.exit(0),
        "stop_all" => {
            for j in state.jobs.snapshot().0.into_iter().filter(|j| !j.finished) {
                let _ = state.jobs.stop(&state.daemon, &j.uid);
            }
        }
        _ if id.starts_with("task:") => {
            let task_id = &id[5..];
            let Ok(task) = state.tasks.get(task_id) else { return };
            // Copying and comparing never delete anything: run them straight away.
            if task.mode == "copy" || task.mode == "check" {
                if let Err(e) = state.start_task(&task, "task") {
                    crate::rclone::app_log(&state.daemon.logs, "ERROR", format!("{}: {e}", task.name));
                }
                refresh(app);
            } else {
                // Sync and move can delete files: show the preview in the window first.
                show_main(app);
                let _ = app.emit("open-task-preview", task_id.to_string());
            }
        }
        _ => {}
    }
}
