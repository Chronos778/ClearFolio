use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION, ERROR_PATH_NOT_FOUND,
    ERROR_SHARING_VIOLATION,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::core::PCWSTR;

use crate::folders::is_transient_or_lock_filename;
use crate::safety::{OwnedHandle, to_win32_path_wide};
use crate::sanitiser::to_extended_length_path;

#[derive(Debug, Clone)]
pub struct ReadinessConfig {
    /// Required duration of unchanged size + mtime before a recently modified file is considered ready.
    pub stability_window: Duration,
    /// Initial retry backoff on sharing violations (production default: 2s).
    pub initial_backoff: Duration,
    /// Single-step backoff ceiling (production default: 60s).
    pub max_step_backoff: Duration,
    /// Total backoff duration before parking a locked file in the visible queue (~2 minutes).
    pub max_total_lock_wait: Duration,
    /// Maximum retry attempts before parking in case retries advance faster than wall time.
    pub max_attempts: u32,
}

impl Default for ReadinessConfig {
    fn default() -> Self {
        Self {
            stability_window: Duration::from_secs(2),
            initial_backoff: Duration::from_secs(2),
            max_step_backoff: Duration::from_secs(60),
            max_total_lock_wait: Duration::from_secs(120),
            max_attempts: 6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadinessVerdict {
    Ready {
        size_bytes: u64,
        mtime_ns: i64,
    },
    IgnoredTransient,
    Stabilizing {
        wait_remaining_ms: u64,
    },
    LockedRetry {
        attempts: u32,
        retry_in_ms: u64,
        reason: String,
    },
    ParkedLocked {
        attempts: u32,
        reason: String,
    },
    AccessDenied {
        is_cfa_candidate: bool,
        reason: String,
    },
    Missing,
}

#[derive(Debug)]
struct TrackedState {
    size_bytes: u64,
    mtime_ns: i64,
    stable_since: Instant,
    first_locked_at: Option<Instant>,
    attempts: u32,
}

#[derive(Debug)]
enum ShareOpenOutcome {
    Opened,
    SharingViolation(String),
    AccessDenied(String),
    Missing,
    OtherError(String),
}

fn probe_share_open(path: &Path) -> ShareOpenOutcome {
    let Ok((_, wide)) = to_win32_path_wide(path) else {
        return ShareOpenOutcome::OtherError("invalid Win32 path".to_string());
    };
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };

    match handle {
        Ok(h) => {
            let _owned = OwnedHandle(h);
            ShareOpenOutcome::Opened
        }
        Err(e) => {
            let code = e.code().0 as u32 & 0xFFFF;
            let msg = std::io::Error::from_raw_os_error(e.code().0).to_string();
            if code == ERROR_SHARING_VIOLATION.0 || code == ERROR_LOCK_VIOLATION.0 {
                ShareOpenOutcome::SharingViolation(msg)
            } else if code == ERROR_ACCESS_DENIED.0 {
                ShareOpenOutcome::AccessDenied(msg)
            } else if code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0 {
                ShareOpenOutcome::Missing
            } else {
                ShareOpenOutcome::OtherError(msg)
            }
        }
    }
}

fn system_time_to_ns(st: SystemTime) -> i64 {
    match st.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
        Err(e) => {
            let d = e.duration();
            -(i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
        }
    }
}

fn is_cfa_protected_location(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    lower.contains("\\documents")
        || lower.contains("\\desktop")
        || lower.contains("\\pictures")
        || lower.contains("\\videos")
        || lower.contains("\\music")
}

/// Evaluates Section 4.5 readiness rules (temp ignore, stability window, share-mode open, exponential backoff -> parked).
pub struct ReadinessTracker {
    config: ReadinessConfig,
    states: HashMap<PathBuf, TrackedState>,
}

impl ReadinessTracker {
    pub fn new(config: ReadinessConfig) -> Self {
        Self {
            config,
            states: HashMap::new(),
        }
    }

    pub fn forget(&mut self, path: &Path) {
        self.states.remove(path);
    }

    pub fn check(&mut self, path: &Path) -> ReadinessVerdict {
        self.check_at(path, Instant::now(), SystemTime::now())
    }

    pub fn check_at(
        &mut self,
        path: &Path,
        now: Instant,
        wall_now: SystemTime,
    ) -> ReadinessVerdict {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if is_transient_or_lock_filename(name) {
            self.states.remove(path);
            return ReadinessVerdict::IgnoredTransient;
        }

        let ext_path = to_extended_length_path(path).unwrap_or_else(|_| path.to_path_buf());
        let meta = match std::fs::metadata(&ext_path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.states.remove(path);
                return ReadinessVerdict::Missing;
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                return ReadinessVerdict::AccessDenied {
                    is_cfa_candidate: is_cfa_protected_location(path),
                    reason: e.to_string(),
                };
            }
            Err(_) => return ReadinessVerdict::Missing,
        };

        let size_bytes = meta.len();
        let mtime = meta.modified().unwrap_or(wall_now);
        let mtime_ns = system_time_to_ns(mtime);
        let file_age = wall_now.duration_since(mtime).unwrap_or(Duration::ZERO);

        let entry = self
            .states
            .entry(path.to_path_buf())
            .or_insert_with(|| TrackedState {
                size_bytes,
                mtime_ns,
                stable_since: if file_age >= self.config.stability_window {
                    now.checked_sub(self.config.stability_window).unwrap_or(now)
                } else {
                    now
                },
                first_locked_at: None,
                attempts: 0,
            });

        if entry.size_bytes != size_bytes || entry.mtime_ns != mtime_ns {
            entry.size_bytes = size_bytes;
            entry.mtime_ns = mtime_ns;
            entry.stable_since = now;
            entry.first_locked_at = None;
            entry.attempts = 0;
        }

        let stable_elapsed = now.saturating_duration_since(entry.stable_since);
        if stable_elapsed < self.config.stability_window {
            let rem = self.config.stability_window.saturating_sub(stable_elapsed);
            return ReadinessVerdict::Stabilizing {
                wait_remaining_ms: u64::try_from(rem.as_millis()).unwrap_or(u64::MAX),
            };
        }

        match probe_share_open(path) {
            ShareOpenOutcome::Opened => {
                self.states.remove(path);
                ReadinessVerdict::Ready {
                    size_bytes,
                    mtime_ns,
                }
            }
            ShareOpenOutcome::Missing => {
                self.states.remove(path);
                ReadinessVerdict::Missing
            }
            ShareOpenOutcome::AccessDenied(reason) => ReadinessVerdict::AccessDenied {
                is_cfa_candidate: is_cfa_protected_location(path),
                reason,
            },
            ShareOpenOutcome::SharingViolation(reason) | ShareOpenOutcome::OtherError(reason) => {
                let first_lock = *entry.first_locked_at.get_or_insert(now);
                entry.attempts = entry.attempts.saturating_add(1);
                let elapsed = now.saturating_duration_since(first_lock);
                if elapsed >= self.config.max_total_lock_wait
                    || entry.attempts >= self.config.max_attempts
                {
                    ReadinessVerdict::ParkedLocked {
                        attempts: entry.attempts,
                        reason,
                    }
                } else {
                    let shift = entry.attempts.saturating_sub(1).min(10);
                    let mult = 1u32 << shift;
                    let step = self
                        .config
                        .initial_backoff
                        .saturating_mul(mult)
                        .min(self.config.max_step_backoff);
                    ReadinessVerdict::LockedRetry {
                        attempts: entry.attempts,
                        retry_in_ms: u64::try_from(step.as_millis()).unwrap_or(u64::MAX),
                        reason,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn exponential_backoff_progresses_over_2_minutes_before_parking() {
        let tmp = TempDir::new().expect("tempdir");
        let file = tmp.path().join("locked.pdf");
        std::fs::write(&file, b"busy").expect("write");

        let _lock = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&file)
            .expect("exclusive lock");

        let mut tracker = ReadinessTracker::new(ReadinessConfig {
            stability_window: Duration::ZERO,
            ..ReadinessConfig::default()
        });
        let base = Instant::now();
        let wall = SystemTime::now();

        let expect_retry = |t: &mut ReadinessTracker, offset_s: u64| match t.check_at(
            &file,
            base + Duration::from_secs(offset_s),
            wall,
        ) {
            ReadinessVerdict::LockedRetry { retry_in_ms, .. } => retry_in_ms,
            other => panic!("expected LockedRetry at +{offset_s}s, got {other:?}"),
        };

        assert_eq!(expect_retry(&mut tracker, 0), 2_000);
        assert_eq!(expect_retry(&mut tracker, 2), 4_000);
        assert_eq!(expect_retry(&mut tracker, 6), 8_000);
        assert_eq!(expect_retry(&mut tracker, 14), 16_000);
        assert_eq!(expect_retry(&mut tracker, 30), 32_000);

        match tracker.check_at(&file, base + Duration::from_secs(122), wall) {
            ReadinessVerdict::ParkedLocked { attempts, .. } => assert_eq!(attempts, 6),
            other => panic!("expected ParkedLocked after 122s, got {other:?}"),
        }
    }
}
