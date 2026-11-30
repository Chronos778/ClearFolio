use std::collections::HashSet;
use std::path::{Path, PathBuf};

use chrono::Utc;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Database;
use crate::error::{EngineError, EngineResult};
use crate::sanitiser::{resolve_non_colliding_path, sanitise_component, with_collision_suffix};
use crate::traits::FileOps;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedMoveInput {
    pub source_path: PathBuf,
    pub dest_dir: PathBuf,
    pub desired_name: String,
    pub force_cross_volume: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalOpRecord {
    pub id: String,
    pub batch_id: String,
    pub seq: i64,
    pub op_kind: String,
    pub source_path: String,
    pub dest_path: String,
    pub expected_size: u64,
    pub expected_mtime_ns: i64,
    pub expected_blake3: String,
    pub cross_volume: bool,
    pub status: String,
    pub error_msg: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchSummary {
    pub id: String,
    pub mode: String,
    pub status: String,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub note: Option<String>,
    pub op_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ReconcileReport {
    pub promoted_completed: usize,
    pub cancelled_cleanly: usize,
    pub completed_undos: usize,
    pub reset_for_undo: usize,
    pub anomalies: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UndoReport {
    pub batch_id: String,
    pub reverted: usize,
    pub skipped: Vec<UndoSkip>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoSkip {
    pub op_id: String,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchCheckpoint {
    AfterBatchPlanned,
    AfterMarkInProgress(i64),
    AfterCrossVolumeCopyBeforeSourceDelete(i64),
    AfterFilesystemOpBeforeCommit(i64),
    AfterOpCompleted(i64),
}

pub struct Journal;

impl Journal {
    pub fn list_batches(db: &Database, limit: usize) -> EngineResult<Vec<BatchSummary>> {
        db.with_conn("listing journal batches", |conn| {
            let mut stmt = conn.prepare(
                "SELECT b.id, b.mode, b.status, b.created_at, b.completed_at, b.note,
                        (SELECT COUNT(*) FROM journal_ops j WHERE j.batch_id = b.id) AS op_count
                 FROM batches b
                 ORDER BY b.created_at DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit as i64], |r| {
                Ok(BatchSummary {
                    id: r.get(0)?,
                    mode: r.get(1)?,
                    status: r.get(2)?,
                    created_at: r.get(3)?,
                    completed_at: r.get(4)?,
                    note: r.get(5)?,
                    op_count: r.get(6)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }

    pub fn batch_ops(db: &Database, batch_id: &str) -> EngineResult<Vec<JournalOpRecord>> {
        db.with_conn("loading journal operations", |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, batch_id, seq, op_kind, source_path, dest_path, expected_size,
                        expected_mtime_ns, expected_blake3, cross_volume, status, error_msg, updated_at
                 FROM journal_ops
                 WHERE batch_id = ?1
                 ORDER BY seq ASC",
            )?;
            let rows = stmt.query_map(params![batch_id], |r| {
                Ok(JournalOpRecord {
                    id: r.get(0)?,
                    batch_id: r.get(1)?,
                    seq: r.get(2)?,
                    op_kind: r.get(3)?,
                    source_path: r.get(4)?,
                    dest_path: r.get(5)?,
                    expected_size: r.get::<_, i64>(6)? as u64,
                    expected_mtime_ns: r.get(7)?,
                    expected_blake3: r.get(8)?,
                    cross_volume: r.get::<_, i64>(9)? != 0,
                    status: r.get(10)?,
                    error_msg: r.get(11)?,
                    updated_at: r.get(12)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }

    /// Writes `Planned` intent rows to SQLite before touching any filesystem destination.
    pub fn plan_batch(
        db: &Database,
        fs: &dyn FileOps,
        mode: &str,
        note: Option<&str>,
        moves: &[PlannedMoveInput],
    ) -> EngineResult<String> {
        if moves.is_empty() {
            return Err(EngineError::actionable(
                "E_EMPTY_BATCH",
                "Cannot plan an empty file batch.",
                "No files were provided for sorting or renaming.",
                "Select at least one file before applying changes.",
            ));
        }

        let batch_id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let mut reserved_dests: HashSet<String> = HashSet::new();
        let mut planned_ops = Vec::with_capacity(moves.len());

        for (idx, item) in moves.iter().enumerate() {
            let snap = fs.snapshot(&item.source_path)?;
            let desired_sanitised = sanitise_component(&item.desired_name);
            let mut dest_path = resolve_non_colliding_path(&item.dest_dir, &desired_sanitised, fs)?;

            // Also prevent intra-batch target collisions before any disk mutations happen.
            let mut collision_idx = 2u32;
            while reserved_dests.contains(&dest_path.to_string_lossy().to_lowercase()) {
                let candidate_name = with_collision_suffix(&desired_sanitised, collision_idx);
                let candidate_path = item.dest_dir.join(&candidate_name);
                if !fs.exists_case_insensitive(&candidate_path)? {
                    dest_path = candidate_path;
                } else {
                    collision_idx += 1;
                    continue;
                }
                collision_idx += 1;
            }
            reserved_dests.insert(dest_path.to_string_lossy().to_lowercase());

            let cross_volume =
                item.force_cross_volume || !fs.same_volume(&item.source_path, &dest_path)?;

            planned_ops.push(JournalOpRecord {
                id: Uuid::new_v4().to_string(),
                batch_id: batch_id.clone(),
                seq: idx as i64,
                op_kind: "move".to_string(),
                source_path: item.source_path.to_string_lossy().to_string(),
                dest_path: dest_path.to_string_lossy().to_string(),
                expected_size: snap.size_bytes,
                expected_mtime_ns: snap.mtime_ns,
                expected_blake3: snap.blake3,
                cross_volume,
                status: "Planned".to_string(),
                error_msg: None,
                updated_at: now.clone(),
            });
        }

        db.with_conn("recording planned batch", |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO batches (id, mode, status, created_at, note)
                 VALUES (?1, ?2, 'Planned', ?3, ?4)",
                params![batch_id, mode, now, note],
            )?;

            for op in &planned_ops {
                tx.execute(
                    "INSERT INTO journal_ops (
                        id, batch_id, seq, op_kind, source_path, dest_path,
                        expected_size, expected_mtime_ns, expected_blake3,
                        cross_volume, status, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        op.id,
                        op.batch_id,
                        op.seq,
                        op.op_kind,
                        op.source_path,
                        op.dest_path,
                        op.expected_size as i64,
                        op.expected_mtime_ns,
                        op.expected_blake3,
                        i64::from(op.cross_volume),
                        op.status,
                        op.updated_at,
                    ],
                )?;
            }

            tx.commit()?;
            Ok(())
        })?;

        Ok(batch_id)
    }

    pub fn execute_batch(db: &Database, fs: &dyn FileOps, batch_id: &str) -> EngineResult<()> {
        Self::execute_batch_with_observer(db, fs, batch_id, |_| {})
    }

    pub fn execute_batch_with_observer(
        db: &Database,
        fs: &dyn FileOps,
        batch_id: &str,
        mut observer: impl FnMut(BatchCheckpoint),
    ) -> EngineResult<()> {
        observer(BatchCheckpoint::AfterBatchPlanned);
        let ops = Self::batch_ops(db, batch_id)?;

        for op in ops {
            if op.status != "Planned" {
                continue;
            }
            Self::set_op_status(db, &op.id, "InProgress", None)?;
            observer(BatchCheckpoint::AfterMarkInProgress(op.seq));

            let src = Path::new(&op.source_path);
            let dst = Path::new(&op.dest_path);

            let exec_res: EngineResult<()> = if op.cross_volume {
                let copied_hash = fs.copy_preserving_metadata(src, dst)?;
                if copied_hash != op.expected_blake3 {
                    let _ = fs.remove_file(dst);
                    Err(EngineError::actionable(
                        "E_HASH_MISMATCH",
                        format!("Hash changed mid-copy for '{}'.", src.display()),
                        format!(
                            "Expected BLAKE3 {}, observed {}.",
                            op.expected_blake3, copied_hash
                        ),
                        "Source file was left untouched; retry once no program is editing the file.",
                    ))
                } else {
                    observer(BatchCheckpoint::AfterCrossVolumeCopyBeforeSourceDelete(
                        op.seq,
                    ));
                    fs.remove_file(src)
                }
            } else {
                fs.move_same_volume(src, dst)
            };

            if let Err(err) = exec_res {
                Self::set_op_status(db, &op.id, "Failed", Some(&err.to_string()))?;
                Self::refresh_batch_status(db, batch_id)?;
                return Err(err);
            }

            observer(BatchCheckpoint::AfterFilesystemOpBeforeCommit(op.seq));
            Self::set_op_status(db, &op.id, "Completed", None)?;
            let dst_name = dst.file_name().and_then(|s| s.to_str()).unwrap_or_default();
            let _ = db.update_file_path_by_path(&op.source_path, &op.dest_path, dst_name);
            observer(BatchCheckpoint::AfterOpCompleted(op.seq));
        }

        Self::refresh_batch_status(db, batch_id)?;
        Ok(())
    }

    /// Reconciles any `Planned`, `InProgress`, or `UndoInProgress` operations left after a crash.
    pub fn reconcile_unfinished(db: &Database, fs: &dyn FileOps) -> EngineResult<ReconcileReport> {
        let mut report = ReconcileReport::default();
        let pending_ops = db.with_conn("loading unfinished journal ops", |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, batch_id, seq, op_kind, source_path, dest_path, expected_size,
                        expected_mtime_ns, expected_blake3, cross_volume, status, error_msg, updated_at
                 FROM journal_ops
                 WHERE status IN ('Planned', 'InProgress', 'UndoInProgress')
                 ORDER BY batch_id, seq ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(JournalOpRecord {
                    id: r.get(0)?,
                    batch_id: r.get(1)?,
                    seq: r.get(2)?,
                    op_kind: r.get(3)?,
                    source_path: r.get(4)?,
                    dest_path: r.get(5)?,
                    expected_size: r.get::<_, i64>(6)? as u64,
                    expected_mtime_ns: r.get(7)?,
                    expected_blake3: r.get(8)?,
                    cross_volume: r.get::<_, i64>(9)? != 0,
                    status: r.get(10)?,
                    error_msg: r.get(11)?,
                    updated_at: r.get(12)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })?;

        let mut touched_batches = HashSet::new();

        for op in pending_ops {
            touched_batches.insert(op.batch_id.clone());
            let src = Path::new(&op.source_path);
            let dst = Path::new(&op.dest_path);
            let src_exists = fs.exists_case_insensitive(src).unwrap_or(false);
            let dst_exists = fs.exists_case_insensitive(dst).unwrap_or(false);

            match op.status.as_str() {
                "Planned" | "InProgress" => {
                    match (src_exists, dst_exists) {
                        (true, false) => {
                            Self::set_op_status(db, &op.id, "CancelledOnCrash", None)?;
                            report.cancelled_cleanly += 1;
                        }
                        (false, true) => match fs.blake3_file(dst) {
                            Ok(h) if h == op.expected_blake3 => {
                                Self::set_op_status(db, &op.id, "Completed", None)?;
                                report.promoted_completed += 1;
                            }
                            Ok(h) => {
                                let msg = format!(
                                    "Destination hash mismatch after crash (expected {}, got {h})",
                                    op.expected_blake3
                                );
                                Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                                report.anomalies.push(msg);
                            }
                            Err(e) => {
                                let msg = format!("Failed hashing destination on recovery: {e}");
                                Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                                report.anomalies.push(msg);
                            }
                        },
                        (true, true) => {
                            // Cross-volume copy was interrupted before source deletion; verify source intact, then drop uncommitted dst copy.
                            match fs.blake3_file(src) {
                                Ok(h) if h == op.expected_blake3 => {
                                    let _ = fs.remove_file(dst);
                                    Self::set_op_status(db, &op.id, "CancelledOnCrash", None)?;
                                    report.cancelled_cleanly += 1;
                                }
                                Ok(h) => {
                                    let msg = format!(
                                        "Both source and dest exist after crash, and source hash changed (expected {}, got {h})",
                                        op.expected_blake3
                                    );
                                    Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                                    report.anomalies.push(msg);
                                }
                                Err(e) => {
                                    let msg = format!("Failed hashing source during recovery: {e}");
                                    Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                                    report.anomalies.push(msg);
                                }
                            }
                        }
                        (false, false) => {
                            let msg = format!(
                                "Neither source '{}' nor dest '{}' found during crash recovery",
                                op.source_path, op.dest_path
                            );
                            Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                            report.anomalies.push(msg);
                        }
                    }
                }
                "UndoInProgress" => match (src_exists, dst_exists) {
                    (false, true) => {
                        Self::set_op_status(db, &op.id, "Completed", None)?;
                        report.reset_for_undo += 1;
                    }
                    (true, false) => match fs.blake3_file(src) {
                        Ok(h) if h == op.expected_blake3 => {
                            Self::set_op_status(db, &op.id, "Undone", None)?;
                            report.completed_undos += 1;
                        }
                        Ok(h) => {
                            let msg = format!(
                                "Source hash mismatch after crash during Undo (expected {}, got {h})",
                                op.expected_blake3
                            );
                            Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                            report.anomalies.push(msg);
                        }
                        Err(e) => {
                            let msg = format!("Failed hashing source during Undo recovery: {e}");
                            Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                            report.anomalies.push(msg);
                        }
                    },
                    (true, true) => match fs.blake3_file(dst) {
                        Ok(h) if h == op.expected_blake3 => {
                            let _ = fs.remove_file(src);
                            Self::set_op_status(db, &op.id, "Completed", None)?;
                            report.reset_for_undo += 1;
                        }
                        _ => {
                            let msg = format!(
                                "Both paths present during Undo recovery for '{}'",
                                op.source_path
                            );
                            Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                            report.anomalies.push(msg);
                        }
                    },
                    (false, false) => {
                        let msg = format!(
                            "Both paths missing during Undo recovery for '{}'",
                            op.source_path
                        );
                        Self::set_op_status(db, &op.id, "Anomaly", Some(&msg))?;
                        report.anomalies.push(msg);
                    }
                },
                _ => {}
            }
        }

        for batch_id in touched_batches {
            Self::refresh_batch_status(db, &batch_id)?;
        }

        Ok(report)
    }

    /// Replays inverse operations for a batch, verifying every file is still where we left it.
    pub fn undo_batch(db: &Database, fs: &dyn FileOps, batch_id: &str) -> EngineResult<UndoReport> {
        let mut report = UndoReport {
            batch_id: batch_id.to_string(),
            ..Default::default()
        };

        let mut ops = Self::batch_ops(db, batch_id)?;
        ops.reverse();

        for op in ops {
            if op.status != "Completed" {
                continue;
            }

            let src = Path::new(&op.source_path);
            let dst = Path::new(&op.dest_path);

            if !fs.exists_case_insensitive(dst)? {
                report.skipped.push(UndoSkip {
                    op_id: op.id,
                    path: op.dest_path,
                    reason: "File is no longer at the sorted location (it may have been moved or renamed externally).".to_string(),
                });
                continue;
            }

            let actual_hash = fs.blake3_file(dst)?;
            if actual_hash != op.expected_blake3 {
                report.skipped.push(UndoSkip {
                    op_id: op.id,
                    path: op.dest_path,
                    reason: format!(
                        "File contents changed since sorting (expected {}, found {}).",
                        op.expected_blake3, actual_hash
                    ),
                });
                continue;
            }

            if fs.exists_case_insensitive(src)? {
                report.skipped.push(UndoSkip {
                    op_id: op.id,
                    path: op.source_path,
                    reason: "Original path is now occupied by another file; refusing to overwrite."
                        .to_string(),
                });
                continue;
            }

            Self::set_op_status(db, &op.id, "UndoInProgress", None)?;

            let cross_vol = op.cross_volume || !fs.same_volume(dst, src)?;
            let undo_res: EngineResult<()> = if cross_vol {
                let restored_hash = fs.copy_preserving_metadata(dst, src)?;
                if restored_hash != op.expected_blake3 {
                    let _ = fs.remove_file(src);
                    Err(EngineError::actionable(
                        "E_UNDO_HASH_MISMATCH",
                        format!("Undo copy verification failed for '{}'.", dst.display()),
                        format!(
                            "Expected BLAKE3 {}, observed {}.",
                            op.expected_blake3, restored_hash
                        ),
                        "Sorted file was left untouched; retry undo.",
                    ))
                } else {
                    fs.remove_file(dst)
                }
            } else {
                fs.move_same_volume(dst, src)
            };

            match undo_res {
                Ok(()) => {
                    Self::set_op_status(db, &op.id, "Undone", None)?;
                    let src_name = src.file_name().and_then(|s| s.to_str()).unwrap_or_default();
                    let _ = db.update_file_path_by_path(&op.dest_path, &op.source_path, src_name);
                    report.reverted += 1;
                }
                Err(e) => {
                    Self::set_op_status(db, &op.id, "Completed", Some(&e.to_string()))?;
                    Self::refresh_batch_status(db, batch_id)?;
                    return Err(e);
                }
            }
        }

        if report.reverted > 0 {
            let _ = db.mark_queue_reverted_by_batch(batch_id);
        }

        Self::refresh_batch_status(db, batch_id)?;
        Ok(report)
    }

    fn set_op_status(
        db: &Database,
        op_id: &str,
        status: &str,
        error_msg: Option<&str>,
    ) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        db.with_conn("updating journal op status", |conn| {
            conn.execute(
                "UPDATE journal_ops SET status = ?2, error_msg = ?3, updated_at = ?4 WHERE id = ?1",
                params![op_id, status, error_msg, now],
            )?;
            Ok(())
        })
    }

    fn refresh_batch_status(db: &Database, batch_id: &str) -> EngineResult<()> {
        let ops = Self::batch_ops(db, batch_id)?;
        let has_completed = ops.iter().any(|o| o.status == "Completed");
        let has_undone = ops.iter().any(|o| o.status == "Undone");
        let has_failed_or_anomaly = ops
            .iter()
            .any(|o| o.status == "Failed" || o.status == "Anomaly");
        let has_cancelled = ops.iter().any(|o| o.status == "CancelledOnCrash");

        let status = if has_failed_or_anomaly {
            "AttentionNeeded"
        } else if has_completed && has_undone {
            "PartiallyUndone"
        } else if has_completed && has_cancelled {
            "PartiallyCompleted"
        } else if has_completed {
            "Completed"
        } else if has_undone {
            "Undone"
        } else if has_cancelled {
            "Aborted"
        } else {
            "Planned"
        };

        let completed_at = if matches!(
            status,
            "Completed" | "Undone" | "Aborted" | "PartiallyCompleted" | "PartiallyUndone"
        ) {
            Some(Utc::now().to_rfc3339())
        } else {
            None
        };

        db.with_conn("updating batch status", |conn| {
            conn.execute(
                "UPDATE batches SET status = ?2, completed_at = COALESCE(?3, completed_at) WHERE id = ?1",
                params![batch_id, status, completed_at],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{Win32FileOps, write_ads_stream};
    use tempfile::TempDir;

    #[test]
    fn move_and_undo_preserve_motw_and_detect_external_move() {
        let dir = TempDir::new().expect("tempdir");
        let src_dir = dir.path().join("Downloads");
        let dst_dir = dir.path().join("Sorted");
        std::fs::create_dir_all(&src_dir).expect("mkdir src");

        let f1 = src_dir.join("raw1.pdf");
        let f2 = src_dir.join("raw2.pdf");
        std::fs::write(&f1, b"invoice-one").expect("w1");
        std::fs::write(&f2, b"invoice-two").expect("w2");
        let motw = b"[ZoneTransfer]\r\nZoneId=3\r\n";
        write_ads_stream(&f1, ":Zone.Identifier:$DATA", motw).expect("motw1");

        let db = Database::open(&dir.path().join("index.db")).expect("db");
        let fs = Win32FileOps;

        let batch_id = Journal::plan_batch(
            &db,
            &fs,
            "Suggest",
            Some("test batch"),
            &[
                PlannedMoveInput {
                    source_path: f1.clone(),
                    dest_dir: dst_dir.clone(),
                    desired_name: "Acme - Invoice.pdf".to_string(),
                    force_cross_volume: true,
                },
                PlannedMoveInput {
                    source_path: f2.clone(),
                    dest_dir: dst_dir.clone(),
                    desired_name: "Acme - Invoice.pdf".to_string(),
                    force_cross_volume: false,
                },
            ],
        )
        .expect("plan");

        Journal::execute_batch(&db, &fs, &batch_id).expect("execute");

        let d1 = dst_dir.join("Acme - Invoice.pdf");
        let d2 = dst_dir.join("Acme - Invoice (2).pdf");
        assert!(d1.exists() && d2.exists());
        assert!(!f1.exists() && !f2.exists());

        // Simulate user externally moving d2 elsewhere before Undo.
        let external = dir.path().join("UserMoved.pdf");
        std::fs::rename(&d2, &external).expect("external move");

        let undo = Journal::undo_batch(&db, &fs, &batch_id).expect("undo");
        assert_eq!(undo.reverted, 1);
        assert_eq!(undo.skipped.len(), 1);
        assert!(f1.exists());
        assert!(external.exists());

        let streams = fs.read_ads_streams(&f1).expect("motw after undo");
        assert!(
            streams
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(":Zone.Identifier:$DATA")
                    && s.data.as_slice() == motw)
        );
    }
}
