use std::io::{self, BufRead, Write};

use engine::brand;
use engine::memory;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum WorkerRequest {
    Ping,
    Capabilities,
    Shutdown,
}

#[derive(Debug, Serialize)]
struct WorkerResponse {
    ok: bool,
    app: &'static str,
    pid: u32,
    message: String,
}

fn main() {
    let background = std::env::args().any(|a| a == "--background");
    if background {
        let _ = memory::apply_eco_qos_to_current_process();
    }

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let resp = match serde_json::from_str::<WorkerRequest>(trimmed) {
            Ok(WorkerRequest::Ping) => WorkerResponse {
                ok: true,
                app: brand::APP_NAME,
                pid: std::process::id(),
                message: "pong".to_string(),
            },
            Ok(WorkerRequest::Capabilities) => WorkerResponse {
                ok: true,
                app: brand::APP_NAME,
                pid: std::process::id(),
                message: "M0 worker sidecar stub (no models loaded)".to_string(),
            },
            Ok(WorkerRequest::Shutdown) => {
                let done = WorkerResponse {
                    ok: true,
                    app: brand::APP_NAME,
                    pid: std::process::id(),
                    message: "shutting_down".to_string(),
                };
                if let Ok(json) = serde_json::to_string(&done) {
                    let _ = writeln!(stdout, "{json}");
                    let _ = stdout.flush();
                }
                break;
            }
            Err(e) => WorkerResponse {
                ok: false,
                app: brand::APP_NAME,
                pid: std::process::id(),
                message: format!("invalid request: {e}"),
            },
        };

        if let Ok(json) = serde_json::to_string(&resp) {
            let _ = writeln!(stdout, "{json}");
            let _ = stdout.flush();
        }
    }
}
