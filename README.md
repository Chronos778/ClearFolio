# ClearFolio

[![CI](https://github.com/Chronos778/ClearFolio/actions/workflows/ci.yml/badge.svg)](https://github.com/Chronos778/ClearFolio/actions/workflows/ci.yml)
![Platform](https://img.shields.io/badge/Windows-10%2022H2%20%7C%2011%20(x64%20%26%20ARM64)-0F766E)
![On-Device](https://img.shields.io/badge/AI-100%25%20On--Device-0F766E)
![License](https://img.shields.io/badge/License-Apache--2.0-blue)

**Private, on-device file naming and filing for Windows.**

ClearFolio reads what is inside messy downloads, scanned PDFs, receipts, invoices, Office documents, screenshots, and images — then proposes clear, consistent filenames (`Vendor - Type - Amount - YYYY-MM-DD.ext`) and routes files into structured folders. Every change is previewed first, journaled to SQLite before touching disk, and completely undoable. **ClearFolio never deletes files and never uploads file contents.**

---

## Why ClearFolio?

- **Built for real-world chaos (including Indian & international currency formats):** Handles INR (`₹1,23,456.00` Indian digit grouping), USD (`$1,234.56`), EUR (`1.234,56 €`), GBP, and JPY, while refusing to silently guess ambiguous `DD/MM` vs `MM/DD` dates without locale or document context.
- **Safety first — zero silent data loss:** Intent-first SQLite WAL journal (`Planned` → `InProgress` → `Completed`), `MoveFileExW` on same volume, BLAKE3-verified copy preserving NTFS alternate data streams (`Zone.Identifier` / Mark of the Web) and timestamps across volumes, collision suffixing (`" (2)"`), and verified Undo. Tested against **200 random mid-batch process kills**.
- **Native Windows citizenship:** Uses `SHGetKnownFolderPath` (supporting OneDrive-redirected Downloads/Desktop/Documents), skips cloud-only placeholders (`RECALL_ON_DATA_ACCESS`, `RECALL_ON_OPEN`, `OFFLINE`) without triggering downloads, tracks external renames via 128-bit NTFS `FILE_ID_INFO`, and guards against Windows Controlled Folder Access.
- **Featherweight background footprint:** Resident system tray + engine stays at **~15–27 MB RAM** (`530 ms` release cold start); closing the window destroys the WebView2 UI process completely until reopened.
- **Verifiably private:** The `engine` and `worker` crates compile with **zero HTTP/TLS dependencies**, enforced on every build via `cargo xtask check-privacy`.

---

## Project Status & Roadmap

ClearFolio is built in auditable milestones. **M0 through M6** are implemented and verified.

| Milestone | Scope | Status |
| --- | --- | --- |
| **M0 — Skeleton** | Cargo workspace, Tauri 2 tray + destroy-on-close shell, SQLite WAL + FTS5 + vector BLOB store, Win32 file ops, intent journal, 200-kill fault injection, NTFS sanitiser (`proptest`), CI (`x64` + `ARM64`) | Done |
| **M1 — Eval & Baseline** | `evalkit` synthetic 715-file multilingual corpus generator (`34%` degraded), `pdfium-render` text/rasterization, `Windows.Media.Ocr`, `docx`/`xlsx`/`pptx` XML extractors, rules + field extractors + hallucination guard, CI regression gate | Done |
| **M2 — Safe Sorting Loop** | `notify` (`ReadDirectoryChangesW`) watcher, stability & sharing-violation backoff queue, Never-Touch rules, OneDrive placeholder detection, Known Folders, NTFS `FILE_ID_INFO` reconcile, first-run dry-run + `>50` confirm, Review / Not-Sure / Skipped / History UI & CLI | Done |
| **M3 — Intelligence** | Isolated `worker` sidecar (EcoQoS + Job Object memory cap), calibrated 3-signal ensemble (heuristic + local text classifier + `LocalLlm`), plain-language rule compiler & evaluator, Rules & AI tab | Done |
| **M4 — Search & Media** | 128-D local feature embedder + hybrid FTS5/vector RRF search, `Ctrl+K` Search & Duplicates tab, exact BLAKE3 + near-duplicate inspector, local PCM WAV audio transcriber | Done |
| **M5 — UX & Accessibility** | First-run onboarding guide, keyboard shortcuts (`Ctrl+K`, `Ctrl+R`, `1–8`, `?`), skip-to-content landmark, screen-reader labels, tray tooltip polish | Done |
| **M6 — Ship & Packaging** | Per-user Windows `.msi` + NSIS `.exe` Tauri bundle config, `cargo xtask stage-release` portable bundler (`ClearFolio.exe` + `worker.exe` + `clearfolio.exe` + `pdfium.dll`), GitHub Release workflow (`.github/workflows/release.yml`) | Done |

---

## Eval Benchmarks ([eval/baseline.json](eval/baseline.json))

Measured on the deterministic 715-file synthetic `/eval` benchmark (`243` degraded scans/photos = `34.0%`, covering English, Hindi, Marathi, Spanish, German, and Japanese across INR/USD/EUR/GBP):

| Metric | Saved Baseline (`M1`) | Latest Release Gate (`M2`) |
| --- | --- | --- |
| Corpus size | `715` | `715` |
| Document type accuracy | `98.04%` | `98.04%` |
| Vendor exact-match | `83.61%` | `83.61%` |
| Amount exact-match | `78.18%` | `78.18%` |
| Date exact-match | `99.17%` | `99.17%` |
| **Auto-file precision** *(CI floor `>= 98%`)* | **`100.00%`** | **`100.00%`** |
| Auto-file coverage | `79.02%` | `79.02%` |
| Routed safely to Not-Sure inbox | `20.98%` | `20.98%` |
| Classification latency (`p50` / `p95`, release) | `1.90 ms` / `129.55 ms` | `1.76 ms` / `86.24 ms` |
| Eval peak working set | `20.28 MB` | `20.61 MB` |
| Tray cold start (release `idle_memory` probe) | `506 ms` | `530 ms` |
| Idle working set (`--minimized` / post-window destroy) | `14.69 MB` / `28.22 MB` | `15.10 MB` / `26.50 MB` |

*(In M1–M2, missing OS `Windows.Media.Ocr` language packs conservatively route unreadable degraded non-English scans to the Not-Sure inbox rather than risking false moves; M3 introduces bundled RapidOCR packs and multi-signal ensemble voting.)*

---

## Quick Start (Windows 10 22H2 / Windows 11)

### Option A: Download Installer / Portable Zip (End Users)
Download the latest Windows `.msi`, `.exe` setup, or `ClearFolio-win-x64-portable.zip` from **GitHub Releases**, or trigger a build by pushing a version tag (`git tag v0.1.0 && git push origin v0.1.0`) to run `.github/workflows/release.yml`.

To stage a self-contained portable folder locally:
```powershell
npm --prefix app/ui run build
cargo xtask fetch-pdfium --arch win-x64
cargo build --release -p app --features custom-protocol
cargo build --release -p worker -p cli
cargo xtask stage-release --arch win-x64
# Output: dist/ClearFolio-win-x64/ (ClearFolio.exe, worker.exe, clearfolio.exe, pdfium.dll)
```

### Prerequisites (Building from Source)
- **Windows 10 (22H2+)** or **Windows 11** (`x64` or `ARM64`)
- **Rust** toolchain (`1.91+`, tested with `1.100.1`) + **MSVC Build Tools**
- **Node.js** `24+` (or `20+`) + `npm`
- **WebView2 Runtime** (preinstalled on Windows 11)

### 1. Clone, Build UI & Fetch Pinned PDFium
```powershell
git clone https://github.com/Chronos778/ClearFolio.git
cd ClearFolio

# Build the React/Tailwind frontend bundle
npm --prefix app/ui ci
npm --prefix app/ui run build

# Download and SHA-256 verify pinned PDFium (win-x64 or win-arm64)
cargo xtask fetch-pdfium --arch win-x64
```

### 2. Launch the Desktop App & System Tray
```powershell
# Launch with isolated test storage (keeps your personal AppData clean while testing)
cargo run --release -p app -- --data-dir "$env:TEMP\clearfolio-test"

# Or start minimized directly in the Windows system tray
cargo run --release -p app -- --minimized --data-dir "$env:TEMP\clearfolio-test"
```

Inside the app:
- **Folders & Setup**: Add Downloads/Desktop/Documents in one click (or browse with the native Windows folder dialog), choose `Off` / `Suggest` / `Auto`, and configure optional cloud/network opt-ins. Any folder's first scan is always a dry run.
- **Review Queue**: Inspect `original → proposed name → destination`, expand **"Why this name?"** evidence snippets, edit inline, cancel mid-batch, and confirm batches over 50 files.
- **Not-Sure Inbox**: Resolve uncertain documents with one click.
- **Skipped & Locked**: View skipped cloud-only placeholders, active sharing-violation locks, protected dev/system items, and Controlled Folder Access remediation steps.
- **History & Undo**: Expand the File Map for any batch and revert moves with verified hash + Mark of the Web restoration.

### 3. Use the CLI (`clearfolio`)
Every CLI subcommand supports `--json` and `--db <path>`:

```powershell
# Dry-run inspection of a single PDF, scan, image, or Office document
cargo run --release -p cli -- inspect "C:\path\to\invoice.pdf"
cargo run --release -p cli -- --json inspect "C:\path\to\receipt.jpg"

# Discover Known Folders (Downloads / Desktop / Documents)
cargo run --release -p cli -- folders discover

# Register and dry-scan a folder, inspect queue, apply, or undo
cargo run --release -p cli -- folders add "C:\path\to\Inbox" --mode suggest
cargo run --release -p cli -- scan "C:\path\to\Inbox"
cargo run --release -p cli -- queue list --status pending_review
cargo run --release -p cli -- queue apply --all-pending
cargo run --release -p cli -- journal list
cargo run --release -p cli -- journal undo <batch_id>

# Run the live ReadDirectoryChangesW folder watcher
cargo run --release -p cli -- watch
```

---

## Safety Guarantees

1. **Journal first:** Writes batch intent (`size`, `mtime`, `BLAKE3`) to SQLite WAL before touching files; startup crash recovery reconciles unfinished operations automatically.
2. **Never overwrites:** Name collisions append `" (2)"`, `" (3)"` case-insensitively on NTFS.
3. **Preserves Mark of the Web & timestamps:** Cross-volume copies preserve NTFS alternate data streams (`:Zone.Identifier:$DATA`) and Win32 timestamps, verifying `BLAKE3` parity before unlinking the source.
4. **NTFS name sanitisation:** Strips `<>:"/\|?*` and control characters, avoids DOS reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1–9`, `LPT1–9`), NFC-normalises Unicode, caps components at `255` UTF-16 code units, and handles `\\?\` long paths (`> 260` chars).
5. **Readiness & backoff:** Ignores `.crdownload`, `.part`, `.tmp`, `~$*`; waits for stability and opens with `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`; backs off exponentially up to ~2 minutes on sharing violations before parking visibly in the queue.
6. **Never-touch rules:** Skips `.git`, `package.json`, `Cargo.toml`, `pyproject.toml`, `go.mod`, `pom.xml`, `.sln`/`.csproj`, portable-app folders, Windows/Program Files, hidden/system files, `.lnk`/`.url`/`desktop.ini`, cloud placeholders, and network/UNC/`\\wsl$`/removable drives unless explicitly enabled.

---

## Verification & Development Gates

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --release -p app --test idle_memory -- --nocapture
cargo xtask check-privacy
cargo xtask check-brand
cargo run --release -p xtask -- eval
```

---

## Repository Layout

| Path | Purpose |
| --- | --- |
| [crates/engine](crates/engine) | Core domain library: SQLite WAL/FTS5/BLOB vectors, Win32 file ops, NTFS sanitiser, intent journal, OCR/PDF/Office extractors, rules classifier, `notify` watcher, readiness, Never-Touch & cloud policy |
| [crates/worker](crates/worker) | Isolated inference sidecar (Job Object + EcoQoS host for M3+ ML/LLM execution) |
| [crates/cli](crates/cli) | `clearfolio` CLI binary (`--json` automation and inspection) |
| [crates/evalkit](crates/evalkit) | Deterministic multilingual synthetic dataset generator and accuracy/calibration/latency/RAM evaluator |
| [crates/xtask](crates/xtask) | Repo automation (`eval`, `fetch-pdfium`, `check-privacy`, `check-brand`) |
| [app/src-tauri](app/src-tauri) | Tauri 2 native host, tray lifecycle, Win32 `IFileOpenDialog` picker, IPC commands, `idle_memory` probe |
| [app/ui](app/ui) | React 19 + TypeScript + Vite + Tailwind v4 + Motion desktop UI |
| [brand.toml](brand.toml) | Single-source identity, CLI name, URI scheme, and theme tokens |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Crate boundaries, trait abstractions, SQLite storage & process model |
| [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) | Audited license inventory for active Windows x64/ARM64 crates, npm packages, and PDFium |
| [deny.toml](deny.toml) | `cargo-deny` allowed license policy (no GPL/AGPL) |

---

## License

Licensed under the [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0). Third-party dependency licenses are catalogued in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) and enforced in CI via [deny.toml](deny.toml).
