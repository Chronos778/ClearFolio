use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use engine::brand;
use engine::classifier::classify_document;
use engine::db::Database;
use engine::extractors::CompositeExtractor;
use engine::journal::Journal;
use engine::naming::{NamingConfig, build_target_filename};
use engine::ocr::WindowsOcrEngine;
use engine::safety::Win32FileOps;
use engine::sanitiser::sanitise_component;
use serde::Serialize;
use std::sync::Arc;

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
    /// Inspect or undo journal batches
    Journal {
        #[command(subcommand)]
        action: JournalCmd,
    },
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
            let payload = StatusPayload {
                app: brand::APP_NAME,
                cli: brand::CLI_NAME,
                db_path: db_path.display().to_string(),
                schema_version: stats.schema_version,
                files: stats.file_count,
                batches: stats.batch_count,
                unfinished_ops: stats.unfinished_ops,
            };
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!(
                    "{} ({}) — DB: {} (schema v{}, {} files, {} batches, {} unfinished ops)",
                    payload.app,
                    payload.cli,
                    payload.db_path,
                    payload.schema_version,
                    payload.files,
                    payload.batches,
                    payload.unfinished_ops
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
            let decision = classify_document(&path, &extracted);
            let proposed = build_target_filename(&path, &decision, &NamingConfig::default());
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
    }

    Ok(())
}
