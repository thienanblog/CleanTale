//! Tauri shell around `cleantale-core`. The webview only ever sends group ids; every path comes
//! from the built-in rule catalog and the resolved roots on this side.

#[cfg(target_os = "macos")]
mod macos;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use cleantale_core::catalog::{Catalog, Platform, Rule};
use cleantale_core::clean::{self, CleanReport, Mode};
use cleantale_core::history::{self, HistoryEntry};
use cleantale_core::remover::SystemRemover;
use cleantale_core::roots::Roots;
use cleantale_core::scan::{self, RunningApps, ScanReport};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

struct AppState {
    catalog: Catalog,
    /// The last scan. `clean` only accepts groups from it.
    last_scan: Mutex<Option<ScanReport>>,
    data_dir: PathBuf,
    history_file: PathBuf,
}

fn platform() -> Result<Platform, String> {
    Platform::current().ok_or_else(|| "This platform is not supported".to_string())
}

/// Names that identify running apps. Cache folders named after one are skipped so we never pull
/// files from under a running app.
fn running_apps() -> RunningApps {
    #[cfg(target_os = "macos")]
    return macos::running_apps();
    #[cfg(not(target_os = "macos"))]
    RunningApps::new()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccessStatus {
    /// The app runs in App Sandbox (store build) and needs a folder grant.
    sandboxed: bool,
    /// The cache folders can be read now.
    ready: bool,
}

#[tauri::command]
fn access_status() -> AccessStatus {
    #[cfg(target_os = "macos")]
    return AccessStatus { sandboxed: macos::sandboxed(), ready: macos::library_readable() };
    #[cfg(not(target_os = "macos"))]
    AccessStatus { sandboxed: false, ready: true }
}

/// Shows the folder picker so the user can grant ~/Library. Returns "granted", "cancelled" or
/// "wrongFolder". The panel texts come from the UI so they follow the chosen language.
#[tauri::command]
async fn request_access(app: AppHandle, state: State<'_, AppState>, message: String, prompt: String) -> Result<String, String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, state, message, prompt);
        return Ok("granted".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        let data_dir = state.data_dir.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        app.run_on_main_thread(move || {
            let result = match objc2::MainThreadMarker::new() {
                Some(mtm) => macos::request_access(mtm, &data_dir, &message, &prompt),
                None => Err("not on the main thread".to_string()),
            };
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
        let outcome = tauri::async_runtime::spawn_blocking(move || rx.recv())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())??;
        serde_json::to_value(outcome)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .ok_or_else(|| "bad outcome".to_string())
    }
}

/// Display names of installed apps, keyed by cache folder name (bundle id).
#[tauri::command]
async fn app_names(app: AppHandle, names: Vec<String>) -> Result<HashMap<String, String>, String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, names);
        return Ok(HashMap::new());
    }
    #[cfg(target_os = "macos")]
    {
        // AppKit lookups run on the main thread.
        let (tx, rx) = std::sync::mpsc::channel();
        app.run_on_main_thread(move || {
            let _ = tx.send(macos::app_names(&names));
        })
        .map_err(|e| e.to_string())?;
        tauri::async_runtime::spawn_blocking(move || rx.recv())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    }
}

#[tauri::command]
async fn scan(state: State<'_, AppState>) -> Result<ScanReport, String> {
    let platform = platform()?;
    let catalog = state.catalog.clone();
    let report = tauri::async_runtime::spawn_blocking(move || {
        scan::scan(&catalog, platform, &Roots::system(), &running_apps(), SystemTime::now())
    })
    .await
    .map_err(|e| e.to_string())?;
    *state.last_scan.lock().map_err(|e| e.to_string())? = Some(report.clone());
    Ok(report)
}

/// Always moves to the Trash. The webview cannot ask for permanent deletion; if that is offered
/// later it needs its own native confirmation bound to the reviewed selection.
#[tauri::command]
async fn clean(state: State<'_, AppState>, group_ids: Vec<String>) -> Result<CleanReport, String> {
    let platform = platform()?;
    // Take the scan out so a second clean needs a new scan.
    let last_scan = state
        .last_scan
        .lock()
        .map_err(|e| e.to_string())?
        .take()
        .ok_or_else(|| "Scan again before cleaning".to_string())?;
    let catalog = state.catalog.clone();
    let report = tauri::async_runtime::spawn_blocking(move || {
        clean::clean(&clean::Request {
            catalog: &catalog,
            platform,
            roots: &Roots::system(),
            last_scan: &last_scan,
            group_ids: &group_ids,
            mode: Mode::Trash,
            remover: &SystemRemover::new(),
            running: &running_apps,
            now: SystemTime::now(),
        })
    })
    .await
    .map_err(|e| e.to_string())?;
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if report.removed_items > 0 || !report.failures.is_empty() {
        // Files are already gone; a history write error must not hide that from the user.
        if let Err(e) = history::append(&state.history_file, &HistoryEntry::from_report(&report, at)) {
            eprintln!("history: {e}");
        }
    }
    Ok(report)
}

/// The rules for this platform, so the UI can show each rule's title and explanation.
#[tauri::command]
fn rules(state: State<'_, AppState>) -> Result<Vec<Rule>, String> {
    let platform = platform()?;
    Ok(state.catalog.for_platform(platform).cloned().collect())
}

#[tauri::command]
fn history(state: State<'_, AppState>) -> Result<Vec<HistoryEntry>, String> {
    history::read(&state.history_file).map_err(|e| e.to_string())
}

/// The standard macOS menu with "Settings…" (⌘,) added to the app menu after "About".
/// Windows gets no menu bar; settings stay reachable from the sidebar there.
#[cfg(target_os = "macos")]
fn app_menu(handle: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, MenuItemKind, PredefinedMenuItem};
    let menu = Menu::default(handle)?;
    if let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() {
        let settings = MenuItem::with_id(handle, SETTINGS_MENU_ID, "Settings…", true, Some("CmdOrCtrl+,"))?;
        app_menu.insert_items(&[&settings, &PredefinedMenuItem::separator(handle)?], 2)?;
    }
    Ok(menu)
}

const SETTINGS_MENU_ID: &str = "settings";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(app_menu);
    builder
        .on_menu_event(|app, event| {
            if event.id() == SETTINGS_MENU_ID {
                let _ = app.emit("open-settings", ());
            }
        })
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            #[cfg(target_os = "macos")]
            macos::restore_access(&data_dir);
            app.manage(AppState {
                catalog: Catalog::builtin(),
                last_scan: Mutex::new(None),
                history_file: data_dir.join("history.jsonl"),
                data_dir,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![access_status, request_access, app_names, scan, clean, rules, history])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
