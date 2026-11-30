CREATE TABLE IF NOT EXISTS user_rules (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    plain_language TEXT NOT NULL,
    rule_json TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    priority INTEGER NOT NULL DEFAULT 100,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_user_rules_enabled_priority
    ON user_rules (enabled, priority, created_at);

CREATE TABLE IF NOT EXISTS model_packs (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    display_name TEXT NOT NULL,
    tier TEXT NOT NULL,
    path TEXT,
    sha256 TEXT,
    installed INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);
