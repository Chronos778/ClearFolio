import { useState } from "react";
import {
  AlertOctagon,
  Check,
  ChevronDown,
  ChevronUp,
  CloudOff,
  FolderOpen,
  HelpCircle,
  Lock,
  Shield,
  Sparkles,
  X,
} from "lucide-react";
import {
  parseDecision,
  type ApplyReport,
  type SortProgress,
  type SortQueueItem,
} from "../types";

interface ReviewProps {
  items: SortQueueItem[];
  busy: boolean;
  progress: SortProgress | null;
  pendingLargeConfirm: string[] | null;
  lastApplyReport: ApplyReport | null;
  onEditItem: (queueId: string, name: string | null, destDir: string | null) => Promise<void>;
  onApplyItems: (queueIds: string[], confirmLargeBatch: boolean) => Promise<void>;
  onCancelApply: () => Promise<void>;
  onDismissItem: (queueId: string) => Promise<void>;
  onPickFolder: () => Promise<string | null>;
}

export function ReviewTab({
  items,
  busy,
  progress,
  pendingLargeConfirm,
  onEditItem,
  onApplyItems,
  onCancelApply,
  onDismissItem,
  onPickFolder,
}: ReviewProps) {
  const [selected, setSelected] = useState<Record<string, boolean>>({});
  const [expandedEvidence, setExpandedEvidence] = useState<Record<string, boolean>>({});
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draftName, setDraftName] = useState("");
  const [draftDest, setDraftDest] = useState("");

  const activeIds = items.filter((i) => selected[i.id] ?? true).map((i) => i.id);

  const startEdit = (item: SortQueueItem) => {
    setEditingId(item.id);
    setDraftName(item.editedName ?? item.proposedName ?? item.fileName);
    setDraftDest(item.editedDestDir ?? item.proposedDestDir ?? "");
  };

  const saveEdit = async (item: SortQueueItem) => {
    await onEditItem(item.id, draftName.trim() || null, draftDest.trim() || null);
    setEditingId(null);
  };

  return (
    <div className="space-y-4">
      <div className="cf-card p-4 flex flex-wrap items-center justify-between gap-3">
        <div className="space-y-0.5">
          <div className="text-sm font-semibold">
            {items.length} file(s) ready for safe review ({activeIds.length} selected)
          </div>
          <div className="text-xs text-[var(--cf-text-muted)]">
            Zero files are moved until you approve here (or enable Auto after a folder's first dry
            run). Every move is journaled and undoable.
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy || items.length === 0}
            onClick={() => {
              const next: Record<string, boolean> = {};
              const checkAll = activeIds.length < items.length;
              for (const i of items) next[i.id] = checkAll;
              setSelected(next);
            }}
            className="cf-focus px-3 py-1.5 rounded-lg text-xs border border-[var(--cf-border)] bg-[var(--cf-surface)] hover:bg-[var(--cf-surface-muted)]"
          >
            {activeIds.length < items.length ? "Select all" : "Deselect all"}
          </button>
          {busy && progress ? (
            <button
              type="button"
              onClick={() => void onCancelApply()}
              className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium border border-[var(--cf-danger-border)]"
              style={{
                backgroundColor: "var(--cf-danger-bg)",
                color: "var(--cf-danger-text)",
              }}
            >
              <X className="w-3.5 h-3.5" aria-hidden="true" />
              <span>Cancel</span>
            </button>
          ) : (
            <button
              type="button"
              disabled={busy || activeIds.length === 0}
              onClick={() => void onApplyItems(activeIds, false)}
              className="cf-focus inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-lg text-sm font-medium disabled:opacity-50"
              style={{
                backgroundColor: "var(--cf-accent)",
                color: "var(--cf-accent-fg)",
              }}
            >
              <Check className="w-4 h-4" aria-hidden="true" />
              <span>Approve & Sort ({activeIds.length})</span>
            </button>
          )}
        </div>
      </div>

      {progress && (
        <div className="cf-card p-3.5 space-y-1.5" role="status" aria-live="polite">
          <div className="flex justify-between text-xs">
            <span>
              {progress.stage}: <span className="font-mono-path">{progress.currentFile}</span>
            </span>
            <span>
              {progress.processed} / {progress.total}
            </span>
          </div>
          <div className="w-full h-2 rounded-full bg-[var(--cf-surface-muted)] overflow-hidden">
            <div
              className="h-full transition-all"
              style={{
                width: `${Math.round((progress.processed / Math.max(progress.total, 1)) * 100)}%`,
                backgroundColor: "var(--cf-accent)",
              }}
            />
          </div>
        </div>
      )}

      {pendingLargeConfirm && pendingLargeConfirm.length > 50 && (
        <div
          role="alert"
          className="cf-card p-4 border flex flex-wrap items-center justify-between gap-3"
          style={{ borderColor: "var(--cf-accent)" }}
        >
          <div className="text-sm">
            <strong>Confirm batch over 50 files:</strong> You selected{" "}
            {pendingLargeConfirm.length} files. Section 4 safety requires one explicit confirmation
            before moving more than 50 files at once.
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={() => void onApplyItems(pendingLargeConfirm, true)}
            className="cf-focus px-3.5 py-1.5 rounded-lg text-sm font-medium"
            style={{
              backgroundColor: "var(--cf-accent)",
              color: "var(--cf-accent-fg)",
            }}
          >
            Confirm & Sort {pendingLargeConfirm.length} files
          </button>
        </div>
      )}

      {items.length === 0 ? (
        <div className="cf-card p-8 text-center space-y-2">
          <Sparkles className="w-8 h-8 mx-auto text-[var(--cf-text-muted)]" aria-hidden="true" />
          <h2 className="text-base font-semibold">Review queue is clear</h2>
          <p className="text-sm text-[var(--cf-text-muted)] max-w-md mx-auto">
            Add or scan a watched folder in the Folders tab to preview safe names and destinations
            here.
          </p>
        </div>
      ) : (
        <ul className="space-y-2.5">
          {items.map((item) => {
            const isChecked = selected[item.id] ?? true;
            const targetName = item.editedName ?? item.proposedName ?? item.fileName;
            const targetDest = item.editedDestDir ?? item.proposedDestDir ?? "";
            const decision = parseDecision(item.decisionJson);
            const showEv = expandedEvidence[item.id] ?? false;

            return (
              <li key={item.id} className="cf-card p-4 space-y-2.5">
                <div className="flex flex-wrap items-start gap-3">
                  <input
                    type="checkbox"
                    checked={isChecked}
                    onChange={(e) =>
                      setSelected((prev) => ({ ...prev, [item.id]: e.target.checked }))
                    }
                    aria-label={`Select ${item.fileName}`}
                    className="mt-1"
                  />
                  <div className="flex-1 min-w-[240px] space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-xs font-mono-path text-[var(--cf-text-muted)] line-through">
                        {item.fileName}
                      </span>
                      <span className="text-xs text-[var(--cf-text-muted)]">→</span>
                      <span className="text-sm font-semibold font-mono-path break-all">
                        {targetName}
                      </span>
                      <span className="text-[11px] px-2 py-0.5 rounded-full border border-[var(--cf-border)] bg-[var(--cf-surface-muted)]">
                        {item.docType} · {Math.round(item.calibratedConfidence * 100)}%
                      </span>
                    </div>
                    <div className="text-xs text-[var(--cf-text-muted)] font-mono-path break-all">
                      Destination: {targetDest}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() =>
                        setExpandedEvidence((prev) => ({ ...prev, [item.id]: !showEv }))
                      }
                      className="cf-focus inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-xs border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                    >
                      <span>Why this name?</span>
                      {showEv ? (
                        <ChevronUp className="w-3 h-3" aria-hidden="true" />
                      ) : (
                        <ChevronDown className="w-3 h-3" aria-hidden="true" />
                      )}
                    </button>
                    <button
                      type="button"
                      onClick={() => (editingId === item.id ? setEditingId(null) : startEdit(item))}
                      className="cf-focus px-2.5 py-1 rounded-md text-xs border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                    >
                      {editingId === item.id ? "Close" : "Edit"}
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void onDismissItem(item.id)}
                      className="cf-focus px-2.5 py-1 rounded-md text-xs border border-[var(--cf-border)] text-[var(--cf-text-muted)] hover:bg-[var(--cf-surface-muted)]"
                    >
                      Skip
                    </button>
                  </div>
                </div>

                {editingId === item.id && (
                  <div className="p-3 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] space-y-2">
                    <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
                      <input
                        type="text"
                        value={draftName}
                        onChange={(e) => setDraftName(e.target.value)}
                        aria-label="Target filename"
                        className="cf-focus px-2.5 py-1.5 rounded-md border border-[var(--cf-border)] bg-[var(--cf-surface)] font-mono-path text-xs"
                      />
                      <div className="flex gap-1.5">
                        <input
                          type="text"
                          value={draftDest}
                          onChange={(e) => setDraftDest(e.target.value)}
                          aria-label="Destination folder"
                          className="cf-focus flex-1 px-2.5 py-1.5 rounded-md border border-[var(--cf-border)] bg-[var(--cf-surface)] font-mono-path text-xs"
                        />
                        <button
                          type="button"
                          onClick={async () => {
                            const picked = await onPickFolder();
                            if (picked) setDraftDest(picked);
                          }}
                          aria-label="Pick destination folder"
                          className="cf-focus px-2 py-1 rounded-md text-xs border border-[var(--cf-border)] bg-[var(--cf-surface)]"
                        >
                          <FolderOpen className="w-3.5 h-3.5" aria-hidden="true" />
                        </button>
                      </div>
                    </div>
                    <button
                      type="button"
                      onClick={() => void saveEdit(item)}
                      className="cf-focus px-3 py-1 rounded-md text-xs font-medium"
                      style={{
                        backgroundColor: "var(--cf-accent)",
                        color: "var(--cf-accent-fg)",
                      }}
                    >
                      Save edit
                    </button>
                  </div>
                )}

                {showEv && decision && (
                  <div className="p-3 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] text-xs space-y-1.5">
                    <div className="font-medium">
                      Grounded Evidence · Language: {decision.language} · Raw score:{" "}
                      {decision.raw_score.toFixed(2)}
                    </div>
                    <div className="flex flex-wrap gap-3 text-[var(--cf-text-muted)]">
                      <span>Vendor: {decision.fields.vendor ?? "—"}</span>
                      <span>Amount: {decision.fields.amount?.formatted ?? "—"}</span>
                      <span>Date: {decision.fields.date_iso ?? "—"}</span>
                    </div>
                    {decision.evidence.length > 0 && (
                      <ul className="space-y-1 pt-1 border-t border-[var(--cf-border)]">
                        {decision.evidence.map((ev, idx) => (
                          <li key={idx} className="font-mono-path text-[11px] break-all">
                            [{ev.signal} · {ev.field}] {ev.snippet}
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

interface NotSureProps {
  items: SortQueueItem[];
  busy: boolean;
  onResolve: (
    queueId: string,
    editedName: string | null,
    editedDestDir: string | null,
    applyNow: boolean,
  ) => Promise<void>;
  onDismiss: (queueId: string) => Promise<void>;
  onPickFolder: () => Promise<string | null>;
}

export function NotSureTab({ items, busy, onResolve, onDismiss, onPickFolder }: NotSureProps) {
  const [edits, setEdits] = useState<Record<string, { name: string; dest: string }>>({});

  if (items.length === 0) {
    return (
      <div className="cf-card p-8 text-center space-y-2">
        <HelpCircle className="w-8 h-8 mx-auto text-[var(--cf-text-muted)]" aria-hidden="true" />
        <h2 className="text-base font-semibold">Not-Sure inbox is empty</h2>
        <p className="text-sm text-[var(--cf-text-muted)] max-w-md mx-auto">
          Ambiguous dates (DD/MM vs MM/DD), low-confidence files, and missing OCR language scans
          park safely here instead of guessing.
        </p>
      </div>
    );
  }

  return (
    <ul className="space-y-3">
      {items.map((item) => {
        const current = edits[item.id] ?? {
          name: item.editedName ?? item.proposedName ?? item.fileName,
          dest: item.editedDestDir ?? item.proposedDestDir ?? "",
        };
        const decision = parseDecision(item.decisionJson);

        return (
          <li key={item.id} className="cf-card p-4 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="font-mono-path text-sm font-semibold">{item.fileName}</div>
                <div className="text-xs text-[var(--cf-text-muted)]">
                  {item.notSureReason ?? "Confidence below auto-file threshold (requires confirmation)"}
                </div>
              </div>
              <span className="text-xs px-2 py-0.5 rounded-full border border-[var(--cf-border)] bg-[var(--cf-surface-muted)]">
                Signal 1: {item.docType} ({Math.round(item.calibratedConfidence * 100)}%)
              </span>
            </div>

            {decision && decision.evidence.length > 0 && (
              <div className="text-[11px] font-mono-path text-[var(--cf-text-muted)] bg-[var(--cf-surface-muted)] p-2 rounded-md break-all">
                Clue: {decision.evidence[0]?.snippet}
              </div>
            )}

            <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
              <input
                type="text"
                value={current.name}
                onChange={(e) =>
                  setEdits((p) => ({ ...p, [item.id]: { ...current, name: e.target.value } }))
                }
                aria-label={`Resolved filename for ${item.fileName}`}
                className="cf-focus px-2.5 py-1.5 rounded-md border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] font-mono-path text-xs"
              />
              <div className="flex gap-1.5">
                <input
                  type="text"
                  value={current.dest}
                  onChange={(e) =>
                    setEdits((p) => ({ ...p, [item.id]: { ...current, dest: e.target.value } }))
                  }
                  aria-label={`Resolved destination for ${item.fileName}`}
                  className="cf-focus flex-1 px-2.5 py-1.5 rounded-md border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] font-mono-path text-xs"
                />
                <button
                  type="button"
                  onClick={async () => {
                    const picked = await onPickFolder();
                    if (picked) {
                      setEdits((p) => ({ ...p, [item.id]: { ...current, dest: picked } }));
                    }
                  }}
                  aria-label="Browse destination folder"
                  className="cf-focus px-2 py-1 rounded-md text-xs border border-[var(--cf-border)] bg-[var(--cf-surface)]"
                >
                  <FolderOpen className="w-3.5 h-3.5" aria-hidden="true" />
                </button>
              </div>
            </div>

            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  void onResolve(
                    item.id,
                    current.name.trim() || null,
                    current.dest.trim() || null,
                    true,
                  )
                }
                className="cf-focus px-3 py-1.5 rounded-md text-xs font-medium"
                style={{
                  backgroundColor: "var(--cf-accent)",
                  color: "var(--cf-accent-fg)",
                }}
              >
                Save & Move Now
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  void onResolve(
                    item.id,
                    current.name.trim() || null,
                    current.dest.trim() || null,
                    false,
                  )
                }
                className="cf-focus px-3 py-1.5 rounded-md text-xs border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
              >
                Send to Review
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void onDismiss(item.id)}
                className="cf-focus px-3 py-1.5 rounded-md text-xs border border-[var(--cf-border)] text-[var(--cf-text-muted)] hover:bg-[var(--cf-surface-muted)]"
              >
                Leave untouched
              </button>
            </div>
          </li>
        );
      })}
    </ul>
  );
}

interface BlockedProps {
  items: SortQueueItem[];
  onRetryScan: () => Promise<void>;
  busy: boolean;
}

export function BlockedTab({ items, onRetryScan, busy }: BlockedProps) {
  const iconFor = (status: SortQueueItem["status"]) => {
    switch (status) {
      case "skipped_cloud":
        return CloudOff;
      case "parked_locked":
        return Lock;
      case "access_denied":
        return AlertOctagon;
      default:
        return Shield;
    }
  };

  const labelFor = (status: SortQueueItem["status"]) => {
    switch (status) {
      case "skipped_cloud":
        return "In the cloud, skipped";
      case "parked_locked":
        return "Locked / In use";
      case "access_denied":
        return "Access denied (Controlled Folder Access)";
      case "skipped_never_touch":
        return "Protected (Never touch)";
      default:
        return status;
    }
  };

  return (
    <div className="space-y-4">
      <div className="cf-card p-4 flex flex-wrap items-center justify-between gap-3">
        <div className="text-xs text-[var(--cf-text-muted)]">
          Files skipped because they are cloud-only placeholders, open/locked by another app,
          inside developer/system folders, or blocked by Windows Controlled Folder Access.
        </div>
        <button
          type="button"
          disabled={busy}
          onClick={() => void onRetryScan()}
          className="cf-focus px-3 py-1.5 rounded-md text-xs font-medium border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
        >
          Re-check all folders
        </button>
      </div>

      {items.length === 0 ? (
        <div className="cf-card p-8 text-center space-y-2">
          <Shield className="w-8 h-8 mx-auto text-[var(--cf-text-muted)]" aria-hidden="true" />
          <h2 className="text-base font-semibold">No skipped, locked, or cloud files</h2>
          <p className="text-sm text-[var(--cf-text-muted)]">
            Every skipped cloud placeholder or locked file will be listed visibly here rather than
            failing silently.
          </p>
        </div>
      ) : (
        <ul className="divide-y divide-[var(--cf-border)] cf-card px-4">
          {items.map((item) => {
            const Icon = iconFor(item.status);
            return (
              <li key={item.id} className="py-3 flex items-start gap-3">
                <Icon className="w-4 h-4 mt-0.5 text-[var(--cf-text-muted)] shrink-0" aria-hidden="true" />
                <div className="min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-mono-path text-sm font-medium">{item.fileName}</span>
                    <span className="text-[11px] px-2 py-0.5 rounded-full border border-[var(--cf-border)] bg-[var(--cf-surface-muted)]">
                      {labelFor(item.status)}
                    </span>
                  </div>
                  <div className="text-xs font-mono-path text-[var(--cf-text-muted)] break-all">
                    {item.sourcePath}
                  </div>
                  {item.detailReason && (
                    <div className="text-xs text-[var(--cf-text-muted)]">{item.detailReason}</div>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
