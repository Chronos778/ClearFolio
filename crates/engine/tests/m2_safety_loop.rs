use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use engine::db::{Database, QueueStatus};
use engine::folders::{
    FolderMode, discover_known_folders, inspect_cloud_placeholder, set_win32_file_attributes,
    validate_watched_folder_candidate,
};
use engine::journal::Journal;
use engine::readiness::ReadinessConfig;
use engine::safety::{Win32FileOps, write_ads_stream};
use engine::traits::FileOps;
use engine::watcher::{FolderWatcher, SortOrchestrator};
use tempfile::TempDir;

fn fast_orchestrator(db: Database) -> SortOrchestrator {
    SortOrchestrator::with_readiness_config(
        db,
        ReadinessConfig {
            stability_window: Duration::ZERO,
            initial_backoff: Duration::from_millis(2),
            max_step_backoff: Duration::from_millis(8),
            max_total_lock_wait: Duration::from_secs(60),
            max_attempts: 3,
        },
    )
}

#[test]
fn never_touch_dev_projects_portable_hidden_shortcuts_and_transient_files() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("Downloads");
    fs::create_dir_all(&root).expect("mkdir root");

    let real_invoice = root.join("invoice_101.txt");
    fs::write(
        &real_invoice,
        "TAX INVOICE\nVendor: Acme Cloud Pvt Ltd\nTotal: $240.00\nDate: 2026-10-15\n",
    )
    .expect("write real invoice");

    let dev_git = root.join("rust_proj");
    fs::create_dir_all(dev_git.join(".git")).expect("mkdir .git");
    fs::write(dev_git.join("Cargo.toml"), "[package]\nname = \"x\"\n").expect("cargo toml");
    fs::write(dev_git.join("main.rs"), "fn main() {}\n").expect("main.rs");

    let dev_node = root.join("web_proj");
    fs::create_dir_all(&dev_node).expect("mkdir web_proj");
    fs::write(dev_node.join("package.json"), "{}").expect("pkg json");
    fs::write(dev_node.join("index.js"), "console.log(1);").expect("index.js");

    let portable = root.join("MyPortableApp");
    fs::create_dir_all(&portable).expect("mkdir portable");
    fs::write(portable.join("tool.exe"), b"MZ").expect("exe");
    fs::write(portable.join("core.dll"), b"MZ").expect("dll");
    fs::write(portable.join("notes.txt"), "do not move me").expect("portable notes");

    fs::write(root.join("shortcut.lnk"), b"LNK").expect("lnk");
    fs::write(root.join("desktop.ini"), b"[.ShellClassInfo]").expect("desktop.ini");
    fs::write(root.join("partial.crdownload"), b"downloading").expect("crdownload");
    fs::write(root.join("~$active.docx"), b"lock").expect("office lock");

    let hidden_file = root.join("hidden_secret.txt");
    fs::write(&hidden_file, "Secret receipt $50.00 2026-10-01").expect("hidden");
    // FILE_ATTRIBUTE_HIDDEN = 0x2
    set_win32_file_attributes(&hidden_file, 0x2).expect("set hidden attr");

    let db = Database::open(&tmp.path().join("index.db")).expect("db");
    let orch = fast_orchestrator(db.clone());
    let folder = orch
        .add_watched_folder(&root, FolderMode::Suggest, true, false, false, None)
        .expect("add folder");

    let sum = orch.scan_folder(folder.id, false).expect("scan");
    assert_eq!(
        sum.newly_queued_review, 1,
        "only real invoice should queue for review"
    );

    let review = db
        .list_queue_items(Some(folder.id), Some(QueueStatus::PendingReview), 50)
        .expect("list review");
    assert_eq!(review.len(), 1);
    assert_eq!(review[0].file_name, "invoice_101.txt");

    let skipped = db
        .list_queue_items(Some(folder.id), Some(QueueStatus::SkippedNeverTouch), 50)
        .expect("list never touch");
    assert!(
        skipped.len() >= 5,
        "dev projects, portable app, shortcut, desktop.ini, hidden file should be listed in skipped_never_touch; got {}",
        skipped.len()
    );
    assert!(
        !skipped
            .iter()
            .any(|i| i.file_name.ends_with(".crdownload") || i.file_name.starts_with("~$"))
    );
}

#[test]
fn onedrive_cloud_placeholder_never_hydrated_by_default() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("OneDriveDocs");
    fs::create_dir_all(&root).expect("mkdir");

    let placeholder = root.join("cloud_invoice.txt");
    fs::write(
        &placeholder,
        "TAX INVOICE\nVendor: Acme Cloud Pvt Ltd\nTotal: $99.00\nDate: 2026-10-20\n",
    )
    .expect("write");
    // FILE_ATTRIBUTE_OFFLINE = 0x1000 marks placeholder as offline/cloud-only without needing filter driver.
    set_win32_file_attributes(&placeholder, 0x1000).expect("set offline attr");

    let info = inspect_cloud_placeholder(&placeholder).expect("detected offline placeholder");
    assert!(info.flags.iter().any(|f| f == "OFFLINE"));

    let db = Database::open(&tmp.path().join("index.db")).expect("db");
    let orch = fast_orchestrator(db.clone());
    let folder = orch
        .add_watched_folder(&root, FolderMode::Suggest, false, false, false, None)
        .expect("add");

    let sum = orch.scan_folder(folder.id, false).expect("scan");
    assert_eq!(sum.skipped_cloud, 1);
    assert_eq!(sum.newly_queued_review, 0);
    // File must NOT have been read into the full-text/file index while unhydrated.
    assert_eq!(db.stats().expect("stats").file_count, 0);

    // Explicit opt-in enables reading the file when requested by the user.
    orch.update_folder_options(folder.id, false, false, true, None)
        .expect("enable cloud opt-in");
    let sum_opt_in = orch.scan_folder(folder.id, false).expect("scan opt-in");
    assert_eq!(sum_opt_in.skipped_cloud, 0);
    assert_eq!(sum_opt_in.newly_queued_review, 1);
}

#[test]
fn network_unc_wsl_and_system_folders_blocked_by_default() {
    assert!(validate_watched_folder_candidate(Path::new(r"\\server\share\docs"), false).is_err());
    assert!(
        validate_watched_folder_candidate(Path::new(r"\\wsl$\Ubuntu\home\user"), false).is_err()
    );
    assert!(validate_watched_folder_candidate(Path::new(r"C:\Windows\System32"), true).is_err());
    assert!(validate_watched_folder_candidate(Path::new(r"C:\"), true).is_err());

    let known = discover_known_folders();
    assert!(
        !known.is_empty(),
        "SHGetKnownFolderPath should resolve user folders"
    );
}

#[test]
fn sharing_violation_backoff_parks_and_recovers_once_unlocked() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("LockedInbox");
    fs::create_dir_all(&root).expect("mkdir");

    let locked_file = root.join("busy_invoice.txt");
    fs::write(
        &locked_file,
        "TAX INVOICE\nVendor: Beta Systems LLC\nAmount: $450.00\nDate: 2026-10-12\n",
    )
    .expect("write");

    let db = Database::open(&tmp.path().join("index.db")).expect("db");
    let orch = fast_orchestrator(db.clone());
    let folder = orch
        .add_watched_folder(&root, FolderMode::Suggest, false, false, false, None)
        .expect("add");

    // Hold exclusive share_mode=0 lock to provoke Windows ERROR_SHARING_VIOLATION.
    let exclusive = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&locked_file)
        .expect("exclusive lock");

    let p1 = orch.scan_folder(folder.id, false).expect("pass 1");
    assert_eq!(p1.retrying_locked, 1);
    assert_eq!(p1.parked_locked, 0);

    let p2 = orch.scan_folder(folder.id, false).expect("pass 2");
    assert_eq!(p2.retrying_locked, 1);

    let p3 = orch.scan_folder(folder.id, false).expect("pass 3");
    assert_eq!(p3.parked_locked, 1);

    let parked = db
        .list_queue_items(Some(folder.id), Some(QueueStatus::ParkedLocked), 20)
        .expect("parked");
    assert_eq!(parked.len(), 1);

    drop(exclusive);

    let p4 = orch.scan_folder(folder.id, false).expect("pass 4 unlocked");
    assert_eq!(p4.newly_queued_review, 1);
    assert_eq!(
        db.list_queue_items(Some(folder.id), Some(QueueStatus::PendingReview), 20)
            .expect("review")
            .len(),
        1
    );
}

#[test]
fn ntfs_file_id_reconcile_dry_run_over_50_confirm_and_undo() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("FreelanceAuto");
    fs::create_dir_all(&root).expect("mkdir");

    let motw_file = root.join("raw_bill_00.txt");
    fs::write(
        &motw_file,
        "TAX INVOICE\nVendor: Northwind Consulting\nTotal Due: ₹1,23,456.00\nDate: 2026-11-01\n",
    )
    .expect("write initial");
    let motw = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    write_ads_stream(&motw_file, ":Zone.Identifier:$DATA", motw).expect("write motw");

    let db = Database::open(&tmp.path().join("index.db")).expect("db");
    let orch = fast_orchestrator(db.clone());
    let folder = orch
        .add_watched_folder(&root, FolderMode::Auto, false, false, false, None)
        .expect("add Auto folder");

    // 1. First run on any folder MUST be a dry run even when mode is Auto.
    let first_scan = orch.scan_folder(folder.id, true).expect("first scan");
    assert!(first_scan.dry_run);
    assert_eq!(first_scan.auto_applied, 0);
    assert_eq!(first_scan.newly_queued_review, 1);
    assert!(
        motw_file.exists(),
        "dry run must leave original file untouched"
    );

    // 2. Rename externally; 128-bit NTFS FileIdInfo must reconcile existing files & queue row.
    let renamed = root.join("externally_renamed_bill.txt");
    let fs_ops = Win32FileOps;
    fs_ops
        .move_same_volume(&motw_file, &renamed)
        .expect("external rename");

    let reconcile_scan = orch.scan_folder(folder.id, false).expect("reconcile scan");
    assert_eq!(reconcile_scan.reconciled_renames, 1);
    assert_eq!(db.stats().expect("stats").file_count, 1);
    let q = db
        .list_queue_items(Some(folder.id), Some(QueueStatus::PendingReview), 10)
        .expect("queue after rename");
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].file_name, "externally_renamed_bill.txt");

    // 3. Create 51 more invoices -> 52 total -> must require > 50 explicit confirmation.
    orch.confirm_folder_first_run(folder.id)
        .expect("confirm first run");
    for i in 1..=51 {
        let p = root.join(format!("bulk_inv_{i:02}.txt"));
        fs::write(
            &p,
            format!(
                "TAX INVOICE #{i}\nVendor: Acme Studio\nTotal Due: $100.{i:02}\nDate: 2026-11-05\n"
            ),
        )
        .expect("write bulk");
    }

    let bulk_scan = orch.scan_folder(folder.id, true).expect("bulk scan");
    assert!(bulk_scan.requires_batch_confirmation);
    assert_eq!(
        bulk_scan.auto_applied, 0,
        "> 50 files must never auto-apply without explicit confirmation"
    );

    let all_ids: Vec<String> = db
        .list_queue_items(Some(folder.id), Some(QueueStatus::PendingReview), 100)
        .expect("pending 52")
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(all_ids.len(), 52);

    let blocked_apply = orch
        .apply_queue_items(&all_ids, false, None)
        .expect("blocked without confirm");
    assert!(blocked_apply.needs_large_batch_confirmation);
    assert_eq!(blocked_apply.applied_count, 0);

    let confirmed_apply = orch
        .apply_queue_items(&all_ids, true, None)
        .expect("apply confirmed 52");
    assert_eq!(confirmed_apply.applied_count, 52);
    let batch_id = confirmed_apply.batch_id.expect("batch id");
    assert!(!renamed.exists());

    // Undo restores all 52 files + preserves Mark of the Web AND stays dismissed from auto re-sort.
    let undo = Journal::undo_batch(&db, &fs_ops, &batch_id).expect("undo 52");
    assert_eq!(undo.reverted, 52);
    assert!(renamed.exists());
    let streams = fs_ops.read_ads_streams(&renamed).expect("motw preserved");
    assert!(streams.iter().any(
        |s| s.name.eq_ignore_ascii_case(":Zone.Identifier:$DATA") && s.data.as_slice() == motw
    ));

    let post_undo_scan = orch.scan_folder(folder.id, true).expect("post undo scan");
    assert_eq!(
        post_undo_scan.auto_applied, 0,
        "files reverted via Undo must not ping-pong back into Auto sort"
    );
}

#[test]
fn live_notify_watcher_detects_new_file_and_queues_it() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("WatchedLive");
    fs::create_dir_all(&root).expect("mkdir");

    let db = Database::open(&tmp.path().join("index.db")).expect("db");
    let orch = Arc::new(fast_orchestrator(db.clone()));
    let folder = orch
        .add_watched_folder(&root, FolderMode::Suggest, false, false, false, None)
        .expect("add");
    let watcher = FolderWatcher::start(Arc::clone(&orch)).expect("start watcher");
    watcher.sync_watches();

    let incoming = root.join("live_receipt.txt");
    fs::write(
        &incoming,
        "RECEIPT\nMerchant: Metro Mart\nAmount Paid: ₹450.00\nDate: 2026-11-12\n",
    )
    .expect("write incoming");

    let deadline = Instant::now() + Duration::from_secs(6);
    let mut found = false;
    while Instant::now() < deadline {
        let items = db
            .list_queue_items(Some(folder.id), Some(QueueStatus::PendingReview), 10)
            .expect("poll queue");
        if items.iter().any(|i| i.file_name == "live_receipt.txt") {
            found = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    assert!(
        found,
        "ReadDirectoryChangesW watcher should enqueue live_receipt.txt"
    );
}

#[test]
fn organize_folder_now_sorts_mixed_files_updates_search_paths_and_handles_special_fts_chars() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("MessyDownloads");
    fs::create_dir_all(&root).expect("mkdir");

    let video = root.join("clip-2026.mp4");
    let doc = root.join("lecture-notes.pdf");
    let archive = root.join("bundle.zip");
    let invoice = root.join("acme-bill.txt");

    fs::write(&video, b"fake mp4").expect("video");
    fs::write(&doc, b"not-a-real-pdf-header").expect("doc");
    fs::write(&archive, b"PK\x03\x04").expect("zip");
    fs::write(
        &invoice,
        "TAX INVOICE\nVendor: Acme Corp\nTotal Due: $250.00\nDate: 2026-12-01\n",
    )
    .expect("inv");

    let db = Database::open(&tmp.path().join("index.db")).expect("db");
    let orch = SortOrchestrator::with_readiness_config(
        db.clone(),
        ReadinessConfig {
            stability_window: Duration::from_millis(0),
            ..ReadinessConfig::default()
        },
    );
    let folder = orch
        .add_watched_folder(&root, FolderMode::Auto, false, false, false, None)
        .expect("add");

    let report = orch.organize_folder_now(folder.id, None).expect("organize");
    assert_eq!(report.organized_count, 4);
    assert!(!video.exists());
    assert!(!doc.exists());
    assert!(!archive.exists());
    assert!(!invoice.exists());

    let has_ext = |dir: &std::path::Path, ext: &str| {
        fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                e.path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(ext))
            })
    };
    assert!(has_ext(&root.join("Sorted/Media/Videos"), "mp4"));
    assert!(has_ext(&root.join("Sorted/Documents/PDFs"), "pdf"));
    assert!(has_ext(&root.join("Sorted/Packages/Archives"), "zip"));

    // Search with punctuation (hyphens + dots) must not fail FTS5 and must return the NEW moved path!
    let embedder = engine::search::LocalFeatureEmbedder::new();
    let hits = engine::search::hybrid_search(&db, "clip-2026.mp4", 5, &embedder).expect("search");
    assert!(!hits.is_empty());
    assert!(
        hits[0].path.contains("Sorted"),
        "expected moved path in search result, got {}",
        hits[0].path
    );
    assert!(std::path::Path::new(&hits[0].path).exists());

    // Undo restores all 4 files back to root, and a subsequent explicit Organize Now re-organizes them!
    let batch_id = report.batch_id.expect("batch id");
    let undo = Journal::undo_batch(&db, &Win32FileOps, &batch_id).expect("undo");
    assert_eq!(undo.reverted, 4);
    assert!(video.exists() && doc.exists() && archive.exists() && invoice.exists());

    let report2 = orch
        .organize_folder_now(folder.id, None)
        .expect("re-organize");
    assert_eq!(report2.organized_count, 4);
    assert!(!video.exists() && !doc.exists() && !archive.exists() && !invoice.exists());
}
