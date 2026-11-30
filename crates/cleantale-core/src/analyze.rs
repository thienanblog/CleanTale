//! Disk usage analyzer: a read-only tree of one folder the user chose (the home folder or any other
//! folder), and moving chosen entries of that tree to the Trash under strict guards.
//!
//! The walk never follows symlinks and never leaves the root's volume. Folders and files of at
//! least [`SMALL_FILE`] bytes get a node; smaller files are only added up per folder, so memory
//! stays bounded on a home folder with millions of files. Sizes are allocated bytes (what the disk
//! really uses), and a hard-linked file is counted once.
//!
//! Removal ([`trash`]) only ever moves to the Trash and only takes node ids of the tree in memory.
//! It refuses the root, anything inside `~/Library` (the cache rules handle that), the standard
//! home folders themselves, photo and music libraries, secret-looking folders, anything holding
//! one of those, and anything whose identity (or any parent's) changed since the walk.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::clean::{Mode, Remover};
use crate::walk::Identity;
use crate::Error;

/// Files below this size are added up per folder instead of getting a node of their own.
pub const SMALL_FILE: u64 = 1_000_000;

/// Folders directly in the home folder that are never moved to the Trash as a whole.
const STANDARD_FOLDERS: &[&str] =
    &["Applications", "Desktop", "Documents", "Downloads", "Library", "Movies", "Music", "Pictures", "Public", "Sites"];

/// Package extensions of photo, music and video libraries: removing one loses a whole library.
const MEDIA_LIBRARIES: &[&str] = &["photoslibrary", "photolibrary", "migratedphotolibrary", "aplibrary", "musiclibrary", "tvlibrary"];

/// Folder names that usually hold keys or credentials.
const SECRET_FOLDERS: &[&str] = &[".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".password-store", ".1password"];
const SECRET_WORDS: &[&str] = &["secret", "credential", "token", "password", "keychain"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Dir,
    File,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: OsString,
    pub parent: Option<u32>,
    pub kind: Kind,
    pub identity: Identity,
    /// Allocated bytes; for a folder, everything below it.
    pub bytes: u64,
    pub files: u64,
    /// Files under [`SMALL_FILE`] directly in this folder, added up without nodes.
    pub small_bytes: u64,
    pub small_files: u64,
    /// Newest modification time of any file below (or of the file itself).
    pub newest: Option<SystemTime>,
    pub children: Vec<u32>,
    /// The folder could not be listed (macOS protects it, or no permission).
    pub unreadable: bool,
    /// This folder's listing was not complete: an entry could not be read, a volume is mounted
    /// in it, or a sub-folder was not opened.
    pub incomplete: bool,
    /// Something below this node is unreadable or incomplete.
    pub incomplete_below: bool,
    /// Something below this node has a protected name (media library, secrets).
    pub guarded_below: bool,
    /// Bytes of hard-linked files below (or this file itself): another link keeps that data on
    /// disk, so moving it to the Trash may not free it.
    pub linked_bytes: u64,
    /// Moved to the Trash from this tree; no longer listed.
    pub removed: bool,
}

#[derive(Debug, Clone)]
pub struct Tree {
    pub root: PathBuf,
    /// Folders not opened by the walk; a re-check before moving skips them the same way.
    pub skip: Vec<PathBuf>,
    /// Index 0 is the root. A child always has a larger index than its parent.
    pub nodes: Vec<Node>,
    /// Symlinks, special files and mount points (never entered).
    pub skipped: u64,
    /// Entries that could not be read.
    pub errors: u64,
    pub duration: Duration,
}

/// Pause, resume and cancel for a running walk. Workers check it before each folder.
#[derive(Debug, Default)]
pub struct Control {
    cancel: AtomicBool,
    paused: AtomicBool,
}

impl Control {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }
    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    /// Waits while paused. False once cancelled.
    fn proceed(&self) -> bool {
        loop {
            if self.is_cancelled() {
                return false;
            }
            if !self.is_paused() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cancelled;

/// Running totals for progress reports.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    /// Name of the folder just read (a name, never a full path).
    pub current: String,
}

#[derive(Default)]
struct Counters {
    files: AtomicU64,
    folders: AtomicU64,
    bytes: AtomicU64,
    /// (device, inode) of hard-linked files already counted, across all workers.
    seen_links: std::sync::Mutex<HashSet<(u64, u64)>>,
}

/// Walks `root` (a folder). Returns `Cancelled` if `control` was cancelled before the end.
/// Folders in `skip` are listed as unreadable without being opened (other apps' containers: on
/// macOS, opening them asks the user for extra consent).
pub fn analyze(root: &Path, skip: &[PathBuf], control: &Control, progress: &(dyn Fn(&Progress) + Sync)) -> Result<Tree, Cancelled> {
    let started = Instant::now();
    let root = std::fs::canonicalize(root).map_err(|_| Cancelled)?;
    let meta = std::fs::symlink_metadata(&root).map_err(|_| Cancelled)?;
    let identity = Identity::of(&meta);
    let counters = Counters::default();
    let name = root.file_name().map(OsStr::to_os_string).unwrap_or_else(|| root.as_os_str().to_os_string());

    // The root's own listing runs here; each sub-folder of the root is walked on its own thread.
    let mut top = Walk::new(identity.dev, skip, control, &counters, progress);
    top.nodes.push(Node::dir(name, None, identity));
    let child_dirs = top.list(0, &root);
    let mut skipped = top.skipped;
    let mut errors = top.errors;
    let mut nodes = top.nodes;
    let subtrees: Vec<Option<Walk>> = child_dirs
        .par_iter()
        .map(|(index, path)| {
            let mut walk = Walk::new(identity.dev, skip, control, &counters, progress);
            let mut first = nodes_template(&nodes[*index as usize]);
            first.parent = None;
            walk.nodes.push(first);
            walk.run(path)?;
            Some(walk)
        })
        .collect();
    if control.is_cancelled() {
        return Err(Cancelled);
    }
    // Merge: each subtree's node 0 replaces the placeholder made by the root listing.
    for ((index, _), walk) in child_dirs.iter().zip(subtrees) {
        let walk = walk.ok_or(Cancelled)?;
        skipped += walk.skipped;
        errors += walk.errors;
        let offset = nodes.len() as u32 - 1;
        let remap = |i: u32| if i == 0 { *index } else { i + offset };
        let mut sub = walk.nodes.into_iter();
        let head = sub.next().expect("subtree root");
        let target = &mut nodes[*index as usize];
        target.children = head.children.iter().map(|&c| remap(c)).collect();
        target.small_bytes = head.small_bytes;
        target.small_files = head.small_files;
        target.unreadable = head.unreadable;
        target.incomplete = head.incomplete;
        target.newest = head.newest;
        target.linked_bytes = head.linked_bytes;
        for mut node in sub {
            node.parent = node.parent.map(remap);
            node.children = node.children.iter().map(|&c| remap(c)).collect();
            nodes.push(node);
        }
    }
    total_up(&mut nodes);
    Ok(Tree { root, skip: skip.to_vec(), nodes, skipped, errors, duration: started.elapsed() })
}

fn nodes_template(node: &Node) -> Node {
    Node::dir(node.name.clone(), None, node.identity)
}

/// Adds every node's size, file count and newest time into its parents. Children always come
/// after their parent, so one pass from the end is enough.
fn total_up(nodes: &mut [Node]) {
    for node in nodes.iter_mut() {
        if node.kind == Kind::Dir {
            node.bytes = node.small_bytes;
            node.files = node.small_files;
        }
        node.guarded_below = false;
        node.incomplete_below = false;
    }
    for i in (1..nodes.len()).rev() {
        let (bytes, files, linked, newest, guard, gap, parent) = {
            let n = &nodes[i];
            (
                n.bytes,
                n.files,
                n.linked_bytes,
                n.newest,
                n.guarded_below || guarded_name(&n.name),
                n.unreadable || n.incomplete || n.incomplete_below,
                n.parent,
            )
        };
        if let Some(p) = parent {
            let p = &mut nodes[p as usize];
            p.bytes += bytes;
            p.files += files;
            p.linked_bytes += linked;
            if newest > p.newest {
                p.newest = newest;
            }
            p.guarded_below |= guard;
            p.incomplete_below |= gap;
        }
    }
}

struct Walk<'a> {
    dev: u64,
    skip: &'a [PathBuf],
    control: &'a Control,
    counters: &'a Counters,
    progress: &'a (dyn Fn(&Progress) + Sync),
    nodes: Vec<Node>,
    skipped: u64,
    errors: u64,
}

impl<'a> Walk<'a> {
    fn new(
        dev: u64,
        skip: &'a [PathBuf],
        control: &'a Control,
        counters: &'a Counters,
        progress: &'a (dyn Fn(&Progress) + Sync),
    ) -> Walk<'a> {
        Walk { dev, skip, control, counters, progress, nodes: Vec::new(), skipped: 0, errors: 0 }
    }

    /// Walks the subtree whose root is node 0 at `path`. None if cancelled.
    fn run(&mut self, path: &Path) -> Option<()> {
        let mut stack = vec![(0u32, path.to_path_buf())];
        while let Some((index, dir)) = stack.pop() {
            if !self.control.proceed() {
                return None;
            }
            stack.extend(self.list(index, &dir));
        }
        Some(())
    }

    /// Lists one folder into node `index`. Returns its sub-folders to visit.
    fn list(&mut self, index: u32, dir: &Path) -> Vec<(u32, PathBuf)> {
        let mut subdirs = Vec::new();
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => {
                self.nodes[index as usize].unreadable = true;
                self.nodes[index as usize].incomplete = true;
                self.errors += 1;
                return subdirs;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                self.errors += 1;
                self.nodes[index as usize].incomplete = true;
                continue;
            };
            let name = entry.file_name();
            let path = dir.join(&name);
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                self.errors += 1;
                self.nodes[index as usize].incomplete = true;
                continue;
            };
            let file_type = meta.file_type();
            let identity = Identity::of(&meta);
            if file_type.is_dir() {
                if identity.dev != self.dev {
                    // A volume mounted inside the tree belongs to another disk.
                    self.skipped += 1;
                    self.nodes[index as usize].incomplete = true;
                    continue;
                }
                let child = self.nodes.len() as u32;
                let mut node = Node::dir(name, Some(index), identity);
                let skipped = self.skip.contains(&path);
                node.unreadable = skipped;
                self.nodes.push(node);
                self.nodes[index as usize].children.push(child);
                if !skipped {
                    subdirs.push((child, path));
                }
            } else if file_type.is_file() {
                let linked = hard_link_seen(&meta);
                if linked {
                    let mut seen = self.counters.seen_links.lock().unwrap_or_else(|e| e.into_inner());
                    if !seen.insert((identity.dev, identity.ino)) {
                        continue;
                    }
                }
                let bytes = allocated(&meta);
                self.counters.files.fetch_add(1, Ordering::Relaxed);
                self.counters.bytes.fetch_add(bytes, Ordering::Relaxed);
                let modified = meta.modified().ok();
                let parent = &mut self.nodes[index as usize];
                if modified > parent.newest {
                    parent.newest = modified;
                }
                if bytes >= SMALL_FILE {
                    let child = self.nodes.len() as u32;
                    self.nodes.push(Node {
                        name,
                        parent: Some(index),
                        kind: Kind::File,
                        identity,
                        bytes,
                        files: 1,
                        small_bytes: 0,
                        small_files: 0,
                        newest: modified,
                        children: Vec::new(),
                        unreadable: false,
                        incomplete: false,
                        incomplete_below: false,
                        guarded_below: false,
                        linked_bytes: if linked { bytes } else { 0 },
                        removed: false,
                    });
                    self.nodes[index as usize].children.push(child);
                } else {
                    parent.small_bytes += bytes;
                    parent.small_files += 1;
                    if linked {
                        parent.linked_bytes += bytes;
                    }
                }
            } else {
                // Symlinks, sockets, devices: never followed, never counted.
                self.skipped += 1;
            }
        }
        let folders = self.counters.folders.fetch_add(1, Ordering::Relaxed) + 1;
        (self.progress)(&Progress {
            files: self.counters.files.load(Ordering::Relaxed),
            folders,
            bytes: self.counters.bytes.load(Ordering::Relaxed),
            current: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        });
        subdirs
    }
}

impl Node {
    fn dir(name: OsString, parent: Option<u32>, identity: Identity) -> Node {
        Node {
            name,
            parent,
            kind: Kind::Dir,
            identity,
            bytes: 0,
            files: 0,
            small_bytes: 0,
            small_files: 0,
            newest: None,
            children: Vec::new(),
            unreadable: false,
            incomplete: false,
            incomplete_below: false,
            guarded_below: false,
            linked_bytes: 0,
            removed: false,
        }
    }
}

#[cfg(unix)]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    meta.len()
}

#[cfg(unix)]
fn hard_link_seen(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() > 1
}

#[cfg(not(unix))]
fn hard_link_seen(_meta: &std::fs::Metadata) -> bool {
    false
}

/// A name that marks a media library or a secret folder.
fn guarded_name(name: &OsStr) -> bool {
    let lower = name.to_string_lossy().to_lowercase();
    let media = Path::new(&lower).extension().and_then(OsStr::to_str).is_some_and(|ext| MEDIA_LIBRARIES.contains(&ext));
    media || SECRET_FOLDERS.contains(&lower.as_str()) || SECRET_WORDS.iter().any(|w| lower.contains(w))
}

/// Why an entry cannot be moved to the Trash from the analyzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Protection {
    /// The folder being analyzed.
    Root,
    /// Inside ~/Library: app data; only the cache rules clean there.
    Library,
    /// Desktop, Documents, Downloads… themselves (their contents are fine), or the home folder.
    StandardFolder,
    /// A photo, music or TV library, or a folder holding one.
    MediaLibrary,
    /// Keys or credentials, or a folder holding them.
    Secrets,
    /// The folder could not be read, so its contents are unknown.
    Unreadable,
    /// Part of the folder could not be read (or holds another volume), so it is not moved whole.
    Incomplete,
    /// Moving to the Trash from the analyzer is not available here (no home folder, or a
    /// platform without stable file identities yet).
    Unavailable,
}

/// The protected locations, resolved once: the home folder and its Library, canonical, plus the
/// Library's real location if it is a link.
#[derive(Debug, Clone)]
pub struct Guards {
    home: PathBuf,
    libraries: Vec<PathBuf>,
}

impl Guards {
    pub fn new(home: &Path) -> Guards {
        let home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
        let library = home.join("Library");
        let mut libraries = vec![library.clone()];
        if let Ok(real) = std::fs::canonicalize(&library)
            && real != library
        {
            libraries.push(real);
        }
        Guards { home, libraries }
    }
}

fn is_media_name(name: &str) -> bool {
    Path::new(name).extension().and_then(OsStr::to_str).is_some_and(|e| MEDIA_LIBRARIES.contains(&e))
}

impl Tree {
    pub fn path_of(&self, id: u32) -> PathBuf {
        let mut names = Vec::new();
        let mut at = Some(id);
        while let Some(i) = at {
            if i == 0 {
                break;
            }
            let node = &self.nodes[i as usize];
            names.push(node.name.as_os_str());
            at = node.parent;
        }
        let mut path = self.root.clone();
        for name in names.iter().rev() {
            path.push(name);
        }
        path
    }

    /// Ids from the root down to `id`, both included.
    pub fn chain(&self, id: u32) -> Vec<u32> {
        let mut chain = vec![id];
        let mut at = self.nodes[id as usize].parent;
        while let Some(i) = at {
            chain.push(i);
            at = self.nodes[i as usize].parent;
        }
        chain.reverse();
        chain
    }

    fn live(&self, id: u32) -> Option<&Node> {
        let node = self.nodes.get(id as usize)?;
        if self.chain(id).iter().any(|&i| self.nodes[i as usize].removed) {
            return None;
        }
        Some(node)
    }

    /// Why `id` may not be moved to the Trash, or None when it may.
    pub fn protection(&self, id: u32, guards: Option<&Guards>) -> Option<Protection> {
        if cfg!(not(unix)) {
            // No stable device and inode numbers yet, so a replaced entry could not be detected.
            return Some(Protection::Unavailable);
        }
        let Some(guards) = guards else { return Some(Protection::Unavailable) };
        if id == 0 {
            return Some(Protection::Root);
        }
        let node = &self.nodes[id as usize];
        if node.unreadable {
            return Some(Protection::Unreadable);
        }
        let path = self.path_of(id);
        if guards.libraries.iter().any(|l| path.starts_with(l)) {
            return Some(Protection::Library);
        }
        // The home folder itself, a folder holding it, or a standard folder right inside it.
        if guards.home.starts_with(&path) {
            return Some(Protection::StandardFolder);
        }
        if path.parent() == Some(guards.home.as_path()) && STANDARD_FOLDERS.iter().any(|f| OsStr::new(f) == node.name) {
            return Some(Protection::StandardFolder);
        }
        // Every folder above, including the analyzed folder and everything above it: picking a
        // folder inside a library or a secrets folder must not lift its protection.
        for component in path.components() {
            let name = component.as_os_str();
            if is_media_name(&name.to_string_lossy().to_lowercase()) {
                return Some(Protection::MediaLibrary);
            }
            if guarded_name(name) {
                return Some(Protection::Secrets);
            }
        }
        if node.guarded_below {
            return Some(self.guard_kind_below(id));
        }
        if node.kind == Kind::Dir && (node.incomplete || node.incomplete_below) {
            return Some(Protection::Incomplete);
        }
        None
    }

    fn guard_kind_below(&self, id: u32) -> Protection {
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            for &c in &self.nodes[i as usize].children {
                let name = self.nodes[c as usize].name.to_string_lossy().to_lowercase();
                if is_media_name(&name) {
                    return Protection::MediaLibrary;
                }
                stack.push(c);
            }
        }
        Protection::Secrets
    }

    /// One folder's direct entries, largest first, for the UI.
    pub fn listing(&self, id: u32, limit: usize, guards: Option<&Guards>) -> Option<Listing> {
        let node = self.live(id)?;
        let mut children: Vec<u32> = node.children.iter().copied().filter(|&c| !self.nodes[c as usize].removed).collect();
        children.sort_by_key(|&c| std::cmp::Reverse(self.nodes[c as usize].bytes));
        let rest: Vec<u32> = children.split_off(children.len().min(limit));
        let entry = |i: u32| self.entry(i, guards);
        Some(Listing {
            node: entry(id),
            trail: self.chain(id).into_iter().map(|i| Crumb { id: i, name: self.nodes[i as usize].name.to_string_lossy().into_owned() }).collect(),
            entries: children.into_iter().map(entry).collect(),
            rest: Totals {
                count: rest.len() as u64,
                bytes: rest.iter().map(|&i| self.nodes[i as usize].bytes).sum(),
                files: rest.iter().map(|&i| self.nodes[i as usize].files).sum(),
            },
            small: Totals { count: node.small_files, bytes: node.small_bytes, files: node.small_files },
        })
    }

    fn entry(&self, id: u32, guards: Option<&Guards>) -> Entry {
        let node = &self.nodes[id as usize];
        Entry {
            id,
            name: node.name.to_string_lossy().into_owned(),
            kind: node.kind,
            bytes: node.bytes,
            files: node.files,
            newest_modified: node.newest.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()),
            unreadable: node.unreadable,
            has_children: node.children.iter().any(|&c| !self.nodes[c as usize].removed) || node.small_files > 0,
            protection: self.protection(id, guards),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: u32,
    pub name: String,
    pub kind: Kind,
    pub bytes: u64,
    pub files: u64,
    /// Seconds since the Unix epoch.
    pub newest_modified: Option<u64>,
    pub unreadable: bool,
    pub has_children: bool,
    /// Set when the entry cannot be moved to the Trash from here.
    pub protection: Option<Protection>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Crumb {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub count: u64,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub node: Entry,
    /// From the root down to this folder.
    pub trail: Vec<Crumb>,
    /// Largest first, at most the requested limit.
    pub entries: Vec<Entry>,
    /// Entries after the limit, added up.
    pub rest: Totals,
    /// Small files directly in this folder (no entries of their own).
    pub small: Totals,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashReport {
    pub moved_items: u64,
    pub moved_files: u64,
    pub freed_bytes: u64,
    pub moved_names: Vec<String>,
    pub rejected: Vec<Refusal>,
    pub failures: Vec<Refusal>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub id: u32,
    pub reason: String,
}

/// Moves the chosen entries to the Trash. Never deletes permanently. Each id is checked again:
/// it must be in the tree, not protected, and it and every folder above it up to the root must
/// still be the same item (device, inode, type; for the item itself also its modification time)
/// and not a symlink. An id inside another chosen id is skipped (the outer one covers it).
pub fn trash(tree: &mut Tree, ids: &[u32], guards: Option<&Guards>, remover: &dyn Remover) -> TrashReport {
    let mut report = TrashReport::default();
    let mut chosen: Vec<u32> = ids.to_vec();
    chosen.sort_unstable();
    chosen.dedup();
    // Only entries that may go to the Trash count as covering the entries inside them; a refused
    // folder (the root, a standard folder) must not swallow what the user chose inside it.
    let mut allowed = Vec::new();
    for id in chosen {
        if tree.live(id).is_none() {
            report.rejected.push(Refusal { id, reason: "not in this analysis".into() });
        } else if let Some(p) = tree.protection(id, guards) {
            report.rejected.push(Refusal { id, reason: format!("protected: {p:?}") });
        } else {
            allowed.push(id);
        }
    }
    let allowed_set: HashSet<u32> = allowed.iter().copied().collect();
    for id in allowed {
        if tree.chain(id).iter().rev().skip(1).any(|a| allowed_set.contains(a)) {
            continue;
        }
        if let Err(reason) = verify(tree, id) {
            report.rejected.push(Refusal { id, reason });
            continue;
        }
        let path = tree.path_of(id);
        let node = &tree.nodes[id as usize];
        let (is_dir, bytes, files, name) = (
            node.kind == Kind::Dir,
            node.bytes.saturating_sub(node.linked_bytes),
            node.files,
            node.name.to_string_lossy().into_owned(),
        );
        match remover.remove(&path, is_dir, Mode::Trash) {
            Ok(()) => {
                report.moved_items += 1;
                report.moved_files += files;
                report.freed_bytes += bytes;
                report.moved_names.push(name);
                mark_removed(tree, id);
            }
            Err(reason) => report.failures.push(Refusal { id, reason }),
        }
    }
    report
}

/// The item and every folder above it, up to the root, are still what the walk saw. A folder is
/// also walked again: its size, file count and newest time must match the walk, and nothing
/// protected or unreadable may have appeared inside, so the move holds exactly what was reviewed.
fn verify(tree: &Tree, id: u32) -> Result<(), String> {
    verify_chain(tree, id)?;
    if tree.nodes[id as usize].kind == Kind::Dir {
        verify_contents(tree, id)?;
    }
    Ok(())
}

fn verify_contents(tree: &Tree, id: u32) -> Result<(), String> {
    let changed = || "changed since the analysis; analyze again".to_string();
    let then = &tree.nodes[id as usize];
    let control = Control::default();
    let counters = Counters::default();
    let quiet = |_: &Progress| {};
    let mut walk = Walk::new(tree.nodes[0].identity.dev, &tree.skip, &control, &counters, &quiet);
    walk.nodes.push(Node::dir(then.name.clone(), None, then.identity));
    walk.run(&tree.path_of(id)).ok_or_else(changed)?;
    let mut nodes = walk.nodes;
    total_up(&mut nodes);
    let now = &nodes[0];
    let protected_inside = now.guarded_below || now.unreadable || now.incomplete || now.incomplete_below;
    if protected_inside || now.bytes != then.bytes || now.files != then.files || now.newest != then.newest {
        return Err(changed());
    }
    Ok(())
}

fn verify_chain(tree: &Tree, id: u32) -> Result<(), String> {
    let root_dev = tree.nodes[0].identity.dev;
    for &i in &tree.chain(id) {
        let path = tree.path_of(i);
        let meta = std::fs::symlink_metadata(&path).map_err(|_| "no longer there; analyze again".to_string())?;
        if meta.file_type().is_symlink() {
            return Err("replaced by a link; analyze again".into());
        }
        let now = Identity::of(&meta);
        let then = tree.nodes[i as usize].identity;
        if now.dev != then.dev || now.ino != then.ino || now.is_dir != then.is_dir || now.dev != root_dev {
            return Err("changed since the analysis; analyze again".into());
        }
        if i == id && now.modified != then.modified {
            return Err("changed since the analysis; analyze again".into());
        }
    }
    Ok(())
}

fn mark_removed(tree: &mut Tree, id: u32) {
    let (bytes, files, linked) = (tree.nodes[id as usize].bytes, tree.nodes[id as usize].files, tree.nodes[id as usize].linked_bytes);
    tree.nodes[id as usize].removed = true;
    let mut at = tree.nodes[id as usize].parent;
    while let Some(i) = at {
        let node = &mut tree.nodes[i as usize];
        node.bytes = node.bytes.saturating_sub(bytes);
        node.files = node.files.saturating_sub(files);
        node.linked_bytes = node.linked_bytes.saturating_sub(linked);
        at = node.parent;
    }
}

/// Saved result of the last finished analysis, for display at launch. Display only: moving to
/// the Trash always needs the tree of an analysis done in this run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisSummary {
    pub version: u32,
    /// Seconds since the Unix epoch.
    pub at: u64,
    /// "home" or "other".
    pub target: String,
    pub root_name: String,
    pub total_bytes: u64,
    pub files: u64,
    pub duration_ms: u64,
    /// The root's largest entries.
    pub entries: Vec<SummaryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryEntry {
    pub name: String,
    pub kind: Kind,
    pub bytes: u64,
    pub files: u64,
}

const SUMMARY_VERSION: u32 = 1;
const SUMMARY_ENTRIES: usize = 50;

impl AnalysisSummary {
    pub fn from_tree(tree: &Tree, target: &str, at: u64) -> AnalysisSummary {
        let mut top: Vec<&Node> = tree.nodes[0].children.iter().map(|&c| &tree.nodes[c as usize]).filter(|n| !n.removed).collect();
        top.sort_by_key(|n| std::cmp::Reverse(n.bytes));
        AnalysisSummary {
            version: SUMMARY_VERSION,
            at,
            target: target.to_string(),
            root_name: tree.nodes[0].name.to_string_lossy().into_owned(),
            total_bytes: tree.nodes[0].bytes,
            files: tree.nodes[0].files,
            duration_ms: tree.duration.as_millis() as u64,
            entries: top
                .into_iter()
                .take(SUMMARY_ENTRIES)
                .map(|n| SummaryEntry { name: n.name.to_string_lossy().into_owned(), kind: n.kind, bytes: n.bytes, files: n.files })
                .collect(),
        }
    }
}

pub fn save_summary(file: &Path, summary: &AnalysisSummary) -> Result<(), Error> {
    let text = serde_json::to_vec(summary).map_err(|e| Error::Summary(e.to_string()))?;
    crate::summary::write_atomic(file, &text)
}

pub fn load_summary(file: &Path) -> Option<AnalysisSummary> {
    let text = std::fs::read(file).ok()?;
    serde_json::from_slice::<AnalysisSummary>(&text).ok().filter(|s| s.version == SUMMARY_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![7u8; bytes]).unwrap();
    }

    fn quiet(_: &Progress) {}

    fn find(tree: &Tree, rel: &str) -> u32 {
        let want = tree.root.join(rel);
        (0..tree.nodes.len() as u32).find(|&i| tree.path_of(i) == want && !tree.nodes[i as usize].removed).unwrap_or_else(|| panic!("{rel} not in tree"))
    }

    /// Records what would be removed, and actually removes it so later checks see the disk change.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<(PathBuf, Mode)>>);
    impl Remover for Recorder {
        fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String> {
            self.0.lock().unwrap().push((path.to_path_buf(), mode));
            if is_dir { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }.map_err(|e| e.to_string())
        }
    }

    struct Home {
        _dir: tempfile::TempDir,
        home: PathBuf,
    }

    fn home() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("user");
        write(&home.join("Downloads/big.iso"), 3_000_000);
        write(&home.join("Downloads/note.txt"), 10);
        write(&home.join("Projects/app/build/out.bin"), 2_000_000);
        write(&home.join("Projects/app/src/main.rs"), 100);
        write(&home.join("Library/Application Support/com.example.app/data.db"), 2_000_000);
        write(&home.join("Pictures/Photos Library.photoslibrary/database/Photos.sqlite"), 1_500_000);
        write(&home.join("Old/Photos Library.photoslibrary/x.jpg"), 1_200_000);
        write(&home.join(".ssh/id_ed25519"), 400);
        write(&home.join("Backups/api-tokens/keys.txt"), 300);
        Home { _dir: dir, home }
    }

    fn walk(root: &Path) -> Tree {
        analyze(root, &[], &Control::default(), &quiet).unwrap()
    }

    #[test]
    fn sizes_add_up_and_small_files_have_no_node() {
        let h = home();
        let tree = walk(&h.home);
        let downloads = find(&tree, "Downloads");
        let node = &tree.nodes[downloads as usize];
        assert_eq!(node.files, 2);
        assert_eq!(node.small_files, 1);
        assert!(node.bytes >= 3_000_000);
        assert!(tree.nodes.iter().all(|n| n.name != "note.txt"));
        let total: u64 = tree.nodes[0].children.iter().map(|&c| tree.nodes[c as usize].bytes).sum::<u64>() + tree.nodes[0].small_bytes;
        assert_eq!(tree.nodes[0].bytes, total);
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_symlinks_and_counts_hard_links_once() {
        let h = home();
        let outside = h.home.parent().unwrap().join("outside");
        write(&outside.join("huge.bin"), 5_000_000);
        std::os::unix::fs::symlink(&outside, h.home.join("Projects/link")).unwrap();
        std::fs::hard_link(h.home.join("Downloads/big.iso"), h.home.join("Projects/big-again.iso")).unwrap();
        let tree = walk(&h.home);
        assert!(tree.nodes.iter().all(|n| n.name != "huge.bin" && n.name != "link"));
        assert!(tree.skipped >= 1);
        let iso_nodes = tree.nodes.iter().filter(|n| n.name == "big.iso" || n.name == "big-again.iso").count();
        assert_eq!(iso_nodes, 1, "a hard-linked file is counted once");
    }

    #[test]
    fn cancel_returns_no_tree_and_pause_waits() {
        let h = home();
        let control = Control::default();
        control.cancel();
        assert!(analyze(&h.home, &[], &control, &quiet).is_err());

        let control = std::sync::Arc::new(Control::default());
        control.pause();
        let c = control.clone();
        let root = h.home.clone();
        let handle = std::thread::spawn(move || analyze(&root, &[], &c, &quiet).is_ok());
        std::thread::sleep(Duration::from_millis(150));
        assert!(!handle.is_finished(), "a paused walk does not finish");
        control.resume();
        assert!(handle.join().unwrap());
    }

    #[test]
    fn protection_rules() {
        let h = home();
        let tree = walk(&h.home);
        let guards = Guards::new(&h.home);
        let home = Some(&guards);
        assert_eq!(tree.protection(0, home), Some(Protection::Root));
        assert_eq!(tree.protection(find(&tree, "Downloads"), home), Some(Protection::StandardFolder));
        assert_eq!(tree.protection(find(&tree, "Downloads/big.iso"), home), None);
        assert_eq!(tree.protection(find(&tree, "Library/Application Support/com.example.app"), home), Some(Protection::Library));
        assert_eq!(tree.protection(find(&tree, "Pictures/Photos Library.photoslibrary"), home), Some(Protection::MediaLibrary));
        assert_eq!(tree.protection(find(&tree, "Pictures/Photos Library.photoslibrary/database"), home), Some(Protection::MediaLibrary));
        assert_eq!(tree.protection(find(&tree, "Old"), home), Some(Protection::MediaLibrary), "a folder holding a library");
        assert_eq!(tree.protection(find(&tree, ".ssh"), home), Some(Protection::Secrets));
        assert_eq!(tree.protection(find(&tree, "Backups"), home), Some(Protection::Secrets), "a folder holding secrets");
        assert_eq!(tree.protection(find(&tree, "Projects/app/build"), home), None);
    }

    #[test]
    fn trash_moves_allowed_items_only_and_always_to_the_trash() {
        let h = home();
        let mut tree = walk(&h.home);
        let ids = [
            find(&tree, "Downloads/big.iso"),
            find(&tree, "Projects/app/build"),
            find(&tree, "Projects/app/build/out.bin"), // inside a chosen folder: covered by it
            find(&tree, "Library/Application Support/com.example.app"),
            find(&tree, "Downloads"),
            find(&tree, ".ssh"),
            find(&tree, "Old"),
            0,
            9999,
        ];
        let recorder = Recorder::default();
        let before = tree.nodes[0].bytes;
        let report = trash(&mut tree, &ids, Some(&Guards::new(&h.home)), &recorder);
        let mut removed: Vec<PathBuf> = recorder.0.lock().unwrap().iter().map(|(p, m)| {
            assert_eq!(*m, Mode::Trash);
            p.clone()
        }).collect();
        removed.sort();
        assert_eq!(removed, vec![h.home.join("Downloads/big.iso"), h.home.join("Projects/app/build")]);
        assert_eq!(report.moved_items, 2);
        assert_eq!(report.rejected.len(), 6);
        assert!(h.home.join("Library/Application Support/com.example.app/data.db").exists());
        assert!(h.home.join(".ssh/id_ed25519").exists());
        assert_eq!(tree.nodes[0].bytes, before - report.freed_bytes);
        assert!(tree.listing(find(&tree, "Projects/app"), 10, Some(&Guards::new(&h.home))).unwrap().entries.iter().all(|e| e.name != "build"));
    }

    #[test]
    fn trash_refuses_anything_changed_since_the_walk() {
        let h = home();
        let mut tree = walk(&h.home);
        let iso = find(&tree, "Downloads/big.iso");
        let build = find(&tree, "Projects/app/build");
        // Replace the file with a new one of the same name, and the folder's parent with a link.
        std::fs::remove_file(h.home.join("Downloads/big.iso")).unwrap();
        write(&h.home.join("Downloads/big.iso"), 3_000_000);
        let app = h.home.join("Projects/app");
        let moved = h.home.join("Projects/app-real");
        std::fs::rename(&app, &moved).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&moved, &app).unwrap();
        let recorder = Recorder::default();
        let report = trash(&mut tree, &[iso, build], Some(&Guards::new(&h.home)), &recorder);
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 2);
        assert!(moved.join("build/out.bin").exists());
    }

    #[test]
    fn analysis_of_another_folder_still_guards_library_inside_home() {
        let h = home();
        // The user analyzes the folder that holds the home folder.
        let tree = walk(h.home.parent().unwrap());
        let guards = Guards::new(&h.home);
        let home = Some(&guards);
        assert_eq!(tree.protection(find(&tree, "user"), home), Some(Protection::StandardFolder));
        assert_eq!(tree.protection(find(&tree, "user/Library"), home), Some(Protection::Library));
    }

    #[cfg(unix)]
    #[test]
    fn guards_hold_when_home_is_reached_through_a_link() {
        let h = home();
        let link = h.home.parent().unwrap().join("home-link");
        std::os::unix::fs::symlink(&h.home, &link).unwrap();
        let mut tree = walk(&h.home);
        let library_item = find(&tree, "Library/Application Support/com.example.app");
        let downloads = find(&tree, "Downloads");
        let guards = Guards::new(&link);
        let listing = tree.listing(find(&tree, "Library/Application Support"), 10, Some(&guards)).unwrap();
        assert!(listing.entries.iter().all(|e| e.protection == Some(Protection::Library)));
        let recorder = Recorder::default();
        let report = trash(&mut tree, &[library_item, downloads], Some(&guards), &recorder);
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn hard_linked_data_is_not_reported_as_freed() {
        let h = home();
        std::fs::hard_link(h.home.join("Downloads/big.iso"), h.home.join("Projects/big-again.iso")).unwrap();
        let mut tree = walk(&h.home);
        let id = tree
            .nodes
            .iter()
            .position(|n| (n.name == "big.iso" || n.name == "big-again.iso") && n.kind == Kind::File)
            .unwrap() as u32;
        let report = trash(&mut tree, &[id], Some(&Guards::new(&h.home)), &Recorder::default());
        assert_eq!(report.moved_items, 1);
        assert_eq!(report.freed_bytes, 0);
    }

    #[test]
    fn a_root_inside_a_protected_folder_keeps_its_protection() {
        let h = home();
        let guards = Guards::new(&h.home);
        let tree = walk(&h.home.join("Pictures/Photos Library.photoslibrary"));
        assert_eq!(tree.protection(find(&tree, "database"), Some(&guards)), Some(Protection::MediaLibrary));
        write(&h.home.join(".ssh/keys/old.txt"), 10);
        let tree = walk(&h.home.join(".ssh"));
        assert_eq!(tree.protection(find(&tree, "keys"), Some(&guards)), Some(Protection::Secrets));
        let tree = walk(&h.home.join("Library/Application Support"));
        assert_eq!(tree.protection(find(&tree, "com.example.app"), Some(&guards)), Some(Protection::Library));
    }

    #[test]
    fn nothing_moves_without_guards() {
        let h = home();
        let mut tree = walk(&h.home);
        let iso = find(&tree, "Downloads/big.iso");
        let recorder = Recorder::default();
        let report = trash(&mut tree, &[iso], None, &recorder);
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 1);
    }

    #[test]
    fn a_folder_with_unread_parts_is_not_moved_whole() {
        let h = home();
        let skip = vec![h.home.join("Projects/app/build")];
        let mut tree = analyze(&h.home, &skip, &Control::default(), &quiet).unwrap();
        let guards = Guards::new(&h.home);
        assert_eq!(tree.protection(find(&tree, "Projects/app"), Some(&guards)), Some(Protection::Incomplete));
        assert_eq!(tree.protection(find(&tree, "Projects"), Some(&guards)), Some(Protection::Incomplete));
        assert_eq!(tree.protection(find(&tree, "Projects/app/src"), Some(&guards)), None);
        let recorder = Recorder::default();
        let projects = find(&tree, "Projects");
        trash(&mut tree, &[projects], Some(&guards), &recorder);
        assert!(recorder.0.lock().unwrap().is_empty());
    }

    #[test]
    fn a_folder_changed_deep_inside_is_refused() {
        let h = home();
        let mut tree = walk(&h.home);
        let projects = find(&tree, "Projects");
        // A change two levels down leaves the chosen folder's own modification time alone.
        write(&h.home.join("Projects/app/src/new.rs"), 50);
        let recorder = Recorder::default();
        let report = trash(&mut tree, &[projects], Some(&Guards::new(&h.home)), &recorder);
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 1);
        // A new library inside is refused too, even with nothing else changed.
        let mut tree = walk(&h.home);
        let projects = find(&tree, "Projects");
        std::fs::create_dir_all(h.home.join("Projects/app/src/Music.musiclibrary")).unwrap();
        let report = trash(&mut tree, &[projects], Some(&Guards::new(&h.home)), &recorder);
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 1);
    }

    #[test]
    fn skipped_folders_are_not_opened() {
        let h = home();
        let skip = vec![h.home.join("Library/Application Support")];
        let tree = analyze(&h.home, &skip, &Control::default(), &quiet).unwrap();
        let support = find(&tree, "Library/Application Support");
        assert!(tree.nodes[support as usize].unreadable);
        assert!(tree.nodes[support as usize].children.is_empty());
    }

    #[test]
    fn summary_round_trip() {
        let h = home();
        let tree = walk(&h.home);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("last-analysis.json");
        let summary = AnalysisSummary::from_tree(&tree, "home", 42);
        save_summary(&file, &summary).unwrap();
        assert_eq!(load_summary(&file), Some(summary));
    }
}
