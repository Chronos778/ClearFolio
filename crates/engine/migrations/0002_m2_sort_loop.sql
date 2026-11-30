CREATE TABLE IF NOT EXISTS watched_folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    mode TEXT NOT NULL DEFAULT 'suggest',
    include_subfolders INTEGER NOT NULL DEFAULT 0,
    allow_network_or_removable INTEGER NOT NULL DEFAULT 0,
    hydrate_cloud_placeholders INTEGER NOT NULL DEFAULT 0,
    first_run_completed INTEGER NOT NULL DEFAULT 0,
    destination_root TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sort_queue (
    id TEXT PRIMARY KEY,
    folder_id INTEGER NOT NULL,
    source_path TEXT NOT NULL UNIQUE,
    file_name TEXT NOT NULL,
    volume_serial INTEGER,
    file_id_high INTEGER,
    file_id_low INTEGER,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    mtime_ns INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL,
    doc_type TEXT NOT NULL DEFAULT 'other',
    proposed_name TEXT,
    proposed_dest_dir TEXT,
    edited_name TEXT,
    edited_dest_dir TEXT,
    calibrated_confidence REAL NOT NULL DEFAULT 0.0,
    not_sure_reason TEXT,
    decision_json TEXT,
    detail_reason TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_retry_at TEXT,
    last_batch_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    FOREIGN KEY (folder_id) REFERENCES watched_folders(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_sort_queue_folder_status
    ON sort_queue (folder_id, status);

CREATE INDEX IF NOT EXISTS idx_sort_queue_status_updated
    ON sort_queue (status, updated_at);
