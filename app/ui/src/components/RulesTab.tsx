import { useState } from "react";
import { Cpu, Plus, Sparkles, Trash2, Zap } from "lucide-react";
import type {
  CompiledRuleDraft,
  IntelligenceStatus,
  UserRuleRecord,
  WorkerReply,
} from "../types";

interface RulesTabProps {
  rules: UserRuleRecord[];
  intelligence: IntelligenceStatus | null;
  busy: boolean;
  onPreviewRule: (plainLanguage: string) => Promise<CompiledRuleDraft | null>;
  onAddRule: (plainLanguage: string, name?: string) => Promise<void>;
  onToggleRule: (id: string, enabled: boolean) => Promise<void>;
  onDeleteRule: (id: string) => Promise<void>;
  onPingWorker: () => Promise<WorkerReply | null>;
}

export function RulesTab({
  rules,
  intelligence,
  busy,
  onPreviewRule,
  onAddRule,
  onToggleRule,
  onDeleteRule,
  onPingWorker,
}: RulesTabProps) {
  const [plain, setPlain] = useState(
    "Move invoices from Acme Corp over 10000 to Finance/Invoices/Acme"
  );
  const [ruleName, setRuleName] = useState("");
  const [preview, setPreview] = useState<CompiledRuleDraft | null>(null);
  const [workerReply, setWorkerReply] = useState<WorkerReply | null>(null);

  async function handlePreview() {
    const res = await onPreviewRule(plain);
    setPreview(res);
  }

  async function handleAdd() {
    await onAddRule(plain, ruleName.trim() || undefined);
    setPlain("");
    setRuleName("");
    setPreview(null);
  }

  async function handlePing() {
    const res = await onPingWorker();
    if (res) {
      setWorkerReply(res);
    }
  }

  return (
    <div className="space-y-6">
      <section className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5 space-y-4">
        <div className="flex items-start justify-between gap-4 flex-wrap">
          <div>
            <h2 className="text-lg font-semibold flex items-center gap-2">
              <Sparkles className="w-4 h-4 text-[var(--cf-accent)]" aria-hidden="true" />
              Plain-Language Sorting Rules
            </h2>
            <p className="text-xs text-[var(--cf-text-muted)] mt-1">
              Write rules in plain English. They compile locally into structured rules evaluated
              after the 3-signal ensemble.
            </p>
          </div>
        </div>

        <div className="space-y-3">
          <div>
            <label htmlFor="rule-plain" className="block text-xs font-medium mb-1">
              Rule instruction
            </label>
            <textarea
              id="rule-plain"
              rows={2}
              value={plain}
              onChange={(e) => setPlain(e.target.value)}
              placeholder='e.g. "Never auto-file contracts; send to Not Sure" or "Rename Paytm receipts to Receipt_Paytm_{date}_{amount}"'
              className="cf-focus w-full px-3 py-2 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] text-sm"
            />
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              value={ruleName}
              onChange={(e) => setRuleName(e.target.value)}
              placeholder="Optional rule name"
              className="cf-focus flex-1 min-w-[180px] px-3 py-1.5 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] text-sm"
            />
            <button
              type="button"
              disabled={busy || !plain.trim()}
              onClick={() => void handlePreview()}
              className="cf-focus px-3 py-1.5 rounded-lg border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)] text-xs font-medium disabled:opacity-50"
            >
              Preview compiled JSON
            </button>
            <button
              type="button"
              disabled={busy || !plain.trim()}
              onClick={() => void handleAdd()}
              className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium disabled:opacity-50"
              style={{
                backgroundColor: "var(--cf-accent)",
                color: "var(--cf-accent-fg)",
              }}
            >
              <Plus className="w-3.5 h-3.5" aria-hidden="true" />
              Save rule
            </button>
          </div>

          {preview && (
            <pre className="p-3 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] text-xs overflow-x-auto font-mono">
              {JSON.stringify(preview.rule_json, null, 2)}
            </pre>
          )}
        </div>

        <div className="divide-y divide-[var(--cf-border)] border-t border-[var(--cf-border)] pt-2">
          {rules.length === 0 ? (
            <p className="text-xs text-[var(--cf-text-muted)] py-3">
              No custom rules saved yet.
            </p>
          ) : (
            rules.map((r) => (
              <div key={r.id} className="py-3 flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="text-sm font-medium">{r.name}</span>
                    <span className="text-[11px] px-1.5 py-0.5 rounded bg-[var(--cf-surface-muted)] border border-[var(--cf-border)]">
                      {r.enabled ? "Active" : "Paused"}
                    </span>
                  </div>
                  <div className="text-xs text-[var(--cf-text-muted)] mt-0.5">
                    {r.plainLanguage}
                  </div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void onToggleRule(r.id, !r.enabled)}
                    className="cf-focus px-2.5 py-1 rounded-md border border-[var(--cf-border)] text-xs hover:bg-[var(--cf-surface-muted)]"
                  >
                    {r.enabled ? "Pause" : "Enable"}
                  </button>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void onDeleteRule(r.id)}
                    aria-label={`Delete rule ${r.name}`}
                    className="cf-focus p-1.5 rounded-md border border-[var(--cf-border)] text-[var(--cf-text-muted)] hover:text-red-500"
                  >
                    <Trash2 className="w-3.5 h-3.5" aria-hidden="true" />
                  </button>
                </div>
              </div>
            ))
          )}
        </div>
      </section>

      <section className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5 space-y-4">
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <div>
            <h3 className="text-base font-semibold flex items-center gap-2">
              <Cpu className="w-4 h-4 text-[var(--cf-accent)]" aria-hidden="true" />
              On-Device Intelligence &amp; Worker Sidecar
            </h3>
            <p className="text-xs text-[var(--cf-text-muted)] mt-1">
              Active Tier: <strong>{intelligence?.activeTier ?? "Lite"}</strong> · Models dir:{" "}
              <code className="font-mono">{intelligence?.modelsDir ?? "%LOCALAPPDATA%\\ClearFolio\\models"}</code>
            </p>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={() => void handlePing()}
            className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)] text-xs font-medium"
          >
            <Zap className="w-3.5 h-3.5" aria-hidden="true" />
            Test Worker Sidecar (Job Object + EcoQoS)
          </button>
        </div>

        {workerReply && (
          <div className="p-3 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] text-xs font-mono">
            PID {workerReply.pid} · {workerReply.app} · {workerReply.message}
          </div>
        )}

        {intelligence && (
          <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
            {intelligence.packs.map((pack) => (
              <div
                key={pack.id}
                className="p-3 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] flex items-start justify-between gap-2"
              >
                <div className="min-w-0">
                  <div className="text-xs font-medium">{pack.displayName}</div>
                  <div className="text-[11px] text-[var(--cf-text-muted)] mt-0.5">
                    {pack.kind} · {pack.tier} tier
                  </div>
                </div>
                <span
                  className={`text-[11px] px-2 py-0.5 rounded-full border shrink-0 ${
                    pack.installed
                      ? "border-emerald-500/40 text-emerald-600 dark:text-emerald-400"
                      : "border-[var(--cf-border)] text-[var(--cf-text-muted)]"
                  }`}
                >
                  {pack.installed ? "Ready" : "Optional pack"}
                </span>
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
