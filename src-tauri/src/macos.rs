//! macOS-only pieces: the ~/Library folder grant that a sandboxed (Mac App Store) build needs,
//! running apps, and app display names.
//!
//! The grant: the user picks ~/Library (or their home folder) once in an open panel. We keep an
//! app-scoped security-scoped bookmark in the app's data folder and resolve it at every launch,
//! so access survives restarts (verified in the phase 0 spike).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cleantale_core::roots::real_home_dir;
use cleantale_core::scan::{self, RunningApps};
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSWorkspace};
use objc2_foundation::{
    NSData, NSFileManager, NSString, NSURL, NSURLBookmarkCreationOptions, NSURLBookmarkResolutionOptions,
};

const BOOKMARK_FILE: &str = "library-access.bookmark";
/// Grants for the space analyzer: the home folder, and the last other folder the user picked.
pub const HOME_BOOKMARK: &str = "home-access.bookmark";
pub const OTHER_BOOKMARK: &str = "other-access.bookmark";

/// True when this build runs inside App Sandbox (Mac App Store build).
pub fn sandboxed() -> bool {
    std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some()
}

/// The folder the cleaner needs to read.
fn library_dir() -> Option<PathBuf> {
    real_home_dir().map(|h| h.join("Library"))
}

/// True when ~/Library/Caches can be listed right now.
pub fn library_readable() -> bool {
    library_dir().is_some_and(|l| std::fs::read_dir(l.join("Caches")).is_ok())
}

/// Keeps a resolved security-scoped URL alive (and accessing) for the rest of the process.
fn keep_accessing(url: Retained<NSURL>) -> bool {
    // SAFETY: plain Objective-C call on a valid file URL.
    let ok = unsafe { url.startAccessingSecurityScopedResource() };
    if ok {
        // Access must last as long as the app runs; never call stopAccessing.
        std::mem::forget(url);
    }
    ok
}

/// Resolves the saved bookmark at launch. Returns true when access was restored.
pub fn restore_access(data_dir: &Path) -> bool {
    restore_bookmark(data_dir, BOOKMARK_FILE).is_some()
}

/// Resolves one saved bookmark and keeps accessing it. Returns the folder it points to.
pub fn restore_bookmark(data_dir: &Path, name: &str) -> Option<PathBuf> {
    let file = data_dir.join(name);
    let Ok(bytes) = std::fs::read(&file) else { return None };
    let data = NSData::with_bytes(&bytes);
    let mut stale = Bool::NO;
    // SAFETY: `stale` is a valid pointer for the duration of the call.
    let url = unsafe {
        NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
            &data,
            NSURLBookmarkResolutionOptions::WithSecurityScope,
            None,
            &mut stale,
        )
    };
    let Ok(url) = url else {
        let _ = std::fs::remove_file(&file);
        return None;
    };
    if stale.as_bool() {
        let _ = save_bookmark_as(&url, data_dir, name);
    }
    let path = url.path().map(|p| PathBuf::from(p.to_string()));
    if keep_accessing(url) { path } else { None }
}

fn save_bookmark(url: &NSURL, data_dir: &Path) -> Result<(), String> {
    save_bookmark_as(url, data_dir, BOOKMARK_FILE)
}

fn save_bookmark_as(url: &NSURL, data_dir: &Path, name: &str) -> Result<(), String> {
    let data = url
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            NSURLBookmarkCreationOptions::WithSecurityScope,
            None,
            None,
        )
        .map_err(|e| e.localizedDescription().to_string())?;
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    std::fs::write(data_dir.join(name), data.to_vec()).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GrantOutcome {
    Granted,
    Cancelled,
    /// The user picked a folder that does not contain ~/Library.
    WrongFolder,
}

/// Shows the open panel (must run on the main thread). Accepts ~/Library or a folder that
/// contains it, such as the home folder, which is easier to find than the hidden Library.
pub fn request_access(mtm: MainThreadMarker, data_dir: &Path, message: &str, prompt: &str) -> Result<GrantOutcome, String> {
    let library = library_dir().ok_or("home folder not found")?;
    let home = library.parent().ok_or("home folder not found")?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setShowsHiddenFiles(true);
    panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(&home.to_string_lossy()))));
    panel.setMessage(Some(&NSString::from_str(message)));
    panel.setPrompt(Some(&NSString::from_str(prompt)));
    if panel.runModal() != NSModalResponseOK {
        return Ok(GrantOutcome::Cancelled);
    }
    let Some(url) = panel.URL() else { return Ok(GrantOutcome::Cancelled) };
    let picked = url.path().map(|p| PathBuf::from(p.to_string())).ok_or("no path")?;
    if !(library == picked || library.starts_with(&picked)) || !picked.starts_with(home) {
        return Ok(GrantOutcome::WrongFolder);
    }
    save_bookmark(&url, data_dir)?;
    keep_accessing(url);
    Ok(GrantOutcome::Granted)
}

/// Which folder the space analyzer asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalyzeFolder {
    /// The home folder itself (the panel refuses anything else).
    Home,
    /// Any folder the user picks.
    Other,
}

/// Shows the open panel for the space analyzer (main thread). Returns the outcome and, when
/// granted, the folder. The grant is kept as a bookmark so a later launch can analyze it again.
pub fn request_folder(
    mtm: MainThreadMarker,
    data_dir: &Path,
    kind: AnalyzeFolder,
    message: &str,
    prompt: &str,
) -> Result<(GrantOutcome, Option<PathBuf>), String> {
    let home = real_home_dir().ok_or("home folder not found")?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    let start = match kind {
        AnalyzeFolder::Home => home.parent().map(Path::to_path_buf).unwrap_or_else(|| home.clone()),
        AnalyzeFolder::Other => home.clone(),
    };
    panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(&start.to_string_lossy()))));
    panel.setMessage(Some(&NSString::from_str(message)));
    panel.setPrompt(Some(&NSString::from_str(prompt)));
    if panel.runModal() != NSModalResponseOK {
        return Ok((GrantOutcome::Cancelled, None));
    }
    let Some(url) = panel.URL() else { return Ok((GrantOutcome::Cancelled, None)) };
    let picked = url.path().map(|p| PathBuf::from(p.to_string())).ok_or("no path")?;
    let name = match kind {
        AnalyzeFolder::Home if picked != home => return Ok((GrantOutcome::WrongFolder, None)),
        AnalyzeFolder::Home => HOME_BOOKMARK,
        AnalyzeFolder::Other => OTHER_BOOKMARK,
    };
    save_bookmark_as(&url, data_dir, name)?;
    keep_accessing(url);
    Ok((GrantOutcome::Granted, Some(picked)))
}

/// Shows `path` selected in a Finder window.
pub fn reveal_in_finder(path: &Path) -> bool {
    let workspace = NSWorkspace::sharedWorkspace();
    workspace.selectFile_inFileViewerRootedAtPath(Some(&NSString::from_str(&path.to_string_lossy())), &NSString::from_str(""))
}

/// Names that identify running apps; see [`RunningApps`].
pub fn running_apps() -> RunningApps {
    let mut set = RunningApps::new();
    for app in NSWorkspace::sharedWorkspace().runningApplications().iter() {
        let id = app.bundleIdentifier().map(|s| s.to_string());
        let name = app.localizedName().map(|s| s.to_string());
        scan::add_running_app(&mut set, id.as_deref(), name.as_deref());
    }
    set
}

/// Display names of installed apps for cache folders named by bundle id.
pub fn app_names(folder_names: &[String]) -> HashMap<String, String> {
    let workspace = NSWorkspace::sharedWorkspace();
    let files = NSFileManager::defaultManager();
    let mut out = HashMap::new();
    for name in folder_names {
        if !name.contains('.') || name.len() > 255 {
            continue;
        }
        let Some(url) = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(name)) else { continue };
        let Some(path) = url.path() else { continue };
        let display = files.displayNameAtPath(&path).to_string();
        let display = display.strip_suffix(".app").unwrap_or(&display).to_string();
        if !display.is_empty() {
            out.insert(name.clone(), display);
        }
    }
    out
}
