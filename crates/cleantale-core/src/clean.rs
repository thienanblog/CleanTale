//! Cleaning: remove what a fresh plan finds inside groups the user picked from the last scan.
//!
//! Safety rules, all enforced here rather than trusted from the caller:
//! - The caller names groups by id only. Paths always come from the catalog and the roots.
//! - Each group's folder is rebuilt from its rule and root and must match the scanned group,
//!   including its identity (same device and inode as at scan time).
//! - The group folder must still be a real directory (not a symlink) and not denied, and its
//!   owning app must not be running (checked again for every group).
//! - The plan is made again at clean time with the current time, so files that changed since the
//!   scan are kept. If the group grew past what the user reviewed, it is refused.
//! - Right before removal, each item's canonical path must equal the planned path and lie
//!   strictly inside the group folder, and the item must still be the same object (device, inode,
//!   type, modification time) and still old. A folder item must also still be old throughout.
//!
//! Residual risk: a process running as the same user could swap a folder for a symlink in the
//! moment between these checks and the removal call. That process could already delete those
//! files itself, so no access is gained; Trash mode keeps even that case recoverable.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Grouping, Platform, Rule, Tier};
use crate::roots::Roots;
use crate::scan::{self, Group, RunningApps, ScanReport};
use crate::walk::{self, Identity, Item};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// Move to the Trash / Recycle Bin (recoverable). The default.
    Trash,
    /// Remove permanently.
    Delete,
}

/// Held for the whole of a removal that moves user files (the analyzer's and the duplicate
/// finder's), so two of them never interleave their checks and moves.
static REMOVAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn removal_lock() -> std::sync::MutexGuard<'static, ()> {
    REMOVAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Performs the actual removal. Tests use a fake; the app uses [`crate::remover::SystemRemover`].
pub trait Remover: Sync {
    fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String>;
}

/// A group may grow this much between scan and clean (new old files appear as time passes).
const GROWTH_SLACK_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rejected {
    pub group_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanReport {
    pub mode: Mode,
    pub freed_bytes: u64,
    pub removed_items: u64,
    pub removed_files: u64,
    /// Ids of groups that were cleaned (fully or partly).
    pub cleaned_groups: Vec<String>,
    pub rejected: Vec<Rejected>,
    pub failures: Vec<Failure>,
}

pub struct Request<'a> {
    pub catalog: &'a Catalog,
    pub platform: Platform,
    pub roots: &'a Roots,
    pub last_scan: &'a ScanReport,
    pub group_ids: &'a [String],
    pub mode: Mode,
    pub remover: &'a dyn Remover,
    /// Asked again before every group, so an app opened during a long clean is respected.
    pub running: &'a dyn Fn() -> RunningApps,
    pub now: SystemTime,
}

pub fn clean(req: &Request) -> CleanReport {
    let mut report = CleanReport {
        mode: req.mode,
        freed_bytes: 0,
        removed_items: 0,
        removed_files: 0,
        cleaned_groups: Vec::new(),
        rejected: Vec::new(),
        failures: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    for id in req.group_ids {
        if !seen.insert(id.as_str()) {
            continue;
        }
        let (group_dir, cutoff, items) = match prepare_group(req, id) {
            Ok(found) => found,
            Err(reason) => {
                report.rejected.push(Rejected { group_id: id.clone(), reason });
                continue;
            }
        };
        let mut any = false;
        for item in items {
            if let Err(reason) = verify_item(&item, &group_dir, cutoff) {
                report.failures.push(Failure { path: item.path, reason });
                continue;
            }
            match req.remover.remove(&item.path, item.is_dir(), req.mode) {
                Ok(()) => {
                    any = true;
                    report.freed_bytes += item.bytes;
                    report.removed_items += 1;
                    report.removed_files += item.files;
                }
                Err(reason) => report.failures.push(Failure { path: item.path, reason }),
            }
        }
        if any {
            report.cleaned_groups.push(id.clone());
        }
    }
    report
}

/// A group of the last scan whose folder was checked again just now.
pub(crate) struct Resolved<'a> {
    pub rule: &'a Rule,
    pub scanned: &'a Group,
    /// The group folder: canonical, a real directory, the same folder as at scan time.
    pub dir: PathBuf,
    pub dev: u64,
}

/// Checks a group id against the catalog, the roots and the last scan, and checks that its folder
/// is still the real, canonical folder that was scanned. Shared by cleaning and read-only views.
pub(crate) fn resolve_group<'a>(catalog: &'a Catalog, platform: Platform, roots: &Roots, last_scan: &'a ScanReport, id: &str) -> Result<Resolved<'a>, String> {
    let scanned = last_scan.group(id).ok_or("not in the last scan")?;
    let rule = catalog.rule(&scanned.rule_id).ok_or("unknown rule")?;
    if rule.platform != platform {
        return Err("rule is for another platform".into());
    }
    if scan::group_id(rule, scanned.child.as_deref()) != id {
        return Err("group id does not match its rule".into());
    }
    let root = roots.get(rule.root).ok_or("root is not available")?;
    let expected = match (rule.grouping, scanned.child.as_deref()) {
        (Grouping::Whole, None) => root.to_path_buf(),
        (Grouping::PerChild, Some(name)) => {
            if !is_plain_name(name) {
                return Err("invalid folder name".into());
            }
            if rule.denies(name) {
                return Err("folder is protected".into());
            }
            root.join(name)
        }
        _ => return Err("group does not match its rule".into()),
    };
    if expected != scanned.path {
        return Err("group path does not match its rule".into());
    }
    let meta = std::fs::symlink_metadata(&expected).map_err(|e| format!("cannot read folder: {e}"))?;
    if !meta.file_type().is_dir() {
        return Err("folder is no longer a real folder".into());
    }
    let canonical = std::fs::canonicalize(&expected).map_err(|e| format!("cannot resolve folder: {e}"))?;
    if canonical != expected {
        return Err("folder path changed (symlink)".into());
    }
    let identity = Identity::of(&meta);
    let Some(scanned_identity) = scanned.dir_identity else {
        return Err("scan has no folder identity".into());
    };
    if (identity.dev, identity.ino) != (scanned_identity.dev, scanned_identity.ino) {
        return Err("folder was replaced since the scan".into());
    }
    // A per-child group must sit on the root's volume (a disk mounted there is never cleaned).
    let root_dev = std::fs::symlink_metadata(root).map(|m| Identity::of(&m).dev).map_err(|e| format!("cannot read root: {e}"))?;
    if identity.dev != root_dev {
        return Err("folder is on another volume".into());
    }
    Ok(Resolved { rule, scanned, dir: canonical, dev: identity.dev })
}

/// Checks a requested group (see [`resolve_group`]) and the running apps, then plans it again.
/// Returns the group folder (canonical), the age cutoff and the items to remove.
fn prepare_group(req: &Request, id: &str) -> Result<(PathBuf, SystemTime, Vec<Item>), String> {
    let Resolved { rule, scanned, dir: canonical, .. } = resolve_group(req.catalog, req.platform, req.roots, req.last_scan, id)?;
    if scan::owner_running(scanned.child.as_deref(), &(req.running)()) {
        return Err("the app is running".into());
    }
    let cutoff = scan::cutoff(rule, req.now);
    // Fresh plan with the clean-time cutoff: files that changed since the scan are kept.
    let plan = walk::plan_contents(&canonical, cutoff);
    if plan.bytes > scanned.bytes.saturating_add(GROWTH_SLACK_BYTES) {
        return Err("folder grew since the scan; scan again".into());
    }
    if scanned.tier == Tier::Safe && rule.review_above_bytes.is_some_and(|limit| plan.bytes > limit) {
        return Err("folder now needs review; scan again".into());
    }
    Ok((canonical, cutoff, plan.items))
}

/// A single path component: no separators, no `.` or `..`.
fn is_plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None))
}

/// The item must resolve to exactly itself inside the group folder and still be the object that
/// was planned, unchanged and old.
fn verify_item(item: &Item, group_dir: &Path, cutoff: SystemTime) -> Result<(), String> {
    let path = item.path.as_path();
    if path == group_dir || !path.starts_with(group_dir) {
        return Err("outside the group folder".into());
    }
    if path.to_str().is_none() {
        return Err("name is not valid UTF-8".into());
    }
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("cannot read: {e}"))?;
    if Identity::of(&meta) != item.identity {
        return Err("changed since it was planned".into());
    }
    if !walk::is_old(&meta, cutoff) {
        return Err("changed recently".into());
    }
    let canonical = std::fs::canonicalize(path).map_err(|e| format!("cannot resolve: {e}"))?;
    if canonical != path {
        return Err("path changed (symlink)".into());
    }
    if item.is_dir() && !walk::still_removable_as_one(path, &item.identity, cutoff) {
        return Err("folder changed while cleaning".into());
    }
    Ok(())
}
