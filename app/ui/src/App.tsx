import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { MotionConfig } from "motion/react";
import {
  AlertTriangle,
  FolderCheck,
  History,
  Keyboard,
  Minimize2,
  Monitor,
  Moon,
  Search,
  Sparkles,
  Sun,
  Undo2,
} from "lucide-react";
import { BRAND } from "./brand";
import { ShortcutsModal } from "./components/OnboardingCard";
import { OrganizeTab } from "./components/OrganizeTab";
import { RulesTab } from "./components/RulesTab";
import { SearchTab } from "./components/SearchTab";
import {
  parseError,
  type ActionableError,
  type AppStateDto,
  type DuplicateReport,
  type HybridSearchHit,
  type JournalOpRecord,
  type NavTab,
  type OrganizeNowReport,
  type SortProgress,
  type SortQueueItem,
  type ThemeMode,
  type UserRuleRecord,
  type WatchedFolder,
} from "./types";

function formatBatchTime(iso: string): string {
  try {
    return new Date(iso).toLocaleString();
  } catch {
    return iso;
  }
}

export default function App() {
  const [theme, setTheme] = useState<ThemeMode>("auto");
  const [tab, setTab] = useState<NavTab>("organize");
  const [state, setState] = useState<AppStateDto | null>(null);
  const [attentionItems, setAttentionItems] = useState<SortQueueItem[]>([]);
  const [rules, setRules] = useState<UserRuleRecord[]>([]);
  const [batchDetails, setBatchDetails] = useState<Record<string, JournalOpRecord[]>>({});
  const [lastReport, setLastReport] = useState<OrganizeNowReport | null>(null);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<SortProgress | null>(null);
  const [error, setError] = useState<ActionableError | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [showShortcuts, setShowShortcuts] = useState(false);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  useEffect(() => {
    const unlistenPromise = listen<SortProgress>("sort-progress", (evt) => {
      setProgress(evt.payload);
    });
    return () => {
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  const loadAll = useCallback(async () => {
    setError(null);
    try {
      const [appState, ns, locked, cloud, denied, userRules] = await Promise.all([
        invoke<AppStateDto>("get_app_state"),
        invoke<SortQueueItem[]>("list_queue_items", { status: "not_sure", limit: 100 }),
        invoke<SortQueueItem[]>("list_queue_items", { status: "parked_locked", limit: 100 }),
        invoke<SortQueueItem[]>("list_queue_items", { status: "skipped_cloud", limit: 100 }),
        invoke<SortQueueItem[]>("list_queue_items", { status: "access_denied", limit: 100 }),
        invoke<UserRuleRecord[]>("list_rules"),
      ]);
      setState(appState);
      setAttentionItems([...ns, ...locked, ...cloud, ...denied]);
      setRules(userRules);
    } catch (e) {
      setError(parseError(e));
    }
  }, []);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const organizeFolderById = async (folderId: number) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    setProgress(null);
    try {
      const rep = await invoke<OrganizeNowReport>("organize_folder_now", { folderId });
      setLastReport(rep);
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
      setProgress(null);
    }
  };

  const addAndOrganizePath = async (path: string) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    setProgress(null);
    try {
      const existing = state?.watchedFolders.find(
        (f) => f.path.toLowerCase() === path.toLowerCase(),
      );
      let folderId = existing?.id;
      if (!folderId) {
        const res = await invoke<{ folder: WatchedFolder }>("add_watched_folder", {
          path,
          mode: "auto",
          includeSubfolders: false,
          allowNetworkOrRemovable: false,
          hydrateCloudPlaceholders: false,
          destinationRoot: null,
        });
        folderId = res.folder.id;
      }
      const rep = await invoke<OrganizeNowReport>("organize_folder_now", { folderId });
      setLastReport(rep);
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
      setProgress(null);
    }
  };

  const handlePickAndOrganize = async () => {
    try {
      const picked = await invoke<string | null>("pick_folder");
      if (picked) {
        await addAndOrganizePath(picked);
      }
    } catch (e) {
      setError(parseError(e));
    }
  };

  const handleToggleAutoWatch = async (folderId: number, auto: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("update_folder_mode", { folderId, mode: auto ? "auto" : "suggest" });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleToggleSubfolders = async (folder: WatchedFolder, includeSubfolders: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("update_folder_options", {
        folderId: folder.id,
        includeSubfolders,
        allowNetworkOrRemovable: folder.allow_network_or_removable,
        hydrateCloudPlaceholders: folder.hydrate_cloud_placeholders,
        destinationRoot: folder.destination_root,
      });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveFolder = async (folderId: number) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("remove_watched_folder", { folderId });
      if (lastReport?.folderId === folderId) {
        setLastReport(null);
      }
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleOpenPath = async (path: string) => {
    setError(null);
    try {
      await invoke("open_path_in_explorer", { path });
    } catch (e) {
      setError(parseError(e));
    }
  };

  const handleUndo = async (batchId: string) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await invoke<{ reverted: number; skipped: Array<{ reason: string }> }>(
        "undo_batch",
        { batchId },
      );
      setNotice(`Restored ${res.reverted} file(s) back to their original locations.`);
      setLastReport(null);
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleApproveItem = async (queueId: string) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("resolve_not_sure_item", {
        queueId,
        editedName: null,
        editedDestDir: null,
        applyNow: true,
      });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleDismissItem = async (queueId: string) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("dismiss_queue_item", { queueId });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleAddRule = async (plainLanguage: string, name?: string) => {
    setBusy(true);
    setError(null);
    try {
      await invoke<UserRuleRecord>("compile_and_add_rule", { plainLanguage, name });
      setNotice("Rule saved.");
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleToggleRule = async (id: string, enabled: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await invoke<boolean>("toggle_rule", { id, enabled });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleDeleteRule = async (id: string) => {
    setBusy(true);
    setError(null);
    try {
      await invoke<boolean>("delete_rule", { id });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleHybridSearch = async (query: string): Promise<HybridSearchHit[]> => {
    setBusy(true);
    setError(null);
    try {
      return await invoke<HybridSearchHit[]>("hybrid_search", { query, limit: 25 });
    } catch (e) {
      setError(parseError(e));
      return [];
    } finally {
      setBusy(false);
    }
  };

  const handleFindDuplicates = async (): Promise<DuplicateReport | null> => {
    setBusy(true);
    setError(null);
    try {
      return await invoke<DuplicateReport>("find_duplicates", { threshold: 0.94 });
    } catch (e) {
      setError(parseError(e));
      return null;
    } finally {
      setBusy(false);
    }
  };

  const toggleBatchOps = async (batchId: string) => {
    if (batchDetails[batchId]) {
      setBatchDetails((prev) => {
        const next = { ...prev };
        delete next[batchId];
        return next;
      });
      return;
    }
    try {
      const ops = await invoke<JournalOpRecord[]>("get_batch_ops", { batchId });
      setBatchDetails((prev) => ({ ...prev, [batchId]: ops }));
    } catch (e) {
      setError(parseError(e));
    }
  };

  const handleDestroyToTray = async () => {
    try {
      await invoke("destroy_main_window");
    } catch (e) {
      setError(parseError(e));
    }
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const inInput =
        target?.tagName === "INPUT" ||
        target?.tagName === "TEXTAREA" ||
        target?.tagName === "SELECT" ||
        target?.isContentEditable;

      if (e.key === "Escape" && showShortcuts) {
        setShowShortcuts(false);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setTab("search");
        setTimeout(() => {
          document.getElementById("hybrid-search-input")?.focus();
        }, 30);
        return;
      }
      if (inInput) return;
      if (e.key === "?") {
        e.preventDefault();
        setShowShortcuts((v) => !v);
        return;
      }
      const tabOrder: NavTab[] = ["organize", "search", "rules", "history"];
      const idx = Number(e.key) - 1;
      if (idx >= 0 && idx < tabOrder.length) {
        setTab(tabOrder[idx]);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  const navItems: Array<{ id: NavTab; label: string; icon: typeof FolderCheck; badge?: number }> = [
    { id: "organize", label: "Organize", icon: FolderCheck, badge: state?.watchedFolders.length },
    { id: "search", label: "Search", icon: Search },
    { id: "rules", label: "Rules", icon: Sparkles, badge: rules.length },
    { id: "history", label: "History & Undo", icon: History, badge: state?.recentBatches.length },
  ];

  return (
    <MotionConfig reducedMotion="user">
      <a
        href="#main-content"
        className="sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-50 focus:px-3 focus:py-1.5 focus:rounded-md focus:bg-[var(--cf-accent)] focus:text-[var(--cf-accent-fg)] text-xs font-medium"
      >
        Skip to main content
      </a>
      <div className="min-h-screen flex flex-col md:flex-row select-none">
        <nav
          aria-label="Primary navigation"
          className="md:w-60 shrink-0 border-b md:border-b-0 md:border-r border-[var(--cf-border)] p-4 flex flex-col gap-3"
        >
          <div className="flex items-center gap-2.5 px-1">
            <div
              className="w-8 h-8 rounded-lg flex items-center justify-center shrink-0 font-semibold text-sm"
              style={{
                backgroundColor: "var(--cf-accent)",
                color: "var(--cf-accent-fg)",
              }}
              aria-hidden="true"
            >
              CF
            </div>
            <div className="min-w-0">
              <div className="font-semibold text-base truncate">{BRAND.appName}</div>
              <div className="text-xs text-[var(--cf-text-muted)] truncate">100% Offline</div>
            </div>
          </div>

          <div className="flex md:flex-col gap-1 overflow-x-auto" role="tablist">
            {navItems.map((item) => {
              const Icon = item.icon;
              const active = tab === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setTab(item.id)}
                  className={`cf-focus flex items-center justify-between gap-2 px-3 py-2 rounded-lg text-sm font-medium transition-colors text-left whitespace-nowrap ${
                    active
                      ? "bg-[var(--cf-surface)] border border-[var(--cf-border)] shadow-xs"
                      : "hover:bg-[var(--cf-surface-muted)] text-[var(--cf-text-muted)]"
                  }`}
                >
                  <span className="flex items-center gap-2.5">
                    <Icon className="w-4 h-4 shrink-0" aria-hidden="true" />
                    <span>{item.label}</span>
                  </span>
                  {typeof item.badge === "number" && item.badge > 0 && (
                    <span className="text-[11px] px-1.5 py-0.5 rounded-full bg-[var(--cf-surface-muted)] border border-[var(--cf-border)]">
                      {item.badge}
                    </span>
                  )}
                </button>
              );
            })}
          </div>

          <div className="mt-auto pt-3 border-t border-[var(--cf-border)] flex flex-col gap-2">
            <div className="flex items-center gap-1" role="group" aria-label="Color theme">
              {(
                [
                  { id: "auto", label: "System", Icon: Monitor },
                  { id: "light", label: "Light", Icon: Sun },
                  { id: "dark", label: "Dark", Icon: Moon },
                ] as const
              ).map(({ id, label, Icon }) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => setTheme(id)}
                  aria-pressed={theme === id}
                  className={`cf-focus flex-1 flex items-center justify-center gap-1 px-2 py-1.5 rounded-md text-xs border transition-colors ${
                    theme === id
                      ? "border-[var(--cf-accent)] bg-[var(--cf-surface)] font-medium"
                      : "border-transparent text-[var(--cf-text-muted)] hover:bg-[var(--cf-surface-muted)]"
                  }`}
                >
                  <Icon className="w-3.5 h-3.5" aria-hidden="true" />
                  <span>{label}</span>
                </button>
              ))}
            </div>
          </div>
        </nav>

        <main
          id="main-content"
          tabIndex={-1}
          className="flex-1 p-5 md:p-7 overflow-y-auto max-w-4xl outline-none"
        >
          <header className="flex flex-wrap items-center justify-between gap-3 mb-6">
            <div>
              <h1 className="text-xl font-semibold tracking-tight">
                {tab === "organize" && "Organize Your Folders"}
                {tab === "search" && "Search & Duplicates"}
                {tab === "rules" && "Custom Rules"}
                {tab === "history" && "History & Undo"}
              </h1>
              <p className="text-xs text-[var(--cf-text-muted)]">
                Private, on-device file organization with 1-click Undo.
              </p>
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => setShowShortcuts(true)}
                aria-label="Keyboard shortcuts"
                title="Keyboard shortcuts (?)"
                className="cf-focus inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-sm border border-[var(--cf-border)] bg-[var(--cf-surface)] hover:bg-[var(--cf-surface-muted)]"
              >
                <Keyboard className="w-3.5 h-3.5" aria-hidden="true" />
              </button>
              <button
                type="button"
                onClick={() => void handleDestroyToTray()}
                title="Minimize to system tray"
                className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium border border-[var(--cf-border)] bg-[var(--cf-surface)] hover:bg-[var(--cf-surface-muted)]"
              >
                <Minimize2 className="w-3.5 h-3.5" aria-hidden="true" />
                <span>Minimize to tray</span>
              </button>
            </div>
          </header>

          {progress && (
            <div className="mb-4 p-3 rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] text-xs space-y-1.5">
              <div className="flex justify-between">
                <span>Organizing {progress.currentFile}...</span>
                <span>
                  {progress.processed} / {progress.total}
                </span>
              </div>
              <div className="w-full h-1.5 rounded-full bg-[var(--cf-surface-muted)] overflow-hidden">
                <div
                  className="h-full transition-all"
                  style={{
                    width: `${progress.total > 0 ? Math.round((progress.processed / progress.total) * 100) : 0}%`,
                    backgroundColor: "var(--cf-accent)",
                  }}
                />
              </div>
            </div>
          )}

          {notice && (
            <div
              role="status"
              aria-live="polite"
              className="mb-4 p-3 rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] text-xs"
            >
              {notice}
            </div>
          )}

          {error && (
            <section
              role="alert"
              className="mb-5 p-4 rounded-xl border"
              style={{
                backgroundColor: "var(--cf-danger-bg)",
                borderColor: "var(--cf-danger-border)",
                color: "var(--cf-danger-text)",
              }}
            >
              <div className="flex items-start gap-2.5">
                <AlertTriangle className="w-5 h-5 shrink-0 mt-0.5" aria-hidden="true" />
                <div className="text-sm space-y-1">
                  <div className="font-semibold">{error.what}</div>
                  <div className="text-xs opacity-90">{error.why}</div>
                  <div className="text-xs">
                    <strong>How to fix:</strong> {error.fix}
                  </div>
                </div>
              </div>
            </section>
          )}

          {tab === "organize" && state && (
            <OrganizeTab
              knownFolders={state.knownFolders}
              watchedFolders={state.watchedFolders}
              attentionItems={attentionItems}
              lastReport={lastReport}
              busy={busy}
              onPickAndOrganize={handlePickAndOrganize}
              onQuickOrganizeKnown={addAndOrganizePath}
              onOrganizeFolder={organizeFolderById}
              onToggleAutoWatch={handleToggleAutoWatch}
              onToggleSubfolders={handleToggleSubfolders}
              onRemoveFolder={handleRemoveFolder}
              onOpenPath={handleOpenPath}
              onUndoBatch={handleUndo}
              onApproveItem={handleApproveItem}
              onDismissItem={handleDismissItem}
            />
          )}

          {tab === "search" && (
            <SearchTab
              busy={busy}
              onSearch={handleHybridSearch}
              onFindDuplicates={handleFindDuplicates}
              onOpenPath={handleOpenPath}
            />
          )}

          {tab === "rules" && (
            <RulesTab
              rules={rules}
              busy={busy}
              onAddRule={handleAddRule}
              onToggleRule={handleToggleRule}
              onDeleteRule={handleDeleteRule}
            />
          )}

          {tab === "history" && (
            <section className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5">
              {!state || state.recentBatches.length === 0 ? (
                <div className="py-8 text-center space-y-2">
                  <History className="w-8 h-8 mx-auto text-[var(--cf-text-muted)]" aria-hidden="true" />
                  <h2 className="text-base font-semibold">No history yet</h2>
                  <p className="text-xs text-[var(--cf-text-muted)] max-w-md mx-auto">
                    Every time ClearFolio organizes files, it records them here so you can undo any
                    batch with one click.
                  </p>
                </div>
              ) : (
                <ul className="divide-y divide-[var(--cf-border)]">
                  {state.recentBatches.map((batch) => {
                    const ops = batchDetails[batch.id];
                    return (
                      <li key={batch.id} className="py-3 space-y-2">
                        <div className="flex flex-wrap items-center justify-between gap-3">
                          <div className="min-w-0">
                            <div className="text-sm font-medium">
                              Organized {batch.op_count} file{batch.op_count === 1 ? "" : "s"}
                              {batch.status === "Reverted" && " (Undone)"}
                            </div>
                            <div className="text-xs text-[var(--cf-text-muted)]">
                              {formatBatchTime(batch.created_at)}
                            </div>
                          </div>
                          <div className="flex items-center gap-2">
                            <button
                              type="button"
                              onClick={() => void toggleBatchOps(batch.id)}
                              className="cf-focus px-2.5 py-1 rounded-md text-xs border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                            >
                              {ops ? "Hide files" : "See files"}
                            </button>
                            {batch.status === "Completed" && (
                              <button
                                type="button"
                                disabled={busy}
                                onClick={() => void handleUndo(batch.id)}
                                className="cf-focus inline-flex items-center gap-1 px-3 py-1 rounded-md text-xs font-medium border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                              >
                                <Undo2 className="w-3 h-3" aria-hidden="true" />
                                Undo
                              </button>
                            )}
                          </div>
                        </div>
                        {ops && (
                          <ul className="p-3 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] space-y-1 text-xs">
                            {ops.map((op) => (
                              <li key={op.id} className="break-all">
                                {op.source_path} → {op.dest_path}
                              </li>
                            ))}
                          </ul>
                        )}
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>
          )}
        </main>
      </div>
      <ShortcutsModal open={showShortcuts} onClose={() => setShowShortcuts(false)} />
    </MotionConfig>
  );
}
