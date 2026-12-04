use std::cmp::Ordering;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{EngineError, EngineResult};
use crate::folders::{FolderMode, WatchedFolder};
use crate::traits::{EmbeddingRecord, Modality, VectorHit, VectorIndex};

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_m2_sort_loop.sql")),
    (3, include_str!("../migrations/0003_m3_intelligence.sql")),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexStats {
    pub file_count: i64,
    pub fts_count: i64,
    pub embedding_count: i64,
    pub batch_count: i64,
    pub journal_op_count: i64,
    pub unfinished_ops: i64,
    pub schema_version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexedFileInput {
    pub volume_serial: Option<u64>,
    pub file_id_high: Option<u64>,
    pub file_id_low: Option<u64>,
    pub path: String,
    pub file_name: String,
    pub extension: String,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub blake3: String,
    pub doc_type: String,
    pub extracted_text: String,
    pub metadata_json: String,
}

#[derive(Debug, Clone, Copy)]
pub struct WatchedFolderInput<'a> {
    pub path: &'a str,
    pub display_name: &'a str,
    pub mode: FolderMode,
    pub include_subfolders: bool,
    pub allow_network_or_removable: bool,
    pub hydrate_cloud_placeholders: bool,
    pub destination_root: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QueueStatus {
    PendingReview,
    NotSure,
    ParkedLocked,
    SkippedCloud,
    SkippedNeverTouch,
    AccessDenied,
    Applied,
    Dismissed,
}

impl QueueStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PendingReview => "pending_review",
            Self::NotSure => "not_sure",
            Self::ParkedLocked => "parked_locked",
            Self::SkippedCloud => "skipped_cloud",
            Self::SkippedNeverTouch => "skipped_never_touch",
            Self::AccessDenied => "access_denied",
            Self::Applied => "applied",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn parse(s: &str) -> EngineResult<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pending_review" => Ok(Self::PendingReview),
            "not_sure" => Ok(Self::NotSure),
            "parked_locked" => Ok(Self::ParkedLocked),
            "skipped_cloud" => Ok(Self::SkippedCloud),
            "skipped_never_touch" => Ok(Self::SkippedNeverTouch),
            "access_denied" => Ok(Self::AccessDenied),
            "applied" => Ok(Self::Applied),
            "dismissed" => Ok(Self::Dismissed),
            other => Err(EngineError::actionable(
                "E_INVALID_QUEUE_STATUS",
                format!("Unknown queue status '{other}'."),
                "The stored queue state did not match a valid status.",
                "Refresh the folder scan.",
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortQueueItem {
    pub id: String,
    pub folder_id: i64,
    pub source_path: String,
    pub file_name: String,
    pub volume_serial: Option<u64>,
    pub file_id_high: Option<u64>,
    pub file_id_low: Option<u64>,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub status: QueueStatus,
    pub doc_type: String,
    pub proposed_name: Option<String>,
    pub proposed_dest_dir: Option<String>,
    pub edited_name: Option<String>,
    pub edited_dest_dir: Option<String>,
    pub calibrated_confidence: f32,
    pub not_sure_reason: Option<String>,
    pub decision_json: Option<String>,
    pub detail_reason: Option<String>,
    pub attempts: i64,
    pub next_retry_at: Option<String>,
    pub last_batch_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QueueCounts {
    pub pending_review: i64,
    pub not_sure: i64,
    pub parked_locked: i64,
    pub skipped_cloud: i64,
    pub skipped_never_touch: i64,
    pub access_denied: i64,
    pub applied: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FtsHit {
    pub file_id: i64,
    pub path: String,
    pub file_name: String,
    pub rank: f64,
}

/// Thread-safe handle around the SQLite WAL database.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(path: &Path) -> EngineResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| EngineError::Io {
                context: format!("creating database directory {}", parent.display()),
                source: e,
            })?;
        }
        let conn = Connection::open(path).map_err(|source| EngineError::Database {
            context: "opening database file",
            source,
        })?;
        Self::init_connection(conn, false)
    }

    pub fn open_in_memory() -> EngineResult<Self> {
        let conn = Connection::open_in_memory().map_err(|source| EngineError::Database {
            context: "opening in-memory database",
            source,
        })?;
        Self::init_connection(conn, true)
    }

    fn init_connection(conn: Connection, in_memory: bool) -> EngineResult<Self> {
        let pragma_sql = if in_memory {
            "PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;"
        } else {
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;"
        };
        conn.execute_batch(pragma_sql)
            .map_err(|source| EngineError::Database {
                context: "configuring SQLite pragmas",
                source,
            })?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.run_migrations()?;
        Ok(db)
    }

    pub(crate) fn with_conn<T>(
        &self,
        context: &'static str,
        f: impl FnOnce(&mut Connection) -> Result<T, rusqlite::Error>,
    ) -> EngineResult<T> {
        let mut guard = self.conn.lock().map_err(|_| {
            EngineError::actionable(
                "E_DB_LOCK_POISONED",
                "The local database connection lock became invalid.",
                "A prior database thread panicked while holding the connection mutex.",
                "Restart the application; the SQLite WAL journal will recover automatically.",
            )
        })?;
        f(&mut guard).map_err(|source| EngineError::Database { context, source })
    }

    fn run_migrations(&self) -> EngineResult<()> {
        self.with_conn("applying schema migrations", |conn| {
            conn.execute(
                "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL)",
                [],
            )?;
            let current: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                    [],
                    |r| r.get(0),
                )?;

            for &(version, sql) in MIGRATIONS {
                if version > current {
                    let tx = conn.transaction()?;
                    tx.execute_batch(sql)?;
                    tx.execute(
                        "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                        params![version, Utc::now().to_rfc3339()],
                    )?;
                    tx.commit()?;
                }
            }
            Ok(())
        })
    }

    pub fn stats(&self) -> EngineResult<IndexStats> {
        self.with_conn("reading database stats", |conn| {
            let file_count = conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
            let fts_count = conn.query_row("SELECT COUNT(*) FROM files_fts", [], |r| r.get(0))?;
            let embedding_count =
                conn.query_row("SELECT COUNT(*) FROM embeddings", [], |r| r.get(0))?;
            let batch_count = conn.query_row("SELECT COUNT(*) FROM batches", [], |r| r.get(0))?;
            let journal_op_count =
                conn.query_row("SELECT COUNT(*) FROM journal_ops", [], |r| r.get(0))?;
            let unfinished_ops = conn.query_row(
                "SELECT COUNT(*) FROM journal_ops WHERE status IN ('Planned', 'InProgress', 'UndoInProgress')",
                [],
                |r| r.get(0),
            )?;
            let schema_version = conn.query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |r| r.get(0),
            )?;
            Ok(IndexStats {
                file_count,
                fts_count,
                embedding_count,
                batch_count,
                journal_op_count,
                unfinished_ops,
                schema_version,
            })
        })
    }

    pub fn upsert_file(&self, input: &IndexedFileInput) -> EngineResult<i64> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("upserting indexed file", |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO files (
                    volume_serial, file_id_high, file_id_low, path, file_name, extension,
                    size_bytes, mtime_ns, blake3, doc_type, metadata_json, indexed_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(path) DO UPDATE SET
                    volume_serial = excluded.volume_serial,
                    file_id_high = excluded.file_id_high,
                    file_id_low = excluded.file_id_low,
                    file_name = excluded.file_name,
                    extension = excluded.extension,
                    size_bytes = excluded.size_bytes,
                    mtime_ns = excluded.mtime_ns,
                    blake3 = excluded.blake3,
                    doc_type = excluded.doc_type,
                    metadata_json = excluded.metadata_json,
                    indexed_at = excluded.indexed_at",
                params![
                    input.volume_serial.map(|v| v as i64),
                    input.file_id_high.map(|v| v as i64),
                    input.file_id_low.map(|v| v as i64),
                    input.path,
                    input.file_name,
                    input.extension,
                    input.size_bytes as i64,
                    input.mtime_ns,
                    input.blake3,
                    input.doc_type,
                    input.metadata_json,
                    now,
                ],
            )?;

            let file_id: i64 = tx.query_row(
                "SELECT id FROM files WHERE path = ?1",
                params![input.path],
                |r| r.get(0),
            )?;

            tx.execute("DELETE FROM files_fts WHERE file_id = ?1", params![file_id])?;
            tx.execute(
                "INSERT INTO files_fts (file_id, file_name, extracted_text, metadata_text)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    file_id,
                    input.file_name,
                    input.extracted_text,
                    input.metadata_json
                ],
            )?;

            tx.commit()?;
            Ok(file_id)
        })
    }

    pub fn update_file_path_by_id(
        &self,
        file_id: i64,
        new_path: &str,
        new_name: &str,
    ) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("updating file path", |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE files SET path = ?2, file_name = ?3, indexed_at = ?4 WHERE id = ?1",
                params![file_id, new_path, new_name, now],
            )?;
            let existing: Option<(String, String)> = tx
                .query_row(
                    "SELECT extracted_text, metadata_text FROM files_fts WHERE file_id = ?1",
                    params![file_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((extracted, meta)) = existing {
                tx.execute("DELETE FROM files_fts WHERE file_id = ?1", params![file_id])?;
                tx.execute(
                    "INSERT INTO files_fts (file_id, file_name, extracted_text, metadata_text)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![file_id, new_name, extracted, meta],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn search_fts(&self, query: &str, limit: usize) -> EngineResult<Vec<FtsHit>> {
        let safe_tokens: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| !t.is_empty())
            .map(|t| format!("\"{}\"*", t.replace('"', "")))
            .collect();
        if safe_tokens.is_empty() {
            return Ok(Vec::new());
        }
        let safe_query = safe_tokens.join(" OR ");
        self.with_conn("running FTS5 query", |conn| {
            let mut stmt = conn.prepare(
                "SELECT f.id, f.path, f.file_name, bm25(files_fts) AS rank
                 FROM files_fts
                 JOIN files f ON f.id = files_fts.file_id
                 WHERE files_fts MATCH ?1
                 ORDER BY rank ASC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![safe_query, limit as i64], |r| {
                Ok(FtsHit {
                    file_id: r.get(0)?,
                    path: r.get(1)?,
                    file_name: r.get(2)?,
                    rank: r.get(3)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }

    pub fn update_file_path_by_path(
        &self,
        old_path: &str,
        new_path: &str,
        new_name: &str,
    ) -> EngineResult<bool> {
        let maybe_id: Option<i64> = self.with_conn("finding file id by path", |conn| {
            conn.query_row(
                "SELECT id FROM files WHERE lower(path) = lower(?1)",
                params![old_path],
                |r| r.get(0),
            )
            .optional()
        })?;
        let Some(file_id) = maybe_id else {
            return Ok(false);
        };
        self.update_file_path_by_id(file_id, new_path, new_name)?;
        Ok(true)
    }

    pub fn find_file_by_ntfs_id(
        &self,
        volume_serial: u64,
        file_id_high: u64,
        file_id_low: u64,
    ) -> EngineResult<Option<(i64, String)>> {
        self.with_conn("querying file by NTFS ID", |conn| {
            conn.query_row(
                "SELECT id, path FROM files
                 WHERE volume_serial = ?1 AND file_id_high = ?2 AND file_id_low = ?3
                 LIMIT 1",
                params![
                    volume_serial as i64,
                    file_id_high as i64,
                    file_id_low as i64
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
        })
    }

    pub fn reconcile_external_rename(
        &self,
        file_id: i64,
        old_path: &str,
        new_path: &str,
        new_name: &str,
    ) -> EngineResult<()> {
        self.update_file_path_by_id(file_id, new_path, new_name)?;
        let now = Utc::now().to_rfc3339();
        self.with_conn("updating sort_queue path after external rename", |conn| {
            conn.execute(
                "UPDATE sort_queue
                 SET source_path = ?2, file_name = ?3, updated_at = ?4
                 WHERE lower(source_path) = lower(?1) AND status != 'applied'",
                params![old_path, new_path, new_name, now],
            )?;
            Ok(())
        })
    }

    pub fn upsert_watched_folder(
        &self,
        input: &WatchedFolderInput<'_>,
    ) -> EngineResult<WatchedFolder> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("upserting watched folder", |conn| {
            conn.execute(
                "INSERT INTO watched_folders (
                    path, display_name, mode, include_subfolders, allow_network_or_removable,
                    hydrate_cloud_placeholders, first_run_completed, destination_root, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8, ?9)
                 ON CONFLICT(path) DO UPDATE SET
                    display_name = excluded.display_name,
                    mode = excluded.mode,
                    include_subfolders = excluded.include_subfolders,
                    allow_network_or_removable = excluded.allow_network_or_removable,
                    hydrate_cloud_placeholders = excluded.hydrate_cloud_placeholders,
                    destination_root = excluded.destination_root,
                    updated_at = excluded.updated_at",
                params![
                    input.path,
                    input.display_name,
                    input.mode.as_str(),
                    i64::from(input.include_subfolders),
                    i64::from(input.allow_network_or_removable),
                    i64::from(input.hydrate_cloud_placeholders),
                    input.destination_root,
                    now,
                    now
                ],
            )?;
            let id: i64 = conn.query_row(
                "SELECT id FROM watched_folders WHERE path = ?1",
                params![input.path],
                |r| r.get(0),
            )?;
            Self::read_watched_folder_conn(conn, id)
        })?
    }

    fn map_watched_folder_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<WatchedFolder> {
        let mode_str: String = r.get(3)?;
        let mode = FolderMode::parse(&mode_str).unwrap_or(FolderMode::Suggest);
        Ok(WatchedFolder {
            id: r.get(0)?,
            path: r.get(1)?,
            display_name: r.get(2)?,
            mode,
            include_subfolders: r.get::<_, i64>(4)? != 0,
            allow_network_or_removable: r.get::<_, i64>(5)? != 0,
            hydrate_cloud_placeholders: r.get::<_, i64>(6)? != 0,
            first_run_completed: r.get::<_, i64>(7)? != 0,
            destination_root: r.get(8)?,
            created_at: r.get(9)?,
            updated_at: r.get(10)?,
        })
    }

    fn read_watched_folder_conn(
        conn: &Connection,
        id: i64,
    ) -> rusqlite::Result<EngineResult<WatchedFolder>> {
        let folder = conn
            .query_row(
                "SELECT id, path, display_name, mode, include_subfolders, allow_network_or_removable,
                        hydrate_cloud_placeholders, first_run_completed, destination_root, created_at, updated_at
                 FROM watched_folders WHERE id = ?1",
                params![id],
                Self::map_watched_folder_row,
            )
            .optional()?;
        Ok(folder.ok_or_else(|| {
            EngineError::actionable(
                "E_FOLDER_NOT_FOUND",
                format!("Watched folder id {id} was not found."),
                "The requested folder may have been removed.",
                "Refresh watched folders and select an existing folder.",
            )
        }))
    }

    pub fn list_watched_folders(&self) -> EngineResult<Vec<WatchedFolder>> {
        self.with_conn("listing watched folders", |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, path, display_name, mode, include_subfolders, allow_network_or_removable,
                        hydrate_cloud_placeholders, first_run_completed, destination_root, created_at, updated_at
                 FROM watched_folders
                 ORDER BY id ASC",
            )?;
            let rows = stmt.query_map([], Self::map_watched_folder_row)?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }

    pub fn get_watched_folder(&self, id: i64) -> EngineResult<WatchedFolder> {
        self.with_conn("reading watched folder", |conn| {
            Self::read_watched_folder_conn(conn, id)
        })?
    }

    pub fn set_folder_mode(&self, id: i64, mode: FolderMode) -> EngineResult<WatchedFolder> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("updating watched folder mode", |conn| {
            conn.execute(
                "UPDATE watched_folders SET mode = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, mode.as_str(), now],
            )?;
            Self::read_watched_folder_conn(conn, id)
        })?
    }

    pub fn set_folder_options(
        &self,
        id: i64,
        include_subfolders: bool,
        allow_network_or_removable: bool,
        hydrate_cloud_placeholders: bool,
        destination_root: Option<&str>,
    ) -> EngineResult<WatchedFolder> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("updating watched folder options", |conn| {
            conn.execute(
                "UPDATE watched_folders
                 SET include_subfolders = ?2,
                     allow_network_or_removable = ?3,
                     hydrate_cloud_placeholders = ?4,
                     destination_root = ?5,
                     updated_at = ?6
                 WHERE id = ?1",
                params![
                    id,
                    i64::from(include_subfolders),
                    i64::from(allow_network_or_removable),
                    i64::from(hydrate_cloud_placeholders),
                    destination_root,
                    now
                ],
            )?;
            Self::read_watched_folder_conn(conn, id)
        })?
    }

    pub fn mark_folder_first_run_completed(&self, id: i64) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("marking folder first run completed", |conn| {
            conn.execute(
                "UPDATE watched_folders SET first_run_completed = 1, updated_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            Ok(())
        })
    }

    pub fn remove_watched_folder(&self, id: i64) -> EngineResult<()> {
        self.with_conn("removing watched folder", |conn| {
            conn.execute("DELETE FROM watched_folders WHERE id = ?1", params![id])?;
            Ok(())
        })
    }

    pub fn find_queue_snapshot(
        &self,
        source_path: &str,
    ) -> EngineResult<Option<(String, QueueStatus, u64, i64)>> {
        self.with_conn("checking cached sort_queue snapshot", |conn| {
            let row = conn
                .query_row(
                    "SELECT id, status, size_bytes, mtime_ns FROM sort_queue WHERE source_path = ?1",
                    params![source_path],
                    |r| {
                        let st: String = r.get(1)?;
                        Ok((
                            r.get(0)?,
                            QueueStatus::parse(&st).unwrap_or(QueueStatus::PendingReview),
                            r.get::<_, i64>(2)? as u64,
                            r.get(3)?,
                        ))
                    },
                )
                .optional()?;
            Ok(row)
        })
    }

    pub fn upsert_queue_item(&self, item: &SortQueueItem) -> EngineResult<()> {
        self.with_conn("upserting sort_queue item", |conn| {
            conn.execute(
                "INSERT INTO sort_queue (
                    id, folder_id, source_path, file_name, volume_serial, file_id_high, file_id_low,
                    size_bytes, mtime_ns, status, doc_type, proposed_name, proposed_dest_dir,
                    edited_name, edited_dest_dir, calibrated_confidence, not_sure_reason,
                    decision_json, detail_reason, attempts, next_retry_at, last_batch_id,
                    created_at, updated_at
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    ?8, ?9, ?10, ?11, ?12, ?13,
                    ?14, ?15, ?16, ?17,
                    ?18, ?19, ?20, ?21, ?22,
                    ?23, ?24
                 )
                 ON CONFLICT(source_path) DO UPDATE SET
                    folder_id = excluded.folder_id,
                    file_name = excluded.file_name,
                    volume_serial = excluded.volume_serial,
                    file_id_high = excluded.file_id_high,
                    file_id_low = excluded.file_id_low,
                    size_bytes = excluded.size_bytes,
                    mtime_ns = excluded.mtime_ns,
                    status = excluded.status,
                    doc_type = excluded.doc_type,
                    proposed_name = excluded.proposed_name,
                    proposed_dest_dir = excluded.proposed_dest_dir,
                    edited_name = CASE
                        WHEN sort_queue.size_bytes != excluded.size_bytes
                          OR sort_queue.mtime_ns != excluded.mtime_ns THEN NULL
                        ELSE COALESCE(excluded.edited_name, sort_queue.edited_name)
                    END,
                    edited_dest_dir = CASE
                        WHEN sort_queue.size_bytes != excluded.size_bytes
                          OR sort_queue.mtime_ns != excluded.mtime_ns THEN NULL
                        ELSE COALESCE(excluded.edited_dest_dir, sort_queue.edited_dest_dir)
                    END,
                    last_batch_id = CASE
                        WHEN sort_queue.size_bytes != excluded.size_bytes
                          OR sort_queue.mtime_ns != excluded.mtime_ns THEN NULL
                        ELSE sort_queue.last_batch_id
                    END,
                    calibrated_confidence = excluded.calibrated_confidence,
                    not_sure_reason = excluded.not_sure_reason,
                    decision_json = excluded.decision_json,
                    detail_reason = excluded.detail_reason,
                    attempts = excluded.attempts,
                    next_retry_at = excluded.next_retry_at,
                    updated_at = excluded.updated_at",
                params![
                    item.id,
                    item.folder_id,
                    item.source_path,
                    item.file_name,
                    item.volume_serial.map(|v| v as i64),
                    item.file_id_high.map(|v| v as i64),
                    item.file_id_low.map(|v| v as i64),
                    item.size_bytes as i64,
                    item.mtime_ns,
                    item.status.as_str(),
                    item.doc_type,
                    item.proposed_name,
                    item.proposed_dest_dir,
                    item.edited_name,
                    item.edited_dest_dir,
                    f64::from(item.calibrated_confidence),
                    item.not_sure_reason,
                    item.decision_json,
                    item.detail_reason,
                    item.attempts,
                    item.next_retry_at,
                    item.last_batch_id,
                    item.created_at,
                    item.updated_at,
                ],
            )?;
            Ok(())
        })
    }

    fn map_sort_queue_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SortQueueItem> {
        let status_raw: String = r.get(9)?;
        let status = QueueStatus::parse(&status_raw).unwrap_or(QueueStatus::PendingReview);
        Ok(SortQueueItem {
            id: r.get(0)?,
            folder_id: r.get(1)?,
            source_path: r.get(2)?,
            file_name: r.get(3)?,
            volume_serial: r.get::<_, Option<i64>>(4)?.map(|v| v as u64),
            file_id_high: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
            file_id_low: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
            size_bytes: r.get::<_, i64>(7)? as u64,
            mtime_ns: r.get(8)?,
            status,
            doc_type: r.get(10)?,
            proposed_name: r.get(11)?,
            proposed_dest_dir: r.get(12)?,
            edited_name: r.get(13)?,
            edited_dest_dir: r.get(14)?,
            calibrated_confidence: r.get::<_, f64>(15)? as f32,
            not_sure_reason: r.get(16)?,
            decision_json: r.get(17)?,
            detail_reason: r.get(18)?,
            attempts: r.get(19)?,
            next_retry_at: r.get(20)?,
            last_batch_id: r.get(21)?,
            created_at: r.get(22)?,
            updated_at: r.get(23)?,
        })
    }

    pub fn list_queue_items(
        &self,
        folder_id: Option<i64>,
        status: Option<QueueStatus>,
        limit: usize,
    ) -> EngineResult<Vec<SortQueueItem>> {
        self.with_conn("listing sort_queue items", |conn| {
            let status_str = status.map(|s| s.as_str().to_string());
            let mut stmt = conn.prepare(
                "SELECT id, folder_id, source_path, file_name, volume_serial, file_id_high, file_id_low,
                        size_bytes, mtime_ns, status, doc_type, proposed_name, proposed_dest_dir,
                        edited_name, edited_dest_dir, calibrated_confidence, not_sure_reason,
                        decision_json, detail_reason, attempts, next_retry_at, last_batch_id,
                        created_at, updated_at
                 FROM sort_queue
                 WHERE (?1 IS NULL OR folder_id = ?1)
                   AND (?2 IS NULL OR status = ?2)
                 ORDER BY updated_at DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![folder_id, status_str, limit as i64], Self::map_sort_queue_row)?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }

    pub fn get_queue_items_by_ids(&self, ids: &[String]) -> EngineResult<Vec<SortQueueItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.with_conn("loading selected sort_queue items", |conn| {
            let mut out = Vec::with_capacity(ids.len());
            let mut stmt = conn.prepare(
                "SELECT id, folder_id, source_path, file_name, volume_serial, file_id_high, file_id_low,
                        size_bytes, mtime_ns, status, doc_type, proposed_name, proposed_dest_dir,
                        edited_name, edited_dest_dir, calibrated_confidence, not_sure_reason,
                        decision_json, detail_reason, attempts, next_retry_at, last_batch_id,
                        created_at, updated_at
                 FROM sort_queue
                 WHERE id = ?1",
            )?;
            for id in ids {
                if let Some(item) = stmt.query_row(params![id], Self::map_sort_queue_row).optional()? {
                    out.push(item);
                }
            }
            Ok(out)
        })
    }

    pub fn edit_queue_item(
        &self,
        id: &str,
        edited_name: Option<String>,
        edited_dest_dir: Option<String>,
    ) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("updating sort_queue edit fields", |conn| {
            conn.execute(
                "UPDATE sort_queue
                 SET edited_name = ?2, edited_dest_dir = ?3, updated_at = ?4
                 WHERE id = ?1",
                params![id, edited_name, edited_dest_dir, now],
            )?;
            Ok(())
        })
    }

    pub fn set_queue_status(
        &self,
        id: &str,
        status: QueueStatus,
        detail_reason: Option<&str>,
        last_batch_id: Option<&str>,
    ) -> EngineResult<()> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("updating sort_queue status", |conn| {
            conn.execute(
                "UPDATE sort_queue
                 SET status = ?2,
                     detail_reason = COALESCE(?3, detail_reason),
                     last_batch_id = COALESCE(?4, last_batch_id),
                     updated_at = ?5
                 WHERE id = ?1",
                params![id, status.as_str(), detail_reason, last_batch_id, now],
            )?;
            Ok(())
        })
    }

    pub fn mark_queue_reverted_by_batch(&self, batch_id: &str) -> EngineResult<usize> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("marking sort_queue items dismissed after undo", |conn| {
            let changed = conn.execute(
                "UPDATE sort_queue
                 SET status = 'dismissed',
                     detail_reason = 'Reverted by Undo — left untouched until you re-queue',
                     updated_at = ?2
                 WHERE last_batch_id = ?1 AND status = 'applied'",
                params![batch_id, now],
            )?;
            Ok(changed)
        })
    }

    pub fn requeue_undone_for_folder(&self, folder_id: i64) -> EngineResult<usize> {
        self.with_conn("requeueing undone items for explicit organize", |conn| {
            let deleted = conn.execute(
                "DELETE FROM sort_queue
                 WHERE folder_id = ?1
                   AND status = 'dismissed'
                   AND detail_reason LIKE 'Reverted by Undo%'",
                params![folder_id],
            )?;
            Ok(deleted)
        })
    }

    pub fn prune_missing_queue_items(
        &self,
        folder_id: i64,
        present_paths: &std::collections::HashSet<String>,
    ) -> EngineResult<usize> {
        self.with_conn("pruning stale sort_queue items", |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, source_path FROM sort_queue
                 WHERE folder_id = ?1 AND status != 'applied'",
            )?;
            let rows: Vec<(String, String)> = stmt
                .query_map(params![folder_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            let mut deleted = 0usize;
            for (id, path) in rows {
                let key = path.replace('/', "\\").to_ascii_lowercase();
                if !present_paths.contains(&key) {
                    deleted += conn.execute("DELETE FROM sort_queue WHERE id = ?1", params![id])?;
                }
            }
            Ok(deleted)
        })
    }

    pub fn queue_counts(&self) -> EngineResult<QueueCounts> {
        self.with_conn("counting sort_queue items", |conn| {
            let mut counts = QueueCounts::default();
            let mut stmt =
                conn.prepare("SELECT status, COUNT(*) FROM sort_queue GROUP BY status")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (st, n) = row?;
                match st.as_str() {
                    "pending_review" => counts.pending_review = n,
                    "not_sure" => counts.not_sure = n,
                    "parked_locked" => counts.parked_locked = n,
                    "skipped_cloud" => counts.skipped_cloud = n,
                    "skipped_never_touch" => counts.skipped_never_touch = n,
                    "access_denied" => counts.access_denied = n,
                    "applied" => counts.applied = n,
                    _ => {}
                }
            }
            Ok(counts)
        })
    }
}

fn l2_normalize(vec: &[f32]) -> Vec<f32> {
    let norm_sq: f64 = vec.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    if norm_sq <= 0.0 {
        return vec.to_vec();
    }
    let inv = (1.0 / norm_sq.sqrt()) as f32;
    vec.iter().map(|&v| v * inv).collect()
}

fn encode_f32_le(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vec.len() * 4);
    for &v in vec {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

fn dot_f32_le(query: &[f32], blob: &[u8]) -> Option<f32> {
    let (chunks, remainder) = blob.as_chunks::<4>();
    if !remainder.is_empty() || chunks.len() != query.len() {
        return None;
    }
    let mut sum = 0.0f32;
    for (&q, &chunk) in query.iter().zip(chunks) {
        let val = f32::from_le_bytes(chunk);
        sum += q * val;
    }
    Some(sum)
}

impl VectorIndex for Database {
    fn upsert_embedding(&self, record: EmbeddingRecord) -> EngineResult<()> {
        if record.vector.is_empty() {
            return Err(EngineError::actionable(
                "E_EMPTY_EMBEDDING",
                "Cannot store an empty embedding vector.",
                "The embedder returned zero dimensions.",
                "Verify the embedding model configuration and retry.",
            ));
        }
        let normalized = l2_normalize(&record.vector);
        let blob = encode_f32_le(&normalized);
        let now = Utc::now().to_rfc3339();
        let dims = normalized.len() as i64;
        self.with_conn("upserting vector embedding", |conn| {
            conn.execute(
                "INSERT INTO embeddings (file_id, modality, model_id, dims, norm_vec, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(file_id, modality) DO UPDATE SET
                    model_id = excluded.model_id,
                    dims = excluded.dims,
                    norm_vec = excluded.norm_vec,
                    updated_at = excluded.updated_at",
                params![
                    record.file_id,
                    record.modality.as_str(),
                    record.model_id,
                    dims,
                    blob,
                    now
                ],
            )?;
            Ok(())
        })
    }

    fn query_cosine(
        &self,
        model_id: &str,
        modality: Modality,
        query: &[f32],
        top_k: usize,
    ) -> EngineResult<Vec<VectorHit>> {
        if top_k == 0 || query.is_empty() {
            return Ok(Vec::new());
        }
        let q_norm = l2_normalize(query);
        let rows: Vec<(i64, Vec<u8>)> = self.with_conn("scanning vector blobs", |conn| {
            let mut stmt = conn.prepare(
                "SELECT file_id, norm_vec FROM embeddings WHERE modality = ?1 AND model_id = ?2",
            )?;
            let mapped = stmt.query_map(params![modality.as_str(), model_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            mapped.collect::<Result<Vec<_>, _>>()
        })?;

        let mut hits: Vec<VectorHit> = rows
            .into_iter()
            .filter_map(|(file_id, blob)| {
                dot_f32_le(&q_norm, &blob).map(|score| VectorHit { file_id, score })
            })
            .collect();

        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
        hits.truncate(top_k);
        Ok(hits)
    }

    fn stale_file_ids(&self, model_id: &str, modality: Modality) -> EngineResult<Vec<i64>> {
        self.with_conn("querying stale embeddings", |conn| {
            let mut stmt = conn.prepare(
                "SELECT f.id FROM files f
                 LEFT JOIN embeddings e ON e.file_id = f.id AND e.modality = ?1
                 WHERE e.file_id IS NULL OR e.model_id != ?2",
            )?;
            let rows = stmt.query_map(params![modality.as_str(), model_id], |r| r.get(0))?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRuleRecord {
    pub id: String,
    pub name: String,
    pub plain_language: String,
    pub rule_json: String,
    pub enabled: bool,
    pub priority: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPackRecord {
    pub id: String,
    pub kind: String,
    pub display_name: String,
    pub tier: String,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub installed: bool,
    pub updated_at: String,
}

impl Database {
    pub fn insert_user_rule(&self, rule: &UserRuleRecord) -> EngineResult<()> {
        self.with_conn("inserting user rule", |conn| {
            conn.execute(
                "INSERT INTO user_rules (id, name, plain_language, rule_json, enabled, priority, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                   name = excluded.name,
                   plain_language = excluded.plain_language,
                   rule_json = excluded.rule_json,
                   enabled = excluded.enabled,
                   priority = excluded.priority,
                   updated_at = excluded.updated_at",
                params![
                    rule.id,
                    rule.name,
                    rule.plain_language,
                    rule.rule_json,
                    i64::from(rule.enabled),
                    rule.priority,
                    rule.created_at,
                    rule.updated_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn list_user_rules(&self, only_enabled: bool) -> EngineResult<Vec<UserRuleRecord>> {
        self.with_conn("listing user rules", |conn| {
            let sql = if only_enabled {
                "SELECT id, name, plain_language, rule_json, enabled, priority, created_at, updated_at
                 FROM user_rules WHERE enabled = 1 ORDER BY priority ASC, created_at ASC"
            } else {
                "SELECT id, name, plain_language, rule_json, enabled, priority, created_at, updated_at
                 FROM user_rules ORDER BY priority ASC, created_at ASC"
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], |r| {
                Ok(UserRuleRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    plain_language: r.get(2)?,
                    rule_json: r.get(3)?,
                    enabled: r.get::<_, i64>(4)? != 0,
                    priority: r.get(5)?,
                    created_at: r.get(6)?,
                    updated_at: r.get(7)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }

    pub fn set_user_rule_enabled(&self, id: &str, enabled: bool) -> EngineResult<bool> {
        let now = Utc::now().to_rfc3339();
        self.with_conn("toggling user rule", |conn| {
            let changed = conn.execute(
                "UPDATE user_rules SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
                params![i64::from(enabled), now, id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn delete_user_rule(&self, id: &str) -> EngineResult<bool> {
        self.with_conn("deleting user rule", |conn| {
            let changed = conn.execute("DELETE FROM user_rules WHERE id = ?1", params![id])?;
            Ok(changed > 0)
        })
    }

    pub fn upsert_model_pack(&self, pack: &ModelPackRecord) -> EngineResult<()> {
        self.with_conn("upserting model pack", |conn| {
            conn.execute(
                "INSERT INTO model_packs (id, kind, display_name, tier, path, sha256, installed, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                   kind = excluded.kind,
                   display_name = excluded.display_name,
                   tier = excluded.tier,
                   path = excluded.path,
                   sha256 = excluded.sha256,
                   installed = excluded.installed,
                   updated_at = excluded.updated_at",
                params![
                    pack.id,
                    pack.kind,
                    pack.display_name,
                    pack.tier,
                    pack.path,
                    pack.sha256,
                    i64::from(pack.installed),
                    pack.updated_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn list_model_packs(&self) -> EngineResult<Vec<ModelPackRecord>> {
        self.with_conn("listing model packs", |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, kind, display_name, tier, path, sha256, installed, updated_at
                 FROM model_packs ORDER BY tier ASC, id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(ModelPackRecord {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    display_name: r.get(2)?,
                    tier: r.get(3)?,
                    path: r.get(4)?,
                    sha256: r.get(5)?,
                    installed: r.get::<_, i64>(6)? != 0,
                    updated_at: r.get(7)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }

    pub fn get_indexed_file_with_text(
        &self,
        file_id: i64,
    ) -> EngineResult<Option<(IndexedFileRow, String)>> {
        self.with_conn("getting indexed file by id", |conn| {
            conn.query_row(
                "SELECT f.id, f.path, f.file_name, f.extension, f.size_bytes, f.mtime_ns,
                        f.blake3, f.doc_type, f.indexed_at, COALESCE(fts.extracted_text, '')
                 FROM files f
                 LEFT JOIN files_fts fts ON fts.file_id = f.id
                 WHERE f.id = ?1",
                params![file_id],
                |r| {
                    Ok((
                        IndexedFileRow {
                            id: r.get(0)?,
                            path: r.get(1)?,
                            file_name: r.get(2)?,
                            extension: r.get(3)?,
                            size_bytes: r.get::<_, i64>(4)? as u64,
                            mtime_ns: r.get(5)?,
                            blake3: r.get(6)?,
                            doc_type: r.get(7)?,
                            indexed_at: r.get(8)?,
                        },
                        r.get(9)?,
                    ))
                },
            )
            .optional()
        })
    }

    pub fn find_exact_duplicate_groups(
        &self,
    ) -> EngineResult<Vec<crate::duplicates::ExactDuplicateGroup>> {
        self.with_conn("finding exact duplicate groups", |conn| {
            let mut hash_stmt = conn.prepare(
                "SELECT blake3, MAX(size_bytes)
                 FROM files
                 GROUP BY blake3
                 HAVING COUNT(*) > 1
                 ORDER BY MAX(size_bytes) DESC",
            )?;
            let hashes: Vec<(String, u64)> = hash_stmt
                .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?
                .collect::<Result<Vec<_>, _>>()?;

            let mut groups = Vec::with_capacity(hashes.len());
            for (blake3, size_bytes) in hashes {
                let mut file_stmt = conn.prepare(
                    "SELECT id, path, file_name, extension, size_bytes, mtime_ns, blake3, doc_type, indexed_at
                     FROM files WHERE blake3 = ?1 ORDER BY path ASC",
                )?;
                let files: Vec<IndexedFileRow> = file_stmt
                    .query_map(params![&blake3], |r| {
                        Ok(IndexedFileRow {
                            id: r.get(0)?,
                            path: r.get(1)?,
                            file_name: r.get(2)?,
                            extension: r.get(3)?,
                            size_bytes: r.get::<_, i64>(4)? as u64,
                            mtime_ns: r.get(5)?,
                            blake3: r.get(6)?,
                            doc_type: r.get(7)?,
                            indexed_at: r.get(8)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                if files.len() > 1 {
                    groups.push(crate::duplicates::ExactDuplicateGroup {
                        blake3,
                        size_bytes,
                        files,
                    });
                }
            }
            Ok(groups)
        })
    }

    pub fn list_embeddings_for_model(
        &self,
        model_id: &str,
        modality: Modality,
    ) -> EngineResult<Vec<(i64, Vec<u8>)>> {
        self.with_conn("listing embeddings for model", |conn| {
            let mut stmt = conn.prepare(
                "SELECT file_id, norm_vec FROM embeddings WHERE model_id = ?1 AND modality = ?2",
            )?;
            let rows = stmt.query_map(params![model_id, modality.as_str()], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedFileRow {
    pub id: i64,
    pub path: String,
    pub file_name: String,
    pub extension: String,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub blake3: String,
    pub doc_type: String,
    pub indexed_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts5_and_blob_vector_cosine_roundtrip() {
        let db = Database::open_in_memory().expect("in-memory db");
        let id1 = db
            .upsert_file(&IndexedFileInput {
                volume_serial: Some(1u64),
                file_id_high: Some(0),
                file_id_low: Some(101),
                path: "C:\\Docs\\acme-invoice.pdf".to_string(),
                file_name: "acme-invoice.pdf".to_string(),
                extension: "pdf".to_string(),
                size_bytes: 1200,
                mtime_ns: 1_700_000_000,
                blake3: "abc".to_string(),
                doc_type: "invoice".to_string(),
                extracted_text: "Acme Cloud Services GST Invoice INR 1,23,456.00".to_string(),
                metadata_json: "{}".to_string(),
            })
            .expect("insert 1");
        let id2 = db
            .upsert_file(&IndexedFileInput {
                volume_serial: Some(1u64),
                file_id_high: Some(0),
                file_id_low: Some(102),
                path: "C:\\Docs\\train-ticket.pdf".to_string(),
                file_name: "train-ticket.pdf".to_string(),
                extension: "pdf".to_string(),
                size_bytes: 900,
                mtime_ns: 1_700_000_100,
                blake3: "def".to_string(),
                doc_type: "ticket".to_string(),
                extracted_text: "IRCTC PNR Boarding Pass".to_string(),
                metadata_json: "{}".to_string(),
            })
            .expect("insert 2");

        let fts_hits = db.search_fts("Acme", 10).expect("fts search");
        assert_eq!(fts_hits.len(), 1);
        assert_eq!(fts_hits[0].file_id, id1);

        db.upsert_embedding(EmbeddingRecord {
            file_id: id1,
            modality: Modality::Text,
            model_id: "e5-small-v1".to_string(),
            vector: vec![1.0, 0.0, 0.0],
        })
        .expect("emb 1");
        db.upsert_embedding(EmbeddingRecord {
            file_id: id2,
            modality: Modality::Text,
            model_id: "e5-small-v1".to_string(),
            vector: vec![0.0, 1.0, 0.0],
        })
        .expect("emb 2");

        let vec_hits = db
            .query_cosine("e5-small-v1", Modality::Text, &[0.9, 0.1, 0.0], 2)
            .expect("cosine");
        assert_eq!(vec_hits[0].file_id, id1);
        assert!(vec_hits[0].score > vec_hits[1].score);
        assert!(
            db.stale_file_ids("e5-small-v2", Modality::Text)
                .expect("stale")
                .len()
                == 2
        );
    }
}
