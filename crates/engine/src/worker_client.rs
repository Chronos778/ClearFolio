use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::classifier::ClassificationDecision;
use crate::error::{EngineError, EngineResult};
use crate::intelligence::IntelligenceStatus;
use crate::memory::WorkerJob;
use crate::traits::CompiledRuleDraft;

pub const DEFAULT_WORKER_MEMORY_CAP_BYTES: usize = 1536 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerReply {
    pub ok: bool,
    pub app: String,
    pub pid: u32,
    pub message: String,
    pub payload: Option<serde_json::Value>,
}

/// Manages an isolated `worker` child process bound to a Windows Job Object with memory caps
/// and EcoQoS background throttling.
pub struct WorkerClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    _job: WorkerJob,
    pub pid: u32,
}

impl WorkerClient {
    pub fn spawn(worker_exe: &Path, memory_cap_bytes: usize) -> EngineResult<Self> {
        let mut cmd = Command::new(worker_exe);
        cmd.arg("--background")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            EngineError::actionable(
                "E_WORKER_SPAWN",
                format!(
                    "Failed to launch worker sidecar '{}'.",
                    worker_exe.display()
                ),
                e.to_string(),
                "Build the worker binary (`cargo build -p worker`) or reinstall ClearFolio.",
            )
        })?;

        let pid = child.id();
        let job = WorkerJob::new(memory_cap_bytes)?;
        job.assign_pid(pid)?;

        let stdin = child.stdin.take().ok_or_else(|| EngineError::Io {
            context: "opening worker stdin".to_string(),
            source: std::io::Error::other("missing stdin pipe"),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| EngineError::Io {
            context: "opening worker stdout".to_string(),
            source: std::io::Error::other("missing stdout pipe"),
        })?;

        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            _job: job,
            pid,
        })
    }

    fn send_raw(&mut self, request: serde_json::Value) -> EngineResult<WorkerReply> {
        let line = serde_json::to_string(&request).map_err(|e| EngineError::Io {
            context: "serializing worker request".to_string(),
            source: std::io::Error::other(e.to_string()),
        })?;
        writeln!(self.stdin, "{line}").map_err(|e| EngineError::Io {
            context: "writing worker stdin".to_string(),
            source: e,
        })?;
        self.stdin.flush().map_err(|e| EngineError::Io {
            context: "flushing worker stdin".to_string(),
            source: e,
        })?;

        let mut resp_line = String::new();
        let n = self
            .stdout
            .read_line(&mut resp_line)
            .map_err(|e| EngineError::Io {
                context: "reading worker stdout".to_string(),
                source: e,
            })?;
        if n == 0 {
            return Err(EngineError::actionable(
                "E_WORKER_EOF",
                "Worker sidecar exited unexpectedly.",
                "EOF received on worker stdout.",
                "Restart the worker or check if it hit the memory cap.",
            ));
        }

        let reply: WorkerReply =
            serde_json::from_str(resp_line.trim()).map_err(|e| EngineError::Io {
                context: "parsing worker response JSON".to_string(),
                source: std::io::Error::other(e.to_string()),
            })?;
        if !reply.ok {
            return Err(EngineError::actionable(
                "E_WORKER_ERROR",
                reply.message.clone(),
                format!("Worker PID {} returned ok=false.", reply.pid),
                "Check the request parameters and try again.",
            ));
        }
        Ok(reply)
    }

    pub fn ping(&mut self) -> EngineResult<WorkerReply> {
        self.send_raw(serde_json::json!({ "op": "ping" }))
    }

    pub fn capabilities(&mut self) -> EngineResult<IntelligenceStatus> {
        let reply = self.send_raw(serde_json::json!({ "op": "capabilities" }))?;
        let payload = reply.payload.ok_or_else(|| EngineError::Io {
            context: "missing capabilities payload".to_string(),
            source: std::io::Error::other("null payload"),
        })?;
        serde_json::from_value(payload).map_err(|e| EngineError::Io {
            context: "decoding worker capabilities".to_string(),
            source: std::io::Error::other(e.to_string()),
        })
    }

    pub fn classify(
        &mut self,
        path: &Path,
        text_excerpt: &str,
        language_hint: Option<&str>,
    ) -> EngineResult<ClassificationDecision> {
        let reply = self.send_raw(serde_json::json!({
            "op": "classify",
            "path": path.to_string_lossy(),
            "text_excerpt": text_excerpt,
            "language_hint": language_hint,
        }))?;
        let payload = reply.payload.ok_or_else(|| EngineError::Io {
            context: "missing classify payload".to_string(),
            source: std::io::Error::other("null payload"),
        })?;
        serde_json::from_value(payload).map_err(|e| EngineError::Io {
            context: "decoding worker classification".to_string(),
            source: std::io::Error::other(e.to_string()),
        })
    }

    pub fn compile_rule(&mut self, plain_language: &str) -> EngineResult<CompiledRuleDraft> {
        let reply = self.send_raw(serde_json::json!({
            "op": "compile_rule",
            "plain_language": plain_language,
        }))?;
        let payload = reply.payload.ok_or_else(|| EngineError::Io {
            context: "missing compile_rule payload".to_string(),
            source: std::io::Error::other("null payload"),
        })?;
        serde_json::from_value(payload).map_err(|e| EngineError::Io {
            context: "decoding compiled rule".to_string(),
            source: std::io::Error::other(e.to_string()),
        })
    }

    pub fn shutdown(&mut self) -> EngineResult<()> {
        let _ = self.send_raw(serde_json::json!({ "op": "shutdown" }))?;
        let _ = self.child.wait();
        Ok(())
    }
}

impl Drop for WorkerClient {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Locates `worker.exe` next to the current executable or in Cargo's target directories.
pub fn resolve_worker_executable() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("worker.exe");
        if sibling.is_file() {
            return Some(sibling);
        }
        if let Some(parent) = dir.parent() {
            let up = parent.join("worker.exe");
            if up.is_file() {
                return Some(up);
            }
        }
    }
    for rel in ["target/debug/worker.exe", "target/release/worker.exe"] {
        let p = PathBuf::from(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}
