use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, UNIX_EPOCH};

use chrono::Utc;
use notify::{Event, RecursiveMode, Watcher, recommended_watcher};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::classifier::RouteDisposition;
use crate::db::{Database, IndexedFileInput, QueueStatus, SortQueueItem, WatchedFolderInput};
use crate::error::{EngineError, EngineResult};
use crate::extractors::CompositeExtractor;
use crate::folders::{
    FolderMode, NeverTouchReason, WatchedFolder, check_never_touch, compute_dest_dir,
    default_sorted_root, inspect_cloud_placeholder, should_skip_directory,
    validate_watched_folder_candidate,
};
use crate::intelligence::{StructuredFallbackLlm, classify_with_ensemble};
use crate::journal::{Journal, PlannedMoveInput};
use crate::naming::{NamingConfig, build_target_filename};
use crate::ocr::WindowsOcrEngine;
use crate::readiness::{ReadinessConfig, ReadinessTracker, ReadinessVerdict};
use crate::rules::{evaluate_user_rules, render_rule_template};
use crate::safety::{Win32FileOps, query_ntfs_file_id};
use crate::sanitiser::sanitise_component;
use crate::search::{LocalFeatureEmbedder, index_file_embeddings};
use crate::traits::FileOps;

pub const LARGE_BATCH_CONFIRM_THRESHOLD: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortProgress {
    pub processed: usize,
    pub total: usize,
    pub current_file: String,
    pub stage: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScanSummary {
    pub folder_id: i64,
    pub folder_path: String,
    pub mode: String,
    pub dry_run: bool,
    pub requires_batch_confirmation: bool,
    pub newly_queued_review: usize,
    pub auto_applied: usize,
    pub not_sure: usize,
    pub skipped_cloud: usize,
    pub skipped_never_touch: usize,
    pub parked_locked: usize,
    pub retrying_locked: usize,
    pub stabilizing: usize,
    pub access_denied: usize,
    pub reconciled_renames: usize,
    pub last_batch_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReport {
    pub batch_id: Option<String>,
    pub applied_count: usize,
    pub needs_large_batch_confirmation: bool,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeNowReport {
    pub folder_id: i64,
    pub sorted_root: String,
    pub organized_count: usize,
    pub held_by_rules: usize,
    pub skipped_cloud: usize,
    pub skipped_never_touch: usize,
    pub parked_locked: usize,
    pub access_denied: usize,
    pub batch_id: Option<String>,
    pub errors: Vec<String>,
}

/// Core M2 sorting loop coordinator: folder policies, readiness, extraction, review queue, and journaled apply.
pub struct SortOrchestrator {
    db: Database,
    extractor: Arc<CompositeExtractor>,
    readiness: Mutex<ReadinessTracker>,
    work_lock: Mutex<()>,
    cancel_requested: AtomicBool,
    naming: NamingConfig,
}

impl SortOrchestrator {
    pub fn new(db: Database) -> Self {
        Self::with_readiness_config(db, ReadinessConfig::default())
    }

    pub fn with_readiness_config(db: Database, readiness_cfg: ReadinessConfig) -> Self {
        let ocr = Arc::new(WindowsOcrEngine::new());
        let extractor = Arc::new(CompositeExtractor::with_ocr(ocr));
        Self {
            db,
            extractor,
            readiness: Mutex::new(ReadinessTracker::new(readiness_cfg)),
            work_lock: Mutex::new(()),
            cancel_requested: AtomicBool::new(false),
            naming: NamingConfig::default(),
        }
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn list_folders(&self) -> EngineResult<Vec<WatchedFolder>> {
        self.db.list_watched_folders()
    }

    pub fn request_cancel(&self) {
        self.cancel_requested.store(true, Ordering::SeqCst);
    }

    pub fn reset_cancel(&self) {
        self.cancel_requested.store(false, Ordering::SeqCst);
    }

    pub fn add_watched_folder(
        &self,
        path: &Path,
        mode: FolderMode,
        include_subfolders: bool,
        allow_network_or_removable: bool,
        hydrate_cloud_placeholders: bool,
        destination_root: Option<&str>,
    ) -> EngineResult<WatchedFolder> {
        validate_watched_folder_candidate(path, allow_network_or_removable)?;
        let display_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Folder")
            .to_string();
        let path_str = path.display().to_string();
        self.db.upsert_watched_folder(&WatchedFolderInput {
            path: &path_str,
            display_name: &display_name,
            mode,
            include_subfolders,
            allow_network_or_removable,
            hydrate_cloud_placeholders,
            destination_root,
        })
    }

    pub fn update_folder_mode(
        &self,
        folder_id: i64,
        mode: FolderMode,
    ) -> EngineResult<WatchedFolder> {
        self.db.set_folder_mode(folder_id, mode)
    }

    pub fn update_folder_options(
        &self,
        folder_id: i64,
        include_subfolders: bool,
        allow_network_or_removable: bool,
        hydrate_cloud_placeholders: bool,
        destination_root: Option<&str>,
    ) -> EngineResult<WatchedFolder> {
        let current = self.db.get_watched_folder(folder_id)?;
        validate_watched_folder_candidate(Path::new(&current.path), allow_network_or_removable)?;
        self.db.set_folder_options(
            folder_id,
            include_subfolders,
            allow_network_or_removable,
            hydrate_cloud_placeholders,
            destination_root,
        )
    }

    pub fn confirm_folder_first_run(&self, folder_id: i64) -> EngineResult<()> {
        self.db.mark_folder_first_run_completed(folder_id)
    }

    pub fn remove_folder(&self, folder_id: i64) -> EngineResult<()> {
        self.db.remove_watched_folder(folder_id)
    }

    /// Scans all non-Off folders; intended for background startup / periodic reconcile ticks.
    pub fn scan_all_active(&self, allow_auto_apply: bool) -> EngineResult<Vec<ScanSummary>> {
        let folders = self.db.list_watched_folders()?;
        let mut summaries = Vec::new();
        for folder in folders {
            if folder.mode == FolderMode::Off {
                continue;
            }
            if let Ok(summary) = self.scan_folder(folder.id, allow_auto_apply) {
                summaries.push(summary);
            }
        }
        Ok(summaries)
    }

    pub fn scan_folder(&self, folder_id: i64, allow_auto_apply: bool) -> EngineResult<ScanSummary> {
        let _guard = self.work_lock.lock().map_err(|_| {
            EngineError::actionable(
                "E_WORK_LOCK_POISONED",
                "Sorting worker mutex is poisoned.",
                "A prior scan thread terminated unexpectedly.",
                "Restart ClearFolio; all completed operations remain safe in SQLite.",
            )
        })?;
        self.cancel_requested.store(false, Ordering::SeqCst);
        self.scan_folder_inner(folder_id, allow_auto_apply)
    }

    fn scan_folder_inner(
        &self,
        folder_id: i64,
        allow_auto_apply: bool,
    ) -> EngineResult<ScanSummary> {
        let folder = self.db.get_watched_folder(folder_id)?;
        let watch_root = PathBuf::from(&folder.path);
        validate_watched_folder_candidate(&watch_root, folder.allow_network_or_removable)?;

        let dest_root = default_sorted_root(&folder);
        let mut summary = ScanSummary {
            folder_id: folder.id,
            folder_path: folder.path.clone(),
            mode: folder.mode.as_str().to_string(),
            dry_run: !folder.first_run_completed,
            ..Default::default()
        };

        let CollectedEntries {
            files: candidates,
            skipped_dirs,
        } = collect_candidate_entries(&watch_root, &dest_root, folder.include_subfolders)?;

        let mut present_keys: HashSet<String> =
            HashSet::with_capacity(candidates.len() + skipped_dirs.len());
        let fs = Win32FileOps;

        // Record protected dev-project / portable directories once cleanly without scanning inside them.
        for (dir_path, reason) in skipped_dirs {
            let key = normalize_key(&dir_path);
            present_keys.insert(key);
            self.record_directory_skip(folder.id, &dir_path, reason)?;
            summary.skipped_never_touch += 1;
        }

        let mut auto_candidate_ids: Vec<String> = Vec::new();
        for path in candidates {
            if self.cancel_requested.load(Ordering::SeqCst) {
                break;
            }
            let key = normalize_key(&path);
            present_keys.insert(key);

            // 1. Check Win32 cloud placeholder attributes BEFORE opening handles or reading contents.
            if let Some(cloud_info) = inspect_cloud_placeholder(&path)
                && !folder.hydrate_cloud_placeholders
            {
                self.record_skipped_cloud(folder.id, &path, &cloud_info.flags)?;
                summary.skipped_cloud += 1;
                continue;
            }

            // 2. Check Section 4.6 never-touch guards.
            if let Some(reason) = check_never_touch(&watch_root, &dest_root, &path) {
                if reason == NeverTouchReason::TransientOrLockFile {
                    // Active browser downloads / editor temp locks stay quiet until settled.
                    continue;
                }
                self.record_never_touch_file(folder.id, &path, reason)?;
                summary.skipped_never_touch += 1;
                continue;
            }

            // 3. Reconcile external renames using 128-bit NTFS FileIdInfo before inspecting or re-indexing.
            if let Ok(ntfs_id) = query_ntfs_file_id(&path)
                && let Ok(Some((existing_id, old_path))) = self.db.find_file_by_ntfs_id(
                    ntfs_id.volume_serial,
                    ntfs_id.file_id_high,
                    ntfs_id.file_id_low,
                )
                && !old_path.eq_ignore_ascii_case(&path.to_string_lossy())
                && !Path::new(&old_path).exists()
            {
                let new_name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if self
                    .db
                    .reconcile_external_rename(
                        existing_id,
                        &old_path,
                        &path.to_string_lossy(),
                        new_name,
                    )
                    .is_ok()
                {
                    summary.reconciled_renames += 1;
                }
            }

            // 4. Readiness check: size+mtime stability + FILE_SHARE_READ|WRITE|DELETE open + backoff.
            let verdict = {
                let mut tracker = self.readiness.lock().map_err(|_| {
                    EngineError::actionable(
                        "E_READINESS_LOCK",
                        "Readiness tracker lock became invalid.",
                        "A thread panicked while tracking file stability.",
                        "Restart the application.",
                    )
                })?;
                tracker.check(&path)
            };

            match verdict {
                ReadinessVerdict::IgnoredTransient | ReadinessVerdict::Missing => continue,
                ReadinessVerdict::Stabilizing { .. } => {
                    summary.stabilizing += 1;
                    continue;
                }
                ReadinessVerdict::LockedRetry {
                    attempts,
                    retry_in_ms,
                    reason,
                } => {
                    summary.retrying_locked += 1;
                    self.record_locked_item(
                        folder.id,
                        &path,
                        attempts,
                        Some(retry_in_ms),
                        &reason,
                    )?;
                    continue;
                }
                ReadinessVerdict::ParkedLocked { attempts, reason } => {
                    summary.parked_locked += 1;
                    self.record_locked_item(folder.id, &path, attempts, None, &reason)?;
                    continue;
                }
                ReadinessVerdict::AccessDenied {
                    is_cfa_candidate,
                    reason,
                } => {
                    summary.access_denied += 1;
                    self.record_access_denied(folder.id, &path, is_cfa_candidate, &reason)?;
                    continue;
                }
                ReadinessVerdict::Ready {
                    size_bytes,
                    mtime_ns,
                } => {
                    // Skip re-extracting unchanged files already queued/applied/dismissed unless currently blocked.
                    let path_str = path.to_string_lossy().to_string();
                    if let Some((existing_id, existing_status, prev_size, prev_mtime)) =
                        self.db.find_queue_snapshot(&path_str)?
                        && prev_size == size_bytes
                        && prev_mtime == mtime_ns
                        && matches!(
                            existing_status,
                            QueueStatus::PendingReview
                                | QueueStatus::NotSure
                                | QueueStatus::Dismissed
                        )
                    {
                        if existing_status == QueueStatus::PendingReview {
                            auto_candidate_ids.push(existing_id);
                        } else if existing_status == QueueStatus::NotSure {
                            summary.not_sure += 1;
                        }
                        continue;
                    }

                    let ntfs = query_ntfs_file_id(&path).ok();
                    let Ok(blake3) = fs.blake3_file(&path) else {
                        continue;
                    };
                    let extracted = match self.extractor.extract_file(&path) {
                        Ok(c) => c,
                        Err(e) => crate::traits::ExtractedContent {
                            text: String::new(),
                            language_hint: None,
                            page_count: 0,
                            needs_ocr: false,
                            metadata: serde_json::json!({ "extract_error": e.to_string() }),
                        },
                    };
                    let llm = StructuredFallbackLlm;
                    let mut decision = classify_with_ensemble(&path, &extracted, Some(&llm));
                    let active_rules = self.db.list_user_rules(true).unwrap_or_default();
                    let rule_match =
                        evaluate_user_rules(&active_rules, &path, &extracted, &mut decision);
                    let proposed_name =
                        match rule_match.as_ref().and_then(|m| m.name_template.as_deref()) {
                            Some(tpl) => render_rule_template(tpl, &path, &decision),
                            None => build_target_filename(&path, &decision, &self.naming),
                        };
                    let proposed_dest =
                        match rule_match.as_ref().and_then(|m| m.dest_subdir.as_deref()) {
                            Some(sub) => {
                                let root = folder
                                    .destination_root
                                    .as_deref()
                                    .map(PathBuf::from)
                                    .unwrap_or_else(|| default_sorted_root(&folder));
                                let mut dest = root;
                                for part in sub.split('/').filter(|p| !p.trim().is_empty()) {
                                    dest.push(sanitise_component(part.trim()));
                                }
                                dest
                            }
                            None => {
                                if decision.doc_type == crate::traits::DocType::Other {
                                    smart_fallback_dest_dir(&folder, &path)
                                } else {
                                    compute_dest_dir(&folder, &decision)
                                }
                            }
                        };
                    let decision_json =
                        serde_json::to_string(&decision).unwrap_or_else(|_| "{}".to_string());
                    let ext_str = path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let file_name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_string();

                    let file_id = self.db.upsert_file(&IndexedFileInput {
                        volume_serial: ntfs.map(|n| n.volume_serial),
                        file_id_high: ntfs.map(|n| n.file_id_high),
                        file_id_low: ntfs.map(|n| n.file_id_low),
                        path: path_str.clone(),
                        file_name: file_name.clone(),
                        extension: ext_str,
                        size_bytes,
                        mtime_ns,
                        blake3,
                        doc_type: decision.doc_type.as_str().to_string(),
                        extracted_text: extracted.text.clone(),
                        metadata_json: extracted.metadata.to_string(),
                    })?;

                    if let Ok(Some((row, _))) = self.db.get_indexed_file_with_text(file_id) {
                        let embedder = LocalFeatureEmbedder::new();
                        let _ = index_file_embeddings(&self.db, &row, &extracted.text, &embedder);
                    }

                    let now = Utc::now().to_rfc3339();
                    let queue_id = Uuid::new_v4().to_string();
                    let queue_status = match decision.disposition {
                        RouteDisposition::AutoFile => QueueStatus::PendingReview,
                        RouteDisposition::NotSure => QueueStatus::NotSure,
                    };

                    let item = SortQueueItem {
                        id: queue_id.clone(),
                        folder_id: folder.id,
                        source_path: path_str,
                        file_name,
                        volume_serial: ntfs.map(|n| n.volume_serial),
                        file_id_high: ntfs.map(|n| n.file_id_high),
                        file_id_low: ntfs.map(|n| n.file_id_low),
                        size_bytes,
                        mtime_ns,
                        status: queue_status,
                        doc_type: decision.doc_type.as_str().to_string(),
                        proposed_name: Some(proposed_name),
                        proposed_dest_dir: Some(proposed_dest.display().to_string()),
                        edited_name: None,
                        edited_dest_dir: None,
                        calibrated_confidence: decision.calibrated_confidence,
                        not_sure_reason: decision.not_sure_reason.clone(),
                        decision_json: Some(decision_json),
                        detail_reason: None,
                        attempts: 0,
                        next_retry_at: None,
                        last_batch_id: None,
                        created_at: now.clone(),
                        updated_at: now,
                    };
                    self.db.upsert_queue_item(&item)?;

                    if queue_status == QueueStatus::PendingReview {
                        summary.newly_queued_review += 1;
                        auto_candidate_ids.push(queue_id);
                    } else {
                        summary.not_sure += 1;
                    }
                }
            }
        }

        let _ = self.db.prune_missing_queue_items(folder.id, &present_keys);

        if auto_candidate_ids.len() > LARGE_BATCH_CONFIRM_THRESHOLD {
            summary.requires_batch_confirmation = true;
        }

        if folder.mode == FolderMode::Auto
            && allow_auto_apply
            && folder.first_run_completed
            && !auto_candidate_ids.is_empty()
            && !summary.requires_batch_confirmation
        {
            let apply_res = self.apply_queue_items_inner(&auto_candidate_ids, false, None)?;
            summary.auto_applied = apply_res.applied_count;
            summary.last_batch_id = apply_res.batch_id;
        }

        Ok(summary)
    }

    /// One-click folder organization: marks first run confirmed, scans the folder,
    /// and immediately applies all ready items (including smart extension fallbacks)
    /// while still respecting Never-Touch, Cloud Placeholders, Locked files, and user rules.
    pub fn organize_folder_now(
        &self,
        folder_id: i64,
        progress_cb: Option<&dyn Fn(SortProgress)>,
    ) -> EngineResult<OrganizeNowReport> {
        let _guard = self.work_lock.lock().map_err(|_| {
            EngineError::actionable(
                "E_WORK_LOCK_POISONED",
                "Sorting worker mutex is poisoned.",
                "A prior operation thread terminated unexpectedly.",
                "Restart ClearFolio; all completed operations remain safe in SQLite.",
            )
        })?;
        self.cancel_requested.store(false, Ordering::SeqCst);
        self.db.mark_folder_first_run_completed(folder_id)?;
        let _ = self.db.requeue_undone_for_folder(folder_id);

        let folder = self.db.get_watched_folder(folder_id)?;
        let sorted_root = default_sorted_root(&folder).display().to_string();
        let scan = self.scan_folder_inner(folder_id, false)?;

        let review =
            self.db
                .list_queue_items(Some(folder_id), Some(QueueStatus::PendingReview), 2000)?;
        let not_sure =
            self.db
                .list_queue_items(Some(folder_id), Some(QueueStatus::NotSure), 2000)?;

        let mut to_apply: Vec<String> = review.into_iter().map(|i| i.id).collect();
        let mut held_by_rules = 0usize;
        for item in not_sure {
            let held = item
                .not_sure_reason
                .as_deref()
                .is_some_and(|r| r.starts_with("Matched user rule:"));
            if held {
                held_by_rules += 1;
            } else {
                to_apply.push(item.id);
            }
        }

        let apply = if to_apply.is_empty() {
            ApplyReport::default()
        } else {
            self.apply_queue_items_inner(&to_apply, true, progress_cb)?
        };

        Ok(OrganizeNowReport {
            folder_id,
            sorted_root,
            organized_count: apply.applied_count,
            held_by_rules,
            skipped_cloud: scan.skipped_cloud,
            skipped_never_touch: scan.skipped_never_touch,
            parked_locked: scan.parked_locked,
            access_denied: scan.access_denied,
            batch_id: apply.batch_id,
            errors: apply.errors,
        })
    }

    pub fn apply_queue_items(
        &self,
        queue_ids: &[String],
        confirm_large_batch: bool,
        progress_cb: Option<&dyn Fn(SortProgress)>,
    ) -> EngineResult<ApplyReport> {
        let _guard = self.work_lock.lock().map_err(|_| {
            EngineError::actionable(
                "E_WORK_LOCK_POISONED",
                "Sorting worker mutex is poisoned.",
                "A prior operation thread terminated unexpectedly.",
                "Restart ClearFolio; all completed operations remain safe in SQLite.",
            )
        })?;
        self.cancel_requested.store(false, Ordering::SeqCst);
        self.apply_queue_items_inner(queue_ids, confirm_large_batch, progress_cb)
    }

    fn apply_queue_items_inner(
        &self,
        queue_ids: &[String],
        confirm_large_batch: bool,
        progress_cb: Option<&dyn Fn(SortProgress)>,
    ) -> EngineResult<ApplyReport> {
        let items = self.db.get_queue_items_by_ids(queue_ids)?;
        if items.is_empty() {
            return Ok(ApplyReport::default());
        }

        let eligible: Vec<SortQueueItem> = items
            .into_iter()
            .filter(|i| {
                matches!(i.status, QueueStatus::PendingReview | QueueStatus::NotSure)
                    && Path::new(&i.source_path).exists()
            })
            .collect();

        if eligible.is_empty() {
            return Ok(ApplyReport::default());
        }

        if eligible.len() > LARGE_BATCH_CONFIRM_THRESHOLD && !confirm_large_batch {
            return Ok(ApplyReport {
                batch_id: None,
                applied_count: 0,
                needs_large_batch_confirmation: true,
                cancelled: false,
                errors: vec![format!(
                    "Batch contains {} files (> {LARGE_BATCH_CONFIRM_THRESHOLD}); explicit confirmation is required.",
                    eligible.len()
                )],
            });
        }

        let total = eligible.len();
        let mut moves = Vec::with_capacity(total);
        let mut touched_folders: HashSet<i64> = HashSet::new();

        for (idx, item) in eligible.iter().enumerate() {
            if self.cancel_requested.load(Ordering::SeqCst) {
                return Ok(ApplyReport {
                    batch_id: None,
                    applied_count: 0,
                    needs_large_batch_confirmation: false,
                    cancelled: true,
                    errors: Vec::new(),
                });
            }

            if let Some(cb) = progress_cb {
                cb(SortProgress {
                    processed: idx,
                    total,
                    current_file: item.file_name.clone(),
                    stage: "planning".to_string(),
                });
            }

            let desired = item
                .edited_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or(item.proposed_name.as_deref())
                .unwrap_or(&item.file_name);
            let dest_dir = item
                .edited_dest_dir
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or(item.proposed_dest_dir.as_deref())
                .ok_or_else(|| {
                    EngineError::actionable(
                        "E_NO_DEST_DIR",
                        format!("Missing destination folder for '{}'.", item.file_name),
                        "No target folder was configured or proposed.",
                        "Specify a target destination folder before applying.",
                    )
                })?;

            touched_folders.insert(item.folder_id);
            moves.push(PlannedMoveInput {
                source_path: PathBuf::from(&item.source_path),
                dest_dir: PathBuf::from(dest_dir),
                desired_name: sanitise_component(desired),
                force_cross_volume: false,
            });
        }

        let fs = Win32FileOps;
        let mode_label = "Suggest";
        let note = Some(format!("Sorted {} file(s)", moves.len()));
        let batch_id = Journal::plan_batch(&self.db, &fs, mode_label, note.as_deref(), &moves)?;

        if self.cancel_requested.load(Ordering::SeqCst) {
            return Ok(ApplyReport {
                batch_id: Some(batch_id),
                applied_count: 0,
                needs_large_batch_confirmation: false,
                cancelled: true,
                errors: Vec::new(),
            });
        }

        Journal::execute_batch_with_observer(&self.db, &fs, &batch_id, |ckpt| {
            if let crate::journal::BatchCheckpoint::AfterOpCompleted(seq) = ckpt
                && let Some(cb) = progress_cb
                && let Some(item) = eligible.get(seq as usize)
            {
                cb(SortProgress {
                    processed: (seq as usize) + 1,
                    total,
                    current_file: item.file_name.clone(),
                    stage: "applied".to_string(),
                });
            }
        })?;

        for item in &eligible {
            self.db
                .set_queue_status(&item.id, QueueStatus::Applied, None, Some(&batch_id))?;
        }

        if let Ok(ops) = Journal::batch_ops(&self.db, &batch_id) {
            for op in ops {
                if op.status == "Completed" {
                    let dest_name = Path::new(&op.dest_path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default();
                    let _ =
                        self.db
                            .update_file_path_by_path(&op.source_path, &op.dest_path, dest_name);
                }
            }
        }

        for fid in touched_folders {
            let _ = self.db.mark_folder_first_run_completed(fid);
        }

        Ok(ApplyReport {
            batch_id: Some(batch_id),
            applied_count: eligible.len(),
            needs_large_batch_confirmation: false,
            cancelled: false,
            errors: Vec::new(),
        })
    }

    pub fn resolve_not_sure_item(
        &self,
        queue_id: &str,
        edited_name: Option<String>,
        edited_dest_dir: Option<String>,
        apply_now: bool,
    ) -> EngineResult<Option<ApplyReport>> {
        self.db
            .edit_queue_item(queue_id, edited_name, edited_dest_dir)?;
        self.db.set_queue_status(
            queue_id,
            QueueStatus::PendingReview,
            Some("Resolved by user from Not sure inbox"),
            None,
        )?;
        if apply_now {
            let rep = self.apply_queue_items(&[queue_id.to_string()], false, None)?;
            return Ok(Some(rep));
        }
        Ok(None)
    }

    pub fn dismiss_queue_item(&self, queue_id: &str) -> EngineResult<()> {
        self.db.set_queue_status(
            queue_id,
            QueueStatus::Dismissed,
            Some("Dismissed by user"),
            None,
        )
    }

    pub fn requeue_item(&self, queue_id: &str) -> EngineResult<()> {
        self.db.set_queue_status(
            queue_id,
            QueueStatus::PendingReview,
            Some("Re-queued by user"),
            None,
        )
    }

    fn record_directory_skip(
        &self,
        folder_id: i64,
        dir: &Path,
        reason: NeverTouchReason,
    ) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        let item = SortQueueItem {
            id: Uuid::new_v4().to_string(),
            folder_id,
            source_path: dir.display().to_string(),
            file_name: dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("folder")
                .to_string(),
            volume_serial: None,
            file_id_high: None,
            file_id_low: None,
            size_bytes: 0,
            mtime_ns: 0,
            status: QueueStatus::SkippedNeverTouch,
            doc_type: "other".to_string(),
            proposed_name: None,
            proposed_dest_dir: None,
            edited_name: None,
            edited_dest_dir: None,
            calibrated_confidence: 0.0,
            not_sure_reason: None,
            decision_json: None,
            detail_reason: Some(reason.description()),
            attempts: 0,
            next_retry_at: None,
            last_batch_id: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.upsert_queue_item(&item)
    }

    fn record_never_touch_file(
        &self,
        folder_id: i64,
        path: &Path,
        reason: NeverTouchReason,
    ) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        let item = SortQueueItem {
            id: Uuid::new_v4().to_string(),
            folder_id,
            source_path: path.display().to_string(),
            file_name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string(),
            volume_serial: None,
            file_id_high: None,
            file_id_low: None,
            size_bytes: 0,
            mtime_ns: 0,
            status: QueueStatus::SkippedNeverTouch,
            doc_type: "other".to_string(),
            proposed_name: None,
            proposed_dest_dir: None,
            edited_name: None,
            edited_dest_dir: None,
            calibrated_confidence: 0.0,
            not_sure_reason: None,
            decision_json: None,
            detail_reason: Some(reason.description()),
            attempts: 0,
            next_retry_at: None,
            last_batch_id: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.upsert_queue_item(&item)
    }

    fn record_skipped_cloud(
        &self,
        folder_id: i64,
        path: &Path,
        flags: &[String],
    ) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        let detail = format!(
            "Cloud-only placeholder ({}); never downloaded or read unless enabled per folder.",
            flags.join(", ")
        );
        let item = SortQueueItem {
            id: Uuid::new_v4().to_string(),
            folder_id,
            source_path: path.display().to_string(),
            file_name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string(),
            volume_serial: None,
            file_id_high: None,
            file_id_low: None,
            size_bytes: 0,
            mtime_ns: 0,
            status: QueueStatus::SkippedCloud,
            doc_type: "other".to_string(),
            proposed_name: None,
            proposed_dest_dir: None,
            edited_name: None,
            edited_dest_dir: None,
            calibrated_confidence: 0.0,
            not_sure_reason: None,
            decision_json: None,
            detail_reason: Some(detail),
            attempts: 0,
            next_retry_at: None,
            last_batch_id: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.upsert_queue_item(&item)
    }

    fn record_locked_item(
        &self,
        folder_id: i64,
        path: &Path,
        attempts: u32,
        retry_in_ms: Option<u64>,
        raw_reason: &str,
    ) -> EngineResult<()> {
        let now_dt = Utc::now();
        let now = now_dt.to_rfc3339();
        let (detail, next_retry_at) = match retry_in_ms {
            Some(ms) => {
                let next_dt = now_dt + chrono::Duration::milliseconds(ms as i64);
                (
                    format!(
                        "File is in use (attempt {attempts}); retrying with backoff ({ms} ms): {raw_reason}"
                    ),
                    Some(next_dt.to_rfc3339()),
                )
            }
            None => (
                format!(
                    "File remained locked after {attempts} attempt(s) (~2 min backoff); parked until released: {raw_reason}"
                ),
                None,
            ),
        };
        let meta = fs::metadata(path).ok();
        let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime_ns = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
            .unwrap_or(0);

        let item = SortQueueItem {
            id: Uuid::new_v4().to_string(),
            folder_id,
            source_path: path.display().to_string(),
            file_name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string(),
            volume_serial: None,
            file_id_high: None,
            file_id_low: None,
            size_bytes,
            mtime_ns,
            status: QueueStatus::ParkedLocked,
            doc_type: "other".to_string(),
            proposed_name: None,
            proposed_dest_dir: None,
            edited_name: None,
            edited_dest_dir: None,
            calibrated_confidence: 0.0,
            not_sure_reason: None,
            decision_json: None,
            detail_reason: Some(detail),
            attempts: i64::from(attempts),
            next_retry_at,
            last_batch_id: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.upsert_queue_item(&item)
    }

    fn record_access_denied(
        &self,
        folder_id: i64,
        path: &Path,
        is_cfa_candidate: bool,
        raw_reason: &str,
    ) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        let detail = if is_cfa_candidate {
            format!(
                "Controlled Folder Access may have blocked access ({raw_reason}). Fix: Windows Security -> Virus & threat protection -> Ransomware protection -> Allow an app through Controlled folder access."
            )
        } else {
            format!("Access denied ({raw_reason}). Check folder permissions and retry.")
        };
        let item = SortQueueItem {
            id: Uuid::new_v4().to_string(),
            folder_id,
            source_path: path.display().to_string(),
            file_name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string(),
            volume_serial: None,
            file_id_high: None,
            file_id_low: None,
            size_bytes: 0,
            mtime_ns: 0,
            status: QueueStatus::AccessDenied,
            doc_type: "other".to_string(),
            proposed_name: None,
            proposed_dest_dir: None,
            edited_name: None,
            edited_dest_dir: None,
            calibrated_confidence: 0.0,
            not_sure_reason: None,
            decision_json: None,
            detail_reason: Some(detail),
            attempts: 0,
            next_retry_at: None,
            last_batch_id: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.upsert_queue_item(&item)
    }
}

fn normalize_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

struct CollectedEntries {
    files: Vec<PathBuf>,
    skipped_dirs: Vec<(PathBuf, NeverTouchReason)>,
}

fn collect_candidate_entries(
    watch_root: &Path,
    dest_root: &Path,
    recursive: bool,
) -> EngineResult<CollectedEntries> {
    let mut files = Vec::new();
    let mut skipped_dirs = Vec::new();
    let mut stack = vec![watch_root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).map_err(|e| EngineError::Io {
            context: format!("reading watched folder {}", dir.display()),
            source: e,
        })?;
        for entry in entries {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if !recursive {
                    continue;
                }
                if should_skip_directory(watch_root, dest_root, &path) {
                    if let Some(reason) =
                        check_never_touch(watch_root, dest_root, &path.join("_probe"))
                        && !matches!(reason, NeverTouchReason::SortedDestinationSubtree)
                    {
                        skipped_dirs.push((path, reason));
                    }
                    continue;
                }
                stack.push(path);
            } else if ft.is_file() {
                files.push(path);
            }
        }
    }

    files.sort();
    Ok(CollectedEntries {
        files,
        skipped_dirs,
    })
}

enum WatcherCmd {
    FsChanged,
    SyncWatches,
    ScanNow(Option<i64>),
    Stop,
}

/// Live `ReadDirectoryChangesW` (`notify`) watcher daemon driving debounced scans and retries with ~0% idle CPU.
fn smart_fallback_dest_dir(folder: &WatchedFolder, path: &Path) -> PathBuf {
    let base = default_sorted_root(folder);
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "flv" | "m4v" => {
            base.join("Media").join("Videos")
        }
        "mp3" | "wav" | "m4a" | "flac" | "ogg" | "opus" | "aac" => base.join("Media").join("Audio"),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" | "svg" | "ico" | "tif"
        | "tiff" => base.join("Media").join("Images"),
        "pdf" => base.join("Documents").join("PDFs"),
        "docx" | "doc" | "xlsx" | "xls" | "pptx" | "ppt" | "csv" | "odt" | "ods" | "odp"
        | "rtf" => base.join("Documents").join("Office"),
        "txt" | "md" | "epub" | "mobi" => base.join("Documents").join("Text"),
        "ttf" | "otf" | "woff" | "woff2" => base.join("Packages").join("Fonts"),
        "iso" | "img" | "vhd" | "vhdx" => base.join("Packages").join("DiskImages"),
        "exe" | "msi" | "msix" | "appx" => base.join("Packages").join("Installers"),
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" => {
            base.join("Packages").join("Archives")
        }
        _ => base.join("General"),
    }
}

pub struct FolderWatcher {
    cmd_tx: Sender<WatcherCmd>,
    worker: Option<JoinHandle<()>>,
}

impl FolderWatcher {
    pub fn start(orchestrator: Arc<SortOrchestrator>) -> EngineResult<Self> {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WatcherCmd>();
        let fs_tx = cmd_tx.clone();

        let mut watcher = recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(evt) = res
                && !evt.paths.is_empty()
            {
                let _ = fs_tx.send(WatcherCmd::FsChanged);
            }
        })
        .map_err(|e| {
            EngineError::actionable(
                "E_WATCHER_INIT",
                "Could not initialize Windows folder watcher.",
                e.to_string(),
                "Verify ReadDirectoryChangesW is supported and restart ClearFolio.",
            )
        })?;

        let worker = thread::Builder::new()
            .name("clearfolio-watcher".to_string())
            .spawn(move || {
                let mut active_watches: HashMap<i64, (PathBuf, bool)> = HashMap::new();
                Self::reconcile_watches(&orchestrator, &mut watcher, &mut active_watches);
                let mut needs_retry_poll = orchestrator
                    .scan_all_active(true)
                    .map(|sums| {
                        sums.iter()
                            .any(|s| s.stabilizing > 0 || s.retrying_locked > 0)
                    })
                    .unwrap_or(false);

                let mut debounce_deadline: Option<Instant> = None;

                loop {
                    let wait_for = match (debounce_deadline, needs_retry_poll) {
                        (Some(dl), _) => Some(dl.saturating_duration_since(Instant::now())),
                        (None, true) => Some(Duration::from_secs(2)),
                        (None, false) => None,
                    };

                    let msg = match wait_for {
                        Some(d) => match cmd_rx.recv_timeout(d) {
                            Ok(cmd) => Some(cmd),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        },
                        None => match cmd_rx.recv() {
                            Ok(cmd) => Some(cmd),
                            Err(_) => break,
                        },
                    };

                    match msg {
                        Some(WatcherCmd::FsChanged) => {
                            debounce_deadline = Some(Instant::now() + Duration::from_millis(400));
                        }
                        Some(WatcherCmd::SyncWatches) => {
                            Self::reconcile_watches(
                                &orchestrator,
                                &mut watcher,
                                &mut active_watches,
                            );
                        }
                        Some(WatcherCmd::ScanNow(Some(fid))) => {
                            debounce_deadline = None;
                            if let Ok(sum) = orchestrator.scan_folder(fid, true) {
                                needs_retry_poll = sum.stabilizing > 0 || sum.retrying_locked > 0;
                            }
                        }
                        Some(WatcherCmd::ScanNow(None)) => {
                            debounce_deadline = None;
                            needs_retry_poll = orchestrator
                                .scan_all_active(true)
                                .map(|sums| {
                                    sums.iter()
                                        .any(|s| s.stabilizing > 0 || s.retrying_locked > 0)
                                })
                                .unwrap_or(false);
                        }
                        Some(WatcherCmd::Stop) => break,
                        None => {
                            debounce_deadline = None;
                            needs_retry_poll = orchestrator
                                .scan_all_active(true)
                                .map(|sums| {
                                    sums.iter()
                                        .any(|s| s.stabilizing > 0 || s.retrying_locked > 0)
                                })
                                .unwrap_or(false);
                        }
                    }
                }
            })
            .map_err(|e| EngineError::Io {
                context: "spawning folder watcher thread".to_string(),
                source: e,
            })?;

        Ok(Self {
            cmd_tx,
            worker: Some(worker),
        })
    }

    pub fn sync_watches(&self) {
        let _ = self.cmd_tx.send(WatcherCmd::SyncWatches);
    }

    pub fn trigger_scan(&self, folder_id: Option<i64>) {
        let _ = self.cmd_tx.send(WatcherCmd::ScanNow(folder_id));
    }

    fn reconcile_watches(
        orchestrator: &SortOrchestrator,
        watcher: &mut notify::RecommendedWatcher,
        active: &mut HashMap<i64, (PathBuf, bool)>,
    ) {
        let Ok(folders) = orchestrator.db().list_watched_folders() else {
            return;
        };

        let mut desired: HashMap<i64, (PathBuf, bool)> = HashMap::new();
        for f in folders {
            if f.mode != FolderMode::Off {
                let p = PathBuf::from(&f.path);
                if validate_watched_folder_candidate(&p, f.allow_network_or_removable).is_ok() {
                    desired.insert(f.id, (p, f.include_subfolders));
                }
            }
        }

        let to_remove: Vec<i64> = active
            .iter()
            .filter(|(id, spec)| desired.get(id) != Some(*spec))
            .map(|(id, _)| *id)
            .collect();
        for id in to_remove {
            if let Some((old_path, _)) = active.remove(&id) {
                let _ = watcher.unwatch(&old_path);
            }
        }

        for (id, (path, recursive)) in desired {
            if let std::collections::hash_map::Entry::Vacant(e) = active.entry(id) {
                let mode = if recursive {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                };
                if watcher.watch(&path, mode).is_ok() {
                    e.insert((path, recursive));
                }
            }
        }
    }
}

impl Drop for FolderWatcher {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(WatcherCmd::Stop);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
