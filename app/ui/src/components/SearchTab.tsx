import { useState } from "react";
import { Copy, FolderOpen, Search } from "lucide-react";
import type { DuplicateReport, HybridSearchHit } from "../types";

interface SearchTabProps {
  busy: boolean;
  onSearch: (query: string) => Promise<HybridSearchHit[]>;
  onFindDuplicates: () => Promise<DuplicateReport | null>;
  onOpenPath: (path: string) => Promise<void>;
}

function humanCategory(docType: string): string {
  return docType
    .split("_")
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
    .join(" ");
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function SearchTab({
  busy,
  onSearch,
  onFindDuplicates,
  onOpenPath,
}: SearchTabProps) {
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<HybridSearchHit[]>([]);
  const [searched, setSearched] = useState(false);
  const [dups, setDups] = useState<DuplicateReport | null>(null);

  async function handleSearchSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!query.trim()) return;
    const res = await onSearch(query);
    setHits(res);
    setSearched(true);
  }

  async function handleScanDuplicates() {
    const res = await onFindDuplicates();
    if (res) setDups(res);
  }

  return (
    <div className="space-y-6">
      <section className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5 space-y-4">
          <div>
            <h2 className="text-base font-semibold flex items-center gap-2">
              <Search className="w-4 h-4 text-[var(--cf-accent)]" aria-hidden="true" />
              Find Any File
            </h2>
            <p className="text-xs text-[var(--cf-text-muted)] mt-1">
              Search by file name, words inside PDFs or documents, or topic (like &ldquo;flight&rdquo;
              or &ldquo;invoice&rdquo;).
            </p>
          </div>

          <form onSubmit={(e) => void handleSearchSubmit(e)} className="flex gap-2">
            <label htmlFor="hybrid-search-input" className="sr-only">
              Search your files
            </label>
            <input
              id="hybrid-search-input"
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder='Try "invoice", "resume", "flight", or a company name...'
              className="cf-focus flex-1 px-3 py-2 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] text-sm"
            />
            <button
              type="submit"
              disabled={busy || !query.trim()}
              className="cf-focus px-4 py-2 rounded-lg text-xs font-medium disabled:opacity-50"
              style={{
                backgroundColor: "var(--cf-accent)",
                color: "var(--cf-accent-fg)",
              }}
            >
              Search
            </button>
          </form>

          {searched && (
            <div className="divide-y divide-[var(--cf-border)] border-t border-[var(--cf-border)] pt-2">
              {hits.length === 0 ? (
                <p className="text-xs text-[var(--cf-text-muted)] py-3">
                  No files matched &ldquo;{query}&rdquo;. Organize a folder first so ClearFolio can
                  index its files.
                </p>
              ) : (
                hits.map((h) => (
                        <div key={h.fileId} className="py-3 flex items-start justify-between gap-3">
                          <div className="min-w-0 space-y-1">
                            <div className="flex items-center gap-2 flex-wrap">
                              <span className="text-sm font-medium truncate">{h.fileName}</span>
                                <span className="text-[11px] px-2 py-0.5 rounded-full bg-[var(--cf-surface-muted)] border border-[var(--cf-border)]">
                                  {humanCategory(h.docType)}
                                </span>
                            </div>
                            <div className="text-xs text-[var(--cf-text-muted)] truncate">{h.path}</div>
                            {h.snippet && (
                              <div className="text-xs text-[var(--cf-text-muted)] line-clamp-2">
                                {h.snippet}
                              </div>
                            )}
                          </div>
                          <button
                            type="button"
                            onClick={() => void onOpenPath(h.path)}
                            className="cf-focus shrink-0 inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg border border-[var(--cf-border)] text-xs hover:bg-[var(--cf-surface-muted)]"
                          >
                            <FolderOpen className="w-3.5 h-3.5" aria-hidden="true" />
                            Show in folder
                          </button>
                        </div>
                        ))
            )}
                      </div>
        )}
                    </section>

                    <section className="rounded-xl border border-[var(--cf-border)] bg-[var(--cf-surface)] p-5 space-y-4">
                      <div className="flex items-center justify-between gap-3 flex-wrap">
                        <div>
                          <h3 className="text-base font-semibold flex items-center gap-2">
                            <Copy className="w-4 h-4 text-[var(--cf-accent)]" aria-hidden="true" />
                            Duplicate Files
                          </h3>
                          <p className="text-xs text-[var(--cf-text-muted)] mt-1">
                            Find identical or very similar copies across your organized folders. Nothing is ever
                            deleted automatically.
                          </p>
                        </div>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => void handleScanDuplicates()}
                          className="cf-focus px-3 py-1.5 rounded-lg border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)] text-xs font-medium"
                        >
                          Check for Duplicates
                        </button>
                      </div>

                      {dups && (
                        <div className="space-y-3 text-xs">
                          <div>
                              <div className="font-medium mb-1.5">
                                Identical Files ({dups.exactGroups.length} group{dups.exactGroups.length === 1 ? "" : "s"})
                              </div>
                              {dups.exactGroups.length === 0 ? (
                <p className="text-[var(--cf-text-muted)]">No identical duplicate files found.</p>
                              ) : (
                                <div className="space-y-2">
                                    {
                                      dups.exactGroups.map((g, idx) => (
                    <div
                      key={g.blake3}
                      className="p-3 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] space-y-1.5"
                    >
                      <div className="text-[11px] font-medium text-[var(--cf-text-muted)]">
                        Duplicate group #{idx + 1} · {formatBytes(g.sizeBytes)} each
                      </div>
                      {g.files.map((f) => (
                        <div key={f.id} className="flex items-center justify-between gap-2">
                          <span className="truncate">{f.path}</span>
                          <button
                            type="button"
                            onClick={() => void onOpenPath(f.path)}
                            className="cf-focus shrink-0 text-[11px] underline text-[var(--cf-accent)]"
                          >
                            Show
                          </button>
                        </div>
                      ))}
                    </div>
                  ))}
                </div>
              )}
            </div>

            {dups.nearPairs.length > 0 && (
              <div>
                <div className="font-medium mb-1.5">
                  Very Similar Files ({dups.nearPairs.length})
                </div>
                <div className="space-y-2">
                  {dups.nearPairs.map((p) => (
                    <div
                      key={`${p.fileA.id}-${p.fileB.id}`}
                      className="p-3 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] space-y-1"
                    >
                      <div className="font-medium">
                        {Math.round(p.similarity * 100)}% similar
                      </div>
                      <div className="truncate">{p.fileA.path}</div>
                      <div className="truncate">{p.fileB.path}</div>
                    </div>
                  ))}
                </div>
              </div>
                                      )}
          </div>
                              )}
                            </section>
                          </div>
                          );
}
