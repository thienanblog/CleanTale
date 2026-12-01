//! Tauri commands of the space analyzer. The webview names a target ("home" or "other") and node
//! ids of the tree held here; every path is resolved on this side.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cleantale_core::analyze::{self, AnalysisSummary, Control, Guards, Listing, Tree, TrashReport};
use cleantale_core::history::{self, HistoryEntry};
use cleantale_core::remover::SystemRemover;
use cleantale_core::roots::real_home_dir;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::{now_secs, AppState};

/// Rejection messages; `src/lib/api.ts` matches them.
const CANCELLED: &str = "analyze-cancelled";
const BUSY: &str = "analyze-busy";
const STALE: &str = "analyze-stale";
const PROGRESS_EVENT: &str = "analyze-progress";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const HOME: &str = "home";
const OTHER: &str = "other";

#[derive(Default)]
pub struct Analysis {
    /// The running walk, if any.
    running: Mutex<Option<Arc<Control>>>,
    /// The finished tree with its id. Moving to the Trash only works on this tree.
    tree: Mutex<Option<(u64, Tree)>>,
    generation: AtomicU64,
    /// The other folder the user granted (restored at launch).
    pub other: Mutex<Option<PathBuf>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    /// "home" or "other".
    id: &'static str,
    /// Folder name for display (never a full path).
    name: String,
    /// Readable now; otherwise the user must grant it first.
    available: bool,
}

/// The home folder, canonical: tree paths are canonical, so the guards and the container skip list
/// compare against the same spelling.
pub(crate) fn home_dir() -> Option<PathBuf> {
    real_home_dir().map(|h| std::fs::canonicalize(&h).unwrap_or(h))
}

pub(crate) fn target_path(state: &AppState, target: &str) -> Result<PathBuf, String> {
    match target {
        HOME => home_dir().ok_or_else(|| "home folder not found".to_string()),
        OTHER => state.analysis.other.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| "no folder chosen".to_string()),
        _ => Err("unknown target".to_string()),
    }
}

/// The protected home locations, or None when the home folder is unknown (then nothing moves).
pub(crate) fn guards() -> Option<Guards> {
    home_dir().map(|h| Guards::new(&h))
}

fn display_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The folders that can be analyzed: always the home folder, and the last other folder picked.
#[tauri::command]
pub fn analyze_targets(state: State<'_, AppState>) -> Vec<Target> {
    let mut out = Vec::new();
    if let Some(home) = home_dir() {
        out.push(Target { id: HOME, name: display_name(&home), available: std::fs::read_dir(&home).is_ok() });
    }
    if let Some(other) = state.analysis.other.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        out.push(Target { id: OTHER, name: display_name(&other), available: std::fs::read_dir(&other).is_ok() });
    }
    out
}

/// Shows the folder picker for "home" (must be the home folder) or "other" (any folder).
/// Returns "granted", "cancelled" or "wrongFolder".
#[tauri::command]
pub async fn analyze_grant(app: AppHandle, state: State<'_, AppState>, target: String, message: String, prompt: String) -> Result<String, String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, state, message, prompt);
        return if target == HOME { Ok("granted".into()) } else { Err("not supported on this platform".into()) };
    }
    #[cfg(target_os = "macos")]
    {
        use crate::macos::{self, AnalyzeFolder};
        let kind = match target.as_str() {
            HOME => AnalyzeFolder::Home,
            OTHER => AnalyzeFolder::Other,
            _ => return Err("unknown target".into()),
        };
        let data_dir = state.data_dir.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        app.run_on_main_thread(move || {
            let result = match objc2::MainThreadMarker::new() {
                Some(mtm) => macos::request_folder(mtm, &data_dir, kind, &message, &prompt),
                None => Err("not on the main thread".to_string()),
            };
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
        let (outcome, folder) = tauri::async_runtime::spawn_blocking(move || rx.recv())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())??;
        if let (AnalyzeFolder::Other, Some(folder)) = (kind, folder) {
            *state.analysis.other.lock().unwrap_or_else(|e| e.into_inner()) = Some(folder);
        }
        serde_json::to_value(outcome)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .ok_or_else(|| "bad outcome".to_string())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisResult {
    /// Pass it back with every list, reveal and trash call.
    tree_id: u64,
    target: String,
    root_name: String,
    total_bytes: u64,
    files: u64,
    /// Symlinks, special files and mount points that were not entered.
    skipped: u64,
    /// Entries that could not be read (protected by macOS or no permission).
    errors: u64,
    duration_ms: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressEvent {
    generation: u64,
    #[serde(flatten)]
    progress: analyze::Progress,
}

/// Walks the target. One walk at a time; starting one drops the previous tree, so nothing can be
/// moved to the Trash until it finishes. Rejects with "analyze-cancelled" after a cancel.
#[tauri::command]
pub async fn analyze_start(app: AppHandle, state: State<'_, AppState>, target: String) -> Result<AnalysisResult, String> {
    let root = target_path(&state, &target)?;
    let control = Arc::new(Control::default());
    {
        let mut running = state.analysis.running.lock().unwrap_or_else(|e| e.into_inner());
        if running.is_some() {
            return Err(BUSY.into());
        }
        *running = Some(control.clone());
    }
    *state.analysis.tree.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let generation = state.analysis.generation.fetch_add(1, Ordering::SeqCst) + 1;
    // Other apps' containers ask the user for extra consent when opened; never open them.
    let skip: Vec<PathBuf> = home_dir()
        .map(|h| vec![h.join("Library/Containers"), h.join("Library/Group Containers")])
        .unwrap_or_default();
    let walk_control = control.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let last = Mutex::new(None::<Instant>);
        let progress = |p: &analyze::Progress| {
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|t| t.elapsed() < PROGRESS_INTERVAL) {
                return;
            }
            *last = Some(Instant::now());
            let _ = app.emit(PROGRESS_EVENT, ProgressEvent { generation, progress: p.clone() });
        };
        analyze::analyze(&root, &skip, &walk_control, &progress)
    })
    .await;
    // Publish and end the walk in one step while holding `running`: no other walk can start in
    // between, and only the newest generation's tree is ever published.
    let mut running = state.analysis.running.lock().unwrap_or_else(|e| e.into_inner());
    if running.as_ref().is_some_and(|c| Arc::ptr_eq(c, &control)) {
        *running = None;
    }
    let tree = match result {
        Ok(Ok(tree)) => tree,
        Ok(Err(_)) => return Err(CANCELLED.into()),
        Err(e) => return Err(format!("analysis failed: {e}")),
    };
    if state.analysis.generation.load(Ordering::SeqCst) != generation {
        return Err(CANCELLED.into());
    }
    let summary = AnalysisSummary::from_tree(&tree, &target, now_secs());
    if let Err(e) = analyze::save_summary(&state.analysis_file, &summary) {
        eprintln!("saved analysis: {e}");
    }
    let result = AnalysisResult {
        tree_id: generation,
        target,
        root_name: summary.root_name.clone(),
        total_bytes: summary.total_bytes,
        files: summary.files,
        skipped: tree.skipped,
        errors: tree.errors,
        duration_ms: summary.duration_ms,
    };
    *state.analysis.tree.lock().unwrap_or_else(|e| e.into_inner()) = Some((generation, tree));
    drop(running);
    Ok(result)
}

fn with_running(state: &AppState, f: impl FnOnce(&Control)) -> bool {
    match state.analysis.running.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(control) => {
            f(control);
            true
        }
        None => false,
    }
}

#[tauri::command]
pub fn analyze_pause(state: State<'_, AppState>) -> bool {
    with_running(&state, Control::pause)
}

#[tauri::command]
pub fn analyze_resume(state: State<'_, AppState>) -> bool {
    with_running(&state, Control::resume)
}

#[tauri::command]
pub fn analyze_cancel(state: State<'_, AppState>) -> bool {
    with_running(&state, |c| {
        c.cancel();
        c.resume();
    })
}

/// One folder of the current tree (the root when `node_id` is None), largest entries first.
#[tauri::command]
pub fn analyze_list(state: State<'_, AppState>, tree_id: u64, node_id: Option<u32>, limit: Option<u32>) -> Result<Listing, String> {
    let guard = state.analysis.tree.lock().unwrap_or_else(|e| e.into_inner());
    let (id, tree) = guard.as_ref().ok_or(STALE)?;
    if *id != tree_id {
        return Err(STALE.into());
    }
    let limit = limit.unwrap_or(50).clamp(1, 500) as usize;
    tree.listing(node_id.unwrap_or(0), limit, guards().as_ref()).ok_or_else(|| "not in this analysis".to_string())
}

/// Shows an entry of the current tree in Finder.
#[tauri::command]
pub async fn analyze_reveal(app: AppHandle, state: State<'_, AppState>, tree_id: u64, node_id: u32) -> Result<(), String> {
    let path = {
        let guard = state.analysis.tree.lock().unwrap_or_else(|e| e.into_inner());
        let (id, tree) = guard.as_ref().ok_or(STALE)?;
        if *id != tree_id || tree.listing(node_id, 1, None).is_none() {
            return Err(STALE.into());
        }
        tree.path_of(node_id)
    };
    #[cfg(target_os = "macos")]
    {
        app.run_on_main_thread(move || {
            crate::macos::reveal_in_finder(&path);
        })
        .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, path);
        Err("not supported on this platform".into())
    }
}

/// Moves entries of the current tree to the Trash (never deletes). Every id is checked again in
/// the engine: protected entries and anything changed since the walk are refused.
#[tauri::command]
pub async fn analyze_trash(state: State<'_, AppState>, tree_id: u64, node_ids: Vec<u32>) -> Result<TrashReport, String> {
    // The id is checked before the tree is taken out; while the files move, a list or a second
    // trash call is refused as stale.
    let (id, mut tree) = {
        let mut slot = state.analysis.tree.lock().unwrap_or_else(|e| e.into_inner());
        match slot.as_ref() {
            Some((id, _)) if *id == tree_id && state.analysis.generation.load(Ordering::SeqCst) == tree_id => {}
            _ => return Err(STALE.into()),
        }
        slot.take().ok_or(STALE)?
    };
    let (tree, report) = tauri::async_runtime::spawn_blocking(move || {
        let report = analyze::trash(&mut tree, &node_ids, guards().as_ref(), &SystemRemover::new());
        (tree, report)
    })
    .await
    .map_err(|e| e.to_string())?;
    {
        // A new walk started meanwhile owns the slot; this tree is then simply dropped.
        let mut slot = state.analysis.tree.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() && state.analysis.generation.load(Ordering::SeqCst) == id {
            *slot = Some((id, tree));
        }
    }
    if report.moved_items > 0 || !report.failures.is_empty() {
        let entry = HistoryEntry {
            at: now_secs(),
            mode: cleantale_core::clean::Mode::Trash,
            freed_bytes: report.freed_bytes,
            removed_items: report.moved_items,
            removed_files: report.moved_files,
            failed_items: report.failures.len() as u64,
            groups: report.moved_names.iter().map(|n| format!("analyze:{n}")).collect(),
        };
        if let Err(e) = history::append(&state.history_file, &entry) {
            eprintln!("history: {e}");
        }
    }
    Ok(report)
}

/// The saved summary of the last finished analysis, or null. Display only.
#[tauri::command]
pub fn analyze_last(state: State<'_, AppState>) -> Option<AnalysisSummary> {
    analyze::load_summary(&state.analysis_file)
}
