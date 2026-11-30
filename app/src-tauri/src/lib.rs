use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use engine::brand;
use engine::db::{Database, IndexStats};
use engine::journal::{BatchSummary, Journal, ReconcileReport, UndoReport};
use engine::memory;
use engine::safety::Win32FileOps;
use engine::sanitiser::sanitise_component;
use engine::traits::InferenceTier;
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::window::{Effect, EffectsBuilder};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};

struct AppState {
    db: Database,
    db_path: String,
    data_dir: PathBuf,
    reconcile: ReconcileReport,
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
    recent_batches: Vec<BatchSummary>,
    reconcile: ReconcileReport,
    working_set_mb: f64,
    accent_light: &'static str,
    accent_dark: &'static str,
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

#[tauri::command]
fn get_app_state(state: State<'_, AppState>) -> Result<AppStateDto, CommandErrorDto> {
    let stats = state.db.stats()?;
    let recent_batches = Journal::list_batches(&state.db, 25)?;
    let ws_bytes = memory::process_tree_working_set_bytes(std::process::id()).unwrap_or(0);
    Ok(AppStateDto {
        app_name: brand::APP_NAME,
        cli_name: brand::CLI_NAME,
        tagline: brand::TAGLINE,
        tier: InferenceTier::Lite,
        db_path: state.db_path.clone(),
        stats,
        recent_batches,
        reconcile: state.reconcile.clone(),
        working_set_mb: ws_bytes as f64 / (1024.0 * 1024.0),
        accent_light: brand::ACCENT_LIGHT,
        accent_dark: brand::ACCENT_DARK,
    })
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
        .inner_size(1040.0, 720.0)
        .min_inner_size(760.0, 560.0)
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
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open_item, &quit_item])?;

    let mut tray = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip(brand::APP_NAME)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "open" => open_or_focus_main_window(app),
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
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            sanitise_preview,
            undo_batch,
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
