//! Tauri commands of the duplicate finder. The webview names a target ("home" or "other", the
//! same folders the space analyzer was granted) and file ids of the search held here; every path is
//! resolved on this side.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cleantale_core::analyze::Control;
use cleantale_core::duplicates::{self, Options, Search, TrashReport, View, VIEW_GROUPS};
use cleantale_core::history::{self, HistoryEntry};
use cleantale_core::remover::SystemRemover;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::analysis::{guards, target_path};
use crate::{now_secs, AppState};

/// Rejection messages; `src/lib/api.ts` matches them.
const CANCELLED: &str = "duplicates-cancelled";
const BUSY: &str = "duplicates-busy";
const STALE: &str = "duplicates-stale";
const UNREADABLE: &str = "duplicates-unreadable";
const PROGRESS_EVENT: &str = "duplicates-progress";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Default)]
pub struct Duplicates {
    /// The running search, if any.
    running: Mutex<Option<Arc<Control>>>,
    /// The finished search with its id. Moving to the Trash only works on this search.
    search: Mutex<Option<(u64, Search)>>,
    generation: AtomicU64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    /// Pass it back with every view, reveal and trash call.
    search_id: u64,
    target: String,
    #[serde(flatten)]
    view: View,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressEvent {
    generation: u64,
    #[serde(flatten)]
    progress: duplicates::Progress,
}

/// Searches the target for files with the same content. One search at a time; starting one drops
/// the previous result, so nothing can be moved until it finishes. Rejects with
/// "duplicates-cancelled" after a cancel.
#[tauri::command]
pub async fn duplicates_start(app: AppHandle, state: State<'_, AppState>, target: String) -> Result<SearchResult, String> {
    let root = target_path(&state, &target)?;
    let control = Arc::new(Control::default());
    {
        let mut running = state.duplicates.running.lock().unwrap_or_else(|e| e.into_inner());
        if running.is_some() {
            return Err(BUSY.into());
        }
        *running = Some(control.clone());
    }
    *state.duplicates.search.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let generation = state.duplicates.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let walk_control = control.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let last = Mutex::new(None::<Instant>);
        let progress = |p: &duplicates::Progress| {
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|t| t.elapsed() < PROGRESS_INTERVAL) {
                return;
            }
            *last = Some(Instant::now());
            let _ = app.emit(PROGRESS_EVENT, ProgressEvent { generation, progress: p.clone() });
        };
        duplicates::find(&root, &Options::default(), guards().as_ref(), &walk_control, &progress)
    })
    .await;
    // Publish and end the search in one step while holding `running`: no other search can start
    // in between, and only the newest generation's result is ever published.
    let mut running = state.duplicates.running.lock().unwrap_or_else(|e| e.into_inner());
    if running.as_ref().is_some_and(|c| Arc::ptr_eq(c, &control)) {
        *running = None;
    }
    let search = match result {
        Ok(Ok(search)) => search,
        Ok(Err(duplicates::FindError::Cancelled)) => return Err(CANCELLED.into()),
        Ok(Err(duplicates::FindError::Unreadable)) => return Err(UNREADABLE.into()),
        Err(e) => return Err(format!("search failed: {e}")),
    };
    if state.duplicates.generation.load(Ordering::SeqCst) != generation {
        return Err(CANCELLED.into());
    }
    let view = search.view(VIEW_GROUPS);
    *state.duplicates.search.lock().unwrap_or_else(|e| e.into_inner()) = Some((generation, search));
    drop(running);
    Ok(SearchResult { search_id: generation, target, view })
}

#[tauri::command]
pub fn duplicates_cancel(state: State<'_, AppState>) -> bool {
    match state.duplicates.running.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(control) => {
            control.cancel();
            true
        }
        None => false,
    }
}

/// The groups of the current search that still hold two or more copies.
#[tauri::command]
pub fn duplicates_view(state: State<'_, AppState>, search_id: u64) -> Result<View, String> {
    let guard = state.duplicates.search.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some((id, search)) if *id == search_id => Ok(search.view(VIEW_GROUPS)),
        _ => Err(STALE.into()),
    }
}

/// Shows a file of the current search in Finder.
#[tauri::command]
pub async fn duplicates_reveal(app: AppHandle, state: State<'_, AppState>, search_id: u64, file_id: u32) -> Result<(), String> {
    let path = {
        let guard = state.duplicates.search.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some((id, search)) if *id == search_id => search.file_path(file_id).ok_or(STALE)?,
            _ => return Err(STALE.into()),
        }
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

/// Moves files of the current search to the Trash (never deletes). The engine keeps at least one
/// verified copy per group and refuses anything changed since the search.
#[tauri::command]
pub async fn duplicates_trash(state: State<'_, AppState>, search_id: u64, file_ids: Vec<u32>) -> Result<TrashReport, String> {
    // The id is checked before the search is taken out; while the files move, a view or a second
    // trash call is refused as stale.
    let (id, mut search) = {
        let mut slot = state.duplicates.search.lock().unwrap_or_else(|e| e.into_inner());
        match slot.as_ref() {
            Some((id, _)) if *id == search_id && state.duplicates.generation.load(Ordering::SeqCst) == search_id => {}
            _ => return Err(STALE.into()),
        }
        slot.take().ok_or(STALE)?
    };
    let (search, report) = tauri::async_runtime::spawn_blocking(move || {
        let report = duplicates::trash(&mut search, &file_ids, guards().as_ref(), &SystemRemover::new());
        (search, report)
    })
    .await
    .map_err(|e| e.to_string())?;
    {
        // A new search started meanwhile owns the slot; this one is then simply dropped.
        let mut slot = state.duplicates.search.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() && state.duplicates.generation.load(Ordering::SeqCst) == id {
            *slot = Some((id, search));
        }
    }
    if report.moved_files > 0 || !report.failures.is_empty() {
        let entry = HistoryEntry {
            at: now_secs(),
            mode: cleantale_core::clean::Mode::Trash,
            freed_bytes: report.freed_bytes,
            removed_items: report.moved_files,
            removed_files: report.moved_files,
            failed_items: report.failures.len() as u64,
            groups: report.moved_names.iter().map(|n| format!("duplicates:{n}")).collect(),
        };
        if let Err(e) = history::append(&state.history_file, &entry) {
            eprintln!("history: {e}");
        }
    }
    Ok(report)
}
