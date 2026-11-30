import { useState } from "react";
import { Copy, Database, Search } from "lucide-react";
import type { DuplicateReport, HybridSearchHit } from "../types";

interface SearchTabProps {
  busy: boolean;
  onSearch: (query: string) => Promise<HybridSearchHit[]>;
  onReindex: () => Promise<number | null>;
  onFindDuplicates: () => Promise<DuplicateReport | null>;
}

export function SearchTab({
  busy,
  onSearch,
  onReindex,
  onFindDuplicates,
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
        <div className="flex items-start justify-between gap-4 flex-wrap">
          <div>
            <h2 className="text-lg font-semibold flex items-center gap-2">
              <Search className="w-4 h-4 text-[var(--cf-accent)]" aria-hidden="true" />
              Hybrid Semantic &amp; Keyword Search
            </h2>
            <p className="text-xs text-[var(--cf-text-muted)] mt-1">
              Searches across extracted document text, OCR, transcripts, and image color/semantic
              vectors using FTS5 + cosine RRF.
            </p>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={() => void onReindex()}
            className="cf-focus inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)] text-xs font-medium"
          >
            <Database className="w-3.5 h-3.5" aria-hidden="true" />
            Backfill Embeddings
          </button>
        </div>

        <form onSubmit={(e) => void handleSearchSubmit(e)} className="flex gap-2">
          <label htmlFor="hybrid-search-input" className="sr-only">
            Search indexed files
          </label>
          <input
            id="hybrid-search-input"
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder='Try "flight", "Acme invoice", "blue hotel receipt", or "NDA"...'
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
                No indexed files matched &ldquo;{query}&rdquo;.
              </p>
            ) : (
              hits.map((h) => (
                <div key={h.fileId} className="py-3 space-y-1">
                  <div className="flex items-center justify-between gap-2 flex-wrap">
                    <div className="flex items-center gap-2 min-w-0">
                      <span className="text-sm font-medium truncate">{h.fileName}</span>
                      <span className="text-[11px] px-1.5 py-0.5 rounded bg-[var(--cf-surface-muted)] border border-[var(--cf-border)]">
                        {h.docType}
                      </span>
                    </div>
                    <div className="flex items-center gap-1.5 text-[11px] text-[var(--cf-text-muted)]">
                      {h.matchedModalities.map((m) => (
                        <span
                          key={m}
                          className="px-1.5 py-0.5 rounded border border-[var(--cf-border)]"
                        >
                          {m}
                        </span>
                      ))}
                      <span className="font-mono">score {h.score.toFixed(3)}</span>
                    </div>
                  </div>
                  <div className="text-xs text-[var(--cf-text-muted)] font-mono truncate">
                    {h.path}
                  </div>
                  {h.snippet && (
                    <div className="text-xs text-[var(--cf-text-muted)] line-clamp-2">
                      {h.snippet}
                    </div>
                  )}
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
              Exact &amp; Near-Duplicate Inspector
            </h3>
            <p className="text-xs text-[var(--cf-text-muted)] mt-1">
              Detects byte-identical files (BLAKE3) and high-similarity near-duplicates without
              auto-deleting anything.
            </p>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={() => void handleScanDuplicates()}
            className="cf-focus px-3 py-1.5 rounded-lg border border-[var(--cf-border)] hover:bg-[var(--cf-surface-muted)] text-xs font-medium"
          >
            Scan for Duplicates
          </button>
        </div>

        {dups && (
          <div className="space-y-3 text-xs">
            <div>
              <div className="font-medium mb-1">
                Exact BLAKE3 Groups ({dups.exactGroups.length})
              </div>
              {dups.exactGroups.length === 0 ? (
                <p className="text-[var(--cf-text-muted)]">No exact duplicates found.</p>
              ) : (
                <div className="space-y-2">
                  {dups.exactGroups.map((g) => (
                    <div
                      key={g.blake3}
                      className="p-3 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] space-y-1"
                    >
                      <div className="font-mono text-[11px] text-[var(--cf-text-muted)]">
                        {g.sizeBytes} bytes · blake3:{g.blake3.slice(0, 16)}…
                      </div>
                      {g.files.map((f) => (
                        <div key={f.id} className="font-mono truncate">
                          {f.path}
                        </div>
                      ))}
                    </div>
                  ))}
                </div>
              )}
            </div>

            <div>
              <div className="font-medium mb-1">
                Near-Duplicate Pairs ({dups.nearPairs.length})
              </div>
              {dups.nearPairs.length === 0 ? (
                <p className="text-[var(--cf-text-muted)]">No near-duplicate pairs above threshold.</p>
              ) : (
                <div className="space-y-2">
                  {dups.nearPairs.map((p) => (
                    <div
                      key={`${p.fileA.id}-${p.fileB.id}`}
                      className="p-3 rounded-lg border border-[var(--cf-border)] bg-[var(--cf-bg)] space-y-1"
                    >
                      <div className="font-medium">
                        {(p.similarity * 100).toFixed(1)}% similar ({p.modality})
                      </div>
                      <div className="font-mono truncate">{p.fileA.path}</div>
                      <div className="font-mono truncate">{p.fileB.path}</div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}
      </section>
    </div>
  );
}
