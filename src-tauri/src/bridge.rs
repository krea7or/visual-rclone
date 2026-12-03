//! Development-only HTTP bridge: lets the UI run in a normal browser tab
//! (http://localhost:1420) against the real Rust backend.
//! Compiled only in debug builds and enabled only with `VR_DEV_BRIDGE=1`.

use serde_json::{Value, json};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

use crate::commands::dispatch;
use crate::state::AppState;

const ADDR: &str = "127.0.0.1:1430";
const ALLOWED_ORIGIN: &str = "http://localhost:1420";

pub fn start(app: AppHandle) {
    if std::env::var("VR_DEV_BRIDGE").as_deref() != Ok("1") {
        return;
    }
    let server = match tiny_http::Server::http(ADDR) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("dev bridge: no se pudo abrir {ADDR}: {e}");
            return;
        }
    };
    eprintln!("dev bridge escuchando en http://{ADDR}");
    for _ in 0..4 {
        let server = server.clone();
        let app = app.clone();
        std::thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let origin_ok = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Origin"))
                    .map(|h| h.value.as_str() == ALLOWED_ORIGIN)
                    .unwrap_or(false);
                let cors = [
                    tiny_http::Header::from_bytes("Access-Control-Allow-Origin", ALLOWED_ORIGIN).unwrap(),
                    tiny_http::Header::from_bytes("Access-Control-Allow-Headers", "Content-Type").unwrap(),
                    tiny_http::Header::from_bytes("Access-Control-Allow-Methods", "POST, OPTIONS").unwrap(),
                    tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                ];
                let respond = |code: u16, body: String| {
                    let mut r = tiny_http::Response::from_string(body).with_status_code(code);
                    for h in cors.iter().cloned() {
                        r.add_header(h);
                    }
                    r
                };
                if !origin_ok {
                    let _ = req.respond(respond(403, "{}".into()));
                    continue;
                }
                if req.method() == &tiny_http::Method::Options {
                    let _ = req.respond(respond(204, String::new()));
                    continue;
                }
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let cmd = parsed.get("cmd").and_then(Value::as_str).unwrap_or("").to_string();
                let args = parsed.get("args").cloned().unwrap_or(Value::Null);
                let state = app.state::<AppState>();
                let out = match dispatch(&app, &state, &cmd, args) {
                    Ok(data) => json!({ "ok": true, "data": data }),
                    Err(error) => json!({ "ok": false, "error": error }),
                };
                let _ = req.respond(respond(200, out.to_string()));
            }
        });
    }
}
