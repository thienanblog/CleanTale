//! Scanning: find cleanable groups and measure them. Scanning never changes the disk.
//!
//! A scan covers all rules for the platform, the quick set, or rules the user picked by id
//! ([`Scope`]). It can report progress and be cancelled; a cancelled scan returns no report.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Grouping, Platform, Rule, Tier};
use crate::roots::Roots;
use crate::walk::{self, Identity, Plan};

/// What a scan covers. Rules are named by id only; paths always come from the catalog and roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanMode {
    /// Rules marked `quick` in the catalog (app caches).
    Quick,
    /// Every rule for the platform.
    Full,
    /// The rules the user picked.
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub mode: ScanMode,
    /// Rule ids; only used by [`ScanMode::Custom`].
    pub rule_ids: Vec<String>,
}

impl Scope {
    pub fn full() -> Scope {
        Scope { mode: ScanMode::Full, rule_ids: Vec::new() }
    }

    /// The rules this scope covers, in catalog order. A custom scope must name at least one rule,
    /// and every id must be a rule of this platform.
    pub fn rules<'c>(&self, catalog: &'c Catalog, platform: Platform) -> Result<Vec<&'c Rule>, String> {
        let rules: Vec<&Rule> = catalog.for_platform(platform).collect();
        match self.mode {
            ScanMode::Full => Ok(rules),
            ScanMode::Quick => Ok(rules.into_iter().filter(|r| r.quick).collect()),
            ScanMode::Custom => {
                if self.rule_ids.is_empty() {
                    return Err("pick at least one location".into());
                }
                if let Some(bad) = self.rule_ids.iter().find(|id| !rules.iter().any(|r| &r.id == *id)) {
                    return Err(format!("unknown location {bad:?}"));
                }
                Ok(rules.into_iter().filter(|r| self.rule_ids.contains(&r.id)).collect())
            }
        }
    }
}

/// One scannable location (a rule), for the location picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    pub id: String,
    pub title: crate::catalog::Text,
    pub why: crate::catalog::Text,
    pub quick: bool,
    /// The folder exists and can be read now (false before the user grants access).
    pub available: bool,
}

/// The rules of this platform as locations.
pub fn locations(catalog: &Catalog, platform: Platform, roots: &Roots) -> Vec<Location> {
    catalog
        .for_platform(platform)
        .map(|rule| Location {
            id: rule.id.clone(),
            title: rule.title.clone(),
            why: rule.why.clone(),
            quick: rule.quick,
            available: roots.get(rule.root).is_some_and(|root| std::fs::read_dir(root).is_ok()),
        })
        .collect()
}

/// Progress of a running scan, reported after each group is measured.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    /// The group just measured: its rule and folder name (none for a whole-root group).
    pub rule_id: String,
    pub child: Option<String>,
    /// Cleanable bytes found so far.
    pub bytes_found: u64,
}

/// The scan was cancelled; it produced no report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

#[derive(Default)]
pub struct Options<'a> {
    /// When set, the scan stops as soon as it can and returns [`Cancelled`].
    pub cancel: Option<&'a AtomicBool>,
    /// Called from worker threads after each group.
    pub progress: Option<&'a (dyn Fn(&Progress) + Sync)>,
}

/// Lower-cased names that identify apps running now: bundle ids, app names and the parts of a
/// bundle id after its first segment (`com.google.Chrome` gives `google` and `chrome`). A cache
/// folder whose name is one of these is skipped.
pub type RunningApps = HashSet<String>;

/// Adds the identifying names of one running app to `set`.
pub fn add_running_app(set: &mut RunningApps, bundle_id: Option<&str>, name: Option<&str>) {
    if let Some(id) = bundle_id {
        let id = id.to_lowercase();
        set.extend(id.split('.').skip(1).filter(|s| !s.is_empty()).map(str::to_string));
        set.insert(id);
    }
    if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
        set.insert(name.to_lowercase());
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    /// `<rule id>:<folder name>` for per-child rules, `<rule id>` for whole-root rules.
    pub id: String,
    pub rule_id: String,
    /// Folder name of a per-child group; none for a whole-root group.
    pub child: Option<String>,
    pub path: PathBuf,
    pub tier: Tier,
    /// Selected in the UI by default (safe tier, not too large, owner app not running).
    pub preselected: bool,
    /// The owning app is running (see [`RunningApps`]); cleaning skips the group.
    pub owner_running: bool,
    pub bytes: u64,
    pub files: u64,
    pub items: u64,
    pub kept_recent: u64,
    pub skipped_links: u64,
    pub errors: u64,
    /// Newest modification time of any file in the group, in seconds since the Unix epoch.
    pub newest_modified: Option<u64>,
    /// Identity of the group folder at scan time; cleaning refuses a replaced folder.
    #[serde(skip)]
    pub dir_identity: Option<Identity>,
}

/// The result of a completed scan. It lives only in memory: it is deliberately not
/// `Deserialize`, so a saved file can never be turned back into something `clean` accepts.
///
/// The saved summary type reads back from JSON...
/// ```
/// let _ = serde_json::from_str::<cleantale_core::summary::ScanSummary>("{}");
/// ```
/// ...but the same call does not compile for a report (E0277: `Deserialize` is not implemented).
/// ```compile_fail,E0277
/// let _ = serde_json::from_str::<cleantale_core::scan::ScanReport>("{}");
/// ```
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    /// Set by [`crate::session::ScanSession`] when the scan is stored; `clean` must name it, so a
    /// selection made on an older scan cannot be applied to a newer one.
    pub scan_id: u64,
    pub groups: Vec<Group>,
    pub total_bytes: u64,
    pub duration_ms: u64,
    /// Rules whose root is missing or not readable (for example before the user grants access).
    pub unavailable_rules: Vec<String>,
}

impl ScanReport {
    pub fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }
}

pub fn cutoff(rule: &Rule, now: SystemTime) -> SystemTime {
    now.checked_sub(Duration::from_secs(u64::from(rule.min_age_hours) * 3600))
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

pub fn group_id(rule: &Rule, child: Option<&str>) -> String {
    match child {
        Some(name) => format!("{}:{}", rule.id, name),
        None => rule.id.clone(),
    }
}

/// True when the group's folder name identifies a running app (see [`RunningApps`]).
pub fn owner_running(child: Option<&str>, running: &RunningApps) -> bool {
    child.is_some_and(|name| running.contains(&name.to_lowercase()))
}

/// Full scan of every rule for the platform, without progress or cancel.
pub fn scan(catalog: &Catalog, platform: Platform, roots: &Roots, running: &RunningApps, now: SystemTime) -> ScanReport {
    let rules: Vec<&Rule> = catalog.for_platform(platform).collect();
    scan_rules(&rules, roots, running, now, &Options::default()).expect("a scan without a cancel flag always finishes")
}

/// Scans the given rules (see [`Scope::rules`]). Returns [`Cancelled`] and no report when the
/// cancel flag is set at any point before the scan finishes.
pub fn scan_rules(rules: &[&Rule], roots: &Roots, running: &RunningApps, now: SystemTime, options: &Options) -> Result<ScanReport, Cancelled> {
    let started = Instant::now();
    let cancelled = || options.cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    let mut report = ScanReport::default();
    // List every group first so progress has a stable total.
    let mut targets = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        if cancelled() {
            return Err(Cancelled);
        }
        let Some(root) = roots.get(rule.root) else {
            report.unavailable_rules.push(rule.id.clone());
            continue;
        };
        match group_targets(rule, root) {
            Ok(found) => targets.extend(found.into_iter().map(|(child, path)| (index, child, path))),
            Err(()) => report.unavailable_rules.push(rule.id.clone()),
        }
    }
    let total = targets.len() as u64;
    let done = AtomicU64::new(0);
    let bytes_found = AtomicU64::new(0);
    let never = AtomicBool::new(false);
    let cancel = options.cancel.unwrap_or(&never);
    // Outer None: the group was cut short by a cancel. Inner None: nothing to clean there.
    let measured: Vec<Option<Option<(usize, Group)>>> = targets
        .into_par_iter()
        .map(|(index, child, path)| {
            let rule = rules[index];
            // The folder's identity is read before the walk and checked after it, so a folder
            // replaced mid-walk never pairs one folder's sizes with another folder's identity.
            let before = std::fs::symlink_metadata(&path).ok().map(|m| Identity::of(&m));
            let plan = walk::plan_contents_until(&path, cutoff(rule, now), cancel)?;
            let after = std::fs::symlink_metadata(&path).ok().map(|m| Identity::of(&m));
            let same = before.is_some_and(|b| after.is_some_and(|a| (a.dev, a.ino, a.is_dir) == (b.dev, b.ino, b.is_dir)));
            let group = make_group(rule, child, path, &plan, running, before.filter(|_| same));
            let keep = same && group.items > 0 && group.bytes > 0;
            let found = if keep { bytes_found.fetch_add(group.bytes, Ordering::Relaxed) + group.bytes } else { bytes_found.load(Ordering::Relaxed) };
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(progress) = options.progress {
                progress(&Progress { done, total, rule_id: rule.id.clone(), child: group.child.clone(), bytes_found: found });
            }
            Some(keep.then_some((index, group)))
        })
        .collect();
    // Any group cut short, or a flag set after the last group, discards the whole scan.
    if cancelled() || measured.iter().any(Option::is_none) {
        return Err(Cancelled);
    }
    let mut groups: Vec<(usize, Group)> = measured.into_iter().flatten().flatten().collect();
    groups.sort_by(|(ia, a), (ib, b)| ia.cmp(ib).then_with(|| b.bytes.cmp(&a.bytes)).then_with(|| a.id.cmp(&b.id)));
    report.groups = groups.into_iter().map(|(_, g)| g).collect();
    report.total_bytes = report.groups.iter().map(|g| g.bytes).sum();
    report.duration_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

/// The folders a rule turns into groups. Per-child: real (non-symlink) sub-folders of the root
/// that the rule does not deny. Loose files directly in the root are left alone.
fn group_targets(rule: &Rule, root: &Path) -> Result<Vec<(Option<String>, PathBuf)>, ()> {
    match rule.grouping {
        Grouping::Whole => Ok(vec![(None, root.to_path_buf())]),
        Grouping::PerChild => {
            let root_dev = Identity::of(&std::fs::symlink_metadata(root).map_err(|_| ())?).dev;
            let entries = std::fs::read_dir(root).map_err(|_| ())?;
            let mut out = Vec::new();
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else { continue };
                if rule.denies(&name) {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
                // A volume mounted directly under the root is not a cache folder: never a group.
                if meta.file_type().is_dir() && Identity::of(&meta).dev == root_dev {
                    out.push((Some(name), path));
                }
            }
            Ok(out)
        }
    }
}

fn make_group(rule: &Rule, child: Option<String>, path: PathBuf, plan: &Plan, running: &RunningApps, dir_identity: Option<Identity>) -> Group {
    let owner_running = owner_running(child.as_deref(), running);
    let too_large = rule.review_above_bytes.is_some_and(|limit| plan.bytes > limit);
    let tier = if too_large { Tier::Review } else { rule.tier };
    Group {
        dir_identity,
        id: group_id(rule, child.as_deref()),
        rule_id: rule.id.clone(),
        preselected: tier == Tier::Safe && !owner_running,
        owner_running,
        child,
        path,
        tier,
        bytes: plan.bytes,
        files: plan.files,
        items: plan.items.len() as u64,
        kept_recent: plan.kept_recent,
        skipped_links: plan.skipped_links,
        errors: plan.errors,
        newest_modified: plan.newest_modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()),
    }
}
