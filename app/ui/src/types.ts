export type ThemeMode = "auto" | "light" | "dark";
export type NavTab = "organize" | "search" | "rules" | "history";
export type FolderMode = "off" | "suggest" | "auto";
export type QueueStatus =
  | "pending_review"
  | "not_sure"
  | "parked_locked"
  | "skipped_cloud"
  | "skipped_never_touch"
  | "access_denied"
  | "applied"
  | "dismissed";

export interface IndexStats {
  file_count: number;
  fts_count: number;
  embedding_count: number;
  batch_count: number;
  journal_op_count: number;
  unfinished_ops: number;
  schema_version: number;
}

export interface KnownFolderSuggestion {
  id: string;
  label: string;
  path: string;
  exists: boolean;
  cloud_provider: string | null;
}

export interface WatchedFolder {
  id: number;
  path: string;
  display_name: string;
  mode: FolderMode;
  include_subfolders: boolean;
  allow_network_or_removable: boolean;
  hydrate_cloud_placeholders: boolean;
  first_run_completed: boolean;
  destination_root: string | null;
  created_at: string;
  updated_at: string;
}

export interface QueueCounts {
  pendingReview: number;
  notSure: number;
  parkedLocked: number;
  skippedCloud: number;
  skippedNeverTouch: number;
  accessDenied: number;
  applied: number;
}

export interface BatchSummary {
  id: string;
  mode: string;
  status: string;
  created_at: string;
  completed_at: string | null;
  note: string | null;
  op_count: number;
}

export interface JournalOpRecord {
  id: string;
  batch_id: string;
  seq: number;
  op_kind: string;
  source_path: string;
  dest_path: string;
  expected_size: number;
  expected_mtime_ns: number;
  expected_blake3: string;
  cross_volume: boolean;
  status: string;
  error_msg: string | null;
  updated_at: string;
}

export interface ReconcileReport {
  promoted_completed: number;
  cancelled_cleanly: number;
  completed_undos: number;
  reset_for_undo: number;
  anomalies: string[];
}

export interface AppStateDto {
  appName: string;
  cliName: string;
  tagline: string;
  tier: "Full" | "Lite";
  dbPath: string;
  stats: IndexStats;
  knownFolders: KnownFolderSuggestion[];
  watchedFolders: WatchedFolder[];
  queueCounts: QueueCounts;
  recentBatches: BatchSummary[];
  reconcile: ReconcileReport;
  workingSetMb: number;
}

export interface EvidenceSnippet {
  signal: string;
  field: string;
  snippet: string;
}

export interface ClassificationDecision {
  doc_type: string;
  language: string;
  fields: {
    vendor: string | null;
    amount: {
      currency: string;
      formatted: string;
      raw_match: string;
      minor_units: number;
    } | null;
    date_iso: string | null;
    date_raw: string | null;
    date_ambiguous: boolean;
    reference: string | null;
  };
  raw_score: number;
  calibrated_confidence: number;
  disposition: "auto_file" | "not_sure";
  not_sure_reason: string | null;
  evidence: EvidenceSnippet[];
}

export interface SortQueueItem {
  id: string;
  folderId: number;
  sourcePath: string;
  fileName: string;
  sizeBytes: number;
  mtimeNs: number;
  status: QueueStatus;
  docType: string;
  proposedName: string | null;
  proposedDestDir: string | null;
  editedName: string | null;
  editedDestDir: string | null;
  calibratedConfidence: number;
  notSureReason: string | null;
  decisionJson: string | null;
  detailReason: string | null;
  attempts: number;
  nextRetryAt: string | null;
  lastBatchId: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface ScanSummary {
  folderId: number;
  folderPath: string;
  mode: string;
  dryRun: boolean;
  requiresBatchConfirmation: boolean;
  newlyQueuedReview: number;
  autoApplied: number;
  notSure: number;
  skippedCloud: number;
  skippedNeverTouch: number;
  parkedLocked: number;
  retryingLocked: number;
  stabilizing: number;
  accessDenied: number;
  reconciledRenames: number;
  lastBatchId: string | null;
}

export interface ApplyReport {
  batchId: string | null;
  appliedCount: number;
  needsLargeBatchConfirmation: boolean;
  cancelled: boolean;
  errors: string[];
}

export interface SortProgress {
  processed: number;
  total: number;
  currentFile: string;
  stage: string;
}

export interface SanitisePreviewDto {
  input: string;
  sanitised: string;
  utf16Units: number;
}

export interface ActionableError {
  code: string;
  what: string;
  why: string;
  fix: string;
}

export interface UserRuleRecord {
  id: string;
  name: string;
  plainLanguage: string;
  ruleJson: string;
  enabled: boolean;
  priority: number;
  createdAt: string;
  updatedAt: string;
}

export interface CompiledRuleDraft {
  description: string;
  rule_json: Record<string, unknown>;
}

export interface ModelPackStatus {
  id: string;
  kind: string;
  displayName: string;
  tier: string;
  installed: boolean;
  path: string | null;
}

export interface OcrLanguage {
  tag: string;
  display_name: string;
  provider: string;
}

export interface IntelligenceStatus {
  activeTier: "Lite" | "Full";
  modelsDir: string;
  rapidocrAvailable: boolean;
  llmAvailable: boolean;
  onnxClassifierAvailable: boolean;
  ocrLanguages: OcrLanguage[];
  packs: ModelPackStatus[];
}

export interface WorkerReply {
  ok: boolean;
  app: string;
  pid: number;
  message: string;
  payload: unknown;
}

export interface HybridSearchHit {
  fileId: number;
  path: string;
  fileName: string;
  docType: string;
  score: number;
  ftsRank: number | null;
  vectorScore: number | null;
  snippet: string;
  matchedModalities: string[];
}

export interface IndexedFileRow {
  id: number;
  path: string;
  fileName: string;
  extension: string;
  sizeBytes: number;
  mtimeNs: number;
  blake3: string;
  docType: string;
  indexedAt: string;
}

export interface ExactDuplicateGroup {
  blake3: string;
  sizeBytes: number;
  files: IndexedFileRow[];
}

export interface NearDuplicatePair {
  fileA: IndexedFileRow;
  fileB: IndexedFileRow;
  similarity: number;
  modality: string;
}

export interface DuplicateReport {
  exactGroups: ExactDuplicateGroup[];
  nearPairs: NearDuplicatePair[];
}

export interface OrganizeNowReport {
  folderId: number;
  sortedRoot: string;
  organizedCount: number;
  heldByRules: number;
  skippedCloud: number;
  skippedNeverTouch: number;
  parkedLocked: number;
  accessDenied: number;
  batchId: string | null;
  errors: string[];
}

export function parseDecision(raw: string | null): ClassificationDecision | null {
  if (!raw) return null;
  try {
    return JSON.parse(raw) as ClassificationDecision;
  } catch {
    return null;
  }
}

export function parseError(err: unknown): ActionableError {
  if (typeof err === "object" && err !== null && "what" in err && "why" in err && "fix" in err) {
    return err as ActionableError;
  }
  return {
    code: "E_IPC",
    what: "Could not communicate with the local desktop engine.",
    why: err instanceof Error ? err.message : String(err),
    fix: "Verify the ClearFolio desktop host is running (not a standalone browser tab) and click Refresh.",
  };
}
