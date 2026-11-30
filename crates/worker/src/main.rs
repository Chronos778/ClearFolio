use std::io::{self, BufRead, Write};
use std::path::Path;

use engine::brand;
use engine::intelligence::{
    StructuredFallbackLlm, classify_with_ensemble, discover_intelligence_status,
};
use engine::memory;
use engine::rules::compile_plain_language_rule;
use engine::traits::ExtractedContent;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum WorkerRequest {
    Ping,
    Capabilities,
    Classify {
        path: String,
        text_excerpt: String,
        language_hint: Option<String>,
    },
    CompileRule {
        plain_language: String,
    },
    Shutdown,
}

#[derive(Debug, Serialize)]
struct WorkerResponse {
    ok: bool,
    app: &'static str,
    pid: u32,
    message: String,
    payload: Option<serde_json::Value>,
}

fn ok_resp(message: impl Into<String>, payload: Option<serde_json::Value>) -> WorkerResponse {
    WorkerResponse {
        ok: true,
        app: brand::APP_NAME,
        pid: std::process::id(),
        message: message.into(),
        payload,
    }
}

fn err_resp(message: impl Into<String>) -> WorkerResponse {
    WorkerResponse {
        ok: false,
        app: brand::APP_NAME,
        pid: std::process::id(),
        message: message.into(),
        payload: None,
    }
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

        let mut should_break = false;
        let resp = match serde_json::from_str::<WorkerRequest>(trimmed) {
            Ok(WorkerRequest::Ping) => ok_resp("pong", None),
            Ok(WorkerRequest::Capabilities) => {
                let status = discover_intelligence_status(None);
                ok_resp(
                    format!("worker ready ({:?} tier)", status.active_tier),
                    serde_json::to_value(status).ok(),
                )
            }
            Ok(WorkerRequest::Classify {
                path,
                text_excerpt,
                language_hint,
            }) => {
                let extracted = ExtractedContent {
                    text: text_excerpt,
                    language_hint,
                    page_count: 1,
                    needs_ocr: false,
                    metadata: serde_json::Value::Null,
                };
                let llm = StructuredFallbackLlm;
                let decision = classify_with_ensemble(Path::new(&path), &extracted, Some(&llm));
                ok_resp("classified", serde_json::to_value(decision).ok())
            }
            Ok(WorkerRequest::CompileRule { plain_language }) => {
                match compile_plain_language_rule(&plain_language) {
                    Ok(draft) => ok_resp("compiled", serde_json::to_value(draft).ok()),
                    Err(e) => err_resp(e.to_string()),
                }
            }
            Ok(WorkerRequest::Shutdown) => {
                should_break = true;
                ok_resp("shutting_down", None)
            }
            Err(e) => err_resp(format!("invalid request: {e}")),
        };

        if let Ok(json) = serde_json::to_string(&resp) {
            let _ = writeln!(stdout, "{json}");
            let _ = stdout.flush();
        }

        if should_break {
            break;
        }
    }
}
