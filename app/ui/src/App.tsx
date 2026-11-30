import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { MotionConfig, motion } from "motion/react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Database,
  FolderCheck,
  FolderCog,
  HelpCircle,
  History,
  Inbox,
  Keyboard,
  Minimize2,
  Monitor,
  Moon,
  RefreshCw,
  Search,
  ShieldAlert,
  Sparkles,
  Sun,
} from "lucide-react";
import { BRAND } from "./brand";
import { FolderSetupTab } from "./components/FolderSetupTab";
import { OnboardingCard, ShortcutsModal } from "./components/OnboardingCard";
import { BlockedTab, NotSureTab, ReviewTab } from "./components/QueueTabs";
import { RulesTab } from "./components/RulesTab";
import { SearchTab } from "./components/SearchTab";
import {
  parseError,
  type ActionableError,
  type AppStateDto,
  type ApplyReport,
  type CompiledRuleDraft,
  type DuplicateReport,
  type FolderMode,
  type HybridSearchHit,
  type IntelligenceStatus,
  type JournalOpRecord,
  type NavTab,
  type SanitisePreviewDto,
  type SortProgress,
  type SortQueueItem,
  type ThemeMode,
  type UserRuleRecord,
  type WorkerReply,
} from "./types";

export default function App() {
  const [theme, setTheme] = useState<ThemeMode>("auto");
  const [tab, setTab] = useState<NavTab>("folders");
  const [state, setState] = useState<AppStateDto | null>(null);
  const [reviewItems, setReviewItems] = useState<SortQueueItem[]>([]);
  const [notSureItems, setNotSureItems] = useState<SortQueueItem[]>([]);
  const [blockedItems, setBlockedItems] = useState<SortQueueItem[]>([]);
  const [rules, setRules] = useState<UserRuleRecord[]>([]);
  const [intelligence, setIntelligence] = useState<IntelligenceStatus | null>(null);
  const [batchDetails, setBatchDetails] = useState<Record<string, JournalOpRecord[]>>({});
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<SortProgress | null>(null);
  const [pendingLargeConfirm, setPendingLargeConfirm] = useState<string[] | null>(null);
  const [lastApplyReport, setLastApplyReport] = useState<ApplyReport | null>(null);
  const [error, setError] = useState<ActionableError | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [rawFilename, setRawFilename] = useState("CON:Acme/Receipt*2026?.pdf");
  const [sanitiseOut, setSanitiseOut] = useState<SanitisePreviewDto | null>(null);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [onboardingDismissed, setOnboardingDismissed] = useState<boolean>(() => {
    try {
      return localStorage.getItem("clearfolio.onboardingDismissed") === "1";
    } catch {
      return false;
    }
  });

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
    setLoading(true);
    setError(null);
    try {
      const [appState, rev, ns, cloud, locked, denied, neverTouch, userRules, intel] =
        await Promise.all([
          invoke<AppStateDto>("get_app_state"),
          invoke<SortQueueItem[]>("list_queue_items", { status: "pending_review", limit: 300 }),
          invoke<SortQueueItem[]>("list_queue_items", { status: "not_sure", limit: 300 }),
          invoke<SortQueueItem[]>("list_queue_items", { status: "skipped_cloud", limit: 200 }),
          invoke<SortQueueItem[]>("list_queue_items", { status: "parked_locked", limit: 200 }),
          invoke<SortQueueItem[]>("list_queue_items", { status: "access_denied", limit: 200 }),
          invoke<SortQueueItem[]>("list_queue_items", { status: "skipped_never_touch", limit: 200 }),
          invoke<UserRuleRecord[]>("list_rules"),
          invoke<IntelligenceStatus>("get_intelligence_status"),
        ]);
      setState(appState);
      setReviewItems(rev);
      setNotSureItems(ns);
      setBlockedItems([...denied, ...locked, ...cloud, ...neverTouch]);
      setRules(userRules);
      setIntelligence(intel);
      if (appState.watchedFolders.length > 0 && tab === "folders" && rev.length > 0) {
        setTab("review");
      }
    } catch (e) {
      setError(parseError(e));
    } finally {
      setLoading(false);
    }
  }, [tab]);

  useEffect(() => {
    void loadAll();
    // Load initial state once on mount
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const runSanitise = async (value: string) => {
    setRawFilename(value);
    try {
      const res = await invoke<SanitisePreviewDto>("sanitise_preview", { input: value });
      setSanitiseOut(res);
    } catch (e) {
      setError(parseError(e));
    }
  };

  useEffect(() => {
    void runSanitise(rawFilename);
    // Initial preview on mount
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const pickFolder = async () => {
    try {
      return await invoke<string | null>("pick_folder");
    } catch (e) {
      setError(parseError(e));
      return null;
    }
  };

  const handleAddFolder = async (opts: {
    path: string;
    mode: FolderMode;
    includeSubfolders: boolean;
    allowNetworkOrRemovable: boolean;
    hydrateCloudPlaceholders: boolean;
    destinationRoot: string | null;
  }) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await invoke<{ scan: { newlyQueuedReview: number; notSure: number } }>(
        "add_watched_folder",
        opts,
      );
      setNotice(
        `Added '${opts.path}' (dry run: ${res.scan.newlyQueuedReview} review, ${res.scan.notSure} not sure).`,
      );
      await loadAll();
      if (res.scan.newlyQueuedReview > 0) {
        setTab("review");
      }
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleUpdateMode = async (folderId: number, mode: FolderMode) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("update_folder_mode", { folderId, mode });
      setNotice(`Folder mode updated to ${mode.toUpperCase()}.`);
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleUpdateOptions = async (
    folderId: number,
    opts: {
      includeSubfolders: boolean;
      allowNetworkOrRemovable: boolean;
      hydrateCloudPlaceholders: boolean;
      destinationRoot: string | null;
    },
  ) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("update_folder_options", { folderId, ...opts });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleScanFolder = async (folderId: number) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const scan = await invoke<{ newlyQueuedReview: number; notSure: number; autoApplied: number }>(
        "scan_watched_folder",
        { folderId },
      );
      setNotice(
        `Scan finished: ${scan.newlyQueuedReview} review, ${scan.notSure} not-sure, ${scan.autoApplied} auto-applied.`,
      );
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleScanAll = async () => {
    setBusy(true);
    setError(null);
    try {
      await invoke("scan_all_folders");
      setNotice("Completed scan across all active watched folders.");
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleConfirmFirstRun = async (folderId: number) => {
    setBusy(true);
    try {
      await invoke("confirm_folder_first_run", { folderId });
      setNotice("First-run dry preview confirmed.");
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveFolder = async (folderId: number) => {
    setBusy(true);
    try {
      await invoke("remove_watched_folder", { folderId });
      setNotice("Removed watched folder (your existing files are untouched).");
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleEditQueueItem = async (
    queueId: string,
    editedName: string | null,
    editedDestDir: string | null,
  ) => {
    setError(null);
    try {
      await invoke("edit_queue_item", { queueId, editedName, editedDestDir });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    }
  };

  const handleApplyItems = async (queueIds: string[], confirmLargeBatch: boolean) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    setProgress({ processed: 0, total: queueIds.length, currentFile: "Preparing…", stage: "starting" });
    try {
      const rep = await invoke<ApplyReport>("apply_queue_items", {
        queueIds,
        confirmLargeBatch,
      });
      setLastApplyReport(rep);
      if (rep.needsLargeBatchConfirmation) {
        setPendingLargeConfirm(queueIds);
      } else {
        setPendingLargeConfirm(null);
        setNotice(
          rep.cancelled
            ? "Sorting cancelled cleanly before mutating remaining files."
            : `Sorted ${rep.appliedCount} file(s) safely with Undo journal.`,
        );
      }
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
      setProgress(null);
    }
  };

  const handleCancelApply = async () => {
    await invoke("cancel_sorting");
  };

  const handleResolveNotSure = async (
    queueId: string,
    editedName: string | null,
    editedDestDir: string | null,
    applyNow: boolean,
  ) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("resolve_not_sure_item", { queueId, editedName, editedDestDir, applyNow });
      setNotice(applyNow ? "Item resolved and moved safely." : "Moved item to Review queue.");
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleDismissQueueItem = async (queueId: string) => {
    setBusy(true);
    try {
      await invoke("dismiss_queue_item", { queueId });
      await loadAll();
    } catch (e) {
      setError(parseError(e));
    } finally {
      setBusy(false);
    }
  };

  const handleUndo = async (batchId: string) => {
    setBusy(true);
    setNotice(null);
    setError(null);
    try {
      const res = await invoke<{ reverted: number; skipped: Array<{ reason: string }> }>(
        "undo_batch",
        { batchId },
      );
      setNotice(`Reverted ${res.reverted} operation(s); skipped ${res.skipped.length}.`);
      await loadAll();
    } catch (e) {
      setError(parseError(e));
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

  const handlePreviewRule = async (plainLanguage: string): Promise<CompiledRuleDraft | null> => {
    setError(null);
    try {
      return await invoke<CompiledRuleDraft>("preview_compile_rule", { plainLanguage });
    } catch (e) {
      setError(parseError(e));
      return null;
    }
  };

  const handleAddRule = async (plainLanguage: string, name?: string) => {
    setBusy(true);
    setError(null);
    try {
      await invoke<UserRuleRecord>("compile_and_add_rule", { plainLanguage, name });
      setNotice("Saved plain-language rule.");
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

  const handlePingWorker = async (): Promise<WorkerReply | null> => {
    setBusy(true);
    setError(null);
    try {
      return await invoke<WorkerReply>("ping_worker");
    } catch (e) {
      setError(parseError(e));
      return null;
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

  const handleReindexEmbeddings = async (): Promise<number | null> => {
    setBusy(true);
    setError(null);
    try {
      const updated = await invoke<number>("reindex_embeddings");
      setNotice(`Indexed embeddings for ${updated} file(s).`);
      await loadAll();
      return updated;
    } catch (e) {
      setError(parseError(e));
      return null;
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

  const handleDismissOnboarding = () => {
    setOnboardingDismissed(true);
    try {
      localStorage.setItem("clearfolio.onboardingDismissed", "1");
    } catch {
      // ignore storage errors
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
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r") {
        e.preventDefault();
        void handleScanAll();
        return;
      }
      if (inInput) return;
      if (e.key === "?") {
        e.preventDefault();
        setShowShortcuts((v) => !v);
        return;
      }
      const tabOrder: NavTab[] = [
        "review",
        "not_sure",
        "folders",
        "rules",
        "search",
        "blocked",
        "history",
        "overview",
      ];
      const idx = Number(e.key) - 1;
      if (idx >= 0 && idx < tabOrder.length) {
        setTab(tabOrder[idx]);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  const blockedCount = blockedItems.length;
  const navItems: Array<{ id: NavTab; label: string; icon: typeof Activity; badge?: number }> = [
    { id: "review", label: "Review Queue", icon: Inbox, badge: reviewItems.length },
    { id: "not_sure", label: "Not Sure Inbox", icon: HelpCircle, badge: notSureItems.length },
    { id: "folders", label: "Folders & Setup", icon: FolderCog, badge: state?.watchedFolders.length },
    { id: "rules", label: "Rules & AI", icon: Sparkles, badge: rules.length },
    { id: "search", label: "Search & Duplicates", icon: Search },
    { id: "blocked", label: "Skipped & Locked", icon: ShieldAlert, badge: blockedCount },
    { id: "history", label: "History & Undo", icon: History },
    { id: "overview", label: "Engine & Safety", icon: Activity },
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
          className="md:w-64 shrink-0 border-b md:border-b-0 md:border-r border-[var(--cf-border)] p-4 flex flex-col gap-3"
        >
          <div className="flex items-center justify-between gap-2 px-1">
            <div className="flex items-center gap-2.5 min-w-0">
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
                <div className="text-xs text-[var(--cf-text-muted)] truncate">
                  On-device · Offline
                </div>
              </div>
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
            <div className="flex items-center justify-between gap-2 text-xs px-1">
              <span className="text-[var(--cf-text-muted)]">Active tier</span>
              <span className="px-2 py-0.5 rounded-full font-medium border border-[var(--cf-border)] bg-[var(--cf-surface)]">
                {state?.tier ?? "Lite"} · Rules + OCR
              </span>
            </div>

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

        <main id="main-content" tabIndex={-1} className="flex-1 p-5 md:p-7 overflow-y-auto max-w-5xl outline-none">
          <header className="flex flex-wrap items-center justify-between gap-3 mb-6">
            <div>
              <h1 className="text-xl font-semibold tracking-tight">
                {tab === "review" && "Review & Approve Proposed Changes"}
                {tab === "not_sure" && "Not-Sure Inbox"}
                {tab === "folders" && "Watched Folders & Cloud Rules"}
                {tab === "rules" && "Plain-Language Rules & Local AI"}
                {tab === "search" && "Hybrid Search & Duplicate Inspector"}
                {tab === "blocked" && "Skipped, Cloud & Locked Files"}
                {tab === "history" && "Journal History & Undo"}
                {tab === "overview" && "Local Engine & Filename Safety"}
              </h1>
              <p className="text-sm text-[var(--cf-text-muted)]">{BRAND.tagline}</p>
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => setShowShortcuts(true)}
                aria-label="Keyboard shortcuts (?)"
                title="Keyboard shortcuts (?)"
                className="cf-focus inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-sm border border-[var(--cf-border)] bg-[var(--cf-surface)] hover:bg-[var(--cf-surface-muted)]"
              >
                <Keyboard className="w-3.5 h-3.5" aria-hidden="true" />
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleScanAll()}
                className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-sm border border-[var(--cf-border)] bg-[var(--cf-surface)] hover:bg-[var(--cf-surface-muted)]"
              >
                <RefreshCw className={`w-3.5 h-3.5 ${busy || loading ? "animate-spin" : ""}`} aria-hidden="true" />
                <span>Scan All</span>
              </button>
              <button
                type="button"
                onClick={() => void handleDestroyToTray()}
                title="Close window and keep engine in system tray (releases WebView2 memory)"
                className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-sm font-medium"
                style={{
                  backgroundColor: "var(--cf-accent)",
                  color: "var(--cf-accent-fg)",
                }}
              >
                <Minimize2 className="w-3.5 h-3.5" aria-hidden="true" />
                <span>Close to tray</span>
              </button>
            </div>
          </header>

          {state && state.watchedFolders.length === 0 && !onboardingDismissed && (
            <div className="mb-5">
              <OnboardingCard
                knownFolders={state.knownFolders}
                busy={busy}
                onQuickAdd={async (path, mode) => {
                  await handleAddFolder({
                    path,
                    mode,
                    includeSubfolders: false,
                    allowNetworkOrRemovable: false,
                    hydrateCloudPlaceholders: false,
                    destinationRoot: null,
                  });
                }}
                onDismiss={handleDismissOnboarding}
              />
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
                  <div className="font-semibold">
                    {error.what}{" "}
                    <span className="font-mono-path text-xs opacity-80">({error.code})</span>
                  </div>
                  <div>
                    <strong>Why:</strong> {error.why}
                  </div>
                  <div>
                    <strong>Fix:</strong> {error.fix}
                  </div>
                </div>
              </div>
            </section>
          )}

          {notice && (
            <div
              role="status"
              aria-live="polite"
              className="mb-5 p-3 rounded-xl cf-card flex items-center gap-2 text-sm"
            >
              <CheckCircle2 className="w-4 h-4 text-[var(--cf-accent)] shrink-0" aria-hidden="true" />
              <span>{notice}</span>
            </div>
          )}

          <motion.div
            key={tab}
            initial={{ opacity: 0, y: 6 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ type: "spring", stiffness: 360, damping: 32 }}
            className="space-y-4"
          >
            {tab === "review" && (
              <ReviewTab
                items={reviewItems}
                busy={busy}
                progress={progress}
                pendingLargeConfirm={pendingLargeConfirm}
                lastApplyReport={lastApplyReport}
                onEditItem={handleEditQueueItem}
                onApplyItems={handleApplyItems}
                onCancelApply={handleCancelApply}
                onDismissItem={handleDismissQueueItem}
                onPickFolder={pickFolder}
              />
            )}

            {tab === "not_sure" && (
              <NotSureTab
                items={notSureItems}
                busy={busy}
                onResolve={handleResolveNotSure}
                onDismiss={handleDismissQueueItem}
                onPickFolder={pickFolder}
              />
            )}

            {tab === "folders" && state && (
              <FolderSetupTab
                knownFolders={state.knownFolders}
                watchedFolders={state.watchedFolders}
                busy={busy}
                onPickFolder={pickFolder}
                onAddFolder={handleAddFolder}
                onUpdateMode={handleUpdateMode}
                onUpdateOptions={handleUpdateOptions}
                onScanFolder={handleScanFolder}
                onConfirmFirstRun={handleConfirmFirstRun}
                onRemoveFolder={handleRemoveFolder}
              />
            )}

            {tab === "rules" && (
              <RulesTab
                rules={rules}
                intelligence={intelligence}
                busy={busy}
                onPreviewRule={handlePreviewRule}
                onAddRule={handleAddRule}
                onToggleRule={handleToggleRule}
                onDeleteRule={handleDeleteRule}
                onPingWorker={handlePingWorker}
              />
            )}

            {tab === "search" && (
              <SearchTab
                busy={busy}
                onSearch={handleHybridSearch}
                onReindex={handleReindexEmbeddings}
                onFindDuplicates={handleFindDuplicates}
              />
            )}

            {tab === "blocked" && (
              <BlockedTab items={blockedItems} onRetryScan={handleScanAll} busy={busy} />
            )}

            {tab === "history" && (
              <section className="cf-card p-5">
                {!state || state.recentBatches.length === 0 ? (
                  <div className="py-8 text-center space-y-2">
                    <History className="w-8 h-8 mx-auto text-[var(--cf-text-muted)]" aria-hidden="true" />
                    <h2 className="text-base font-semibold">No sorted batches yet</h2>
                    <p className="text-sm text-[var(--cf-text-muted)] max-w-md mx-auto">
                      Every rename and move is written to the SQLite intent journal before touching a
                      file, so you can inspect and undo any batch here.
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
                                {batch.mode} · {batch.op_count} operation(s) ·{" "}
                                <span className="font-mono-path text-xs">{batch.status}</span>
                              </div>
                              <div className="text-xs text-[var(--cf-text-muted)] font-mono-path truncate">
                                {batch.id} · {batch.created_at}
                              </div>
                            </div>
                            <div className="flex items-center gap-2">
                              <button
                                type="button"
                                onClick={() => void toggleBatchOps(batch.id)}
                                className="cf-focus px-2.5 py-1 rounded-md text-xs border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                              >
                                {ops ? "Hide files" : "File map"}
                              </button>
                              {batch.status === "Completed" && (
                                <button
                                  type="button"
                                  disabled={busy}
                                  onClick={() => void handleUndo(batch.id)}
                                  className="cf-focus px-3 py-1 rounded-md text-xs font-medium border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                                >
                                  Undo batch
                                </button>
                              )}
                            </div>
                          </div>
                          {ops && (
                            <ul className="p-3 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] space-y-1 text-xs font-mono-path">
                              {ops.map((op) => (
                                <li key={op.id} className="break-all">
                                  [{op.status}] {op.source_path} → {op.dest_path}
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

            {tab === "overview" && state && (
              <div className="space-y-4">
                <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
                  <div className="cf-card p-4">
                    <div className="flex items-center gap-2 text-xs text-[var(--cf-text-muted)] mb-1">
                      <Database className="w-3.5 h-3.5" aria-hidden="true" />
                      <span>SQLite Schema & WAL</span>
                    </div>
                    <div className="text-lg font-semibold">v{state.stats.schema_version}</div>
                    <div className="text-xs text-[var(--cf-text-muted)] mt-1">
                      {state.stats.file_count} files · {state.stats.embedding_count} embeddings
                    </div>
                  </div>
                  <div className="cf-card p-4">
                    <div className="flex items-center gap-2 text-xs text-[var(--cf-text-muted)] mb-1">
                      <FolderCheck className="w-3.5 h-3.5" aria-hidden="true" />
                      <span>Journal Integrity</span>
                    </div>
                    <div className="text-lg font-semibold">
                      {state.stats.unfinished_ops === 0 ? "Clean" : `${state.stats.unfinished_ops} pending`}
                    </div>
                    <div className="text-xs text-[var(--cf-text-muted)] mt-1">
                      {state.stats.batch_count} batches · {state.stats.journal_op_count} ops
                    </div>
                  </div>
                  <div className="cf-card p-4">
                    <div className="flex items-center gap-2 text-xs text-[var(--cf-text-muted)] mb-1">
                      <Activity className="w-3.5 h-3.5" aria-hidden="true" />
                      <span>Process Tree Working Set</span>
                    </div>
                    <div className="text-lg font-semibold">{state.workingSetMb.toFixed(1)} MB</div>
                    <div className="text-xs text-[var(--cf-text-muted)] mt-1">
                      Drops ≤ 80 MB when closed to tray
                    </div>
                  </div>
                </div>

                <section className="cf-card p-4 space-y-2">
                  <h2 className="text-sm font-semibold">Local Index Location</h2>
                  <p className="font-mono-path text-xs break-all text-[var(--cf-text-muted)]">
                    {state.dbPath}
                  </p>
                  <p className="text-xs text-[var(--cf-text-muted)]">
                    Zero outbound network calls from <code className="font-mono-path">engine</code> or{" "}
                    <code className="font-mono-path">worker</code>. Startup crash reconciliation
                    anomalies: <strong>{state.reconcile.anomalies.length}</strong>.
                  </p>
                </section>

                <section className="cf-card p-5 space-y-3">
                  <label htmlFor="raw-name-input" className="block text-sm font-medium">
                    Test candidate filename against Windows / NTFS rules
                  </label>
                  <input
                    id="raw-name-input"
                    type="text"
                    value={rawFilename}
                    onChange={(e) => void runSanitise(e.target.value)}
                    className="cf-focus w-full px-3 py-2 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] font-mono-path text-sm"
                  />
                  {sanitiseOut && (
                    <div className="p-3 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] space-y-1">
                      <div className="font-mono-path text-sm font-semibold break-all">
                        {sanitiseOut.sanitised}
                      </div>
                      <div className="text-xs text-[var(--cf-text-muted)]">
                        {sanitiseOut.utf16Units} / 255 UTF-16 units · NFC normalised
                      </div>
                    </div>
                  )}
                </section>
              </div>
            )}
          </motion.div>
        </main>
      </div>
      <ShortcutsModal open={showShortcuts} onClose={() => setShowShortcuts(false)} />
    </MotionConfig>
  );
}
