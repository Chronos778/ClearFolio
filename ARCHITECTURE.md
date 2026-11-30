# Architecture

> Single-source branding lives in [brand.toml](brand.toml). No user file contents or network telemetry ever leave the device; `engine` and `worker` compile with zero HTTP-client dependencies (enforced in CI via `cargo tree`).

## 1. Crate Topology

| Crate | Path | Purpose | Network | UI |
| --- | --- | --- | --- | --- |
| `engine` | `crates/engine` | Pure core domain logic: traits, SQLite WAL + FTS5 + vector store, intent journal & Undo, Win32 file safety, filename sanitiser, rule/decision pipeline | **Forbidden** | None |
| `worker` | `crates/worker` | Out-of-process inference sidecar (LLM, Whisper, ONNX, OCR/PDF rasterisation) running inside a Windows Job Object with EcoQoS and idle teardown | **Forbidden** | None |
| `app` | `app/src-tauri` | Tauri 2 shell: resident system tray, single-instance lock, IPC bridge, on-demand WebView2 lifecycle (`destroy()` on close), model downloader & updater (M6) | Controlled (downloads/updates/licensing only) | React + Vite + Tailwind v4 + Motion |
| `cli` | `crates/cli` | CLI binary (`--json`), Task-Scheduler & URI-scheme entrypoint | None in M0 | Stdout / JSON |
| `evalkit` | `crates/evalkit` | Synthetic + augmented evaluation dataset generator, accuracy/calibration/latency/RAM harness, regression gate | None | None |
| `xtask` | `crates/xtask` | Workspace automation (`eval`, `check-privacy`, `check-brand`, `fault-inject`) | None | None |

## 2. Process & Memory Model

```text
+---------------------------------------------------------------+
| App Shell (resident tray + engine, target <= 80 MB idle)       |
|  - Tray icon + engine SQLite WAL + folder watcher (M2+)       |
|  - Single-instance lock (tauri-plugin-single-instance)        |
|  - WebView2 window created on demand;                         |
|    explicitly WebviewWindow::destroy() on close               |
+-------------------------------+-------------------------------+
                                | Named pipe / framed stdio IPC
                                v
+---------------------------------------------------------------+
| Worker Sidecar (spawned on demand, killed after idle)          |
|  - Below-normal priority + EcoQoS (background jobs)           |
|  - Windows Job Object: KILL_ON_JOB_CLOSE + hard memory cap    |
|  - Hosts PDFium, ONNX Runtime, Whisper, llama.cpp             |
|  - Crash-isolated: restartable without taking down tray/app   |
+---------------------------------------------------------------+
```

- **Why destroy-on-close**: Hiding a Tauri WebView2 window leaves `msedgewebview2.exe` renderer and GPU subprocesses resident at ~150–300+ MB. Destroying the `WebviewWindow` releases WebView2 completely while keeping the Rust tray and `engine` resident under the 80 MB budget.
- **Worker isolation**: Model loading and inference happen exclusively in `worker` so a native OOM or driver fault in CUDA/DirectML/Vulkan/PDFium/llama.cpp never corrupts the journal or terminates the tray process.

## 3. Core Abstractions (`engine::traits`)

Every platform and AI subsystem sits behind a trait so backends can be swapped or mocked cleanly in tests:

- `Extractor`: Extracts raw text, metadata, and structured fields from a container (PDF text layer, Office XML, audio/image metadata).
- `OcrEngine`: Discovers installed/available languages, reports missing language packs explicitly, and recognizes text + per-block confidence from rasterized pages or images.
- `Transcriber`: Performs VAD-gated speech-to-text with segment timestamps.
- `LocalLlm`: Produces grammar-constrained JSON classifications, extracted fields, and natural-language rule compilations.
- `Embedder`: Generates L2-normalized vector embeddings for text and images along with `model_id` and dimensionality.
- `VectorIndex`: Stores and queries embeddings for hybrid search. M0 chooses **brute-force cosine over normalized `f32`/`i8` `BLOB`s in SQLite** (see §4).
- `FileOps`: Abstracts safe filesystem primitives (`Win32FileOps` in production, fault-injectable/in-memory or temp-root adapters in tests).

## 4. Storage Layout (`%LOCALAPPDATA%\<APP_NAME>\`)

- `index.db` — SQLite in `WAL` mode (`synchronous = NORMAL`, `foreign_keys = ON`):
  - `schema_migrations`: deterministic versioned DDL migrations.
  - `files`: tracked files keyed on NTFS volume serial + 128-bit/64-bit file ID, path, size, mtime, `blake3`, inferred type, extracted metadata JSON.
  - `files_fts`: `FTS5` virtual table synchronized with `files` for BM25 keyword search (fused via Reciprocal Rank Fusion in M4).
  - `embeddings`: `(file_id, modality, model_id, dims, norm_vec BLOB)` for brute-force cosine similarity search.
    - **Justification vs `sqlite-vec`**: `sqlite-vec` (`0.1.7-alpha.2`) is pre-1.0 alpha and uses brute-force scanning without HNSW. Storing normalized `BLOB`s in standard SQLite tables avoids unsafe `sqlite3_auto_extension` FFI and `vec0` schema constraints across `x64`/`aarch64-pc-windows-msvc`, keeps vector rows transactional with `files`/`FTS5`, enables trivial incremental re-embedding via `WHERE model_id != ?`, and scans tens of thousands of vectors in single-digit milliseconds in Rust.
  - `batches` & `journal_ops`: Write-ahead intent log (`Planned` → `InProgress` → `Completed` / `Failed` / `Undone`) recording `batch_id`, `source_path`, `dest_path`, `size_bytes`, `mtime_ns`, `blake3`, `cross_volume`, and `error_msg`.

## 5. File Safety Guarantees (M0 Foundation)

1. **Intent-first journal**: Every move/rename writes `Planned` to SQLite before touching the filesystem, transitions through `InProgress` to `Completed`, and reconciles unfinished operations on startup.
2. **Never overwrite**: Collisions deterministically append `" (2)"`, `" (3)"`, etc. via case-insensitive probing on Windows.
3. **Same-volume vs cross-volume**: Same-volume moves use `MoveFileExW` (without `MOVEFILE_REPLACE_EXISTING`). Cross-volume moves copy file data + NTFS alternate data streams (preserving `Zone.Identifier` / Mark of the Web) + Win32 file timestamps, verify `blake3` digest parity on the destination, flush, and only then unlink the source.
4. **Undo verification**: Inverse operations check that the file still exists at `dest_path` and matches expected size/hash before moving back; externally moved/edited files are reported rather than overwritten.
5. **Filename sanitiser**: Enforces NTFS/Win32 constraints (`<>:"/\|?*`, control characters, DOS reserved device names `CON`/`PRN`/`AUX`/`NUL`/`COM1–9`/`LPT1–9` with or without extensions, trailing dots/spaces, NFC normalization, ≤255 UTF-16 code units per component, `\\?\` long-path support).
