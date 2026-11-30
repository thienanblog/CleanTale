//! Scanning: find cleanable groups and measure them. Scanning never changes the disk.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use rayon::prelude::*;
use serde::Serialize;

use crate::catalog::{Catalog, Grouping, Platform, Rule, Tier};
use crate::roots::Roots;
use crate::walk::{self, Identity, Plan};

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
    /// Identity of the group folder at scan time; cleaning refuses a replaced folder.
    #[serde(skip)]
    pub dir_identity: Option<Identity>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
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

pub fn scan(catalog: &Catalog, platform: Platform, roots: &Roots, running: &RunningApps, now: SystemTime) -> ScanReport {
    let started = Instant::now();
    let mut report = ScanReport::default();
    for rule in catalog.for_platform(platform) {
        let Some(root) = roots.get(rule.root) else {
            report.unavailable_rules.push(rule.id.clone());
            continue;
        };
        let targets = match group_targets(rule, root) {
            Ok(targets) => targets,
            Err(()) => {
                report.unavailable_rules.push(rule.id.clone());
                continue;
            }
        };
        let cut = cutoff(rule, now);
        let mut groups: Vec<Group> = targets
            .into_par_iter()
            .map(|(child, path)| {
                let plan = walk::plan_contents(&path, cut);
                make_group(rule, child, path, &plan, running)
            })
            .filter(|g| g.items > 0 && g.bytes > 0)
            .collect();
        groups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
        report.groups.extend(groups);
    }
    report.total_bytes = report.groups.iter().map(|g| g.bytes).sum();
    report.duration_ms = started.elapsed().as_millis() as u64;
    report
}

/// The folders a rule turns into groups. Per-child: real (non-symlink) sub-folders of the root
/// that the rule does not deny. Loose files directly in the root are left alone.
fn group_targets(rule: &Rule, root: &Path) -> Result<Vec<(Option<String>, PathBuf)>, ()> {
    match rule.grouping {
        Grouping::Whole => Ok(vec![(None, root.to_path_buf())]),
        Grouping::PerChild => {
            let entries = std::fs::read_dir(root).map_err(|_| ())?;
            let mut out = Vec::new();
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else { continue };
                if rule.denies(&name) {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
                if meta.file_type().is_dir() {
                    out.push((Some(name), path));
                }
            }
            Ok(out)
        }
    }
}

fn make_group(rule: &Rule, child: Option<String>, path: PathBuf, plan: &Plan, running: &RunningApps) -> Group {
    let owner_running = owner_running(child.as_deref(), running);
    let too_large = rule.review_above_bytes.is_some_and(|limit| plan.bytes > limit);
    let tier = if too_large { Tier::Review } else { rule.tier };
    let dir_identity = std::fs::symlink_metadata(&path).ok().map(|m| Identity::of(&m));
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
    }
}
