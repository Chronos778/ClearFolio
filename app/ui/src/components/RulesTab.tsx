import { useState } from "react";
import { Plus, Sparkles, Trash2 } from "lucide-react";
import type { UserRuleRecord } from "../types";

interface RulesTabProps {
  rules: UserRuleRecord[];
  busy: boolean;
  onAddRule: (plainLanguage: string, name?: string) => Promise<void>;
  onToggleRule: (id: string, enabled: boolean) => Promise<void>;
  onDeleteRule: (id: string) => Promise<void>;
}

const EXAMPLE_RULES = [
  "Move invoices from Acme Corp over 10000 to Finance/Acme",
  "Never auto-file contracts; send to Not Sure",
  "Put screenshots in Media/Screenshots",
];

export function RulesTab({
  rules,
  busy,
  onAddRule,
  onToggleRule,
  onDeleteRule,
}: RulesTabProps) {
  const [plain, setPlain] = useState("");
  const [ruleName, setRuleName] = useState("");

    async function handleAdd(e: React.FormEvent) {
      e.preventDefault();
      if (!plain.trim()) return;
      await onAddRule(plain, ruleName.trim() || undefined);
      setPlain("");
      setRuleName("");
    }

    return (
      <div className="space-y-6">
        <section className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5 space-y-4">
            <div>
              <h2 className="text-base font-semibold flex items-center gap-2">
                <Sparkles className="w-4 h-4 text-[var(--cf-accent)]" aria-hidden="true" />
                Custom Sorting Rules
              </h2>
              <p className="text-xs text-[var(--cf-text-muted)] mt-1">
                Tell ClearFolio in plain English how you want specific files handled.
              </p>
            </div>

              <div className="flex flex-wrap gap-1.5">
                {EXAMPLE_RULES.map((ex) => (
                  <button
                    key={ex}
                    type="button"
                    onClick={() => setPlain(ex)}
                    className="cf-focus text-[11px] px-2.5 py-1 rounded-full border border-[var(--cf-border)] bg-[var(--cf-bg)] hover:bg-[var(--cf-surface-muted)] text-[var(--cf-text-muted)]"
                  >
                    + {ex}
                  </button>
                ))}
              </div>

              <form onSubmit={(e) => void handleAdd(e)} className="space-y-3">
                <div>
                  <label htmlFor="rule-plain" className="block text-xs font-medium mb-1">
                    Rule in plain English
                  </label>
                  <textarea
                    id="rule-plain"
                    rows={2}
                    value={plain}
                    onChange={(e) => setPlain(e.target.value)}
                    placeholder='e.g. "Move invoices from Acme over 10000 to Finance/Acme"'
                    className="cf-focus w-full px-3 py-2 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] text-sm"
                  />
                </div>

                <div className="flex flex-wrap items-center gap-2">
                  <input
                    type="text"
                    value={ruleName}
                    onChange={(e) => setRuleName(e.target.value)}
                    placeholder="Optional short label (e.g. Acme Invoices)"
                    className="cf-focus flex-1 min-w-[180px] px-3 py-1.5 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] text-sm"
                  />
                  <button
                    type="submit"
                    disabled={busy || !plain.trim()}
                    className="cf-focus inline-flex items-center gap-1.5 px-4 py-1.5 rounded-lg text-xs font-medium disabled:opacity-50"
                    style={{
                      backgroundColor: "var(--cf-accent)",
                      color: "var(--cf-accent-fg)",
                    }}
                  >
                    <Plus className="w-3.5 h-3.5" aria-hidden="true" />
                    Add Rule
                  </button>
                </div>
              </form>

            <div className="divide-y divide-[var(--cf-border)] border-t border-[var(--cf-border)] pt-2">
              {rules.length === 0 ? (
                <p className="text-xs text-[var(--cf-text-muted)] py-3">
                  No custom rules yet. ClearFolio will organize files into Documents, Finance, Media,
                  and Packages automatically.
                </p>
              ) : (
                rules.map((r) => (
                  <div key={r.id} className="py-3 flex items-start justify-between gap-3">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="text-sm font-medium">{r.name}</span>
                          <span className="text-[11px] px-2 py-0.5 rounded-full bg-[var(--cf-surface-muted)] border border-[var(--cf-border)]">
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
      </div>
    );
  }
