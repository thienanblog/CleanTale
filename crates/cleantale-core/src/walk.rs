//! Plans what to remove inside one group folder.
//!
//! The walk never follows symlinks and never plans the group folder itself, only its contents.
//! A sub-folder whose whole tree is old enough (files and folders alike) and holds no symlinks or
//! unreadable entries becomes one item, so the Trash gets one entry instead of thousands.
//! Otherwise the walk goes inside it and plans its old entries one by one.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Deeper trees are left alone rather than risking a stack overflow.
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub items: Vec<Item>,
    pub bytes: u64,
    pub files: u64,
    /// Files kept because they changed after the cutoff.
    pub kept_recent: u64,
    /// Symlinks and special files that are never touched.
    pub skipped_links: u64,
    /// Entries that could not be read.
    pub errors: u64,
}

impl Plan {
    fn absorb_counters(&mut self, other: &Plan) {
        self.kept_recent += other.kept_recent;
        self.skipped_links += other.skipped_links;
        self.errors += other.errors;
    }
}

/// Plans the contents of `dir`. Entries modified at or after `cutoff` are kept.
pub fn plan_contents(dir: &Path, cutoff: SystemTime) -> Plan {
    walk(dir, cutoff, 0).plan
}

/// True when the folder and everything in it is still older than `cutoff`, with no symlinks or
/// unreadable entries: the same test that let the planner remove it as one item.
pub fn still_removable_as_one(dir: &Path, cutoff: SystemTime) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return false };
    meta.file_type().is_dir() && is_old(&meta, cutoff) && walk(dir, cutoff, 0).complete
}

struct Walked {
    plan: Plan,
    /// True when everything below is planned and nothing was kept, skipped or unreadable.
    complete: bool,
}

fn walk(dir: &Path, cutoff: SystemTime, depth: usize) -> Walked {
    let mut plan = Plan::default();
    if depth >= MAX_DEPTH {
        plan.errors += 1;
        return Walked { plan, complete: false };
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => {
            plan.errors += 1;
            return Walked { plan, complete: false };
        }
    };
    let mut complete = true;
    for entry in entries {
        let Ok(entry) = entry else {
            plan.errors += 1;
            complete = false;
            continue;
        };
        let path = entry.path();
        // symlink_metadata: a symlink is reported as a symlink, never as its target.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            plan.errors += 1;
            complete = false;
            continue;
        };
        let file_type = meta.file_type();
        if file_type.is_file() {
            if is_old(&meta, cutoff) {
                let bytes = disk_bytes(&meta);
                plan.bytes += bytes;
                plan.files += 1;
                plan.items.push(Item { path, bytes, files: 1, is_dir: false });
            } else {
                plan.kept_recent += 1;
                complete = false;
            }
        } else if file_type.is_dir() {
            let sub = walk(&path, cutoff, depth + 1);
            plan.absorb_counters(&sub.plan);
            if sub.complete && is_old(&meta, cutoff) {
                plan.bytes += sub.plan.bytes;
                plan.files += sub.plan.files;
                plan.items.push(Item { path, bytes: sub.plan.bytes, files: sub.plan.files, is_dir: true });
            } else {
                complete = false;
                plan.bytes += sub.plan.bytes;
                plan.files += sub.plan.files;
                plan.items.extend(sub.plan.items);
            }
        } else {
            // Symlinks, sockets, pipes, devices.
            plan.skipped_links += 1;
            complete = false;
        }
    }
    Walked { plan, complete }
}

fn is_old(meta: &Metadata, cutoff: SystemTime) -> bool {
    // Unknown modification time counts as recent: keep it.
    meta.modified().map(|m| m < cutoff).unwrap_or(false)
}

/// Bytes the entry occupies on disk (what removing it frees), not its logical length.
#[cfg(unix)]
fn disk_bytes(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
fn disk_bytes(meta: &Metadata) -> u64 {
    meta.len()
}
