CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    volume_serial INTEGER,
    file_id_high INTEGER,
    file_id_low INTEGER,
    path TEXT NOT NULL UNIQUE,
    file_name TEXT NOT NULL,
    extension TEXT NOT NULL DEFAULT '',
    size_bytes INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    blake3 TEXT NOT NULL,
    doc_type TEXT NOT NULL DEFAULT 'other',
    metadata_json TEXT NOT NULL DEFAULT '{}',
    indexed_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_files_ntfs_id
    ON files (volume_serial, file_id_high, file_id_low);

CREATE INDEX IF NOT EXISTS idx_files_blake3
    ON files (blake3);

CREATE VIRTUAL TABLE IF NOT EXISTS files_fts USING fts5(
    file_id UNINDEXED,
    file_name,
    extracted_text,
    metadata_text,
    tokenize = 'unicode61'
);

CREATE TABLE IF NOT EXISTS embeddings (
    file_id INTEGER NOT NULL,
    modality TEXT NOT NULL,
    model_id TEXT NOT NULL,
    dims INTEGER NOT NULL,
    norm_vec BLOB NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (file_id, modality),
    FOREIGN KEY (file_id) REFERENCES files(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_embeddings_model
    ON embeddings (modality, model_id);

CREATE TABLE IF NOT EXISTS batches (
    id TEXT PRIMARY KEY,
    mode TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at TEXT NOT NULL,
    completed_at TEXT,
    note TEXT
);

CREATE TABLE IF NOT EXISTS journal_ops (
    id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    op_kind TEXT NOT NULL,
    source_path TEXT NOT NULL,
    dest_path TEXT NOT NULL,
    expected_size INTEGER NOT NULL,
    expected_mtime_ns INTEGER NOT NULL,
    expected_blake3 TEXT NOT NULL,
    cross_volume INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL,
    error_msg TEXT,
    updated_at TEXT NOT NULL,
    FOREIGN KEY (batch_id) REFERENCES batches(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_journal_ops_batch
    ON journal_ops (batch_id, seq);

CREATE INDEX IF NOT EXISTS idx_journal_ops_status
    ON journal_ops (status);
