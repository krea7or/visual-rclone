//! Every backend operation goes through `dispatch`, so the Tauri command and the
//! debug HTTP bridge share exactly the same code path.

use serde::Serialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_opener::OpenerExt;

use crate::jobs::StartJob;
use crate::mounts::SavedMount;
use crate::settings::Settings;
use crate::state::AppState;
use crate::tasks::Task;

fn arg_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| format!("Falta el parámetro «{key}»"))
}

fn to_value<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

pub fn dispatch(app: &AppHandle, state: &AppState, cmd: &str, args: Value) -> Result<Value, String> {
    match cmd {
        "status" => to_value(state.daemon.status()),
        "restart" => to_value(crate::start_daemon(app)?),
        "rc" => {
            let method = arg_str(&args, "method")?;
            let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
            state.daemon.call(method, params)
        }
        "logs" => {
            let since = args.get("since").and_then(Value::as_u64).unwrap_or(0);
            let logs = state.daemon.logs.lock().unwrap();
            Ok(json!({ "epoch": logs.epoch, "lines": logs.since(since) }))
        }
        "logs_clear" => {
            state.daemon.logs.lock().unwrap().clear();
            Ok(Value::Null)
        }
        "settings_get" => to_value(state.settings()),
        "settings_set" => {
            let new: Settings = serde_json::from_value(args.get("settings").cloned().unwrap_or_default())
                .map_err(|e| format!("Ajustes inválidos: {e}"))?;
            new.save(&state.file("settings.json"))?;
            *state.settings.write().unwrap() = new.clone();
            to_value(new)
        }
        "remotes" => remotes(state),

        // ---- Jobs ----
        "job_start" => {
            let req: StartJob = serde_json::from_value(args).map_err(|e| format!("Trabajo inválido: {e}"))?;
            to_value(state.jobs.start(&state.daemon, req)?)
        }
        "job_stop" => {
            state.jobs.stop(&state.daemon, arg_str(&args, "uid")?)?;
            Ok(Value::Null)
        }
        "job_get" => to_value(state.jobs.get(arg_str(&args, "uid")?)),
        "job_result" => state
            .jobs
            .result(arg_str(&args, "uid")?)
            .ok_or_else(|| "El resultado ya no está disponible: se guarda hasta que cierras la app. Los detalles están en el registro de la tarea.".to_string()),
        "job_conflicts" => to_value(
            state
                .jobs
                .conflicts_of(arg_str(&args, "uid")?)
                .ok_or("Esos conflictos ya no están disponibles.")?,
        ),
        "job_resolve" => {
            let decisions: Vec<(String, String)> = args
                .get("decisions")
                .and_then(Value::as_array)
                .ok_or("Faltan las decisiones")?
                .iter()
                .filter_map(|d| Some((d.get("path")?.as_str()?.to_string(), d.get("action")?.as_str()?.to_string())))
                .collect();
            let binary = state.daemon.status().binary.ok_or("rclone no está disponible")?;
            let started = state.jobs.resolve(&state.daemon, &binary, &state.settings(), &state.file("resolve"), arg_str(&args, "uid")?, decisions)?;
            to_value(started)
        }
        "job_issues" => to_value(
            state
                .jobs
                .issues_of(arg_str(&args, "uid")?)
                .ok_or("Esa lista de archivos con error ya no está disponible.")?,
        ),
        "job_fix" => {
            let paths: Vec<String> = args
                .get("paths")
                .and_then(Value::as_array)
                .ok_or("Faltan los archivos")?
                .iter()
                .filter_map(|p| p.as_str().map(String::from))
                .collect();
            let download = args.get("download").and_then(Value::as_bool).unwrap_or(false);
            // Ignoring needs no rclone.
            let binary = state.daemon.status().binary.unwrap_or_default();
            let started = state.jobs.fix(
                &state.daemon,
                &binary,
                &state.settings(),
                &state.file("resolve"),
                arg_str(&args, "uid")?,
                arg_str(&args, "action")?,
                paths,
                download,
            )?;
            to_value(started)
        }
        "jobs_list" => {
            let (jobs, summary) = state.jobs.snapshot();
            Ok(json!({ "jobs": jobs, "summary": summary }))
        }
        "jobs_clear" => {
            state.jobs.clear_finished();
            Ok(Value::Null)
        }

        "explorer_transfer" => {
            let ask_when = state.settings().explorer_ask_when;
            let job = Task::explorer_transfer(
                arg_str(&args, "kind")?,
                arg_str(&args, "src")?,
                arg_str(&args, "dst")?,
                arg_str(&args, "label")?,
                &ask_when,
            )?;
            let binary = state.daemon.status().binary.ok_or("rclone no está disponible")?;
            to_value(state.jobs.start_process(&state.daemon, &binary, &state.settings(), job)?)
        }

        // ---- Tasks ----
        "tasks_list" => to_value(state.tasks.all_with_next_run(&state.log_dir)),
        "task_log_dir" => Ok(json!(state.log_dir.display().to_string())),
        "task_save" => {
            let task: Task = serde_json::from_value(args.get("task").cloned().unwrap_or_default())
                .map_err(|e| format!("Tarea inválida: {e}"))?;
            let saved = state.tasks.save(task)?;
            crate::tray::refresh(app);
            to_value(saved)
        }
        "task_delete" => {
            state.tasks.delete(arg_str(&args, "id")?)?;
            crate::tray::refresh(app);
            Ok(Value::Null)
        }
        "task_run" => {
            let task = state.tasks.get(arg_str(&args, "id")?)?;
            to_value(state.start_task(&task, "task")?)
        }
        "task_preview" => {
            let task: Task = match args.get("task") {
                Some(t) => serde_json::from_value(t.clone()).map_err(|e| format!("Tarea inválida: {e}"))?,
                None => state.tasks.get(arg_str(&args, "id")?)?,
            };
            let binary = state.daemon.status().binary.ok_or("rclone no está disponible")?;
            state.tasks.preview(&task, arg_str(&args, "token")?, &binary, &state.settings())
        }
        "task_preview_cancel" => {
            state.tasks.cancel_preview(arg_str(&args, "token")?);
            Ok(Value::Null)
        }
        // ---- Mounts ----
        "mounts_list" => Ok(state.mounts.status(&state.daemon)),
        "mount_save" => {
            let m: SavedMount = serde_json::from_value(args.get("mount").cloned().unwrap_or_default())
                .map_err(|e| format!("Montaje inválido: {e}"))?;
            to_value(state.mounts.save(m)?)
        }
        "mount_delete" => {
            state.mounts.delete(&state.daemon, arg_str(&args, "id")?)?;
            Ok(Value::Null)
        }
        "mount_start" => {
            state.mounts.mount(&state.daemon, arg_str(&args, "id")?)?;
            Ok(Value::Null)
        }
        "mount_stop" => {
            state.mounts.unmount(&state.daemon, arg_str(&args, "id")?)?;
            Ok(Value::Null)
        }
        "mount_suggest" => Ok(json!(crate::mounts::suggest_point(arg_str(&args, "remote")?))),

        // ---- System ----
        "autostart_get" => Ok(json!(app.autolaunch().is_enabled().unwrap_or(false))),
        "autostart_set" => {
            let enabled = args.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            let al = app.autolaunch();
            if enabled { al.enable() } else { al.disable() }.map_err(|e| format!("No se pudo cambiar el inicio automático: {e}"))?;
            Ok(json!(al.is_enabled().unwrap_or(enabled)))
        }
        "open_path" => {
            let path = arg_str(&args, "path")?;
            app.opener().open_path(path, None::<&str>).map_err(|e| format!("No se pudo abrir {path}: {e}"))?;
            Ok(Value::Null)
        }
        "open_url" => {
            let url = arg_str(&args, "url")?;
            if !url.starts_with("https://") {
                return Err("Solo se abren enlaces https".into());
            }
            app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "local_roots" => to_value(local_roots()),
        "platform" => Ok(json!({ "os": std::env::consts::OS, "arch": std::env::consts::ARCH })),
        other => Err(format!("Comando desconocido: {other}")),
    }
}

/// Remote names and types only: secrets from `config/dump` never reach the UI.
fn remotes(state: &AppState) -> Result<Value, String> {
    let dump = state.daemon.call("config/dump", json!({}))?;
    let mut out: Vec<Value> = dump
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(name, conf)| {
                    json!({
                        "name": name,
                        "type": conf.get("type").and_then(Value::as_str).unwrap_or(""),
                        "provider": conf.get("provider").and_then(Value::as_str),
                        "sharepoint": crate::sharepoint::is_sharepoint(conf),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|v| v["name"].as_str().unwrap_or("").to_lowercase());
    Ok(Value::Array(out))
}

#[derive(Serialize)]
struct LocalRoot {
    label: String,
    path: String,
}

fn local_roots() -> Vec<LocalRoot> {
    let mut roots = Vec::new();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if let Some(h) = home {
        roots.push(LocalRoot { label: "Carpeta personal".into(), path: h.display().to_string() });
    }
    #[cfg(windows)]
    for letter in b'A'..=b'Z' {
        let p = format!("{}:\\", letter as char);
        if std::path::Path::new(&p).exists() {
            roots.push(LocalRoot { label: format!("Unidad {}:", letter as char), path: p });
        }
    }
    #[cfg(not(windows))]
    {
        roots.push(LocalRoot { label: "Disco (/)".into(), path: "/".into() });
        if let Ok(entries) = std::fs::read_dir("/Volumes") {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || e.path().read_link().is_ok() {
                    continue; // the boot volume shows up as a symlink to "/"
                }
                roots.push(LocalRoot { label: name, path: e.path().display().to_string() });
            }
        }
    }
    roots
}
