//! What a group is made of: its largest direct sub-folders and files. Read-only.
//!
//! The group must come from the current in-memory scan, and its folder is checked again the same
//! way `clean` checks it (real, canonical, same folder as scanned). Entries follow the walk rules:
//! symlinks, special files and other volumes are counted as skipped and never entered, and sizes
//! are what a clean would remove now (files older than the rule's age).

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::catalog::{Catalog, Platform};
use crate::clean::{resolve_group, Resolved};
use crate::roots::Roots;
use crate::scan::{self, ScanReport};
use crate::walk::{self, Identity, Plan};

pub const DEFAULT_LIMIT: usize = 20;
pub const MAX_LIMIT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Name relative to the group folder (one path component, never a full path).
    pub name: String,
    pub is_dir: bool,
    /// Cleanable bytes and files (older than the rule's age).
    pub bytes: u64,
    pub files: u64,
    /// Files kept because they changed recently.
    pub kept_recent: u64,
    /// Newest modification time of any file inside, in seconds since the Unix epoch.
    pub newest_modified: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rest {
    pub count: u64,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Breakdown {
    pub group_id: String,
    /// Largest first, at most the requested limit.
    pub entries: Vec<Entry>,
    /// Everything after the limit, added up.
    pub rest: Rest,
    /// Symlinks, special files and mount points anywhere in the group (never entered).
    pub skipped: u64,
    /// Entries that could not be read.
    pub errors: u64,
}

pub struct Request<'a> {
    pub catalog: &'a Catalog,
    pub platform: Platform,
    pub roots: &'a Roots,
    pub last_scan: &'a ScanReport,
    pub group_id: &'a str,
    /// Clamped to 1..=200.
    pub limit: usize,
    pub now: SystemTime,
}

pub fn group_breakdown(req: &Request) -> Result<Breakdown, String> {
    let Resolved { rule, dir, dev, .. } = resolve_group(req.catalog, req.platform, req.roots, req.last_scan, req.group_id)?;
    let cutoff = scan::cutoff(rule, req.now);
    let mut out = Breakdown { group_id: req.group_id.to_string(), entries: Vec::new(), rest: Rest::default(), skipped: 0, errors: 0 };
    let entries = std::fs::read_dir(&dir).map_err(|e| format!("cannot read folder: {e}"))?;
    let mut all = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            out.errors += 1;
            continue;
        };
        let Ok(name) = entry.file_name().into_string() else {
            out.errors += 1;
            continue;
        };
        let path = entry.path();
        // symlink_metadata: a symlink is seen as a symlink, never as its target.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            out.errors += 1;
            continue;
        };
        let identity = Identity::of(&meta);
        let file_type = meta.file_type();
        if identity.dev != dev {
            // A volume mounted inside the group is never entered.
            out.skipped += 1;
        } else if file_type.is_file() {
            let old = walk::is_old(&meta, cutoff);
            all.push(Entry {
                name,
                is_dir: false,
                bytes: if old { walk::disk_bytes(&meta) } else { 0 },
                files: u64::from(old),
                kept_recent: u64::from(!old),
                newest_modified: epoch_secs(identity.modified),
            });
        } else if file_type.is_dir() {
            // Same device as the group (checked above), so the walk stays on this volume.
            let plan: Plan = walk::plan_contents(&path, cutoff);
            out.errors += plan.errors;
            out.skipped += plan.skipped_links;
            all.push(Entry {
                name,
                is_dir: true,
                bytes: plan.bytes,
                files: plan.files,
                kept_recent: plan.kept_recent,
                newest_modified: epoch_secs(plan.newest_modified),
            });
        } else {
            out.skipped += 1;
        }
    }
    all.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| b.kept_recent.cmp(&a.kept_recent)).then_with(|| a.name.cmp(&b.name)));
    let limit = req.limit.clamp(1, MAX_LIMIT);
    for entry in all.drain(limit.min(all.len())..) {
        out.rest.count += 1;
        out.rest.bytes += entry.bytes;
        out.rest.files += entry.files;
    }
    out.entries = all;
    Ok(out)
}

fn epoch_secs(t: Option<SystemTime>) -> Option<u64> {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs())
}
