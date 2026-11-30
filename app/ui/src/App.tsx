import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { motion } from "motion/react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Database,
  FolderCheck,
  History,
  Minimize2,
  Moon,
  RefreshCw,
  ShieldCheck,
  Sun,
  Monitor,
} from "lucide-react";
import { BRAND } from "./brand";

type ThemeMode = "auto" | "light" | "dark";
type NavTab = "overview" | "history" | "safety";

interface IndexStats {
  file_count: number;
  fts_count: number;
  embedding_count: number;
  batch_count: number;
  journal_op_count: number;
  unfinished_ops: number;
  schema_version: number;
}

interface BatchSummary {
  id: string;
  mode: string;
  status: string;
  created_at: string;
  completed_at: string | null;
  note: string | null;
  op_count: number;
}

interface ReconcileReport {
  promoted_completed: number;
  cancelled_cleanly: number;
  completed_undos: number;
  reset_for_undo: number;
  anomalies: string[];
}

interface AppStateDto {
  appName: string;
  cliName: string;
  tagline: string;
  tier: "Full" | "Lite";
  dbPath: string;
  stats: IndexStats;
  recentBatches: BatchSummary[];
  reconcile: ReconcileReport;
  workingSetMb: number;
}

interface SanitisePreviewDto {
  input: string;
  sanitised: string;
  utf16Units: number;
}

interface ActionableError {
  code: string;
  what: string;
  why: string;
  fix: string;
}

function parseError(err: unknown): ActionableError {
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

export default function App() {
  const [theme, setTheme] = useState<ThemeMode>("auto");
  const [tab, setTab] = useState<NavTab>("overview");
  const [state, setState] = useState<AppStateDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ActionableError | null>(null);
  const [rawFilename, setRawFilename] = useState("CON:Acme/Receipt*2026?.pdf");
  const [sanitiseOut, setSanitiseOut] = useState<SanitisePreviewDto | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  const loadState = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await invoke<AppStateDto>("get_app_state");
      setState(data);
    } catch (e) {
      setError(parseError(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadState();
  }, [loadState]);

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
    // Run initial preview once on mount
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleUndo = async (batchId: string) => {
    setNotice(null);
    setError(null);
    try {
      const res = await invoke<{ reverted: number; skipped: Array<{ reason: string }> }>(
        "undo_batch",
        { batchId },
      );
      setNotice(
        `Reverted ${res.reverted} operation(s); skipped ${res.skipped.length}.`,
      );
      await loadState();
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

  const navItems: Array<{ id: NavTab; label: string; icon: typeof Activity }> = [
    { id: "overview", label: "Engine", icon: Activity },
    { id: "history", label: "History & Undo", icon: History },
    { id: "safety", label: "Name Safety", icon: ShieldCheck },
  ];

  return (
    <div className="min-h-screen flex flex-col md:flex-row select-none">
      <nav
        aria-label="Primary navigation"
        className="md:w-60 shrink-0 border-b md:border-b-0 md:border-r border-[var(--cf-border)] p-4 flex flex-col gap-3"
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
                className={`cf-focus flex items-center gap-2.5 px-3 py-2 rounded-lg text-sm font-medium transition-colors text-left whitespace-nowrap ${
                  active
                    ? "bg-[var(--cf-surface)] border border-[var(--cf-border)] shadow-xs"
                    : "hover:bg-[var(--cf-surface-muted)] text-[var(--cf-text-muted)]"
                }`}
              >
                <Icon className="w-4 h-4 shrink-0" aria-hidden="true" />
                <span>{item.label}</span>
              </button>
            );
          })}
        </div>

        <div className="mt-auto pt-3 border-t border-[var(--cf-border)] flex flex-col gap-2">
          <div className="flex items-center justify-between gap-2 text-xs px-1">
            <span className="text-[var(--cf-text-muted)]">Active tier</span>
            <span
              className="px-2 py-0.5 rounded-full font-medium border border-[var(--cf-border)] bg-[var(--cf-surface)]"
              aria-label={`Active tier ${state?.tier ?? "Lite"}`}
            >
              {state?.tier ?? "Lite"} · M0 Core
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

      <main className="flex-1 p-5 md:p-7 overflow-y-auto max-w-4xl">
        <header className="flex flex-wrap items-center justify-between gap-3 mb-6">
          <div>
            <h1 className="text-xl font-semibold tracking-tight">
              {tab === "overview" && "Local Engine & Storage"}
              {tab === "history" && "Journal History & Undo"}
              {tab === "safety" && "NTFS Filename Sanitiser"}
            </h1>
            <p className="text-sm text-[var(--cf-text-muted)]">{BRAND.tagline}</p>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => void loadState()}
              className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-sm border border-[var(--cf-border)] bg-[var(--cf-surface)] hover:bg-[var(--cf-surface-muted)]"
            >
              <RefreshCw className={`w-3.5 h-3.5 ${loading ? "animate-spin" : ""}`} aria-hidden="true" />
              <span>Refresh</span>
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
                  {error.what} <span className="font-mono-path text-xs opacity-80">({error.code})</span>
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

        {loading && !state ? (
          <div className="cf-card p-6 text-sm text-[var(--cf-text-muted)]" aria-busy="true">
            Connecting to local SQLite WAL journal…
          </div>
        ) : (
          <motion.div
            key={tab}
            initial={{ opacity: 0, y: 6 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ type: "spring", stiffness: 360, damping: 32 }}
            className="space-y-4"
          >
            {tab === "overview" && state && (
              <>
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
                    <code className="font-mono-path">worker</code>. Startup crash reconciliation anomalies:{" "}
                    <strong>{state.reconcile.anomalies.length}</strong>.
                  </p>
                </section>
              </>
            )}

            {tab === "history" && (
              <section className="cf-card p-5">
                {!state || state.recentBatches.length === 0 ? (
                  <div className="py-8 text-center space-y-2">
                    <History className="w-8 h-8 mx-auto text-[var(--cf-text-muted)]" aria-hidden="true" />
                    <h2 className="text-base font-semibold">No sorted batches yet</h2>
                    <p className="text-sm text-[var(--cf-text-muted)] max-w-md mx-auto">
                      Every rename and move is written to the SQLite intent journal before touching a file,
                      so you can inspect and undo any batch here.
                    </p>
                  </div>
                ) : (
                  <ul className="divide-y divide-[var(--cf-border)]">
                    {state.recentBatches.map((batch) => (
                      <li key={batch.id} className="py-3 flex flex-wrap items-center justify-between gap-3">
                        <div className="min-w-0">
                          <div className="text-sm font-medium">
                            {batch.mode} · {batch.op_count} operation(s) ·{" "}
                            <span className="font-mono-path text-xs">{batch.status}</span>
                          </div>
                          <div className="text-xs text-[var(--cf-text-muted)] font-mono-path truncate">
                            {batch.id} · {batch.created_at}
                          </div>
                        </div>
                        {batch.status === "Completed" && (
                          <button
                            type="button"
                            onClick={() => void handleUndo(batch.id)}
                            className="cf-focus px-3 py-1 rounded-md text-xs font-medium border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                          >
                            Undo batch
                          </button>
                        )}
                      </li>
                    ))}
                  </ul>
                )}
              </section>
            )}

            {tab === "safety" && (
              <section className="cf-card p-5 space-y-4">
                <div>
                  <label htmlFor="raw-name-input" className="block text-sm font-medium mb-1.5">
                    Test candidate filename against Windows / NTFS rules
                  </label>
                  <input
                    id="raw-name-input"
                    type="text"
                    value={rawFilename}
                    onChange={(e) => void runSanitise(e.target.value)}
                    className="cf-focus w-full px-3 py-2 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] font-mono-path text-sm"
                    placeholder="Enter an unsafe filename (e.g. CON.pdf or trailing dots...)"
                  />
                </div>
                {sanitiseOut && (
                  <div className="p-3.5 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] space-y-1">
                    <div className="text-xs text-[var(--cf-text-muted)]">Sanitised NTFS component</div>
                    <div className="font-mono-path text-sm font-semibold break-all">
                      {sanitiseOut.sanitised}
                    </div>
                    <div className="text-xs text-[var(--cf-text-muted)]">
                      Length: {sanitiseOut.utf16Units} / 255 UTF-16 units · NFC normalised
                    </div>
                  </div>
                )}
              </section>
            )}
          </motion.div>
        )}
      </main>
    </div>
  );
}
