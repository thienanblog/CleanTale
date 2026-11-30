//! Plans what to remove inside one group folder.
//!
//! The walk never follows symlinks, never leaves the group folder's volume (a disk mounted inside
//! a cache folder is skipped), and never plans the group folder itself, only its contents.
//! A sub-folder whose whole tree is old enough (files and folders alike) and holds no symlinks,
//! mount points or unreadable entries becomes one item, so the Trash gets one entry instead of
//! thousands. Otherwise the walk goes inside it and plans its old entries one by one.
//!
//! Every item records the identity of what was planned (device, inode, type, modification time)
//! so the cleaner can refuse anything that changed before removal.
//!
//! Scans can be cancelled ([`plan_contents_until`]). A cancelled walk returns no plan at all, so a
//! half-measured group never reaches a report. The cleaner's own walks cannot be cancelled.

use std::fs::Metadata;
use std::sync::atomic::{AtomicBool, Ordering};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Deeper trees are left alone rather than risking a stack overflow.
const MAX_DEPTH: usize = 64;

/// What a path pointed to when it was planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub dev: u64,
    pub ino: u64,
    pub is_dir: bool,
    pub modified: Option<SystemTime>,
}

impl Identity {
    pub fn of(meta: &Metadata) -> Identity {
        let (dev, ino) = dev_ino(meta);
        Identity { dev, ino, is_dir: meta.file_type().is_dir(), modified: meta.modified().ok() }
    }
}

#[cfg(unix)]
fn dev_ino(meta: &Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(not(unix))]
fn dev_ino(_meta: &Metadata) -> (u64, u64) {
    // Windows: no stable device/inode through std yet; the cleaner falls back to type and mtime.
    (0, 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
    pub identity: Identity,
}

impl Item {
    pub fn is_dir(&self) -> bool {
        self.identity.is_dir
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub items: Vec<Item>,
    pub bytes: u64,
    pub files: u64,
    /// Files kept because they changed after the cutoff.
    pub kept_recent: u64,
    /// Symlinks, special files and mount points that are never touched.
    pub skipped_links: u64,
    /// Entries that could not be read.
    pub errors: u64,
    /// Newest modification time of any regular file seen, kept or planned. Display only.
    pub newest_modified: Option<SystemTime>,
}

impl Plan {
    fn absorb_counters(&mut self, other: &Plan) {
        self.kept_recent += other.kept_recent;
        self.skipped_links += other.skipped_links;
        self.errors += other.errors;
        self.note_modified(other.newest_modified);
    }

    fn note_modified(&mut self, modified: Option<SystemTime>) {
        if modified > self.newest_modified {
            self.newest_modified = modified;
        }
    }
}

/// Plans the contents of `dir`. Entries modified at or after `cutoff` are kept.
pub fn plan_contents(dir: &Path, cutoff: SystemTime) -> Plan {
    plan_dir(dir, cutoff, None).expect("a walk without a cancel flag always finishes")
}

/// Like [`plan_contents`], but stops early when `cancel` is set and then returns `None`, never a
/// partial plan.
pub fn plan_contents_until(dir: &Path, cutoff: SystemTime, cancel: &AtomicBool) -> Option<Plan> {
    plan_dir(dir, cutoff, Some(cancel))
}

fn plan_dir(dir: &Path, cutoff: SystemTime, cancel: Option<&AtomicBool>) -> Option<Plan> {
    let plan = match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_dir() => walk(dir, cutoff, Identity::of(&meta).dev, 0, cancel).plan,
        _ => Plan { errors: 1, ..Plan::default() },
    };
    // Checked after the walk too: a flag set at any point means the result is thrown away.
    if cancel.is_some_and(is_set) { None } else { Some(plan) }
}

fn is_set(flag: &AtomicBool) -> bool {
    flag.load(Ordering::Relaxed)
}

/// True when the folder still is what was planned and everything in it is still older than
/// `cutoff` on the same volume, with no symlinks or unreadable entries.
pub fn still_removable_as_one(dir: &Path, planned: &Identity, cutoff: SystemTime) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return false };
    Identity::of(&meta) == *planned && is_old(&meta, cutoff) && walk(dir, cutoff, planned.dev, 0, None).complete
}

struct Walked {
    plan: Plan,
    /// True when everything below is planned and nothing was kept, skipped or unreadable.
    complete: bool,
}

fn walk(dir: &Path, cutoff: SystemTime, dev: u64, depth: usize, cancel: Option<&AtomicBool>) -> Walked {
    let mut plan = Plan::default();
    // A cancelled walk is never complete, so nothing above it is collapsed into one item.
    if depth >= MAX_DEPTH || cancel.is_some_and(is_set) {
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
        if cancel.is_some_and(is_set) {
            complete = false;
            break;
        }
        let Ok(entry) = entry else {
            plan.errors += 1;
            complete = false;
            continue;
        };
        let path = entry.path();
        // Names the Trash backend cannot pass through losslessly are left alone.
        if path.to_str().is_none() {
            plan.errors += 1;
            complete = false;
            continue;
        }
        // symlink_metadata: a symlink is reported as a symlink, never as its target.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            plan.errors += 1;
            complete = false;
            continue;
        };
        let identity = Identity::of(&meta);
        let file_type = meta.file_type();
        if identity.dev != dev {
            // A mount point inside the group: another volume is never cleaned.
            plan.skipped_links += 1;
            complete = false;
        } else if file_type.is_file() {
            plan.note_modified(identity.modified);
            if is_old(&meta, cutoff) {
                let bytes = disk_bytes(&meta);
                plan.bytes += bytes;
                plan.files += 1;
                plan.items.push(Item { path, bytes, files: 1, identity });
            } else {
                plan.kept_recent += 1;
                complete = false;
            }
        } else if file_type.is_dir() {
            let sub = walk(&path, cutoff, dev, depth + 1, cancel);
            plan.absorb_counters(&sub.plan);
            plan.bytes += sub.plan.bytes;
            plan.files += sub.plan.files;
            if sub.complete && is_old(&meta, cutoff) {
                plan.items.push(Item { path, bytes: sub.plan.bytes, files: sub.plan.files, identity });
            } else {
                complete = false;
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

pub fn is_old(meta: &Metadata, cutoff: SystemTime) -> bool {
    // Unknown modification time counts as recent: keep it.
    meta.modified().map(|m| m < cutoff).unwrap_or(false)
}

/// Bytes the entry occupies on disk (what removing it frees), not its logical length.
#[cfg(unix)]
pub(crate) fn disk_bytes(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
pub(crate) fn disk_bytes(meta: &Metadata) -> u64 {
    meta.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn aged(path: &Path, hours: u64) {
        let t = SystemTime::now() - Duration::from_secs(hours * 3600);
        std::fs::set_times_nofollow(path, std::fs::FileTimes::new().set_modified(t)).unwrap();
    }

    #[test]
    fn cancelled_walk_returns_no_plan() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("a")).unwrap();
        std::fs::write(root.join("a/f"), b"x").unwrap();
        aged(&root.join("a/f"), 48);
        aged(&root.join("a"), 48);
        let cutoff = SystemTime::now() - Duration::from_secs(24 * 3600);

        let cancel = AtomicBool::new(false);
        let plan = plan_contents_until(&root, cutoff, &cancel).expect("not cancelled");
        assert_eq!(plan, plan_contents(&root, cutoff), "the cancellable walk plans the same as the normal one");
        assert_eq!(plan.items.len(), 1);

        cancel.store(true, Ordering::Relaxed);
        assert_eq!(plan_contents_until(&root, cutoff, &cancel), None);
        // An interrupted walk is never complete, so a parent could not collapse it into one item.
        assert!(!walk(&root, cutoff, Identity::of(&std::fs::symlink_metadata(&root).unwrap()).dev, 0, Some(&cancel)).complete);
    }

    #[test]
    fn newest_modified_covers_kept_and_planned_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("a")).unwrap();
        std::fs::write(root.join("a/old"), b"x").unwrap();
        std::fs::write(root.join("new"), b"x").unwrap();
        aged(&root.join("a/old"), 48);
        let cutoff = SystemTime::now() - Duration::from_secs(24 * 3600);
        let plan = plan_contents(&root, cutoff);
        let new = std::fs::metadata(root.join("new")).unwrap().modified().unwrap();
        assert_eq!(plan.newest_modified, Some(new));
        assert_eq!(plan.kept_recent, 1);
    }
}
