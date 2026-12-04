import { useState } from "react";
import {
  CheckCircle2,
  FolderOpen,
  FolderPlus,
  Play,
  Settings2,
  Trash2,
  Undo2,
} from "lucide-react";
import type {
  FolderMode,
  KnownFolderSuggestion,
  OrganizeNowReport,
  SortQueueItem,
  WatchedFolder,
} from "../types";

interface OrganizeTabProps {
  knownFolders: KnownFolderSuggestion[];
  watchedFolders: WatchedFolder[];
  attentionItems: SortQueueItem[];
  lastReport: OrganizeNowReport | null;
  busy: boolean;
  onPickAndOrganize: () => Promise<void>;
  onQuickOrganizeKnown: (path: string) => Promise<void>;
  onOrganizeFolder: (folderId: number) => Promise<void>;
  onToggleAutoWatch: (folderId: number, auto: boolean) => Promise<void>;
  onToggleSubfolders: (folder: WatchedFolder, includeSubfolders: boolean) => Promise<void>;
  onRemoveFolder: (folderId: number) => Promise<void>;
  onOpenPath: (path: string) => Promise<void>;
  onUndoBatch: (batchId: string) => Promise<void>;
  onApproveItem: (queueId: string) => Promise<void>;
  onDismissItem: (queueId: string) => Promise<void>;
}

function humanSkippedReason(item: SortQueueItem): string {
  switch (item.status) {
    case "parked_locked":
      return "Currently open in another app";
    case "skipped_cloud":
      return "Stored only in cloud (OneDrive/Drive)";
    case "skipped_never_touch":
      return item.detailReason ?? "Protected project or system file";
    case "access_denied":
      return "Permission denied by Windows";
    case "not_sure":
      return item.notSureReason ?? "Held for your review";
    default:
      return "Waiting";
  }
}

export function OrganizeTab({
  knownFolders,
  watchedFolders,
  attentionItems,
  lastReport,
  busy,
  onPickAndOrganize,
  onQuickOrganizeKnown,
  onOrganizeFolder,
  onToggleAutoWatch,
  onToggleSubfolders,
  onRemoveFolder,
  onOpenPath,
  onUndoBatch,
  onApproveItem,
  onDismissItem,
}: OrganizeTabProps) {
  const [expandedOptions, setExpandedOptions] = useState<Record<number, boolean>>({});
  const watchedPaths = new Set(watchedFolders.map((f) => f.path.toLowerCase()));
  const quickSuggestions = knownFolders.filter(
    (k) => k.exists && !watchedPaths.has(k.path.toLowerCase()),
  );

  return (
    <div className="space-y-6">
      {lastReport && (
        <section
          aria-live="polite"
          className="rounded-xl border border-emerald-500/40 bg-[var(--cf-surface)] p-4 flex flex-wrap items-center justify-between gap-3"
        >
          <div className="flex items-center gap-3 min-w-0">
            <CheckCircle2 className="w-5 h-5 text-emerald-500 shrink-0" aria-hidden="true" />
            <div className="text-sm">
              <div className="font-semibold">
                Organized {lastReport.organizedCount} file
                {lastReport.organizedCount === 1 ? "" : "s"}
              </div>
              <div className="text-xs text-[var(--cf-text-muted)]">
                {lastReport.parkedLocked > 0 && `${lastReport.parkedLocked} open in another app · `}
                {lastReport.skippedCloud > 0 && `${lastReport.skippedCloud} cloud-only · `}
                {lastReport.heldByRules > 0 && `${lastReport.heldByRules} held by your rules · `}
                Saved to {lastReport.sortedRoot}
              </div>
            </div>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => void onOpenPath(lastReport.sortedRoot)}
              className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-[var(--cf-border)] text-xs font-medium hover:bg-[var(--cf-surface-muted)]"
            >
              <FolderOpen className="w-3.5 h-3.5" aria-hidden="true" />
              Open Sorted Folder
            </button>
            {lastReport.batchId && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void onUndoBatch(lastReport.batchId!)}
                className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-[var(--cf-border)] text-xs font-medium hover:bg-[var(--cf-surface-muted)]"
              >
                <Undo2 className="w-3.5 h-3.5" aria-hidden="true" />
                Undo
              </button>
            )}
          </div>
        </section>
      )}

      <section className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <h2 className="text-base font-semibold">Pick a folder to organize</h2>
            <p className="text-xs text-[var(--cf-text-muted)] mt-0.5">
              ClearFolio sorts documents, finance, media, and downloads into clean subfolders — with
              1-click Undo anytime.
            </p>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={() => void onPickAndOrganize()}
            className="cf-focus inline-flex items-center gap-2 px-4 py-2 rounded-lg text-xs font-medium disabled:opacity-50"
            style={{
              backgroundColor: "var(--cf-accent)",
              color: "var(--cf-accent-fg)",
            }}
          >
            <FolderPlus className="w-4 h-4" aria-hidden="true" />
            Choose Folder &amp; Organize
          </button>
        </div>

        {quickSuggestions.length > 0 && (
          <div className="flex flex-wrap items-center gap-2 pt-1">
            <span className="text-xs text-[var(--cf-text-muted)]">Quick organize:</span>
            {quickSuggestions.slice(0, 4).map((kf) => (
              <button
                key={kf.id}
                type="button"
                disabled={busy}
                onClick={() => void onQuickOrganizeKnown(kf.path)}
                className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] hover:bg-[var(--cf-surface-muted)] text-xs font-medium disabled:opacity-50"
              >
                <Play className="w-3 h-3 text-[var(--cf-accent)]" aria-hidden="true" />
                {kf.label}
              </button>
            ))}
          </div>
        )}
      </section>

      {watchedFolders.length > 0 && (
        <section className="space-y-3">
          <h2 className="text-sm font-semibold text-[var(--cf-text-muted)]">Your Folders</h2>
          <div className="grid grid-cols-1 gap-3">
            {watchedFolders.map((folder) => {
              const sortedPath = folder.destination_root || `${folder.path}\\Sorted`;
              const isAuto = folder.mode === ("auto" as FolderMode);
              const showOpts = Boolean(expandedOptions[folder.id]);
              return (
                <div
                  key={folder.id}
                  className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-4 space-y-3"
                >
                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <div className="min-w-0">
                      <div className="text-sm font-semibold truncate">{folder.display_name}</div>
                      <div className="text-xs text-[var(--cf-text-muted)] truncate">
                        {folder.path}
                      </div>
                    </div>

                    <div className="flex flex-wrap items-center gap-2">
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void onOrganizeFolder(folder.id)}
                        className="cf-focus inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-lg text-xs font-medium disabled:opacity-50"
                        style={{
                          backgroundColor: "var(--cf-accent)",
                          color: "var(--cf-accent-fg)",
                        }}
                      >
                        <Play className="w-3.5 h-3.5" aria-hidden="true" />
                        Organize Now
                      </button>

                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void onOpenPath(sortedPath)}
                        className="cf-focus inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg border border-[var(--cf-border)] text-xs hover:bg-[var(--cf-surface-muted)]"
                      >
                        <FolderOpen className="w-3.5 h-3.5" aria-hidden="true" />
                        Open Sorted
                      </button>

                      <button
                        type="button"
                        onClick={() =>
                          setExpandedOptions((prev) => ({ ...prev, [folder.id]: !showOpts }))
                        }
                        aria-label={`Folder options for ${folder.display_name}`}
                        className="cf-focus p-1.5 rounded-lg border border-[var(--cf-border)] text-[var(--cf-text-muted)] hover:bg-[var(--cf-surface-muted)]"
                      >
                        <Settings2 className="w-3.5 h-3.5" aria-hidden="true" />
                      </button>

                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void onRemoveFolder(folder.id)}
                        aria-label={`Remove ${folder.display_name}`}
                        className="cf-focus p-1.5 rounded-lg border border-[var(--cf-border)] text-[var(--cf-text-muted)] hover:text-red-500"
                      >
                        <Trash2 className="w-3.5 h-3.5" aria-hidden="true" />
                      </button>
                    </div>
                  </div>

                  {showOpts && (
                    <div className="pt-2 border-t border-[var(--cf-border)] flex flex-wrap items-center gap-5 text-xs">
                      <label className="inline-flex items-center gap-2 cursor-pointer">
                        <input
                          type="checkbox"
                          checked={isAuto}
                          disabled={busy}
                          onChange={(e) => void onToggleAutoWatch(folder.id, e.target.checked)}
                        />
                        <span>Auto-organize new files in the background</span>
                      </label>
                      <label className="inline-flex items-center gap-2 cursor-pointer">
                        <input
                          type="checkbox"
                          checked={folder.include_subfolders}
                          disabled={busy}
                          onChange={(e) =>
                            void onToggleSubfolders(folder, e.target.checked)
                          }
                        />
                        <span>Include subfolders</span>
                      </label>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </section>
      )}

      {attentionItems.length > 0 && (
        <section className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5 space-y-3">
          <div>
            <h2 className="text-sm font-semibold">
              Needs Attention ({attentionItems.length})
            </h2>
            <p className="text-xs text-[var(--cf-text-muted)]">
              Files that were held by a rule or skipped safely.
            </p>
          </div>
          <div className="divide-y divide-[var(--cf-border)]">
            {attentionItems.slice(0, 30).map((item) => (
              <div key={item.id} className="py-2.5 flex items-center justify-between gap-3">
                <div className="min-w-0">
                  <div className="text-sm font-medium truncate">{item.fileName}</div>
                  <div className="text-xs text-[var(--cf-text-muted)] truncate">
                    {humanSkippedReason(item)}
                  </div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  {item.status === "not_sure" && (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void onApproveItem(item.id)}
                      className="cf-focus px-2.5 py-1 rounded-md text-xs font-medium border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                    >
                      Move anyway
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void onDismissItem(item.id)}
                    className="cf-focus px-2.5 py-1 rounded-md text-xs text-[var(--cf-text-muted)] hover:bg-[var(--cf-surface-muted)]"
                  >
                    Ignore
                  </button>
                </div>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
