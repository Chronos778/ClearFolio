use std::cmp::Ordering;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{EngineError, EngineResult};
use crate::traits::{EmbeddingRecord, Modality, VectorHit, VectorIndex};

const MIGRATIONS: &[(i64, &str)] = &[(1, include_str!("../migrations/0001_init.sql"))];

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
    pub volume_serial: Option<u32>,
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
                    input.volume_serial.map(i64::from),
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
        self.with_conn("running FTS5 query", |conn| {
            let mut stmt = conn.prepare(
                "SELECT f.id, f.path, f.file_name, bm25(files_fts) AS rank
                 FROM files_fts
                 JOIN files f ON f.id = files_fts.file_id
                 WHERE files_fts MATCH ?1
                 ORDER BY rank ASC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![query, limit as i64], |r| {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts5_and_blob_vector_cosine_roundtrip() {
        let db = Database::open_in_memory().expect("in-memory db");
        let id1 = db
            .upsert_file(&IndexedFileInput {
                volume_serial: Some(1),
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
                volume_serial: Some(1),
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
