use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use clap::{Parser, Subcommand};
use engine::brand;
use engine::db::{Database, QueueStatus, UserRuleRecord};
use engine::duplicates::detect_duplicates;
use engine::extractors::CompositeExtractor;
use engine::folders::{FolderMode, discover_known_folders};
use engine::intelligence::{
    StructuredFallbackLlm, classify_with_ensemble, discover_intelligence_status,
};
use engine::journal::Journal;
use engine::media::LocalAudioTranscriber;
use engine::naming::{NamingConfig, build_target_filename};
use engine::ocr::WindowsOcrEngine;
use engine::rules::{compile_plain_language_rule, evaluate_user_rules, render_rule_template};
use engine::safety::Win32FileOps;
use engine::sanitiser::sanitise_component;
use engine::search::{LocalFeatureEmbedder, backfill_stale_embeddings, hybrid_search};
use engine::traits::Transcriber;
use engine::watcher::{FolderWatcher, SortOrchestrator};
use engine::worker_client::{
    DEFAULT_WORKER_MEMORY_CAP_BYTES, WorkerClient, resolve_worker_executable,
};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Parser)]
#[command(name = brand::CLI_NAME, about = brand::TAGLINE, version)]
struct Cli {
    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,

    /// Override SQLite index path (defaults to %LOCALAPPDATA%\<APP_NAME>\index.db)
    #[arg(long, global = true)]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Inspect local database and engine readiness
    Status,
    /// Sanitise a candidate filename using Windows/NTFS rules
    Sanitise { name: String },
    /// Extract, classify, and propose a safe filename for a single file (dry-run)
    Inspect { path: PathBuf },
    /// Manage watched folders (Off, Suggest, Auto) and discover Known Folders
    Folders {
        #[command(subcommand)]
        action: FolderCmd,
    },
    /// Scan a watched folder (by id or path) and optionally apply pending suggestions
    Scan {
        /// Folder ID or directory path
        target: String,
        /// Apply ready suggestions after scanning (still guarded by first-run dry-run & >50 checks)
        #[arg(long)]
        apply: bool,
        /// Explicitly confirm batches larger than 50 files
        #[arg(long)]
        confirm_large: bool,
    },
    /// Inspect, edit, apply, resolve, or dismiss queued sorting items
    Queue {
        #[command(subcommand)]
        action: QueueCmd,
    },
    /// Run live ReadDirectoryChangesW folder watcher
    Watch {
        /// Stop automatically after N seconds (default: run until Ctrl+C)
        #[arg(long)]
        seconds: Option<u64>,
    },
    /// Inspect or undo journal batches
    Journal {
        #[command(subcommand)]
        action: JournalCmd,
    },
    /// Manage plain-language sorting rules
    Rules {
        #[command(subcommand)]
        action: RuleCmd,
    },
    /// Query or test the isolated worker sidecar (Job Object + EcoQoS)
    Worker {
        #[command(subcommand)]
        action: WorkerCmd,
    },
    /// Show active Intelligence Tier (Lite vs Full), OCR packs, and local model status
    Intelligence,
    /// Run hybrid FTS5 + vector semantic search across indexed files
    Search {
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Backfill local vector embeddings for any stale indexed files
    IndexEmbeddings,
    /// Find exact BLAKE3 and near-duplicate files
    Duplicates {
        #[arg(long, default_value_t = 0.94)]
        threshold: f32,
    },
    /// Transcribe an audio/recording file locally
    Transcribe { path: PathBuf },
}

#[derive(Debug, Subcommand)]
enum RuleCmd {
    /// List configured user rules
    List,
    /// Compile and save a plain-language rule
    Add {
        plain_language: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = 100)]
        priority: i64,
    },
    /// Enable or disable a rule
    Toggle {
        id: String,
        #[arg(long)]
        disabled: bool,
    },
    /// Delete a rule
    Delete { id: String },
}

#[derive(Debug, Subcommand)]
enum WorkerCmd {
    /// Spawn worker sidecar in Job Object + EcoQoS and ping it
    Ping,
    /// Query worker capabilities and active intelligence tier
    Capabilities,
    /// Classify a file using the isolated worker sidecar
    Classify { path: PathBuf },
}

#[derive(Debug, Subcommand)]
enum FolderCmd {
    /// Discover Windows Known Folders (Downloads, Desktop, Documents) and OneDrive redirections
    Discover,
    /// List configured watched folders
    List,
    /// Add or update a watched folder
    Add {
        path: PathBuf,
        #[arg(long, default_value = "suggest")]
        mode: String,
        #[arg(long)]
        subfolders: bool,
        #[arg(long)]
        allow_network: bool,
        #[arg(long)]
        hydrate_cloud: bool,
        #[arg(long)]
        dest: Option<PathBuf>,
    },
    /// Change folder mode (off | suggest | auto)
    Mode { folder_id: i64, mode: String },
    /// Remove a watched folder
    Remove { folder_id: i64 },
}

#[derive(Debug, Subcommand)]
enum QueueCmd {
    /// List queued sorting items
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        folder_id: Option<i64>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Apply specific queue IDs or all pending_review items
    Apply {
        ids: Vec<String>,
        #[arg(long)]
        all_pending: bool,
        #[arg(long)]
        confirm_large: bool,
    },
    /// Resolve a Not-Sure item with optional custom name/destination and apply
    Resolve {
        queue_id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        dest: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    /// Dismiss a queued item without moving the file
    Dismiss { queue_id: String },
}

#[derive(Debug, Subcommand)]
enum JournalCmd {
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    Undo {
        batch_id: String,
    },
}

#[derive(Serialize)]
struct StatusPayload {
    app: &'static str,
    cli: &'static str,
    db_path: String,
    schema_version: i64,
    files: i64,
    batches: i64,
    unfinished_ops: i64,
    watched_folders: usize,
    queue_counts: engine::db::QueueCounts,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let db_path = match cli.db {
        Some(p) => p,
        None => brand::default_db_path()?,
    };

    match cli.command {
        Commands::Status => {
            let db = Database::open(&db_path)?;
            let fs = Win32FileOps;
            let _ = Journal::reconcile_unfinished(&db, &fs)?;
            let stats = db.stats()?;
            let folders = db.list_watched_folders()?;
            let counts = db.queue_counts()?;
            let payload = StatusPayload {
                app: brand::APP_NAME,
                cli: brand::CLI_NAME,
                db_path: db_path.display().to_string(),
                schema_version: stats.schema_version,
                files: stats.file_count,
                batches: stats.batch_count,
                unfinished_ops: stats.unfinished_ops,
                watched_folders: folders.len(),
                queue_counts: counts,
            };
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!(
                    "{} ({}) — DB: {} (schema v{}, {} files, {} batches, {} unfinished ops, {} watched folder(s), {} review / {} not-sure)",
                    payload.app,
                    payload.cli,
                    payload.db_path,
                    payload.schema_version,
                    payload.files,
                    payload.batches,
                    payload.unfinished_ops,
                    payload.watched_folders,
                    payload.queue_counts.pending_review,
                    payload.queue_counts.not_sure
                );
            }
        }
        Commands::Sanitise { name } => {
            let cleaned = sanitise_component(&name);
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "input": name,
                        "sanitised": cleaned
                    }))?
                );
            } else {
                println!("{cleaned}");
            }
        }
        Commands::Inspect { path } => {
            let ocr = Arc::new(WindowsOcrEngine::new());
            let extractor = CompositeExtractor::with_ocr(ocr);
            let extracted = extractor.extract_file(&path)?;
            let llm = StructuredFallbackLlm;
            let mut decision = classify_with_ensemble(&path, &extracted, Some(&llm));
            let db_rules = Database::open(&db_path)
                .ok()
                .and_then(|d| d.list_user_rules(true).ok())
                .unwrap_or_default();
            let rule_match = evaluate_user_rules(&db_rules, &path, &extracted, &mut decision);
            let proposed = match rule_match.as_ref().and_then(|m| m.name_template.as_deref()) {
                Some(tpl) => render_rule_template(tpl, &path, &decision),
                None => build_target_filename(&path, &decision, &NamingConfig::default()),
            };
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "path": path,
                        "proposed_name": proposed,
                        "extracted": extracted,
                        "decision": decision,
                    }))?
                );
            } else {
                println!(
                    "{:?} ({:.2}, {:?}) -> {}",
                    decision.doc_type,
                    decision.calibrated_confidence,
                    decision.disposition,
                    proposed
                );
            }
        }
        Commands::Folders { action } => {
            let db = Database::open(&db_path)?;
            let orch = SortOrchestrator::new(db.clone());
            match action {
                FolderCmd::Discover => {
                    let known = discover_known_folders();
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&known)?);
                    } else {
                        for k in known {
                            let cloud = k
                                .cloud_provider
                                .as_deref()
                                .map(|c| format!(" [{c}]"))
                                .unwrap_or_default();
                            println!("{} -> {}{cloud} (exists={})", k.label, k.path, k.exists);
                        }
                    }
                }
                FolderCmd::List => {
                    let list = orch.list_folders()?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&list)?);
                    } else if list.is_empty() {
                        println!("No watched folders configured yet.");
                    } else {
                        for f in list {
                            println!(
                                "[{}] {} ({}) mode={} first_run_done={} path={}",
                                f.id,
                                f.display_name,
                                f.mode.as_str(),
                                f.mode.as_str(),
                                f.first_run_completed,
                                f.path
                            );
                        }
                    }
                }
                FolderCmd::Add {
                    path,
                    mode,
                    subfolders,
                    allow_network,
                    hydrate_cloud,
                    dest,
                } => {
                    let mode_enum = FolderMode::parse(&mode)?;
                    let dest_str = dest.as_ref().map(|p| p.display().to_string());
                    let folder = orch.add_watched_folder(
                        &path,
                        mode_enum,
                        subfolders,
                        allow_network,
                        hydrate_cloud,
                        dest_str.as_deref(),
                    )?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&folder)?);
                    } else {
                        println!(
                            "Added watched folder [{}] {} (mode={})",
                            folder.id,
                            folder.path,
                            folder.mode.as_str()
                        );
                    }
                }
                FolderCmd::Mode { folder_id, mode } => {
                    let mode_enum = FolderMode::parse(&mode)?;
                    let folder = orch.update_folder_mode(folder_id, mode_enum)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&folder)?);
                    } else {
                        println!("Folder [{}] mode -> {}", folder.id, folder.mode.as_str());
                    }
                }
                FolderCmd::Remove { folder_id } => {
                    orch.remove_folder(folder_id)?;
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(
                                &serde_json::json!({ "removed": folder_id })
                            )?
                        );
                    } else {
                        println!("Removed watched folder [{folder_id}].");
                    }
                }
            }
        }
        Commands::Scan {
            target,
            apply,
            confirm_large,
        } => {
            let db = Database::open(&db_path)?;
            let _ = Journal::reconcile_unfinished(&db, &Win32FileOps)?;
            let orch = SortOrchestrator::new(db.clone());
            let folder_id = if let Ok(id) = target.parse::<i64>() {
                id
            } else {
                let p = PathBuf::from(&target);
                let existing = db
                    .list_watched_folders()?
                    .into_iter()
                    .find(|f| f.path.eq_ignore_ascii_case(&target));
                match existing {
                    Some(f) => f.id,
                    None => {
                        orch.add_watched_folder(&p, FolderMode::Suggest, false, false, false, None)?
                            .id
                    }
                }
            };

            let summary =
                orch.scan_folder(folder_id, apply && !summary_dry_run_hint(&db, folder_id))?;
            let apply_report = if apply && summary.auto_applied == 0 {
                let pending =
                    db.list_queue_items(Some(folder_id), Some(QueueStatus::PendingReview), 500)?;
                let ids: Vec<String> = pending.into_iter().map(|i| i.id).collect();
                if ids.is_empty() || (summary.dry_run && !confirm_large) {
                    None
                } else {
                    Some(orch.apply_queue_items(&ids, confirm_large, None)?)
                }
            } else {
                None
            };

            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "scan": summary,
                        "apply": apply_report,
                    }))?
                );
            } else {
                println!(
                    "Scan folder [{}] {}: review={} not_sure={} cloud_skipped={} never_touch={} locked_retrying={} parked={} access_denied={} reconciled={} dry_run={}",
                    summary.folder_id,
                    summary.folder_path,
                    summary.newly_queued_review,
                    summary.not_sure,
                    summary.skipped_cloud,
                    summary.skipped_never_touch,
                    summary.retrying_locked,
                    summary.parked_locked,
                    summary.access_denied,
                    summary.reconciled_renames,
                    summary.dry_run
                );
                if let Some(rep) = apply_report {
                    println!(
                        "Apply: batch={:?} applied={} needs_large_confirm={}",
                        rep.batch_id, rep.applied_count, rep.needs_large_batch_confirmation
                    );
                }
            }
        }
        Commands::Queue { action } => {
            let db = Database::open(&db_path)?;
            let orch = SortOrchestrator::new(db.clone());
            match action {
                QueueCmd::List {
                    status,
                    folder_id,
                    limit,
                } => {
                    let status_filter = match status {
                        Some(s) => Some(QueueStatus::parse(&s)?),
                        None => None,
                    };
                    let items = db.list_queue_items(folder_id, status_filter, limit)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&items)?);
                    } else if items.is_empty() {
                        println!("Queue is empty.");
                    } else {
                        for i in items {
                            println!(
                                "{}  [{}] {:.0}%  {} -> {} ({})",
                                i.id,
                                i.status.as_str(),
                                i.calibrated_confidence * 100.0,
                                i.file_name,
                                i.edited_name
                                    .as_deref()
                                    .or(i.proposed_name.as_deref())
                                    .unwrap_or("-"),
                                i.edited_dest_dir
                                    .as_deref()
                                    .or(i.proposed_dest_dir.as_deref())
                                    .or(i.detail_reason.as_deref())
                                    .unwrap_or("-")
                            );
                        }
                    }
                }
                QueueCmd::Apply {
                    ids,
                    all_pending,
                    confirm_large,
                } => {
                    let target_ids = if all_pending || ids.is_empty() {
                        db.list_queue_items(None, Some(QueueStatus::PendingReview), 500)?
                            .into_iter()
                            .map(|i| i.id)
                            .collect()
                    } else {
                        ids
                    };
                    let rep = orch.apply_queue_items(&target_ids, confirm_large, None)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rep)?);
                    } else {
                        println!(
                            "Applied {} item(s) (batch={:?}, needs_confirm={})",
                            rep.applied_count, rep.batch_id, rep.needs_large_batch_confirmation
                        );
                    }
                }
                QueueCmd::Resolve {
                    queue_id,
                    name,
                    dest,
                    apply,
                } => {
                    let rep = orch.resolve_not_sure_item(&queue_id, name, dest, apply)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rep)?);
                    } else {
                        println!("Resolved {queue_id} (apply={apply}).");
                    }
                }
                QueueCmd::Dismiss { queue_id } => {
                    orch.dismiss_queue_item(&queue_id)?;
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(
                                &serde_json::json!({ "dismissed": queue_id })
                            )?
                        );
                    } else {
                        println!("Dismissed {queue_id}.");
                    }
                }
            }
        }
        Commands::Watch { seconds } => {
            let db = Database::open(&db_path)?;
            let _ = Journal::reconcile_unfinished(&db, &Win32FileOps)?;
            let orch = Arc::new(SortOrchestrator::new(db));
            let _watcher = FolderWatcher::start(Arc::clone(&orch))?;
            if let Some(secs) = seconds {
                std::thread::sleep(Duration::from_secs(secs));
            } else {
                println!("Watching folders with ReadDirectoryChangesW... Press Ctrl+C to stop.");
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                }
            }
        }
        Commands::Journal { action } => {
            let db = Database::open(&db_path)?;
            let fs = Win32FileOps;
            let _ = Journal::reconcile_unfinished(&db, &fs)?;
            match action {
                JournalCmd::List { limit } => {
                    let batches = Journal::list_batches(&db, limit)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&batches)?);
                    } else if batches.is_empty() {
                        println!("No journal batches recorded yet.");
                    } else {
                        for b in batches {
                            println!(
                                "{}  {:<18} {:<8} ops={}  {}",
                                b.id, b.status, b.mode, b.op_count, b.created_at
                            );
                        }
                    }
                }
                JournalCmd::Undo { batch_id } => {
                    let report = Journal::undo_batch(&db, &fs, &batch_id)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&report)?);
                    } else {
                        println!(
                            "Batch {}: reverted {}, skipped {}",
                            report.batch_id,
                            report.reverted,
                            report.skipped.len()
                        );
                        for skip in &report.skipped {
                            println!("  skipped {}: {}", skip.path, skip.reason);
                        }
                    }
                }
            }
        }
        Commands::Rules { action } => {
            let db = Database::open(&db_path)?;
            match action {
                RuleCmd::List => {
                    let rules = db.list_user_rules(false)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rules)?);
                    } else if rules.is_empty() {
                        println!("No plain-language rules configured yet.");
                    } else {
                        for r in rules {
                            let state = if r.enabled { "enabled" } else { "disabled" };
                            println!(
                                "{} [{}] (p={}) {}: {}",
                                r.id, state, r.priority, r.name, r.plain_language
                            );
                        }
                    }
                }
                RuleCmd::Add {
                    plain_language,
                    name,
                    priority,
                } => {
                    let draft = compile_plain_language_rule(&plain_language)?;
                    let now = Utc::now().to_rfc3339();
                    let id = Uuid::new_v4().to_string();
                    let rule_name =
                        name.unwrap_or_else(|| plain_language.chars().take(40).collect::<String>());
                    let rec = UserRuleRecord {
                        id: id.clone(),
                        name: rule_name,
                        plain_language: draft.description,
                        rule_json: draft.rule_json.to_string(),
                        enabled: true,
                        priority,
                        created_at: now.clone(),
                        updated_at: now,
                    };
                    db.insert_user_rule(&rec)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rec)?);
                    } else {
                        println!("Added rule {}: {}", rec.id, rec.rule_json);
                    }
                }
                RuleCmd::Toggle { id, disabled } => {
                    let updated = db.set_user_rule_enabled(&id, !disabled)?;
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(
                                &serde_json::json!({ "id": id, "updated": updated, "enabled": !disabled })
                            )?
                        );
                    } else {
                        println!("Rule {id} enabled={} (updated={updated})", !disabled);
                    }
                }
                RuleCmd::Delete { id } => {
                    let deleted = db.delete_user_rule(&id)?;
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(
                                &serde_json::json!({ "id": id, "deleted": deleted })
                            )?
                        );
                    } else {
                        println!("Deleted rule {id}: {deleted}");
                    }
                }
            }
        }
        Commands::Worker { action } => {
            let exe = resolve_worker_executable().ok_or_else(|| {
                anyhow::anyhow!("Could not locate worker.exe; run `cargo build -p worker` first")
            })?;
            let mut client = WorkerClient::spawn(&exe, DEFAULT_WORKER_MEMORY_CAP_BYTES)?;
            match action {
                WorkerCmd::Ping => {
                    let reply = client.ping()?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&reply)?);
                    } else {
                        println!("Worker PID {} -> {}", reply.pid, reply.message);
                    }
                }
                WorkerCmd::Capabilities => {
                    let caps = client.capabilities()?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&caps)?);
                    } else {
                        println!(
                            "Tier: {:?} | Models dir: {}",
                            caps.active_tier, caps.models_dir
                        );
                        for p in &caps.packs {
                            println!(
                                "  - {} [{}]: installed={}",
                                p.display_name, p.tier, p.installed
                            );
                        }
                    }
                }
                WorkerCmd::Classify { path } => {
                    let extractor = CompositeExtractor::with_ocr(Arc::new(WindowsOcrEngine::new()));
                    let extracted = extractor.extract_file(&path)?;
                    let decision = client.classify(
                        &path,
                        &extracted.text,
                        extracted.language_hint.as_deref(),
                    )?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&decision)?);
                    } else {
                        println!(
                            "{} -> {:?} (confidence {:.2}, disposition {:?})",
                            path.display(),
                            decision.doc_type,
                            decision.calibrated_confidence,
                            decision.disposition
                        );
                    }
                }
            }
            let _ = client.shutdown();
        }
        Commands::Intelligence => {
            let status = discover_intelligence_status(None);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!("Active Tier: {:?}", status.active_tier);
                println!("Models Dir : {}", status.models_dir);
                println!("OCR Langs  : {}", status.ocr_languages.len());
                for p in &status.packs {
                    println!(
                        "  - {} [{}]: installed={}",
                        p.display_name, p.tier, p.installed
                    );
                }
            }
        }
        Commands::Search { query, limit } => {
            let db = Database::open(&db_path)?;
            let embedder = LocalFeatureEmbedder::new();
            let hits = hybrid_search(&db, &query, limit, &embedder)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else if hits.is_empty() {
                println!("No matches found for '{query}'.");
            } else {
                for h in hits {
                    println!(
                        "[{:.3}] {} ({}) [{}] -> {}",
                        h.score,
                        h.file_name,
                        h.doc_type,
                        h.matched_modalities.join("+"),
                        h.path
                    );
                }
            }
        }
        Commands::IndexEmbeddings => {
            let db = Database::open(&db_path)?;
            let embedder = LocalFeatureEmbedder::new();
            let updated = backfill_stale_embeddings(&db, &embedder)?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({ "updated": updated }))?
                );
            } else {
                println!("Indexed embeddings for {updated} file(s).");
            }
        }
        Commands::Duplicates { threshold } => {
            let db = Database::open(&db_path)?;
            let report = detect_duplicates(&db, threshold)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Exact duplicate groups: {}, near-duplicate pairs: {}",
                    report.exact_groups.len(),
                    report.near_pairs.len()
                );
                for g in &report.exact_groups {
                    println!(
                        "  [exact {} bytes, blake3={}]",
                        g.size_bytes,
                        &g.blake3[..12]
                    );
                    for f in &g.files {
                        println!("    - {}", f.path);
                    }
                }
                for p in &report.near_pairs {
                    println!(
                        "  [near {:.1}%] {} <-> {}",
                        p.similarity * 100.0,
                        p.file_a.path,
                        p.file_b.path
                    );
                }
            }
        }
        Commands::Transcribe { path } => {
            let transcriber = LocalAudioTranscriber::new();
            let transcript = transcriber.transcribe(&path)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&transcript)?);
            } else {
                println!("{}", transcript.full_text);
                for seg in &transcript.segments {
                    println!("  [{}-{} ms] {}", seg.start_ms, seg.end_ms, seg.text);
                }
            }
        }
    }

    Ok(())
}

fn summary_dry_run_hint(db: &Database, folder_id: i64) -> bool {
    db.get_watched_folder(folder_id)
        .map(|f| !f.first_run_completed)
        .unwrap_or(true)
}
