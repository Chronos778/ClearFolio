import { FolderPlus, ShieldCheck, Sparkles, Undo2, X } from "lucide-react";
import type { FolderMode, KnownFolderSuggestion } from "../types";

interface OnboardingCardProps {
  knownFolders: KnownFolderSuggestion[];
  busy: boolean;
  onQuickAdd: (path: string, mode: FolderMode) => Promise<void>;
  onDismiss: () => void;
}

export function OnboardingCard({
  knownFolders,
  busy,
  onQuickAdd,
  onDismiss,
}: OnboardingCardProps) {
  const recommended = knownFolders.filter((k) => k.exists).slice(0, 3);

  return (
    <section
      aria-labelledby="onboarding-heading"
      className="rounded-xl border border-[var(--cf-accent)]/40 bg-[var(--cf-surface)] p-5 space-y-4 shadow-xs"
    >
      <div className="flex items-start justify-between gap-3">
        <div className="space-y-1">
          <div className="inline-flex items-center gap-1.5 text-xs font-medium text-[var(--cf-accent)]">
            <Sparkles className="w-3.5 h-3.5" aria-hidden="true" />
            Welcome to ClearFolio
          </div>
          <h2 id="onboarding-heading" className="text-lg font-semibold">
            Private, on-device file organization in 3 safe steps
          </h2>
          <p className="text-xs text-[var(--cf-text-muted)] max-w-2xl">
            Pick a folder to watch in <strong>Suggest</strong> mode first. ClearFolio reads files
            locally, proposes clean names, and logs every move in a crash-safe SQLite undo journal.
          </p>
        </div>
        <button
          type="button"
          onClick={onDismiss}
          aria-label="Dismiss welcome guide"
          className="cf-focus p-1.5 rounded-md border border-[var(--cf-border)] text-[var(--cf-text-muted)] hover:bg-[var(--cf-surface-muted)]"
        >
          <X className="w-4 h-4" aria-hidden="true" />
        </button>
      </div>

      <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 text-xs">
        <div className="p-3 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] space-y-1">
          <div className="font-medium flex items-center gap-1.5">
            <ShieldCheck className="w-3.5 h-3.5 text-[var(--cf-accent)]" aria-hidden="true" />
            100% Offline
          </div>
          <p className="text-[var(--cf-text-muted)]">
            Zero cloud uploads. Dev projects, cloud placeholders, and locked files are skipped.
          </p>
        </div>
        <div className="p-3 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] space-y-1">
          <div className="font-medium flex items-center gap-1.5">
            <FolderPlus className="w-3.5 h-3.5 text-[var(--cf-accent)]" aria-hidden="true" />
            Dry-Run First
          </div>
          <p className="text-[var(--cf-text-muted)]">
            Nothing moves without your review. Uncertain files go to the Not Sure Inbox.
          </p>
        </div>
        <div className="p-3 rounded-lg bg-[var(--cf-surface-muted)] border border-[var(--cf-border)] space-y-1">
          <div className="font-medium flex items-center gap-1.5">
            <Undo2 className="w-3.5 h-3.5 text-[var(--cf-accent)]" aria-hidden="true" />
            One-Click Undo
          </div>
          <p className="text-[var(--cf-text-muted)]">
            Every batch is journaled with BLAKE3 verification so you can revert anytime.
          </p>
        </div>
      </div>

      {recommended.length > 0 && (
        <div className="flex flex-wrap items-center gap-2 pt-1">
          <span className="text-xs font-medium text-[var(--cf-text-muted)]">
            Quick-start in Suggest mode:
          </span>
          {recommended.map((kf) => (
            <button
              key={kf.id}
              type="button"
              disabled={busy}
              onClick={() => void onQuickAdd(kf.path, "suggest")}
              className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium border border-[var(--cf-border)] bg-[var(--cf-bg)] hover:bg-[var(--cf-surface-muted)] disabled:opacity-50"
            >
              <FolderPlus className="w-3.5 h-3.5" aria-hidden="true" />
              Watch {kf.label}
            </button>
          ))}
        </div>
      )}
    </section>
  );
}

interface ShortcutsModalProps {
  open: boolean;
  onClose: () => void;
}

export function ShortcutsModal({ open, onClose }: ShortcutsModalProps) {
  if (!open) return null;

  const shortcuts: Array<[string, string]> = [
    ["Ctrl + K", "Jump to Search & Duplicates"],
    ["Ctrl + R", "Scan all active folders"],
    ["1 – 7", "Switch between navigation tabs"],
    ["?", "Toggle this keyboard shortcuts dialog"],
    ["Esc", "Close dialog"],
  ];

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="shortcuts-title"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
      onClick={onClose}
    >
      <div
        className="w-full max-w-md rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5 space-y-4 shadow-lg"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between">
          <h2 id="shortcuts-title" className="text-base font-semibold">
            Keyboard Shortcuts
          </h2>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close keyboard shortcuts"
            className="cf-focus p-1 rounded-md border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
          >
            <X className="w-4 h-4" aria-hidden="true" />
          </button>
        </div>

        <ul className="divide-y divide-[var(--cf-border)] text-xs">
          {shortcuts.map(([keys, desc]) => (
            <li key={keys} className="py-2 flex items-center justify-between gap-4">
              <span className="text-[var(--cf-text-muted)]">{desc}</span>
              <kbd className="px-2 py-0.5 rounded border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] font-mono">
                {keys}
              </kbd>
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}
