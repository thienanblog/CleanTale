//! Tauri shell around `cleantale-core`. The webview only ever sends group ids; every path comes
//! from the built-in rule catalog and the resolved roots on this side.

mod analysis;
mod duplicates;
#[cfg(target_os = "macos")]
mod macos;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cleantale_core::breakdown::{self, Breakdown};
use cleantale_core::catalog::{Catalog, Platform, RootKind, Rule};
use cleantale_core::clean::{self, CleanReport, Mode};
use cleantale_core::disk::{self, DiskSpace};
use cleantale_core::history::{self, HistoryEntry};
use cleantale_core::remover::SystemRemover;
use cleantale_core::roots::{real_home_dir, Roots};
use cleantale_core::scan::{self, Location, Options, Progress, RunningApps, ScanMode, ScanReport, Scope};
use cleantale_core::session::ScanSession;
use cleantale_core::summary::{self, ScanSummary};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

struct AppState {
    catalog: Catalog,
    /// The space analyzer: its running walk, its tree and the other folder granted.
    analysis: analysis::Analysis,
    analysis_file: PathBuf,
    /// The duplicate finder: its running search and its result.
    duplicates: duplicates::Duplicates,
    /// The in-memory scan. `clean` only accepts groups from a scan that finished here; the saved
    /// summary on disk is display-only and never loaded into it.
    session: ScanSession,
    data_dir: PathBuf,
    history_file: PathBuf,
    summary_file: PathBuf,
    /// Scan id of the last saved summary; held while saving so an older scan never overwrites a
    /// newer summary.
    saved_scan: Mutex<u64>,
}

/// Rejection message of a cancelled scan; `src/lib/api.ts` matches it.
const SCAN_CANCELLED: &str = "scan-cancelled";
const SCAN_BUSY: &str = "scan-busy";
const PROGRESS_EVENT: &str = "scan-progress";
/// At most this many progress events per second reach the webview (plus the last one).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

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

/// The scannable locations (rules) of this platform, for the location picker.
#[tauri::command]
fn locations(state: State<'_, AppState>) -> Result<Vec<Location>, String> {
    Ok(scan::locations(&state.catalog, platform()?, &Roots::system()))
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressEvent {
    /// Which scan this belongs to; events of an older scan can be dropped.
    generation: u64,
    #[serde(flatten)]
    progress: Progress,
}

/// Scans the chosen locations (all when `mode` is missing). Emits `scan-progress` events while it
/// runs. Rejects with "scan-cancelled" after `cancel_scan` and with "scan-busy" when a scan is
/// already running. Starting a scan drops the previous one, so nothing can be cleaned until this
/// scan finishes.
#[tauri::command]
async fn scan(app: AppHandle, state: State<'_, AppState>, mode: Option<ScanMode>, locations: Option<Vec<String>>) -> Result<ScanReport, String> {
    let platform = platform()?;
    let mode = mode.unwrap_or(ScanMode::Full);
    let scope = Scope { mode, rule_ids: locations.unwrap_or_default() };
    let catalog = state.catalog.clone();
    // Validate before dropping the current scan, so a bad request changes nothing.
    let rule_ids: Vec<String> = scope.rules(&catalog, platform)?.iter().map(|r| r.id.clone()).collect();
    let ticket = state.session.begin().map_err(|_| SCAN_BUSY.to_string())?;
    let generation = ticket.generation();
    let cancel = ticket.cancel_flag();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let rules = scope.rules(&catalog, platform).unwrap_or_default();
        // (time of the last event, its `done`): workers report out of order, so older counts
        // are dropped and the bar never steps back.
        let last_emit = Mutex::new((None::<Instant>, 0u64));
        let progress = |p: &Progress| {
            let mut last = last_emit.lock().unwrap_or_else(|e| e.into_inner());
            if p.done <= last.1 || (p.done < p.total && last.0.is_some_and(|t| t.elapsed() < PROGRESS_INTERVAL)) {
                return;
            }
            *last = (Some(Instant::now()), p.done);
            let _ = app.emit(PROGRESS_EVENT, ProgressEvent { generation, progress: p.clone() });
        };
        let options = Options { cancel: Some(&cancel), progress: Some(&progress) };
        scan::scan_rules(&rules, &Roots::system(), &running_apps(), SystemTime::now(), &options)
    })
    .await;
    // Always end the session's scan, even if the worker failed, or every later scan would be busy.
    let report = match result {
        Ok(result) => state.session.finish(ticket, result).map_err(|_| SCAN_CANCELLED.to_string())?,
        Err(e) => {
            let _ = state.session.finish(ticket, Err(scan::Cancelled));
            return Err(format!("scan failed: {e}"));
        }
    };
    // A scan that could read none of its locations (no access yet) does not replace a useful one.
    if rule_ids.iter().any(|id| !report.unavailable_rules.contains(id)) {
        let mut saved_scan = state.saved_scan.lock().unwrap_or_else(|e| e.into_inner());
        if report.scan_id > *saved_scan {
            let saved = ScanSummary::from_report(&report, mode, rule_ids, now_secs());
            match summary::save(&state.summary_file, &saved) {
                Ok(()) => *saved_scan = report.scan_id,
                Err(e) => eprintln!("saved scan: {e}"),
            }
        }
    }
    Ok(report)
}

pub(crate) fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Stops the running scan. Returns false when none was running.
#[tauri::command]
fn cancel_scan(state: State<'_, AppState>) -> bool {
    state.session.cancel()
}

/// The summary of the last completed scan, saved on disk, for display at launch. Display only:
/// `clean` never accepts its group ids until a new scan finds them again.
#[tauri::command]
fn last_scan(state: State<'_, AppState>) -> Option<ScanSummary> {
    summary::load(&state.summary_file)
}

/// The largest direct sub-folders and files of a group from the current scan. Read-only.
#[tauri::command]
async fn group_breakdown(state: State<'_, AppState>, group_id: String, limit: Option<u32>) -> Result<Breakdown, String> {
    let platform = platform()?;
    let report = state.session.with_report(ScanReport::clone).ok_or_else(|| "Scan again first".to_string())?;
    let catalog = state.catalog.clone();
    tauri::async_runtime::spawn_blocking(move || {
        breakdown::group_breakdown(&breakdown::Request {
            catalog: &catalog,
            platform,
            roots: &Roots::system(),
            last_scan: &report,
            group_id: &group_id,
            limit: limit.map_or(breakdown::DEFAULT_LIMIT, |l| l as usize),
            now: SystemTime::now(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Size and free space of the volume that holds the user's home folder. Tries the granted cache
/// folder first (always reachable in the sandbox), then the home folder, then the app's own data
/// folder, which sits on the same volume.
#[tauri::command]
fn disk_space(state: State<'_, AppState>) -> Result<DiskSpace, String> {
    let candidates = [Roots::system().get(RootKind::UserCaches).map(PathBuf::from), real_home_dir(), Some(state.data_dir.clone())];
    let mut last_error = "no folder to measure".to_string();
    for path in candidates.into_iter().flatten() {
        match disk::space(&path) {
            Ok(space) => return Ok(space),
            Err(e) => last_error = e.to_string(),
        }
    }
    Err(last_error)
}

/// Always moves to the Trash. The webview cannot ask for permanent deletion; if that is offered
/// later it needs its own native confirmation bound to the reviewed selection.
/// `scan_id` is the `scanId` of the report the selection was made on; a selection from an older
/// scan is refused and leaves the current scan in place.
#[tauri::command]
async fn clean(state: State<'_, AppState>, group_ids: Vec<String>, scan_id: Option<u64>) -> Result<CleanReport, String> {
    let platform = platform()?;
    // Take the scan out so a second clean needs a new scan. Refused while a scan runs, after one
    // was cancelled, and for a selection made on another scan.
    let last_scan = state.session.take_for_clean(scan_id).map_err(|reason| format!("Scan again before cleaning ({reason})"))?;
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
    let at = now_secs();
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
            let analysis = analysis::Analysis::default();
            #[cfg(target_os = "macos")]
            {
                macos::restore_bookmark(&data_dir, macos::HOME_BOOKMARK);
                *analysis.other.lock().unwrap_or_else(|e| e.into_inner()) =
                    macos::restore_bookmark(&data_dir, macos::OTHER_BOOKMARK);
            }
            app.manage(AppState {
                catalog: Catalog::builtin(),
                analysis,
                analysis_file: data_dir.join("last-analysis.json"),
                duplicates: duplicates::Duplicates::default(),
                session: ScanSession::default(),
                history_file: data_dir.join("history.jsonl"),
                summary_file: data_dir.join("last-scan.json"),
                saved_scan: Mutex::new(0),
                data_dir,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            access_status,
            request_access,
            app_names,
            locations,
            scan,
            cancel_scan,
            last_scan,
            group_breakdown,
            disk_space,
            clean,
            rules,
            history,
            analysis::analyze_targets,
            analysis::analyze_grant,
            analysis::analyze_start,
            analysis::analyze_pause,
            analysis::analyze_resume,
            analysis::analyze_cancel,
            analysis::analyze_list,
            analysis::analyze_reveal,
            analysis::analyze_trash,
            analysis::analyze_last,
            duplicates::duplicates_start,
            duplicates::duplicates_cancel,
            duplicates::duplicates_view,
            duplicates::duplicates_reveal,
            duplicates::duplicates_trash
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
