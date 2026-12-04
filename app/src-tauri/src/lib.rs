use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Utc;
use engine::brand;
use engine::db::{Database, IndexStats, QueueCounts, QueueStatus, SortQueueItem, UserRuleRecord};
use engine::duplicates::{DuplicateReport, detect_duplicates};
use engine::folders::{FolderMode, KnownFolderSuggestion, WatchedFolder, discover_known_folders};
use engine::intelligence::{IntelligenceStatus, discover_intelligence_status};
use engine::journal::{BatchSummary, Journal, JournalOpRecord, ReconcileReport, UndoReport};
use engine::media::LocalAudioTranscriber;
use engine::memory;
use engine::rules::compile_plain_language_rule;
use engine::safety::Win32FileOps;
use engine::sanitiser::sanitise_component;
use engine::search::{
    HybridSearchHit, LocalFeatureEmbedder, backfill_stale_embeddings,
    hybrid_search as run_hybrid_search,
};
use engine::traits::{CompiledRuleDraft, InferenceTier, Transcriber, Transcript};
use engine::watcher::{
    ApplyReport, FolderWatcher, OrganizeNowReport, ScanSummary, SortOrchestrator,
};
use engine::worker_client::{
    DEFAULT_WORKER_MEMORY_CAP_BYTES, WorkerClient, WorkerReply, resolve_worker_executable,
};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::window::{Effect, EffectsBuilder};
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use uuid::Uuid;
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
};

struct AppState {
    db: Database,
    db_path: String,
    data_dir: PathBuf,
    reconcile: ReconcileReport,
    orchestrator: Arc<SortOrchestrator>,
    watcher: FolderWatcher,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppStateDto {
    app_name: &'static str,
    cli_name: &'static str,
    tagline: &'static str,
    tier: InferenceTier,
    db_path: String,
    stats: IndexStats,
    known_folders: Vec<KnownFolderSuggestion>,
    watched_folders: Vec<WatchedFolder>,
    queue_counts: QueueCounts,
    recent_batches: Vec<BatchSummary>,
    reconcile: ReconcileReport,
    working_set_mb: f64,
    accent_light: &'static str,
    accent_dark: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddFolderResultDto {
    folder: WatchedFolder,
    scan: ScanSummary,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SanitisePreviewDto {
    input: String,
    sanitised: String,
    utf16_units: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandErrorDto {
    code: String,
    what: String,
    why: String,
    fix: String,
}

impl From<engine::error::EngineError> for CommandErrorDto {
    fn from(err: engine::error::EngineError) -> Self {
        let d = err.to_actionable();
        Self {
            code: d.code,
            what: d.what,
            why: d.why,
            fix: d.fix,
        }
    }
}

impl CommandErrorDto {
    fn internal(code: &str, what: &str, why: String, fix: &str) -> Self {
        Self {
            code: code.to_string(),
            what: what.to_string(),
            why,
            fix: fix.to_string(),
        }
    }
}

#[tauri::command]
fn get_app_state(state: State<'_, AppState>) -> Result<AppStateDto, CommandErrorDto> {
    let stats = state.db.stats()?;
    let known_folders = discover_known_folders();
    let watched_folders = state.db.list_watched_folders()?;
    let queue_counts = state.db.queue_counts()?;
    let recent_batches = Journal::list_batches(&state.db, 25)?;
    let ws_bytes = memory::process_tree_working_set_bytes(std::process::id()).unwrap_or(0);
    let tier = discover_intelligence_status(None).active_tier;
    Ok(AppStateDto {
        app_name: brand::APP_NAME,
        cli_name: brand::CLI_NAME,
        tagline: brand::TAGLINE,
        tier,
        db_path: state.db_path.clone(),
        stats,
        known_folders,
        watched_folders,
        queue_counts,
        recent_batches,
        reconcile: state.reconcile.clone(),
        working_set_mb: ws_bytes as f64 / (1024.0 * 1024.0),
        accent_light: brand::ACCENT_LIGHT,
        accent_dark: brand::ACCENT_DARK,
    })
}

#[tauri::command]
async fn pick_folder(window: WebviewWindow) -> Result<Option<String>, CommandErrorDto> {
    let owner_bits = window.hwnd().ok().map(|h| h.0 as isize);
    let (tx, rx) = std::sync::mpsc::channel();
    let app_handle = window.app_handle().clone();
    app_handle
        .run_on_main_thread(move || {
            let res = open_native_folder_dialog(owner_bits);
            let _ = tx.send(res);
        })
        .map_err(|e| {
            CommandErrorDto::internal(
                "E_DIALOG_DISPATCH",
                "Could not open folder picker on UI thread.",
                e.to_string(),
                "Retry selecting a folder.",
            )
        })?;

    tauri::async_runtime::spawn_blocking(move || {
        rx.recv().map_err(|e| {
            CommandErrorDto::internal(
                "E_DIALOG_JOIN",
                "Folder picker task failed.",
                e.to_string(),
                "Retry selecting a folder.",
            )
        })?
    })
    .await
    .map_err(|e| {
        CommandErrorDto::internal(
            "E_DIALOG_JOIN",
            "Folder picker task failed.",
            e.to_string(),
            "Retry selecting a folder.",
        )
    })?
}

fn open_native_folder_dialog(owner_bits: Option<isize>) -> Result<Option<String>, CommandErrorDto> {
    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let should_uninit = init_hr.is_ok();

        let result = (|| -> windows::core::Result<Option<String>> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
            let opts = dialog.GetOptions()?;
            dialog.SetOptions(opts | FOS_PICKFOLDERS)?;
            let owner = owner_bits.map(|raw| HWND(raw as *mut core::ffi::c_void));
            match dialog.Show(owner) {
                Ok(()) => {
                    let item = dialog.GetResult()?;
                    let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                    let path_str = pwstr.to_string()?;
                    CoTaskMemFree(Some(pwstr.0 as *const _));
                    Ok(Some(path_str))
                }
                Err(e) if e.code() == windows::core::HRESULT::from_win32(ERROR_CANCELLED.0) => {
                    Ok(None)
                }
                Err(e) => Err(e),
            }
        })();

        if should_uninit {
            CoUninitialize();
        }

        result.map_err(|e| {
            CommandErrorDto::internal(
                "E_FOLDER_PICKER",
                "Could not open Windows folder selection dialog.",
                e.to_string(),
                "Try entering the folder path manually or restarting the app.",
            )
        })
    }
}

#[tauri::command]
async fn add_watched_folder(
    state: State<'_, AppState>,
    path: String,
    mode: String,
    include_subfolders: bool,
    allow_network_or_removable: bool,
    hydrate_cloud_placeholders: bool,
    destination_root: Option<String>,
) -> Result<AddFolderResultDto, CommandErrorDto> {
    let mode_enum = FolderMode::parse(&mode)?;
    let orch = Arc::clone(&state.orchestrator);
    let dest = destination_root.filter(|s| !s.trim().is_empty());
    let folder = orch.add_watched_folder(
        PathBuf::from(&path).as_path(),
        mode_enum,
        include_subfolders,
        allow_network_or_removable,
        hydrate_cloud_placeholders,
        dest.as_deref(),
    )?;
    state.watcher.sync_watches();
    let fid = folder.id;
    let scan = tauri::async_runtime::spawn_blocking(move || orch.scan_folder(fid, true))
        .await
        .map_err(|e| {
            CommandErrorDto::internal(
                "E_SCAN_TASK",
                "Background folder scan task failed.",
                e.to_string(),
                "Click Scan now to retry.",
            )
        })??;
    Ok(AddFolderResultDto { folder, scan })
}

#[tauri::command]
fn update_folder_mode(
    state: State<'_, AppState>,
    folder_id: i64,
    mode: String,
) -> Result<WatchedFolder, CommandErrorDto> {
    let mode_enum = FolderMode::parse(&mode)?;
    let folder = state
        .orchestrator
        .update_folder_mode(folder_id, mode_enum)?;
    state.watcher.sync_watches();
    Ok(folder)
}

#[tauri::command]
fn update_folder_options(
    state: State<'_, AppState>,
    folder_id: i64,
    include_subfolders: bool,
    allow_network_or_removable: bool,
    hydrate_cloud_placeholders: bool,
    destination_root: Option<String>,
) -> Result<WatchedFolder, CommandErrorDto> {
    let dest = destination_root.filter(|s| !s.trim().is_empty());
    let folder = state.orchestrator.update_folder_options(
        folder_id,
        include_subfolders,
        allow_network_or_removable,
        hydrate_cloud_placeholders,
        dest.as_deref(),
    )?;
    state.watcher.sync_watches();
    Ok(folder)
}

#[tauri::command]
fn remove_watched_folder(
    state: State<'_, AppState>,
    folder_id: i64,
) -> Result<(), CommandErrorDto> {
    state.orchestrator.remove_folder(folder_id)?;
    state.watcher.sync_watches();
    Ok(())
}

#[tauri::command]
fn confirm_folder_first_run(
    state: State<'_, AppState>,
    folder_id: i64,
) -> Result<(), CommandErrorDto> {
    state
        .orchestrator
        .confirm_folder_first_run(folder_id)
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
async fn scan_watched_folder(
    state: State<'_, AppState>,
    folder_id: i64,
) -> Result<ScanSummary, CommandErrorDto> {
    let orch = Arc::clone(&state.orchestrator);
    tauri::async_runtime::spawn_blocking(move || orch.scan_folder(folder_id, true))
        .await
        .map_err(|e| {
            CommandErrorDto::internal(
                "E_SCAN_TASK",
                "Folder scan task failed.",
                e.to_string(),
                "Retry scanning the folder.",
            )
        })?
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
async fn scan_all_folders(state: State<'_, AppState>) -> Result<Vec<ScanSummary>, CommandErrorDto> {
    let orch = Arc::clone(&state.orchestrator);
    tauri::async_runtime::spawn_blocking(move || orch.scan_all_active(true))
        .await
        .map_err(|e| {
            CommandErrorDto::internal(
                "E_SCAN_TASK",
                "Workspace scan task failed.",
                e.to_string(),
                "Retry scanning active folders.",
            )
        })?
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn list_queue_items(
    state: State<'_, AppState>,
    folder_id: Option<i64>,
    status: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<SortQueueItem>, CommandErrorDto> {
    let parsed_status = match status.as_deref() {
        Some(s) if !s.trim().is_empty() && s != "all" => Some(QueueStatus::parse(s)?),
        _ => None,
    };
    state
        .db
        .list_queue_items(folder_id, parsed_status, limit.unwrap_or(200))
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn edit_queue_item(
    state: State<'_, AppState>,
    queue_id: String,
    edited_name: Option<String>,
    edited_dest_dir: Option<String>,
) -> Result<(), CommandErrorDto> {
    state
        .db
        .edit_queue_item(
            &queue_id,
            edited_name.filter(|s| !s.trim().is_empty()),
            edited_dest_dir.filter(|s| !s.trim().is_empty()),
        )
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
async fn apply_queue_items(
    app: AppHandle,
    state: State<'_, AppState>,
    queue_ids: Vec<String>,
    confirm_large_batch: bool,
) -> Result<ApplyReport, CommandErrorDto> {
    let orch = Arc::clone(&state.orchestrator);
    tauri::async_runtime::spawn_blocking(move || {
        let cb = |progress: engine::watcher::SortProgress| {
            let _ = app.emit("sort-progress", progress);
        };
        orch.apply_queue_items(&queue_ids, confirm_large_batch, Some(&cb))
    })
    .await
    .map_err(|e| {
        CommandErrorDto::internal(
            "E_APPLY_TASK",
            "Sorting apply task failed.",
            e.to_string(),
            "Verify disk permissions and retry.",
        )
    })?
    .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn cancel_sorting(state: State<'_, AppState>) {
    state.orchestrator.request_cancel();
}

#[tauri::command]
async fn resolve_not_sure_item(
    state: State<'_, AppState>,
    queue_id: String,
    edited_name: Option<String>,
    edited_dest_dir: Option<String>,
    apply_now: bool,
) -> Result<Option<ApplyReport>, CommandErrorDto> {
    let orch = Arc::clone(&state.orchestrator);
    let name_clean = edited_name.filter(|s| !s.trim().is_empty());
    let dest_clean = edited_dest_dir.filter(|s| !s.trim().is_empty());
    tauri::async_runtime::spawn_blocking(move || {
        orch.resolve_not_sure_item(&queue_id, name_clean, dest_clean, apply_now)
    })
    .await
    .map_err(|e| {
        CommandErrorDto::internal(
            "E_RESOLVE_TASK",
            "Could not resolve Not-Sure item.",
            e.to_string(),
            "Retry approving the item.",
        )
    })?
    .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn dismiss_queue_item(state: State<'_, AppState>, queue_id: String) -> Result<(), CommandErrorDto> {
    state
        .orchestrator
        .dismiss_queue_item(&queue_id)
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn requeue_item(state: State<'_, AppState>, queue_id: String) -> Result<(), CommandErrorDto> {
    state
        .orchestrator
        .requeue_item(&queue_id)
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn get_batch_ops(
    state: State<'_, AppState>,
    batch_id: String,
) -> Result<Vec<JournalOpRecord>, CommandErrorDto> {
    Journal::batch_ops(&state.db, &batch_id).map_err(CommandErrorDto::from)
}

#[tauri::command]
fn sanitise_preview(input: String) -> SanitisePreviewDto {
    let sanitised = sanitise_component(&input);
    let utf16_units = sanitised.encode_utf16().count();
    SanitisePreviewDto {
        input,
        sanitised,
        utf16_units,
    }
}

#[tauri::command]
fn undo_batch(state: State<'_, AppState>, batch_id: String) -> Result<UndoReport, CommandErrorDto> {
    let fs = Win32FileOps;
    Journal::undo_batch(&state.db, &fs, &batch_id).map_err(CommandErrorDto::from)
}

#[tauri::command]
fn list_rules(state: State<'_, AppState>) -> Result<Vec<UserRuleRecord>, CommandErrorDto> {
    state
        .db
        .list_user_rules(false)
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn preview_compile_rule(plain_language: String) -> Result<CompiledRuleDraft, CommandErrorDto> {
    compile_plain_language_rule(&plain_language).map_err(CommandErrorDto::from)
}

#[tauri::command]
fn compile_and_add_rule(
    state: State<'_, AppState>,
    plain_language: String,
    name: Option<String>,
    priority: Option<i64>,
) -> Result<UserRuleRecord, CommandErrorDto> {
    if plain_language.trim().chars().count() > 500 {
        return Err(CommandErrorDto::internal(
            "E_RULE_TOO_LONG",
            "Rule text is too long (maximum 500 characters).",
            "Long rule descriptions cannot be compiled safely.".to_string(),
            "Shorten the rule to a concise single sentence.",
        ));
    }
    let draft = compile_plain_language_rule(&plain_language).map_err(CommandErrorDto::from)?;
    let now = Utc::now().to_rfc3339();
    let rule_name = name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| plain_language.trim().chars().take(42).collect());
    let rec = UserRuleRecord {
        id: Uuid::new_v4().to_string(),
        name: rule_name,
        plain_language: draft.description,
        rule_json: draft.rule_json.to_string(),
        enabled: true,
        priority: priority.unwrap_or(100),
        created_at: now.clone(),
        updated_at: now,
    };
    state
        .db
        .insert_user_rule(&rec)
        .map_err(CommandErrorDto::from)?;
    Ok(rec)
}

#[tauri::command]
fn toggle_rule(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<bool, CommandErrorDto> {
    state
        .db
        .set_user_rule_enabled(&id, enabled)
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn delete_rule(state: State<'_, AppState>, id: String) -> Result<bool, CommandErrorDto> {
    state
        .db
        .delete_user_rule(&id)
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn get_intelligence_status() -> IntelligenceStatus {
    discover_intelligence_status(None)
}

#[tauri::command]
fn hybrid_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<HybridSearchHit>, CommandErrorDto> {
    let embedder = LocalFeatureEmbedder::new();
    run_hybrid_search(&state.db, &query, limit.unwrap_or(25), &embedder)
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn reindex_embeddings(state: State<'_, AppState>) -> Result<usize, CommandErrorDto> {
    let embedder = LocalFeatureEmbedder::new();
    backfill_stale_embeddings(&state.db, &embedder).map_err(CommandErrorDto::from)
}

#[tauri::command]
fn find_duplicates(
    state: State<'_, AppState>,
    threshold: Option<f32>,
) -> Result<DuplicateReport, CommandErrorDto> {
    detect_duplicates(&state.db, threshold.unwrap_or(0.94)).map_err(CommandErrorDto::from)
}

#[tauri::command]
fn transcribe_audio(path: String) -> Result<Transcript, CommandErrorDto> {
    let transcriber = LocalAudioTranscriber::new();
    transcriber
        .transcribe(&PathBuf::from(path))
        .map_err(CommandErrorDto::from)
}

#[tauri::command]
async fn organize_folder_now(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_id: i64,
) -> Result<OrganizeNowReport, CommandErrorDto> {
    let orch = Arc::clone(&state.orchestrator);
    tauri::async_runtime::spawn_blocking(move || {
        orch.organize_folder_now(
            folder_id,
            Some(&|progress| {
                let _ = app.emit("sort-progress", progress);
            }),
        )
    })
    .await
    .map_err(|e| {
        CommandErrorDto::internal(
            "E_ORGANIZE_TASK",
            "Could not organize folder.",
            e.to_string(),
            "Retry organizing the folder.",
        )
    })?
    .map_err(CommandErrorDto::from)
}

#[tauri::command]
fn open_path_in_explorer(path: String) -> Result<(), CommandErrorDto> {
    let target = PathBuf::from(&path);
    let dir_or_file = if target.exists() {
        target
    } else if let Some(parent) = target.parent().filter(|p| p.exists()) {
        parent.to_path_buf()
    } else {
        return Err(CommandErrorDto::internal(
            "E_PATH_NOT_FOUND",
            "Path does not exist.",
            format!("Could not find '{}'.", path),
            "Refresh the folder view.",
        ));
    };

    #[cfg(windows)]
    {
        let canonical = std::fs::canonicalize(&dir_or_file).unwrap_or(dir_or_file.clone());
        let raw = canonical.to_string_lossy();
        let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string();
        if clean.starts_with(r"\\") {
            return Err(CommandErrorDto::internal(
                "E_REMOTE_PATH_BLOCKED",
                "Cannot open network UNC paths directly.",
                format!("Blocked remote path '{clean}'."),
                "Open local drive paths only.",
            ));
        }
        let mut cmd = std::process::Command::new("explorer.exe");
        if dir_or_file.is_file() {
            cmd.arg(format!("/select,{clean}"));
        } else {
            cmd.arg(&clean);
        }
        let _ = cmd.spawn().map_err(|e| {
            CommandErrorDto::internal(
                "E_EXPLORER",
                "Could not open Windows Explorer.",
                e.to_string(),
                "Open the folder manually in File Explorer.",
            )
        })?;
    }
    Ok(())
}

#[tauri::command]
async fn ping_worker() -> Result<WorkerReply, CommandErrorDto> {
    tauri::async_runtime::spawn_blocking(move || {
        let exe = resolve_worker_executable().ok_or_else(|| {
            CommandErrorDto::internal(
                "E_WORKER_MISSING",
                "Worker sidecar binary not found.",
                "Could not locate worker.exe next to the application binary.".to_string(),
                "Build the worker binary (`cargo build -p worker`) or reinstall ClearFolio.",
            )
        })?;
        let mut client = WorkerClient::spawn(&exe, DEFAULT_WORKER_MEMORY_CAP_BYTES)
            .map_err(CommandErrorDto::from)?;
        let reply = client.ping().map_err(CommandErrorDto::from)?;
        let _ = client.shutdown();
        Ok(reply)
    })
    .await
    .map_err(|e| {
        CommandErrorDto::internal(
            "E_WORKER_TASK",
            "Worker ping task failed.",
            e.to_string(),
            "Retry pinging the worker sidecar.",
        )
    })?
}

#[tauri::command]
fn destroy_main_window(app: AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.destroy();
    }
}

fn open_or_focus_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }

    let webview_data = app.state::<AppState>().data_dir.join("webview");
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title(brand::APP_NAME)
        .data_directory(webview_data)
        .inner_size(1160.0, 760.0)
        .min_inner_size(820.0, 580.0)
        .center()
        .visible(true)
        .effects(
            EffectsBuilder::new()
                .effects([Effect::Mica, Effect::Acrylic])
                .build(),
        );

    let _ = builder.build();
}

fn setup_tray(app: &AppHandle, quitting: Arc<AtomicBool>) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(
        app,
        "open",
        format!("Open {}", brand::APP_NAME),
        true,
        None::<&str>,
    )?;
    let scan_item = MenuItem::with_id(app, "scan", "Scan watched folders now", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open_item, &scan_item, &quit_item])?;

    let mut tray = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip(format!(
            "{} — Private on-device file organizer",
            brand::APP_NAME
        ))
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "open" => open_or_focus_main_window(app),
            "scan" => app.state::<AppState>().watcher.trigger_scan(None),
            "quit" => {
                quitting.store(true, Ordering::SeqCst);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                open_or_focus_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        tray = tray.icon(icon);
    }

    tray.build(app)?;
    Ok(())
}

fn parse_data_dir_arg() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            return args.next().map(PathBuf::from);
        }
        if let Some(val) = arg.strip_prefix("--data-dir=") {
            return Some(PathBuf::from(val));
        }
    }
    None
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let data_dir = match parse_data_dir_arg() {
        Some(dir) => dir,
        None => brand::local_app_data_dir().expect("failed to resolve LocalAppData dir"),
    };
    let db_path = data_dir.join("index.db");
    let db = Database::open(&db_path).expect("failed to open index.db");
    let fs = Win32FileOps;
    let reconcile = Journal::reconcile_unfinished(&db, &fs)
        .expect("failed to reconcile unfinished journal operations");
    let orchestrator = Arc::new(SortOrchestrator::new(db.clone()));
    let watcher = FolderWatcher::start(Arc::clone(&orchestrator))
        .expect("failed to initialize folder watcher");

    let quitting = Arc::new(AtomicBool::new(false));
    let quitting_setup = Arc::clone(&quitting);
    let quitting_events = Arc::clone(&quitting);
    let start_minimized = std::env::args().any(|a| a == "--minimized");

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            open_or_focus_main_window(app);
        }))
        .manage(AppState {
            db,
            db_path: db_path.display().to_string(),
            data_dir,
            reconcile,
            orchestrator,
            watcher,
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            pick_folder,
            add_watched_folder,
            update_folder_mode,
            update_folder_options,
            remove_watched_folder,
            confirm_folder_first_run,
            scan_watched_folder,
            scan_all_folders,
            list_queue_items,
            edit_queue_item,
            apply_queue_items,
            cancel_sorting,
            resolve_not_sure_item,
            dismiss_queue_item,
            requeue_item,
            get_batch_ops,
            sanitise_preview,
            undo_batch,
            list_rules,
            preview_compile_rule,
            compile_and_add_rule,
            toggle_rule,
            delete_rule,
            get_intelligence_status,
            ping_worker,
            hybrid_search,
            reindex_embeddings,
            find_duplicates,
            transcribe_audio,
            organize_folder_now,
            open_path_in_explorer,
            destroy_main_window
        ])
        .setup(move |app| {
            setup_tray(app.handle(), Arc::clone(&quitting_setup))?;
            if !start_minimized {
                open_or_focus_main_window(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Tauri application");

    app.run(move |_app_handle, event| {
        if let RunEvent::ExitRequested { api, code, .. } = event
            && code.is_none()
            && !quitting_events.load(Ordering::SeqCst)
        {
            // Keep tray + engine resident after the last WebView2 window is destroyed.
            api.prevent_exit();
        }
    });
}
