use std::env;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use engine::db::Database;
use engine::journal::{BatchCheckpoint, Journal, PlannedMoveInput};
use engine::safety::{Win32FileOps, write_ads_stream};
use engine::traits::FileOps;
use tempfile::TempDir;

const CHILD_ENV: &str = "CLEARFOLIO_FAULT_CHILD_MODE";
const DB_ENV: &str = "CLEARFOLIO_FAULT_DB";
const BATCH_ENV: &str = "CLEARFOLIO_FAULT_BATCH";
const TARGET_CKPT_ENV: &str = "CLEARFOLIO_FAULT_CKPT";

fn checkpoint_code(c: BatchCheckpoint) -> &'static str {
    match c {
        BatchCheckpoint::AfterBatchPlanned => "planned",
        BatchCheckpoint::AfterMarkInProgress(0) => "in_progress_0",
        BatchCheckpoint::AfterCrossVolumeCopyBeforeSourceDelete(0) => "after_copy_0",
        BatchCheckpoint::AfterFilesystemOpBeforeCommit(0) => "before_commit_0",
        BatchCheckpoint::AfterOpCompleted(0) => "after_op_0",
        BatchCheckpoint::AfterMarkInProgress(1) => "in_progress_1",
        BatchCheckpoint::AfterCrossVolumeCopyBeforeSourceDelete(1) => "after_copy_1",
        BatchCheckpoint::AfterFilesystemOpBeforeCommit(1) => "before_commit_1",
        BatchCheckpoint::AfterOpCompleted(1) => "after_op_1",
        BatchCheckpoint::AfterMarkInProgress(_) => "in_progress_n",
        BatchCheckpoint::AfterCrossVolumeCopyBeforeSourceDelete(_) => "after_copy_n",
        BatchCheckpoint::AfterFilesystemOpBeforeCommit(_) => "before_commit_n",
        BatchCheckpoint::AfterOpCompleted(_) => "after_op_n",
    }
}

fn maybe_run_fault_child() -> bool {
    let Ok(mode) = env::var(CHILD_ENV) else {
        return false;
    };

    let db_path = PathBuf::from(env::var(DB_ENV).expect("db env"));
    let batch_id = env::var(BATCH_ENV).expect("batch env");
    let target_ckpt = env::var(TARGET_CKPT_ENV).unwrap_or_default();

    let db = Database::open(&db_path).expect("open child db");
    let fs = Win32FileOps;

    match mode.as_str() {
        "execute_wait_at" => {
            let _ = Journal::execute_batch_with_observer(&db, &fs, &batch_id, |ckpt| {
                if checkpoint_code(ckpt) == target_ckpt {
                    println!("HIT:{target_ckpt}");
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                    // Hold here so the parent process terminates us cleanly via TerminateProcess.
                    std::thread::sleep(Duration::from_secs(30));
                }
            });
        }
        "execute_free" => {
            println!("READY");
            use std::io::Write;
            let _ = std::io::stdout().flush();
            let _ = Journal::execute_batch(&db, &fs, &batch_id);
        }
        "undo_free" => {
            println!("READY");
            use std::io::Write;
            let _ = std::io::stdout().flush();
            let _ = Journal::undo_batch(&db, &fs, &batch_id);
        }
        other => panic!("unknown child mode: {other}"),
    }

    true
}

fn spawn_and_kill(
    exe: &Path,
    mode: &str,
    db_path: &Path,
    batch_id: &str,
    ckpt: &str,
    delay: Duration,
) {
    let mut child = Command::new(exe)
        .arg("--exact")
        .arg("fault_injection_200_kills_preserve_files_and_undo")
        .arg("--nocapture")
        .env(CHILD_ENV, mode)
        .env(DB_ENV, db_path)
        .env(BATCH_ENV, batch_id)
        .env(TARGET_CKPT_ENV, ckpt)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn fault child");

    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let _ = reader.read_line(&mut line);

    if !delay.is_zero() {
        std::thread::sleep(delay);
    }

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn fault_injection_200_kills_preserve_files_and_undo() {
    if maybe_run_fault_child() {
        return;
    }

    let exe = env::current_exe().expect("current_exe");
    let fs = Win32FileOps;

    let deterministic_points = [
        "planned",
        "in_progress_0",
        "after_copy_0",
        "before_commit_0",
        "after_op_0",
        "in_progress_1",
        "after_copy_1",
        "before_commit_1",
        "after_op_1",
        "in_progress_n",
        "before_commit_n",
    ];

    let total_iterations = 200usize;
    for iter in 0..total_iterations {
        let dir = TempDir::new().expect("tempdir");
        let src_dir = dir.path().join("src");
        let dst_dir = dir.path().join("dst");
        std::fs::create_dir_all(&src_dir).expect("mkdir src");
        let db_path = dir.path().join("index.db");
        let db = Database::open(&db_path).expect("open db");

        let mut expected_files = Vec::new();
        let mut moves = Vec::new();

        for i in 0..4usize {
            let src_file = src_dir.join(format!("scan_{i}.pdf"));
            let payload = format!("clearfolio-fault-iter-{iter}-file-{i}-{}", "X".repeat(4096));
            std::fs::write(&src_file, payload.as_bytes()).expect("write src");

            let motw =
                format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://test.local/{iter}/{i}\r\n");
            write_ads_stream(&src_file, ":Zone.Identifier:$DATA", motw.as_bytes())
                .expect("write motw");

            let digest = fs.blake3_file(&src_file).expect("hash");
            let desired_name = if i == 2 {
                "Vendor - Invoice.pdf".to_string()
            } else {
                format!("Vendor - Invoice_{i}.pdf")
            };
            // Alternate cross-volume and same-volume moves in every batch.
            let force_cross = (i + iter) % 2 == 0;

            expected_files.push((src_file.clone(), digest, motw));
            moves.push(PlannedMoveInput {
                source_path: src_file,
                dest_dir: dst_dir.clone(),
                desired_name,
                force_cross_volume: force_cross,
            });
        }

        let batch_id =
            Journal::plan_batch(&db, &fs, "Auto", Some("fault-test"), &moves).expect("plan batch");
        let ops = Journal::batch_ops(&db, &batch_id).expect("ops");

        drop(db);

        if iter < 120 {
            let ckpt = deterministic_points[iter % deterministic_points.len()];
            spawn_and_kill(
                &exe,
                "execute_wait_at",
                &db_path,
                &batch_id,
                ckpt,
                Duration::ZERO,
            );
        } else if iter < 165 {
            let jitter_us = ((iter * 37) % 15) as u64;
            spawn_and_kill(
                &exe,
                "execute_free",
                &db_path,
                &batch_id,
                "",
                Duration::from_millis(jitter_us),
            );
        } else {
            // Let forward batch finish, then inject kills mid-Undo.
            let db_run = Database::open(&db_path).expect("reopen for forward");
            Journal::execute_batch(&db_run, &fs, &batch_id).expect("forward run");
            drop(db_run);
            let jitter_us = ((iter * 19) % 10) as u64;
            spawn_and_kill(
                &exe,
                "undo_free",
                &db_path,
                &batch_id,
                "",
                Duration::from_millis(jitter_us),
            );
        }

        // Reopen DB, run startup crash reconciliation, and verify zero loss/duplication/corruption.
        let db = Database::open(&db_path).expect("reopen after kill");
        let reconcile = Journal::reconcile_unfinished(&db, &fs).expect("reconcile");
        assert!(
            reconcile.anomalies.is_empty(),
            "iter {iter}: unexpected anomalies: {:?}",
            reconcile.anomalies
        );

        for (idx, op) in ops.iter().enumerate() {
            let src = Path::new(&op.source_path);
            let dst = Path::new(&op.dest_path);
            let src_exists = fs.exists_case_insensitive(src).expect("src exists");
            let dst_exists = fs.exists_case_insensitive(dst).expect("dst exists");
            assert_ne!(
                src_exists, dst_exists,
                "iter {iter} op {idx}: file must exist in exactly one place (src={src_exists}, dst={dst_exists})"
            );

            let live_path = if src_exists { src } else { dst };
            let actual_hash = fs.blake3_file(live_path).expect("live hash");
            assert_eq!(
                actual_hash, expected_files[idx].1,
                "iter {iter} op {idx}: hash corrupted"
            );

            let streams = fs.read_ads_streams(live_path).expect("ads");
            let motw_ok = streams.iter().any(|s| {
                s.name.eq_ignore_ascii_case(":Zone.Identifier:$DATA")
                    && s.data == expected_files[idx].2.as_bytes()
            });
            assert!(motw_ok, "iter {iter} op {idx}: Zone.Identifier lost");
        }

        // Undo must bring every single file back cleanly to its original source path.
        let undo = Journal::undo_batch(&db, &fs, &batch_id).expect("undo");
        assert!(
            undo.skipped.is_empty(),
            "iter {iter}: undo skipped ops: {:?}",
            undo.skipped
        );

        for (idx, (orig_src, orig_hash, orig_motw)) in expected_files.iter().enumerate() {
            assert!(
                orig_src.exists(),
                "iter {iter} file {idx}: missing after undo"
            );
            assert_eq!(
                fs.blake3_file(orig_src).expect("hash after undo"),
                *orig_hash
            );
            let streams = fs.read_ads_streams(orig_src).expect("ads after undo");
            assert!(streams.iter().any(|s| {
                s.name.eq_ignore_ascii_case(":Zone.Identifier:$DATA")
                    && s.data == orig_motw.as_bytes()
            }));
        }
    }
}
