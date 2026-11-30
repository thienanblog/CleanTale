//! Cleaning: remove what a fresh plan finds inside groups the user picked from the last scan.
//!
//! Safety rules, all enforced here rather than trusted from the caller:
//! - The caller names groups by id only. Paths always come from the catalog and the roots.
//! - Each group's folder is rebuilt from its rule and root and must match the scanned group.
//! - The group folder must still be a real directory (not a symlink) and not denied.
//! - The plan is made again at clean time with the current time, so files that changed since the
//!   scan are kept.
//! - Right before removal, each item's canonical path must equal the planned path (no symlink
//!   swapped in on the way) and lie strictly inside the group folder, and a folder item must still
//!   be old throughout.
//!
//! Residual risk: a process running as the same user could swap a folder for a symlink in the
//! moment between these checks and the removal call. That needs malware already running as the
//! user; Trash mode keeps even that case recoverable.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Grouping, Platform};
use crate::roots::Roots;
use crate::scan::{self, RunningApps, ScanReport};
use crate::walk;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// Move to the Trash / Recycle Bin (recoverable). The default.
    Trash,
    /// Remove permanently.
    Delete,
}

/// Performs the actual removal. Tests use a fake; the app uses [`crate::remover::SystemRemover`].
pub trait Remover: Sync {
    fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String>;
}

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

#[allow(clippy::too_many_arguments)]
pub fn clean(
    catalog: &Catalog,
    platform: Platform,
    roots: &Roots,
    last_scan: &ScanReport,
    group_ids: &[String],
    mode: Mode,
    remover: &dyn Remover,
    running: &RunningApps,
    now: SystemTime,
) -> CleanReport {
    let mut report = CleanReport {
        mode,
        freed_bytes: 0,
        removed_items: 0,
        removed_files: 0,
        cleaned_groups: Vec::new(),
        rejected: Vec::new(),
        failures: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    for id in group_ids {
        if !seen.insert(id.as_str()) {
            continue;
        }
        let group_dir = match resolve_group(catalog, platform, roots, last_scan, id, running, now) {
            Ok(found) => found,
            Err(reason) => {
                report.rejected.push(Rejected { group_id: id.clone(), reason });
                continue;
            }
        };
        let (group_dir, rule_cutoff) = group_dir;
        // Fresh plan with the clean-time cutoff: files that changed since the scan are kept.
        let plan = walk::plan_contents(&group_dir, rule_cutoff);
        let mut any = false;
        for item in plan.items {
            if let Err(reason) = verify_item(&item.path, &group_dir) {
                report.failures.push(Failure { path: item.path, reason });
                continue;
            }
            if item.is_dir && !walk::still_removable_as_one(&item.path, rule_cutoff) {
                report.failures.push(Failure { path: item.path, reason: "changed while cleaning".into() });
                continue;
            }
            match remover.remove(&item.path, item.is_dir, mode) {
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

/// Checks a requested group against the catalog, the roots and the last scan. Returns the group
/// folder (canonical) and the age cutoff for its rule.
#[allow(clippy::too_many_arguments)]
fn resolve_group(
    catalog: &Catalog,
    platform: Platform,
    roots: &Roots,
    last_scan: &ScanReport,
    id: &str,
    running: &RunningApps,
    now: SystemTime,
) -> Result<(PathBuf, SystemTime), String> {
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
    if scan::owner_running(scanned.child.as_deref(), running) {
        return Err("the app is running".into());
    }
    Ok((canonical, scan::cutoff(rule, now)))
}

/// A single path component: no separators, no `.` or `..`.
fn is_plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None))
}

/// The item must resolve to exactly itself and sit strictly inside the group folder.
fn verify_item(path: &Path, group_dir: &Path) -> Result<(), String> {
    if path == group_dir || !path.starts_with(group_dir) {
        return Err("outside the group folder".into());
    }
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("cannot read: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("became a symlink".into());
    }
    let canonical = std::fs::canonicalize(path).map_err(|e| format!("cannot resolve: {e}"))?;
    if canonical != path {
        return Err("path changed (symlink)".into());
    }
    Ok(())
}
