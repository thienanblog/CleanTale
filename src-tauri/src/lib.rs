//! Tauri shell around `cleantale-core`. The webview only ever sends group ids; every path comes
//! from the built-in rule catalog and the resolved roots on this side.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use cleantale_core::catalog::{Catalog, Platform, Rule};
use cleantale_core::clean::{self, CleanReport, Mode};
use cleantale_core::history::{self, HistoryEntry};
use cleantale_core::remover::SystemRemover;
use cleantale_core::roots::Roots;
use cleantale_core::scan::{self, RunningApps, ScanReport};
use tauri::{Manager, State};

struct AppState {
    catalog: Catalog,
    /// The last scan. `clean` only accepts groups from it.
    last_scan: Mutex<Option<ScanReport>>,
    history_file: PathBuf,
}

fn platform() -> Result<Platform, String> {
    Platform::current().ok_or_else(|| "This platform is not supported".to_string())
}

/// Names that identify running apps (macOS). Cache folders named after one are skipped so we
/// never pull files from under a running app.
#[cfg(target_os = "macos")]
fn running_apps() -> RunningApps {
    use objc2_app_kit::NSWorkspace;
    let mut set = RunningApps::new();
    for app in NSWorkspace::sharedWorkspace().runningApplications().iter() {
        let id = app.bundleIdentifier().map(|s| s.to_string());
        let name = app.localizedName().map(|s| s.to_string());
        scan::add_running_app(&mut set, id.as_deref(), name.as_deref());
    }
    set
}

#[cfg(not(target_os = "macos"))]
fn running_apps() -> RunningApps {
    RunningApps::new()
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let history_file = app.path().app_data_dir()?.join("history.jsonl");
            app.manage(AppState { catalog: Catalog::builtin(), last_scan: Mutex::new(None), history_file });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![scan, clean, rules, history])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
