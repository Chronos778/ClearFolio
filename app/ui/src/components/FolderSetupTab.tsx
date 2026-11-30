import { useState } from "react";
import { Cloud, FolderPlus, FolderSearch, Play, ShieldAlert, Trash2 } from "lucide-react";
import type { FolderMode, KnownFolderSuggestion, WatchedFolder } from "../types";

interface Props {
  knownFolders: KnownFolderSuggestion[];
  watchedFolders: WatchedFolder[];
  busy: boolean;
  onPickFolder: () => Promise<string | null>;
  onAddFolder: (opts: {
    path: string;
    mode: FolderMode;
    includeSubfolders: boolean;
    allowNetworkOrRemovable: boolean;
    hydrateCloudPlaceholders: boolean;
    destinationRoot: string | null;
  }) => Promise<void>;
  onUpdateMode: (folderId: number, mode: FolderMode) => Promise<void>;
  onUpdateOptions: (
    folderId: number,
    opts: {
      includeSubfolders: boolean;
      allowNetworkOrRemovable: boolean;
      hydrateCloudPlaceholders: boolean;
      destinationRoot: string | null;
    },
  ) => Promise<void>;
  onScanFolder: (folderId: number) => Promise<void>;
  onConfirmFirstRun: (folderId: number) => Promise<void>;
  onRemoveFolder: (folderId: number) => Promise<void>;
}

const MODE_LABELS: Array<{ id: FolderMode; label: string; hint: string }> = [
  { id: "off", label: "Off", hint: "Paused" },
  { id: "suggest", label: "Suggest", hint: "Preview in Review queue" },
  { id: "auto", label: "Auto", hint: "File high-confidence matches automatically" },
];

export function FolderSetupTab({
  knownFolders,
  watchedFolders,
  busy,
  onPickFolder,
  onAddFolder,
  onUpdateMode,
  onUpdateOptions,
  onScanFolder,
  onConfirmFirstRun,
  onRemoveFolder,
}: Props) {
  const [customPath, setCustomPath] = useState("");
  const [customMode, setCustomMode] = useState<FolderMode>("suggest");
  const [includeSubfolders, setIncludeSubfolders] = useState(false);
  const [allowNetwork, setAllowNetwork] = useState(false);
  const [hydrateCloud, setHydrateCloud] = useState(false);
  const [destRoot, setDestRoot] = useState("");

  const watchedSet = new Set(watchedFolders.map((f) => f.path.toLowerCase()));

  const handleBrowseSource = async () => {
    const picked = await onPickFolder();
    if (picked) {
      setCustomPath(picked);
    }
  };

  const handleBrowseDest = async () => {
    const picked = await onPickFolder();
    if (picked) {
      setDestRoot(picked);
    }
  };

  const handleAddCustom = async () => {
    if (!customPath.trim()) return;
    await onAddFolder({
      path: customPath.trim(),
      mode: customMode,
      includeSubfolders,
      allowNetworkOrRemovable: allowNetwork,
      hydrateCloudPlaceholders: hydrateCloud,
      destinationRoot: destRoot.trim() ? destRoot.trim() : null,
    });
    setCustomPath("");
  };

  return (
    <div className="space-y-5">
      <section className="cf-card p-5 space-y-3">
        <div>
          <h2 className="text-sm font-semibold">Quick Setup: Windows Known Folders</h2>
          <p className="text-xs text-[var(--cf-text-muted)]">
            Resolved via <code className="font-mono-path">SHGetKnownFolderPath</code> (OneDrive
            redirections detected; cloud-only files stay unhydrated by default). First scan on any
            folder is always a dry run.
          </p>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
          {knownFolders.map((kf) => {
            const added = watchedSet.has(kf.path.toLowerCase());
            return (
              <div
                key={kf.id}
                className="p-3.5 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] flex flex-col justify-between gap-2.5"
              >
                <div className="space-y-1 min-w-0">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-medium text-sm">{kf.label}</span>
                    {kf.cloud_provider && (
                      <span className="inline-flex items-center gap-1 text-[11px] px-2 py-0.5 rounded-full border border-[var(--cf-border)] bg-[var(--cf-surface)]">
                        <Cloud className="w-3 h-3" aria-hidden="true" />
                        {kf.cloud_provider}
                      </span>
                    )}
                  </div>
                  <div className="text-xs font-mono-path text-[var(--cf-text-muted)] break-all">
                    {kf.path}
                  </div>
                </div>
                <button
                  type="button"
                  disabled={busy || !kf.exists || added}
                  onClick={() =>
                    void onAddFolder({
                      path: kf.path,
                      mode: "suggest",
                      includeSubfolders: false,
                      allowNetworkOrRemovable: false,
                      hydrateCloudPlaceholders: false,
                      destinationRoot: null,
                    })
                  }
                  className="cf-focus px-3 py-1.5 rounded-md text-xs font-medium border border-[var(--cf-border)] bg-[var(--cf-surface)] disabled:opacity-50 hover:bg-[var(--cf-surface-muted)]"
                >
                  {added ? "Already watched" : kf.exists ? "Watch in Suggest mode" : "Folder missing"}
                </button>
              </div>
            );
          })}
        </div>
      </section>

      <section className="cf-card p-5 space-y-4">
        <h2 className="text-sm font-semibold">Add Custom Watched Folder</h2>
        <div className="flex flex-wrap gap-2">
          <input
            type="text"
            value={customPath}
            onChange={(e) => setCustomPath(e.target.value)}
            placeholder="C:\Users\You\Downloads"
            aria-label="Watched folder path"
            className="cf-focus flex-1 min-w-[240px] px-3 py-2 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] font-mono-path text-sm"
          />
          <button
            type="button"
            onClick={() => void handleBrowseSource()}
            className="cf-focus inline-flex items-center gap-1.5 px-3 py-2 rounded-lg text-sm border border-[var(--cf-border)] bg-[var(--cf-surface)] hover:bg-[var(--cf-surface-muted)]"
          >
            <FolderSearch className="w-4 h-4" aria-hidden="true" />
            <span>Browse…</span>
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-3">
          <div className="flex items-center gap-1.5" role="group" aria-label="Initial folder mode">
            {MODE_LABELS.map((m) => (
              <button
                key={m.id}
                type="button"
                onClick={() => setCustomMode(m.id)}
                title={m.hint}
                aria-pressed={customMode === m.id}
                className={`cf-focus px-2.5 py-1 rounded-md text-xs border ${
                  customMode === m.id
                    ? "border-[var(--cf-accent)] bg-[var(--cf-surface-muted)] font-medium"
                    : "border-[var(--cf-border)] text-[var(--cf-text-muted)]"
                }`}
              >
                {m.label}
              </button>
            ))}
          </div>

          <input
            type="text"
            value={destRoot}
            onChange={(e) => setDestRoot(e.target.value)}
            placeholder="Optional destination root (default: <Folder>\Sorted)"
            aria-label="Destination root folder"
            className="cf-focus flex-1 min-w-[220px] px-3 py-1.5 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-surface-muted)] font-mono-path text-xs"
          />
          <button
            type="button"
            onClick={() => void handleBrowseDest()}
            className="cf-focus px-2.5 py-1.5 rounded-lg text-xs border border-[var(--cf-border)] bg-[var(--cf-surface)] hover:bg-[var(--cf-surface-muted)]"
          >
            Dest…
          </button>
        </div>

        <div className="flex flex-wrap gap-4 text-xs text-[var(--cf-text-muted)]">
          <label className="inline-flex items-center gap-1.5 cursor-pointer">
            <input
              type="checkbox"
              checked={includeSubfolders}
              onChange={(e) => setIncludeSubfolders(e.target.checked)}
            />
            <span>Include subfolders (skips git/dev projects & portable apps)</span>
          </label>
          <label className="inline-flex items-center gap-1.5 cursor-pointer">
            <input
              type="checkbox"
              checked={allowNetwork}
              onChange={(e) => setAllowNetwork(e.target.checked)}
            />
            <span>Opt-in network / UNC / WSL / removable drives</span>
          </label>
          <label className="inline-flex items-center gap-1.5 cursor-pointer">
            <input
              type="checkbox"
              checked={hydrateCloud}
              onChange={(e) => setHydrateCloud(e.target.checked)}
            />
            <span>Opt-in cloud placeholder download (OneDrive/Dropbox)</span>
          </label>
        </div>

        <button
          type="button"
          disabled={busy || !customPath.trim()}
          onClick={() => void handleAddCustom()}
          className="cf-focus inline-flex items-center gap-1.5 px-4 py-2 rounded-lg text-sm font-medium disabled:opacity-50"
          style={{
            backgroundColor: "var(--cf-accent)",
            color: "var(--cf-accent-fg)",
          }}
        >
          <FolderPlus className="w-4 h-4" aria-hidden="true" />
          <span>Add & Run First Dry Scan</span>
        </button>
      </section>

      <section className="cf-card p-5 space-y-3">
        <h2 className="text-sm font-semibold">Watched Folders ({watchedFolders.length})</h2>
        {watchedFolders.length === 0 ? (
          <p className="text-sm text-[var(--cf-text-muted)] py-4">
            No folders watched yet. Add Downloads, Desktop, Documents, or a test folder above to
            start sorting safely.
          </p>
        ) : (
          <ul className="divide-y divide-[var(--cf-border)]">
            {watchedFolders.map((folder) => (
              <li key={folder.id} className="py-3.5 space-y-2.5">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-semibold text-sm">{folder.display_name}</span>
                      {!folder.first_run_completed && (
                        <span className="inline-flex items-center gap-1 text-[11px] px-2 py-0.5 rounded-full border border-[var(--cf-border)] bg-[var(--cf-surface-muted)]">
                          <ShieldAlert className="w-3 h-3" aria-hidden="true" />
                          Dry-run first pass pending
                        </span>
                      )}
                    </div>
                    <div className="text-xs font-mono-path text-[var(--cf-text-muted)] break-all">
                      {folder.path}
                    </div>
                    <div className="text-xs text-[var(--cf-text-muted)]">
                      Sorts to:{" "}
                      <span className="font-mono-path">
                        {folder.destination_root ?? `${folder.path}\\Sorted`}
                      </span>
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5">
                    {MODE_LABELS.map((m) => (
                      <button
                        key={m.id}
                        type="button"
                        disabled={busy}
                        onClick={() => void onUpdateMode(folder.id, m.id)}
                        aria-pressed={folder.mode === m.id}
                        className={`cf-focus px-2.5 py-1 rounded-md text-xs border ${
                          folder.mode === m.id
                            ? "border-[var(--cf-accent)] bg-[var(--cf-surface-muted)] font-semibold"
                            : "border-[var(--cf-border)] text-[var(--cf-text-muted)]"
                        }`}
                      >
                        {m.label}
                      </button>
                    ))}
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void onScanFolder(folder.id)}
                      className="cf-focus inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-xs border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                    >
                      <Play className="w-3 h-3" aria-hidden="true" />
                      <span>Scan</span>
                    </button>
                    {!folder.first_run_completed && (
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void onConfirmFirstRun(folder.id)}
                        className="cf-focus px-2.5 py-1 rounded-md text-xs border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)]"
                      >
                        Confirm dry-run
                      </button>
                    )}
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void onRemoveFolder(folder.id)}
                      aria-label={`Remove ${folder.display_name}`}
                      className="cf-focus p-1.5 rounded-md border border-[var(--cf-border)] text-[var(--cf-text-muted)] hover:bg-[var(--cf-surface-muted)]"
                    >
                      <Trash2 className="w-3.5 h-3.5" aria-hidden="true" />
                    </button>
                  </div>
                </div>

                <div className="flex flex-wrap gap-4 text-xs text-[var(--cf-text-muted)]">
                  <label className="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={folder.include_subfolders}
                      onChange={(e) =>
                        void onUpdateOptions(folder.id, {
                          includeSubfolders: e.target.checked,
                          allowNetworkOrRemovable: folder.allow_network_or_removable,
                          hydrateCloudPlaceholders: folder.hydrate_cloud_placeholders,
                          destinationRoot: folder.destination_root,
                        })
                      }
                    />
                    <span>Subfolders</span>
                  </label>
                  <label className="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={folder.allow_network_or_removable}
                      onChange={(e) =>
                        void onUpdateOptions(folder.id, {
                          includeSubfolders: folder.include_subfolders,
                          allowNetworkOrRemovable: e.target.checked,
                          hydrateCloudPlaceholders: folder.hydrate_cloud_placeholders,
                          destinationRoot: folder.destination_root,
                        })
                      }
                    />
                    <span>Allow network / removable / WSL</span>
                  </label>
                  <label className="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={folder.hydrate_cloud_placeholders}
                      onChange={(e) =>
                        void onUpdateOptions(folder.id, {
                          includeSubfolders: folder.include_subfolders,
                          allowNetworkOrRemovable: folder.allow_network_or_removable,
                          hydrateCloudPlaceholders: e.target.checked,
                          destinationRoot: folder.destination_root,
                        })
                      }
                    />
                    <span>Allow cloud placeholder download</span>
                  </label>
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
