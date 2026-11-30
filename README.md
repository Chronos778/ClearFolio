# ClearFolio

Private, on-device Windows AI file renamer and organizer.

> Single-source branding lives in [brand.toml](brand.toml). Architectural boundaries and traits live in [ARCHITECTURE.md](ARCHITECTURE.md).

## Current Milestone: M2 (Safe Sorting Loop — First Shippable Slice)

Implemented through M2:
- Cargo workspace (`engine`, `worker`, `app`, `cli`, `evalkit`, `xtask`) and React/TypeScript/Vite/Tailwind v4/Motion UI
- SQLite WAL + FTS5 + normalized BLOB vector store + schema migrations (`%LOCALAPPDATA%\ClearFolio\index.db`)
- Intent-first journal with startup crash reconciliation, verified Undo, and 200-run process-kill fault-injection suite
- Win32 file safety (`MoveFileExW` same-volume, hash-verified cross-volume copy preserving NTFS ADS `Zone.Identifier` and timestamps, `\\?\` long paths)
- Property-tested Windows/NTFS filename sanitiser (UTF-16 <= 255, NFC, reserved DOS names, trailing dots/spaces, case-insensitive collisions)
- Resident Tauri 2 tray shell that destroys the WebView2 window on close to stay under the idle memory budget
- PDF text extraction & page rasterization (`pdfium-render`), `Windows.Media.Ocr` with language enumeration/missing-pack reporting, Office XML (`docx`/`xlsx`/`pptx`), and deterministic rules/currency/date/vendor extractors + hallucination guard + naming
- Live `ReadDirectoryChangesW` (`notify`) folder watcher + 128-bit NTFS `FILE_ID_INFO` external-rename reconciliation + stability & sharing-violation exponential backoff (~2 min -> visible queue)
- Never-Touch guards (`.git`, `package.json`, `Cargo.toml`, `.sln`/`.csproj`, portable apps, hidden/system files, `.lnk`/`.url`/`desktop.ini`, temp locks), OneDrive/cloud placeholder detection (unhydrated by default), network/UNC/`\\wsl$`/removable opt-in protection, first-run dry-run + >50 batch confirmation
- Interactive desktop Review Queue (`old -> proposed -> destination`, inline editing, `"Why this name?"` evidence, bulk apply + Cancel), Not-Sure inbox, Skipped/Locked/CFA queue, Known Folder setup (`SHGetKnownFolderPath`), History File Map + Undo, and full CLI (`folders`, `scan`, `queue`, `watch`, `inspect`, `journal`, `status`, `sanitise`)
- Synthetic 715-file `/eval` generator (`evalkit`, 34.0% degraded, 6 languages, INR/USD/EUR/GBP) and `eval/baseline.json` CI regression gate

## Eval Results ([eval/baseline.json](eval/baseline.json))

| Metric | M1 Baseline (`rules + Windows.Media.Ocr`) |
| --- | --- |
| Corpus size | 715 (`243` degraded = `34.0%`) |
| Type accuracy | `98.04%` |
| Vendor exact-match | `83.61%` |
| Amount exact-match | `78.18%` |
| Date exact-match | `99.17%` |
| Auto-file precision (target >= 98%) | `100.00%` |
| Auto-file coverage | `79.02%` |
| Not-sure rate | `20.98%` |
| Latency p50 / p95 (release) | `1.90 ms` / `129.55 ms` |
| Peak working set | `20.28 MB` |

## Local Commands

```powershell
# UI build
npm --prefix app/ui install
npm --prefix app/ui run build

# Fetch pinned PDFium runtime DLL
cargo xtask fetch-pdfium --arch win-x64

# Rust checks, tests & eval
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo xtask check-privacy
cargo xtask check-brand
cargo xtask eval
```
