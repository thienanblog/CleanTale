//! Disk usage analyzer: a read-only tree of one folder the user chose (the home folder or any other
//! folder), and moving chosen entries of that tree to the Trash under strict guards.
//!
//! The walk never follows symlinks and never leaves the root's volume. Folders and files of at
//! least [`SMALL_FILE`] bytes get a node; smaller files are only added up per folder. Sizes are
//! allocated bytes (what the disk really uses), and a hard-linked file is counted once.
//!
//! Memory: a home folder can hold millions of folders, so a node is a fixed 80-byte record (names
//! live in one byte buffer per chunk, children are linked lists, not vectors), each worker's chunk is
//! kept as it is instead of being copied into one vector, and at most [`NODE_BUDGET`] nodes are
//! made. Past the budget, folders are still walked and counted but added up into their parent.
//! After the walk, folders under [`SMALL_FILE`] bytes are added up into their parent too (they are
//! not worth a row of their own), which leaves most of a home folder's records out of memory.
//!
//! Removal ([`trash`]) only ever moves to the Trash and only takes node ids of the tree in memory.
//! It refuses the root, anything inside `~/Library` (the cache rules handle that), the home folder
//! and its standard folders themselves, photo and music libraries, secret-looking folders, anything
//! holding one of those, folders that were not read completely, and anything whose identity (or any
//! parent's) changed since the walk. A folder is measured again right before the move.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::clean::{Mode, Remover};

/// Files below this size are added up per folder instead of getting a node of their own.
pub const SMALL_FILE: u64 = 1_000_000;

/// Sub-folders of the analyzed folder walked (and merged) per batch.
const ROOT_BATCH: usize = 256;

/// Most nodes one walk makes (80 bytes each, so about 160 MB at worst, names aside).
pub const NODE_BUDGET: u32 = 2_000_000;

/// Folders directly in the home folder that are never moved to the Trash as a whole.
const STANDARD_FOLDERS: &[&str] = &[
    "Applications",
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    "Public",
    "Sites",
];

/// Package extensions of photo, music and video libraries: removing one loses a whole library.
const MEDIA_LIBRARIES: &[&str] = &[
    "photoslibrary",
    "photolibrary",
    "migratedphotolibrary",
    "aplibrary",
    "musiclibrary",
    "tvlibrary",
];

/// Folder names that usually hold keys or credentials.
const SECRET_FOLDERS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".password-store",
    ".1password",
];
const SECRET_WORDS: &[&str] = &["secret", "credential", "token", "password", "keychain"];

const NONE: u32 = u32::MAX;

// Node flags.
const DIR: u8 = 1;
const UNREADABLE: u8 = 1 << 1;
/// The folder's own listing was not complete: an entry could not be read, a volume is mounted in
/// it, or a sub-folder was not opened.
const INCOMPLETE: u8 = 1 << 2;
const INCOMPLETE_BELOW: u8 = 1 << 3;
const GUARDED_BELOW: u8 = 1 << 4;
const REMOVED: u8 = 1 << 5;
/// Sub-folders past the node budget were added up into this folder's small entries.
const FOLDED: u8 = 1 << 6;
/// A small folder added up into this one (see pruning) had a protected name or held one.
const GUARDED_INSIDE: u8 = 1 << 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Dir,
    File,
}

/// Exact modification time, as the file system reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) secs: i64,
    pub(crate) nanos: u32,
}

#[cfg(unix)]
pub(crate) fn stamp(meta: &std::fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    Stamp {
        secs: meta.mtime(),
        nanos: meta.mtime_nsec().clamp(0, 999_999_999) as u32,
    }
}

#[cfg(not(unix))]
pub(crate) fn stamp(meta: &std::fs::Metadata) -> Stamp {
    match meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    {
        Some(d) => Stamp {
            secs: d.as_secs() as i64,
            nanos: d.subsec_nanos(),
        },
        None => Stamp { secs: 0, nanos: 0 },
    }
}

#[cfg(unix)]
pub(crate) fn dev_ino(meta: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(not(unix))]
pub(crate) fn dev_ino(_meta: &std::fs::Metadata) -> (u64, u64) {
    (0, 0)
}

/// Seconds since the Unix epoch for display (0 = unknown).
fn display_secs(s: Stamp) -> u32 {
    s.secs.clamp(0, u32::MAX as i64) as u32
}

/// An exact modification time as one number that sorts like the time: seconds in the high half,
/// nanoseconds in the low half. Used for "newest below", so a same-second rewrite still shows.
fn newest_key(s: Stamp) -> u64 {
    ((display_secs(s) as u64) << 32) | s.nanos as u64
}

/// One folder or large file. Fixed size; the name lives in the chunk's byte buffer.
#[derive(Debug, Clone, Copy)]
struct Node {
    name_at: u32,
    /// Names are at most 255 bytes on every supported file system.
    name_len: u16,
    parent: u32,
    first_child: u32,
    next_sibling: u32,
    ino: u64,
    /// Exact modification time, kept as two fields so the record has no padding.
    mtime_secs: i64,
    mtime_nanos: u32,
    /// Newest modification time below (or of the file itself), as a [`newest_key`]; display and
    /// the re-check before moving.
    newest: u64,
    /// Allocated bytes; for a folder, everything below it.
    bytes: u64,
    /// Files under [`SMALL_FILE`] directly in this folder (and folded sub-folders), added up.
    small_bytes: u64,
    /// Bytes of hard-linked files below: another link keeps that data on disk.
    linked_bytes: u64,
    files: u32,
    small_files: u32,
    flags: u8,
}

impl Node {
    fn new(name: (u32, u16), parent: u32, dir: bool, ino: u64, mtime: Stamp) -> Node {
        Node {
            name_at: name.0,
            name_len: name.1,
            parent,
            first_child: NONE,
            next_sibling: NONE,
            ino,
            mtime_secs: mtime.secs,
            mtime_nanos: mtime.nanos,
            newest: 0,
            bytes: 0,
            small_bytes: 0,
            linked_bytes: 0,
            files: 0,
            small_files: 0,
            flags: if dir { DIR } else { 0 },
        }
    }
    fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
    fn is_dir(&self) -> bool {
        self.has(DIR)
    }
    fn mtime(&self) -> Stamp {
        Stamp {
            secs: self.mtime_secs,
            nanos: self.mtime_nanos,
        }
    }
}

/// Nodes made by one worker, with their names. Global id = `base` + index.
#[derive(Debug, Default)]
struct Chunk {
    base: u32,
    nodes: Vec<Node>,
    names: Vec<u8>,
}

impl Chunk {
    fn push_name(&mut self, name: &OsStr) -> (u32, u16) {
        let bytes = name_bytes(name);
        let len = bytes.len().min(u16::MAX as usize);
        let at = self.names.len() as u32;
        self.names.extend_from_slice(&bytes[..len]);
        (at, len as u16)
    }
    fn name(&self, node: &Node) -> &[u8] {
        &self.names[node.name_at as usize..node.name_at as usize + node.name_len as usize]
    }
}

#[cfg(unix)]
fn name_bytes(name: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    std::borrow::Cow::Borrowed(name.as_bytes())
}

#[cfg(not(unix))]
fn name_bytes(name: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    std::borrow::Cow::Owned(name.to_string_lossy().into_owned().into_bytes())
}

#[cfg(unix)]
fn os_name(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(bytes).to_os_string()
}

#[cfg(not(unix))]
fn os_name(bytes: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(bytes).into_owned())
}

#[derive(Debug)]
pub struct Tree {
    pub root: PathBuf,
    /// Folders not opened by the walk; the re-check before moving skips them the same way.
    pub skip: Vec<PathBuf>,
    /// Device of the root: the walk never leaves it.
    dev: u64,
    /// Chunk 0 holds the root (id 0) and its direct entries; sorted by `base`.
    chunks: Vec<Chunk>,
    /// Symlinks, special files and mount points (never entered).
    pub skipped: u64,
    /// Entries that could not be read.
    pub errors: u64,
    /// The node budget ran out; some folders were added up into their parent.
    pub folded: bool,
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

struct Shared<'a> {
    dev: u64,
    skip: &'a [PathBuf],
    control: &'a Control,
    progress: &'a (dyn Fn(&Progress) + Sync),
    files: AtomicU64,
    folders: AtomicU64,
    bytes: AtomicU64,
    /// Nodes still allowed.
    budget: AtomicU32,
    /// (device, inode) of hard-linked files already counted, across all workers.
    seen_links: Mutex<HashSet<(u64, u64)>>,
}

impl Shared<'_> {
    fn take_node(&self) -> bool {
        self.budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok()
    }
}

/// Walks `root` (a folder). Returns `Cancelled` if `control` was cancelled before the end.
/// Folders in `skip` are listed as unreadable without being opened (other apps' containers: on
/// macOS, opening them asks the user for extra consent).
pub fn analyze(
    root: &Path,
    skip: &[PathBuf],
    control: &Control,
    progress: &(dyn Fn(&Progress) + Sync),
) -> Result<Tree, Cancelled> {
    analyze_with(root, skip, control, progress, NODE_BUDGET, true)
}

fn analyze_with(
    root: &Path,
    skip: &[PathBuf],
    control: &Control,
    progress: &(dyn Fn(&Progress) + Sync),
    budget: u32,
    prune_small: bool,
) -> Result<Tree, Cancelled> {
    let started = Instant::now();
    let root = std::fs::canonicalize(root).map_err(|_| Cancelled)?;
    let meta = std::fs::symlink_metadata(&root).map_err(|_| Cancelled)?;
    let (dev, ino) = dev_ino(&meta);
    let shared = Shared {
        dev,
        skip,
        control,
        progress,
        files: AtomicU64::new(0),
        folders: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        budget: AtomicU32::new(budget.saturating_sub(1)),
        seen_links: Mutex::new(HashSet::new()),
    };
    let name = root
        .file_name()
        .map(OsStr::to_os_string)
        .unwrap_or_else(|| root.as_os_str().to_os_string());

    // The root's own listing runs here; each sub-folder of the root is walked on its own worker,
    // into its own chunk, so nothing is copied when the results come together.
    let mut top = Walk::new(&shared, Chunk::default());
    let at = top.chunk.push_name(&name);
    top.chunk
        .nodes
        .push(Node::new(at, NONE, true, ino, stamp(&meta)));
    let child_dirs = top.list(0, &root);
    let mut skipped = top.skipped;
    let mut errors = top.errors;
    let mut folded = top.folded;
    let mut first = top.chunk;
    let mut base = first.nodes.len() as u32;
    let mut rest = Vec::new();
    // In batches, so a folder with a huge number of sub-folders never holds one result per
    // sub-folder at a time; each batch is merged (and its memory settled) before the next.
    for batch in child_dirs.chunks(ROOT_BATCH) {
        let subtrees: Vec<Option<Walk>> = batch
            .par_iter()
            .map(|(index, path)| {
                let placeholder = &first.nodes[*index as usize];
                let mut chunk = Chunk::default();
                let at = chunk.push_name(&os_name(first.name(placeholder)));
                chunk.nodes.push(Node::new(
                    at,
                    NONE,
                    true,
                    placeholder.ino,
                    placeholder.mtime(),
                ));
                let mut walk = Walk::new(&shared, chunk);
                walk.run(path)?;
                if prune_small {
                    walk.chunk.settle();
                }
                Some(walk)
            })
            .collect();
        if control.is_cancelled() {
            return Err(Cancelled);
        }
        for ((index, _), walk) in batch.iter().zip(subtrees) {
            let walk = walk.ok_or(Cancelled)?;
            skipped += walk.skipped;
            errors += walk.errors;
            folded |= walk.folded;
            let mut chunk = walk.chunk;
            // The subtree's node 0 stands for the placeholder `index` in the first chunk: move its
            // listing there, then point everything at global ids. Node 0 stays as a dead record.
            let remap = |i: u32| match i {
                NONE => NONE,
                0 => *index,
                i => base + i,
            };
            let head = chunk.nodes[0];
            // The last of the subtree root's children, to link the target's existing children after.
            let mut tail = NONE;
            let mut at = head.first_child;
            while at != NONE {
                tail = at;
                at = chunk.nodes[at as usize].next_sibling;
            }
            // Added, not replaced: a folder folded into the root (past the node budget) adds into
            // the root's own listing.
            let previous_first = {
                let target = &mut first.nodes[*index as usize];
                let previous = target.first_child;
                if head.first_child != NONE {
                    target.first_child = remap(head.first_child);
                }
                target.small_bytes += head.small_bytes;
                target.small_files = target.small_files.saturating_add(head.small_files);
                target.linked_bytes += head.linked_bytes;
                target.newest = target.newest.max(head.newest);
                target.flags |= head.flags & (UNREADABLE | INCOMPLETE | FOLDED | GUARDED_INSIDE);
                previous
            };
            chunk.nodes[0].flags = REMOVED;
            chunk.nodes[0].first_child = NONE;
            for node in chunk.nodes.iter_mut().skip(1) {
                node.parent = remap(node.parent);
                node.first_child = remap(node.first_child);
                node.next_sibling = remap(node.next_sibling);
            }
            if tail != NONE {
                chunk.nodes[tail as usize].next_sibling = previous_first;
            }
            chunk.base = base;
            base += chunk.nodes.len() as u32;
            chunk.nodes.shrink_to_fit();
            chunk.names.shrink_to_fit();
            // A chunk left with only its dead record (everything added up) is not worth keeping.
            if chunk.nodes.len() > 1 {
                rest.push(chunk);
            } else {
                base -= chunk.nodes.len() as u32;
            }
        }
    }
    first.nodes.shrink_to_fit();
    first.names.shrink_to_fit();
    let mut chunks = Vec::with_capacity(rest.len() + 1);
    chunks.push(first);
    chunks.extend(rest);
    let mut tree = Tree {
        root,
        skip: skip.to_vec(),
        dev,
        chunks,
        skipped,
        errors,
        folded,
        duration: Duration::ZERO,
    };
    tree.total_up();
    if prune_small {
        tree.prune_small_folders();
    }
    tree.duration = started.elapsed();
    Ok(tree)
}

struct Walk<'a> {
    shared: &'a Shared<'a>,
    chunk: Chunk,
    skipped: u64,
    errors: u64,
    folded: bool,
}

impl<'a> Walk<'a> {
    fn new(shared: &'a Shared<'a>, chunk: Chunk) -> Walk<'a> {
        Walk {
            shared,
            chunk,
            skipped: 0,
            errors: 0,
            folded: false,
        }
    }

    /// Walks the subtree whose root is local node 0 at `path`. None if cancelled.
    fn run(&mut self, path: &Path) -> Option<()> {
        let mut stack = vec![(0u32, path.to_path_buf())];
        while let Some((index, dir)) = stack.pop() {
            if !self.shared.control.proceed() {
                return None;
            }
            stack.extend(self.list(index, &dir));
        }
        Some(())
    }

    fn mark(&mut self, index: u32, flag: u8) {
        self.chunk.nodes[index as usize].flags |= flag;
    }

    fn adopt(&mut self, parent: u32, node: Node) {
        let child = self.chunk.nodes.len() as u32;
        let mut node = node;
        node.next_sibling = self.chunk.nodes[parent as usize].first_child;
        self.chunk.nodes.push(node);
        self.chunk.nodes[parent as usize].first_child = child;
    }

    /// Lists one folder into local node `index`. Returns the sub-folders to visit; a folder past
    /// the node budget comes back with its parent's index, so its contents add up there.
    fn list(&mut self, index: u32, dir: &Path) -> Vec<(u32, PathBuf)> {
        let mut subdirs = Vec::new();
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => {
                self.mark(index, UNREADABLE | INCOMPLETE);
                self.errors += 1;
                return subdirs;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                self.errors += 1;
                self.mark(index, INCOMPLETE);
                continue;
            };
            let name = entry.file_name();
            let path = dir.join(&name);
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                self.errors += 1;
                self.mark(index, INCOMPLETE);
                continue;
            };
            let file_type = meta.file_type();
            let (dev, ino) = dev_ino(&meta);
            if file_type.is_dir() {
                if dev != self.shared.dev {
                    // A volume mounted inside the tree belongs to another disk.
                    self.skipped += 1;
                    self.mark(index, INCOMPLETE);
                    continue;
                }
                let not_opened = self.shared.skip.contains(&path);
                if !self.shared.take_node() {
                    // Out of nodes: keep walking, adding the contents up into this folder.
                    self.folded = true;
                    self.mark(index, FOLDED);
                    if not_opened {
                        self.mark(index, INCOMPLETE);
                    } else {
                        subdirs.push((index, path));
                    }
                    continue;
                }
                let at = self.chunk.push_name(&name);
                let mut node = Node::new(at, index, true, ino, stamp(&meta));
                if not_opened {
                    node.flags |= UNREADABLE;
                }
                let child = self.chunk.nodes.len() as u32;
                self.adopt(index, node);
                if !not_opened {
                    subdirs.push((child, path));
                }
            } else if file_type.is_file() {
                // The newest time counts every file, also a hard link counted elsewhere, so the
                // re-check before moving sees the same thing whichever worker got the link first.
                let modified = stamp(&meta);
                let newest = newest_key(modified);
                let parent = &mut self.chunk.nodes[index as usize];
                parent.newest = parent.newest.max(newest);
                let linked = hard_link(&meta);
                if linked {
                    let mut seen = self
                        .shared
                        .seen_links
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if !seen.insert((dev, ino)) {
                        continue;
                    }
                }
                let bytes = allocated(&meta);
                self.shared.files.fetch_add(1, Ordering::Relaxed);
                self.shared.bytes.fetch_add(bytes, Ordering::Relaxed);
                let large = bytes >= SMALL_FILE;
                if large && !self.shared.take_node() {
                    // Out of nodes: the file is only added up, so the folder is not shown in full
                    // and is not moved whole; a protected name still guards it.
                    self.folded = true;
                    let guarded = guarded_bytes(&name_bytes(&name));
                    let parent = &mut self.chunk.nodes[index as usize];
                    parent.flags |= FOLDED | if guarded { GUARDED_INSIDE } else { 0 };
                    parent.small_bytes += bytes;
                    parent.small_files = parent.small_files.saturating_add(1);
                    if linked {
                        parent.linked_bytes += bytes;
                    }
                } else if large {
                    let at = self.chunk.push_name(&name);
                    let mut node = Node::new(at, index, false, ino, modified);
                    node.bytes = bytes;
                    node.files = 1;
                    node.newest = newest;
                    node.linked_bytes = if linked { bytes } else { 0 };
                    self.adopt(index, node);
                } else {
                    let parent = &mut self.chunk.nodes[index as usize];
                    parent.small_bytes += bytes;
                    parent.small_files = parent.small_files.saturating_add(1);
                    if linked {
                        parent.linked_bytes += bytes;
                    }
                }
            } else {
                // Symlinks, sockets, devices: never followed, never counted.
                self.skipped += 1;
            }
        }
        let folders = self.shared.folders.fetch_add(1, Ordering::Relaxed) + 1;
        (self.shared.progress)(&Progress {
            files: self.shared.files.load(Ordering::Relaxed),
            folders,
            bytes: self.shared.bytes.load(Ordering::Relaxed),
            current: dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        });
        subdirs
    }
}

#[cfg(unix)]
pub(crate) fn allocated(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
pub(crate) fn allocated(meta: &std::fs::Metadata) -> u64 {
    meta.len()
}

#[cfg(unix)]
pub(crate) fn hard_link(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() > 1
}

#[cfg(not(unix))]
pub(crate) fn hard_link(_meta: &std::fs::Metadata) -> bool {
    false
}

/// A name that marks a secret folder or a media library.
pub(crate) fn guarded_name(name: &OsStr) -> bool {
    guarded_bytes(&name_bytes(name))
}

/// [`guarded_name`] on raw name bytes, without allocating (every listed name passes through it).
/// The words are ASCII, so ASCII case folding is enough.
fn guarded_bytes(name: &[u8]) -> bool {
    let media = MEDIA_LIBRARIES.iter().any(|ext| {
        name.len() > ext.len() + 1
            && name[name.len() - ext.len() - 1] == b'.'
            && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext.as_bytes())
    });
    media
        || SECRET_FOLDERS
            .iter()
            .any(|f| name.eq_ignore_ascii_case(f.as_bytes()))
        || SECRET_WORDS.iter().any(|w| {
            name.windows(w.len())
                .any(|part| part.eq_ignore_ascii_case(w.as_bytes()))
        })
}

pub(crate) fn is_media_name(lower: &str) -> bool {
    Path::new(lower)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| MEDIA_LIBRARIES.contains(&e))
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
    /// Part of the folder could not be read (or holds another volume, or was only added up), so
    /// it is not moved whole.
    Incomplete,
    /// Moving to the Trash from the analyzer is not available here (no home folder, or a
    /// platform without stable file identities yet).
    Unavailable,
}

/// The protected locations, resolved once: the home folder and its Library, canonical, plus the
/// Library's real location if it is a link.
#[derive(Debug, Clone)]
pub struct Guards {
    pub(crate) home: PathBuf,
    pub(crate) libraries: Vec<PathBuf>,
    /// Device and inode of the Library folder, to recognize it under another path spelling.
    pub(crate) library_ids: Vec<(u64, u64)>,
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
        let library_ids = libraries
            .iter()
            .filter_map(|l| std::fs::metadata(l).ok())
            .map(|m| dev_ino(&m))
            .collect();
        Guards {
            home,
            libraries,
            library_ids,
        }
    }
}

/// Adds a dropped small folder (and everything in it) into its kept parent, keeping what the
/// guards need: a protected name inside, or a part that was not read.
fn fold(parent: &mut Node, dropped: &Node, dropped_name_guarded: bool) {
    parent.small_bytes += dropped.bytes;
    parent.small_files = parent.small_files.saturating_add(dropped.files);
    if dropped_name_guarded || dropped.has(GUARDED_BELOW) || dropped.has(GUARDED_INSIDE) {
        parent.flags |= GUARDED_INSIDE;
    }
    if dropped.has(UNREADABLE)
        || dropped.has(INCOMPLETE)
        || dropped.has(INCOMPLETE_BELOW)
        || dropped.has(FOLDED)
    {
        parent.flags |= INCOMPLETE;
    }
}

/// A folder under [`SMALL_FILE`] bytes that can be added up into its parent. Unreadable folders
/// stay so the user sees what was not read.
fn droppable(n: &Node) -> bool {
    n.is_dir() && n.bytes < SMALL_FILE && !n.has(UNREADABLE)
}

impl Chunk {
    /// Totals and pruning for one worker's chunk right after its walk (node 0 is its root), so
    /// its memory shrinks before the other workers finish. Same rules as the whole tree's pass.
    fn settle(&mut self) {
        // Hard-linked bytes of each node itself (its small files, or the file), before totals:
        // the whole tree's pass adds the kept children in again, so a kept folder must not keep
        // them already.
        let own_linked: Vec<u64> = self.nodes.iter().map(|n| n.linked_bytes).collect();
        for node in &mut self.nodes {
            if node.is_dir() {
                node.bytes = node.small_bytes;
                node.files = node.small_files;
            }
            node.flags &= !(GUARDED_BELOW | INCOMPLETE_BELOW);
        }
        for i in (1..self.nodes.len()).rev() {
            let n = self.nodes[i];
            if n.parent == NONE {
                continue;
            }
            let guard =
                n.has(GUARDED_BELOW) || n.has(GUARDED_INSIDE) || guarded_bytes(self.name(&n));
            let gap =
                n.has(UNREADABLE) || n.has(INCOMPLETE) || n.has(INCOMPLETE_BELOW) || n.has(FOLDED);
            let p = &mut self.nodes[n.parent as usize];
            p.bytes += n.bytes;
            p.files = p.files.saturating_add(n.files);
            p.linked_bytes += n.linked_bytes;
            p.newest = p.newest.max(n.newest);
            if guard {
                p.flags |= GUARDED_BELOW;
            }
            if gap {
                p.flags |= INCOMPLETE_BELOW;
            }
        }
        let mut map = vec![NONE; self.nodes.len()];
        let mut nodes = Vec::new();
        let mut names = Vec::new();
        for i in 0..self.nodes.len() {
            let n = self.nodes[i];
            let parent_kept = n.parent != NONE && map[n.parent as usize] != NONE;
            if i == 0 || (parent_kept && !droppable(&n)) {
                map[i] = nodes.len() as u32;
                let mut kept = n;
                kept.name_at = names.len() as u32;
                names.extend_from_slice(self.name(&n));
                kept.parent = if n.parent == NONE {
                    NONE
                } else {
                    map[n.parent as usize]
                };
                kept.first_child = NONE;
                kept.next_sibling = NONE;
                kept.linked_bytes = own_linked[i];
                nodes.push(kept);
            } else if parent_kept {
                let guarded = guarded_bytes(self.name(&n));
                let parent = &mut nodes[map[n.parent as usize] as usize];
                fold(parent, &n, guarded);
                parent.linked_bytes += n.linked_bytes;
            }
        }
        for i in 1..nodes.len() {
            let parent = nodes[i].parent as usize;
            nodes[i].next_sibling = nodes[parent].first_child;
            nodes[parent].first_child = i as u32;
        }
        nodes.shrink_to_fit();
        names.shrink_to_fit();
        self.nodes = nodes;
        self.names = names;
    }
}

impl Tree {
    fn chunk_of(&self, id: u32) -> &Chunk {
        let at = self.chunks.partition_point(|c| c.base <= id) - 1;
        &self.chunks[at]
    }

    fn node(&self, id: u32) -> &Node {
        let chunk = self.chunk_of(id);
        &chunk.nodes[(id - chunk.base) as usize]
    }

    fn node_mut(&mut self, id: u32) -> &mut Node {
        let at = self.chunks.partition_point(|c| c.base <= id) - 1;
        let chunk = &mut self.chunks[at];
        &mut chunk.nodes[(id - chunk.base) as usize]
    }

    /// Number of node ids (including dead records).
    pub fn len(&self) -> u32 {
        self.chunks
            .last()
            .map_or(0, |c| c.base + c.nodes.len() as u32)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes the analyzed folder holds (allocated on disk).
    pub fn total_bytes(&self) -> u64 {
        self.node(0).bytes
    }

    pub fn total_files(&self) -> u64 {
        self.node(0).files as u64
    }

    /// Bytes of memory the tree keeps (nodes and names), for diagnostics.
    pub fn memory_bytes(&self) -> usize {
        self.chunks
            .iter()
            .map(|c| c.nodes.capacity() * std::mem::size_of::<Node>() + c.names.capacity())
            .sum()
    }

    pub fn name(&self, id: u32) -> OsString {
        let chunk = self.chunk_of(id);
        os_name(chunk.name(&chunk.nodes[(id - chunk.base) as usize]))
    }

    /// Drops folders under [`SMALL_FILE`] bytes (and everything in them), adding them up into
    /// their parent's small entries. Unreadable folders stay so the user sees what was not read.
    /// Totals and the flags already added up into parents do not change. Runs chunk by chunk, so
    /// memory never holds two full copies.
    fn prune_small_folders(&mut self) {
        let len = self.len() as usize;
        // New id of every kept node; NONE for dropped ones. A parent always comes first.
        let mut map = vec![NONE; len];
        let mut next = 0u32;
        for id in 0..self.len() {
            let n = *self.node(id);
            let parent_kept = n.parent != NONE && !n.has(REMOVED) && map[n.parent as usize] != NONE;
            if id == 0 || (parent_kept && !droppable(&n)) {
                map[id as usize] = next;
                next += 1;
            } else if parent_kept {
                // The highest dropped folder: its whole size moves into the kept parent.
                let guarded = guarded_name(&self.name(id));
                fold(self.node_mut(n.parent), &n, guarded);
            }
        }
        let mut base = 0u32;
        for chunk in &mut self.chunks {
            let old_base = chunk.base;
            let mut nodes = Vec::new();
            let mut names = Vec::new();
            for (i, node) in chunk.nodes.iter().enumerate() {
                if map[old_base as usize + i] == NONE {
                    continue;
                }
                let mut n = *node;
                let name =
                    &chunk.names[n.name_at as usize..n.name_at as usize + n.name_len as usize];
                n.name_at = names.len() as u32;
                names.extend_from_slice(name);
                n.parent = if n.parent == NONE {
                    NONE
                } else {
                    map[n.parent as usize]
                };
                n.first_child = NONE;
                n.next_sibling = NONE;
                nodes.push(n);
            }
            nodes.shrink_to_fit();
            names.shrink_to_fit();
            chunk.base = base;
            base += nodes.len() as u32;
            chunk.nodes = nodes;
            chunk.names = names;
        }
        self.chunks.retain(|c| !c.nodes.is_empty() || c.base == 0);
        for id in 1..self.len() {
            let parent = self.node(id).parent;
            if parent != NONE {
                let first = self.node(parent).first_child;
                self.node_mut(id).next_sibling = first;
                self.node_mut(parent).first_child = id;
            }
        }
    }

    /// Live children of a node, in no particular order.
    fn children(&self, id: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut at = self.node(id).first_child;
        while at != NONE {
            if !self.node(at).has(REMOVED) {
                out.push(at);
            }
            at = self.node(at).next_sibling;
        }
        out
    }

    /// Adds every node's size, file count and newest time into its parents. A child always has a
    /// larger id than its parent, so one pass from the end is enough.
    fn total_up(&mut self) {
        for chunk in &mut self.chunks {
            for node in &mut chunk.nodes {
                if node.is_dir() {
                    node.bytes = node.small_bytes;
                    node.files = node.small_files;
                }
                node.flags &= !(GUARDED_BELOW | INCOMPLETE_BELOW);
            }
        }
        for id in (1..self.len()).rev() {
            let n = *self.node(id);
            if n.parent == NONE || n.has(REMOVED) {
                continue;
            }
            let guard = {
                let chunk = self.chunk_of(id);
                n.has(GUARDED_BELOW) || n.has(GUARDED_INSIDE) || guarded_bytes(chunk.name(&n))
            };
            let gap =
                n.has(UNREADABLE) || n.has(INCOMPLETE) || n.has(INCOMPLETE_BELOW) || n.has(FOLDED);
            let p = self.node_mut(n.parent);
            p.bytes += n.bytes;
            p.files = p.files.saturating_add(n.files);
            p.linked_bytes += n.linked_bytes;
            p.newest = p.newest.max(n.newest);
            if guard {
                p.flags |= GUARDED_BELOW;
            }
            if gap {
                p.flags |= INCOMPLETE_BELOW;
            }
        }
    }

    pub fn path_of(&self, id: u32) -> PathBuf {
        let mut names = Vec::new();
        let mut at = id;
        while at != 0 && at != NONE {
            names.push(self.name(at));
            at = self.node(at).parent;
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
        let mut at = self.node(id).parent;
        while at != NONE {
            chain.push(at);
            at = self.node(at).parent;
        }
        chain.reverse();
        chain
    }

    /// The node exists, is not a dead record, and neither it nor a parent was moved to the Trash.
    fn live(&self, id: u32) -> bool {
        id < self.len()
            && (id == 0 || self.node(id).parent != NONE)
            && self.chain(id).iter().all(|&i| !self.node(i).has(REMOVED))
    }

    /// Why `id` may not be moved to the Trash, or None when it may.
    pub fn protection(&self, id: u32, guards: Option<&Guards>) -> Option<Protection> {
        if cfg!(not(unix)) {
            // No stable device and inode numbers yet, so a replaced entry could not be detected.
            return Some(Protection::Unavailable);
        }
        let Some(guards) = guards else {
            return Some(Protection::Unavailable);
        };
        if id == 0 {
            return Some(Protection::Root);
        }
        let node = *self.node(id);
        if node.has(UNREADABLE) {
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
        let name = self.name(id);
        if path.parent() == Some(guards.home.as_path())
            && STANDARD_FOLDERS.iter().any(|f| OsStr::new(f) == name)
        {
            return Some(Protection::StandardFolder);
        }
        // Every folder above, including the analyzed folder and everything above it: picking a
        // folder inside a library or a secrets folder must not lift its protection.
        for component in path.components() {
            let part = component.as_os_str();
            if is_media_name(&part.to_string_lossy().to_lowercase()) {
                return Some(Protection::MediaLibrary);
            }
            if guarded_name(part) {
                return Some(Protection::Secrets);
            }
        }
        if node.has(GUARDED_BELOW) || node.has(GUARDED_INSIDE) {
            return Some(self.guard_kind_below(id));
        }
        if node.is_dir() && (node.has(INCOMPLETE) || node.has(INCOMPLETE_BELOW) || node.has(FOLDED))
        {
            return Some(Protection::Incomplete);
        }
        None
    }

    fn guard_kind_below(&self, id: u32) -> Protection {
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            for c in self.children(i) {
                if is_media_name(&self.name(c).to_string_lossy().to_lowercase()) {
                    return Protection::MediaLibrary;
                }
                stack.push(c);
            }
        }
        Protection::Secrets
    }

    /// One folder's direct entries, largest first, for the UI.
    pub fn listing(&self, id: u32, limit: usize, guards: Option<&Guards>) -> Option<Listing> {
        if !self.live(id) {
            return None;
        }
        let node = *self.node(id);
        let mut children = self.children(id);
        children.sort_by_key(|&c| std::cmp::Reverse(self.node(c).bytes));
        let rest: Vec<u32> = children.split_off(children.len().min(limit));
        let entry = |i: u32| self.entry(i, guards);
        Some(Listing {
            node: entry(id),
            trail: self
                .chain(id)
                .into_iter()
                .map(|i| Crumb {
                    id: i,
                    name: self.name(i).to_string_lossy().into_owned(),
                })
                .collect(),
            entries: children.into_iter().map(entry).collect(),
            rest: Totals {
                count: rest.len() as u64,
                bytes: rest.iter().map(|&i| self.node(i).bytes).sum(),
                files: rest.iter().map(|&i| self.node(i).files as u64).sum(),
            },
            small: Totals {
                count: node.small_files as u64,
                bytes: node.small_bytes,
                files: node.small_files as u64,
            },
            folded: node.has(FOLDED),
        })
    }

    fn entry(&self, id: u32, guards: Option<&Guards>) -> Entry {
        let node = *self.node(id);
        Entry {
            id,
            name: self.name(id).to_string_lossy().into_owned(),
            kind: if node.is_dir() { Kind::Dir } else { Kind::File },
            bytes: node.bytes,
            files: node.files as u64,
            newest_modified: (node.newest > 0).then_some(node.newest >> 32),
            unreadable: node.has(UNREADABLE),
            has_children: !self.children(id).is_empty() || node.small_files > 0,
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
    /// Sub-folders past the node budget are inside `small` too.
    pub folded: bool,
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
/// it must be in the tree and not protected; it and every folder above it up to the root must
/// still be the same item (device, inode, type; for the item itself also its modification time)
/// and not a symlink; a folder must still hold what was reviewed. An id inside another chosen id
/// is skipped (the outer one covers it).
pub fn trash(
    tree: &mut Tree,
    ids: &[u32],
    guards: Option<&Guards>,
    remover: &dyn Remover,
) -> TrashReport {
    let _removal = crate::clean::removal_lock();
    let mut report = TrashReport::default();
    let mut chosen: Vec<u32> = ids.to_vec();
    chosen.sort_unstable();
    chosen.dedup();
    // Only entries that may go to the Trash count as covering the entries inside them; a refused
    // folder (the root, a standard folder) must not swallow what the user chose inside it.
    let mut allowed = Vec::new();
    for id in chosen {
        if !tree.live(id) {
            report.rejected.push(Refusal {
                id,
                reason: "not in this analysis".into(),
            });
        } else if let Some(p) = tree.protection(id, guards) {
            report.rejected.push(Refusal {
                id,
                reason: format!("protected: {p:?}"),
            });
        } else {
            allowed.push(id);
        }
    }
    let allowed_set: HashSet<u32> = allowed.iter().copied().collect();
    for id in allowed {
        if tree
            .chain(id)
            .iter()
            .rev()
            .skip(1)
            .any(|a| allowed_set.contains(a))
        {
            continue;
        }
        if let Err(reason) = verify(tree, id) {
            report.rejected.push(Refusal { id, reason });
            continue;
        }
        let path = tree.path_of(id);
        let node = *tree.node(id);
        let name = tree.name(id).to_string_lossy().into_owned();
        match remover.remove(&path, node.is_dir(), Mode::Trash) {
            Ok(()) => {
                report.moved_items += 1;
                report.moved_files += node.files as u64;
                report.freed_bytes += node.bytes.saturating_sub(node.linked_bytes);
                report.moved_names.push(name);
                mark_removed(tree, id);
            }
            Err(reason) => report.failures.push(Refusal { id, reason }),
        }
    }
    report
}

/// The item and every folder above it, up to the root, are still what the walk saw. A folder is
/// also measured again: its size, file count and newest time must match the walk, and nothing
/// protected or unreadable may have appeared inside, so the move holds exactly what was reviewed.
fn verify(tree: &Tree, id: u32) -> Result<(), String> {
    verify_chain(tree, id)?;
    if tree.node(id).is_dir() {
        verify_contents(tree, id)?;
    }
    Ok(())
}

fn changed() -> String {
    "changed since the analysis; analyze again".to_string()
}

/// Totals of a folder measured again, without keeping any nodes.
struct Measure {
    bytes: u64,
    files: u64,
    /// Bytes and count of hard-linked files (counted once inside this folder).
    linked_bytes: u64,
    linked_files: u64,
    /// [`newest_key`] of every file, links included.
    newest: u64,
    /// A protected name on a folder or on a file large enough to have its own row.
    guarded: bool,
    incomplete: bool,
}

fn measure(dir: &Path, dev: u64, skip: &[PathBuf]) -> Measure {
    let mut m = Measure {
        bytes: 0,
        files: 0,
        linked_bytes: 0,
        linked_files: 0,
        newest: 0,
        guarded: false,
        incomplete: false,
    };
    let mut linked = HashSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            m.incomplete = true;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                m.incomplete = true;
                continue;
            };
            let name = entry.file_name();
            let path = dir.join(&name);
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                m.incomplete = true;
                continue;
            };
            let (d, ino) = dev_ino(&meta);
            if meta.file_type().is_dir() {
                if guarded_name(&name) {
                    m.guarded = true;
                }
                if d != dev || skip.contains(&path) {
                    m.incomplete = true;
                } else {
                    stack.push(path);
                }
            } else if meta.file_type().is_file() {
                m.newest = m.newest.max(newest_key(stamp(&meta)));
                let bytes = allocated(&meta);
                if bytes >= SMALL_FILE && guarded_name(&name) {
                    m.guarded = true;
                }
                if hard_link(&meta) {
                    if !linked.insert((d, ino)) {
                        continue;
                    }
                    m.linked_bytes += bytes;
                    m.linked_files += 1;
                }
                m.bytes += bytes;
                m.files += 1;
            }
        }
    }
    m
}

/// The folder still holds what the walk saw. Hard-linked files are compared apart: the walk
/// counted a link only where a worker met it first, so a folder may hold fewer of them in the tree
/// than on disk, never more.
fn verify_contents(tree: &Tree, id: u32) -> Result<(), String> {
    let then = *tree.node(id);
    let now = measure(&tree.path_of(id), tree.dev, &tree.skip);
    let then_files = then.files as u64;
    let same_plain_bytes =
        now.bytes - now.linked_bytes == then.bytes.saturating_sub(then.linked_bytes);
    let files_fit = then_files <= now.files && then_files + now.linked_files >= now.files;
    if now.guarded
        || now.incomplete
        || now.newest != then.newest
        || !same_plain_bytes
        || then.linked_bytes > now.linked_bytes
        || !files_fit
    {
        return Err(changed());
    }
    Ok(())
}

fn verify_chain(tree: &Tree, id: u32) -> Result<(), String> {
    for &i in &tree.chain(id) {
        let path = tree.path_of(i);
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|_| "no longer there; analyze again".to_string())?;
        if meta.file_type().is_symlink() {
            return Err("replaced by a link; analyze again".into());
        }
        let (dev, ino) = dev_ino(&meta);
        let then = tree.node(i);
        if dev != tree.dev || ino != then.ino || meta.file_type().is_dir() != then.is_dir() {
            return Err(changed());
        }
        if i == id && stamp(&meta) != then.mtime() {
            return Err(changed());
        }
    }
    Ok(())
}

fn mark_removed(tree: &mut Tree, id: u32) {
    let removed = *tree.node(id);
    tree.node_mut(id).flags |= REMOVED;
    let mut at = removed.parent;
    while at != NONE {
        let node = tree.node_mut(at);
        node.bytes = node.bytes.saturating_sub(removed.bytes);
        node.files = node.files.saturating_sub(removed.files);
        node.linked_bytes = node.linked_bytes.saturating_sub(removed.linked_bytes);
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
        let mut top = tree.children(0);
        top.sort_by_key(|&c| std::cmp::Reverse(tree.node(c).bytes));
        AnalysisSummary {
            version: SUMMARY_VERSION,
            at,
            target: target.to_string(),
            root_name: tree.name(0).to_string_lossy().into_owned(),
            total_bytes: tree.total_bytes(),
            files: tree.total_files(),
            duration_ms: tree.duration.as_millis() as u64,
            entries: top
                .into_iter()
                .take(SUMMARY_ENTRIES)
                .map(|c| {
                    let n = tree.node(c);
                    SummaryEntry {
                        name: tree.name(c).to_string_lossy().into_owned(),
                        kind: if n.is_dir() { Kind::Dir } else { Kind::File },
                        bytes: n.bytes,
                        files: n.files as u64,
                    }
                })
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
    serde_json::from_slice::<AnalysisSummary>(&text)
        .ok()
        .filter(|s| s.version == SUMMARY_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![7u8; bytes]).unwrap();
    }

    fn quiet(_: &Progress) {}

    fn find(tree: &Tree, rel: &str) -> u32 {
        let want = tree.root.join(rel);
        (0..tree.len())
            .find(|&i| tree.live(i) && tree.path_of(i) == want)
            .unwrap_or_else(|| panic!("{rel} not in tree"))
    }

    fn names(tree: &Tree) -> Vec<String> {
        (0..tree.len())
            .filter(|&i| tree.live(i))
            .map(|i| tree.name(i).to_string_lossy().into_owned())
            .collect()
    }

    /// Records what would be removed, and actually removes it so later checks see the disk change.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<(PathBuf, Mode)>>);
    impl Remover for Recorder {
        fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String> {
            self.0.lock().unwrap().push((path.to_path_buf(), mode));
            if is_dir {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            }
            .map_err(|e| e.to_string())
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
        write(
            &home.join("Library/Application Support/com.example.app/data.db"),
            2_000_000,
        );
        write(
            &home.join("Pictures/Photos Library.photoslibrary/database/Photos.sqlite"),
            1_500_000,
        );
        write(
            &home.join("Old/Photos Library.photoslibrary/x.jpg"),
            1_200_000,
        );
        write(&home.join(".ssh/id_ed25519"), 400);
        write(&home.join("Backups/api-tokens/keys.txt"), 300);
        Home { _dir: dir, home }
    }

    /// Without pruning, so the small fixture folders keep their rows.
    fn walk(root: &Path) -> Tree {
        analyze_with(root, &[], &Control::default(), &quiet, NODE_BUDGET, false).unwrap()
    }

    #[test]
    fn small_folders_are_added_up_into_their_parent() {
        let h = home();
        write(&h.home.join("Work/big.bin"), 2_000_000);
        write(&h.home.join("Work/.aws/config"), 100);
        let full = walk(&h.home);
        let pruned = analyze(&h.home, &[], &Control::default(), &quiet).unwrap();
        assert_eq!(pruned.total_bytes(), full.total_bytes());
        assert_eq!(pruned.total_files(), full.total_files());
        let all = names(&pruned);
        assert!(!all.contains(&".ssh".to_string()) && !all.contains(&"src".to_string()));
        assert!(all.contains(&"build".to_string()) && all.contains(&"big.iso".to_string()));
        // Flags added up before pruning still protect the parents.
        let guards = Guards::new(&h.home);
        assert_eq!(
            pruned.protection(find(&pruned, "Work"), Some(&guards)),
            Some(Protection::Secrets),
            "a pruned .aws still guards its parent"
        );
        let app = find(&pruned, "Projects/app");
        assert_eq!(
            pruned.node(app).bytes,
            full.node(find(&full, "Projects/app")).bytes
        );
        // Hard-linked bytes are counted once in every folder above.
        #[cfg(unix)]
        {
            std::fs::hard_link(
                h.home.join("Downloads/big.iso"),
                h.home.join("Projects/app/src/big-again.iso"),
            )
            .unwrap();
            let linked = analyze(&h.home, &[], &Control::default(), &quiet).unwrap();
            let iso = linked
                .node(find(&linked, "Downloads"))
                .linked_bytes
                .max(linked.node(find(&linked, "Projects")).linked_bytes);
            assert!(iso > 0);
            assert_eq!(
                linked.node(0).linked_bytes,
                iso,
                "linked bytes counted once up to the root"
            );
            std::fs::remove_file(h.home.join("Projects/app/src/big-again.iso")).unwrap();
        }
        // Moving still works after pruning.
        let mut pruned = pruned;
        let build = find(&pruned, "Projects/app/build");
        let report = trash(&mut pruned, &[build], Some(&guards), &Recorder::default());
        assert_eq!(report.moved_items, 1);
    }

    #[test]
    fn guarded_names_without_allocating() {
        for name in [
            "Photos Library.photoslibrary",
            "X.MUSICLIBRARY",
            ".ssh",
            ".SSH",
            "api-Tokens",
            "my_password_store",
            "Keychains",
        ] {
            assert!(guarded_bytes(name.as_bytes()), "{name}");
        }
        for name in ["photoslibrary", "Projects", ".sshd", "notes.txt", "library"] {
            assert!(!guarded_bytes(name.as_bytes()), "{name}");
        }
    }

    #[test]
    fn node_record_stays_small() {
        assert!(
            std::mem::size_of::<Node>() <= 80,
            "Node is {} bytes",
            std::mem::size_of::<Node>()
        );
    }

    #[test]
    fn sizes_add_up_and_small_files_have_no_node() {
        let h = home();
        let tree = walk(&h.home);
        let downloads = tree.node(find(&tree, "Downloads"));
        assert_eq!(downloads.files, 2);
        assert_eq!(downloads.small_files, 1);
        assert!(downloads.bytes >= 3_000_000);
        assert!(!names(&tree).contains(&"note.txt".to_string()));
        let total: u64 = tree
            .children(0)
            .iter()
            .map(|&c| tree.node(c).bytes)
            .sum::<u64>()
            + tree.node(0).small_bytes;
        assert_eq!(tree.total_bytes(), total);
    }

    #[test]
    fn the_node_budget_folds_folders_into_their_parent_and_keeps_totals() {
        let h = home();
        let full = walk(&h.home);
        let small = analyze_with(&h.home, &[], &Control::default(), &quiet, 6, false).unwrap();
        assert!(small.folded);
        assert!((0..small.len()).filter(|&i| small.live(i)).count() <= 6);
        assert_eq!(small.total_bytes(), full.total_bytes());
        assert_eq!(small.total_files(), full.total_files());
        // A folder whose listing was folded, and every folder above it, is not moved whole.
        let guards = Guards::new(&h.home);
        let folded: Vec<u32> = (1..small.len())
            .filter(|&i| small.live(i) && small.node(i).has(FOLDED))
            .collect();
        for id in folded {
            for a in small.chain(id).into_iter().skip(1) {
                assert!(small.protection(a, Some(&guards)).is_some());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_symlinks_and_counts_hard_links_once() {
        let h = home();
        let outside = h.home.parent().unwrap().join("outside");
        write(&outside.join("huge.bin"), 5_000_000);
        std::os::unix::fs::symlink(&outside, h.home.join("Projects/link")).unwrap();
        std::fs::hard_link(
            h.home.join("Downloads/big.iso"),
            h.home.join("Projects/big-again.iso"),
        )
        .unwrap();
        let tree = walk(&h.home);
        let all = names(&tree);
        assert!(!all.contains(&"huge.bin".to_string()) && !all.contains(&"link".to_string()));
        assert!(tree.skipped >= 1);
        let isos = all
            .iter()
            .filter(|n| *n == "big.iso" || *n == "big-again.iso")
            .count();
        assert_eq!(isos, 1, "a hard-linked file is counted once");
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
        assert_eq!(
            tree.protection(find(&tree, "Downloads"), home),
            Some(Protection::StandardFolder)
        );
        assert_eq!(
            tree.protection(find(&tree, "Downloads/big.iso"), home),
            None
        );
        assert_eq!(
            tree.protection(
                find(&tree, "Library/Application Support/com.example.app"),
                home
            ),
            Some(Protection::Library)
        );
        assert_eq!(
            tree.protection(find(&tree, "Pictures/Photos Library.photoslibrary"), home),
            Some(Protection::MediaLibrary)
        );
        assert_eq!(
            tree.protection(
                find(&tree, "Pictures/Photos Library.photoslibrary/database"),
                home
            ),
            Some(Protection::MediaLibrary)
        );
        assert_eq!(
            tree.protection(find(&tree, "Old"), home),
            Some(Protection::MediaLibrary),
            "a folder holding a library"
        );
        assert_eq!(
            tree.protection(find(&tree, ".ssh"), home),
            Some(Protection::Secrets)
        );
        assert_eq!(
            tree.protection(find(&tree, "Backups"), home),
            Some(Protection::Secrets),
            "a folder holding secrets"
        );
        assert_eq!(
            tree.protection(find(&tree, "Projects/app/build"), home),
            None
        );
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
        let before = tree.total_bytes();
        let report = trash(&mut tree, &ids, Some(&Guards::new(&h.home)), &recorder);
        let mut removed: Vec<PathBuf> = recorder
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|(p, m)| {
                assert_eq!(*m, Mode::Trash);
                p.clone()
            })
            .collect();
        removed.sort();
        assert_eq!(
            removed,
            vec![
                h.home.join("Downloads/big.iso"),
                h.home.join("Projects/app/build")
            ]
        );
        assert_eq!(report.moved_items, 2);
        assert_eq!(report.rejected.len(), 6);
        assert!(
            h.home
                .join("Library/Application Support/com.example.app/data.db")
                .exists()
        );
        assert!(h.home.join(".ssh/id_ed25519").exists());
        assert_eq!(tree.total_bytes(), before - report.freed_bytes);
        let listing = tree
            .listing(find(&tree, "Projects/app"), 10, Some(&Guards::new(&h.home)))
            .unwrap();
        assert!(listing.entries.iter().all(|e| e.name != "build"));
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
        let report = trash(
            &mut tree,
            &[iso, build],
            Some(&Guards::new(&h.home)),
            &recorder,
        );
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
        assert_eq!(
            tree.protection(find(&tree, "user"), Some(&guards)),
            Some(Protection::StandardFolder)
        );
        assert_eq!(
            tree.protection(find(&tree, "user/Library"), Some(&guards)),
            Some(Protection::Library)
        );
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
        let listing = tree
            .listing(
                find(&tree, "Library/Application Support"),
                10,
                Some(&guards),
            )
            .unwrap();
        assert!(
            listing
                .entries
                .iter()
                .all(|e| e.protection == Some(Protection::Library))
        );
        let recorder = Recorder::default();
        let report = trash(
            &mut tree,
            &[library_item, downloads],
            Some(&guards),
            &recorder,
        );
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn hard_linked_data_is_not_reported_as_freed() {
        let h = home();
        std::fs::hard_link(
            h.home.join("Downloads/big.iso"),
            h.home.join("Projects/big-again.iso"),
        )
        .unwrap();
        let mut tree = walk(&h.home);
        let id = (0..tree.len())
            .find(|&i| {
                tree.live(i)
                    && !tree.node(i).is_dir()
                    && matches!(tree.name(i).to_str(), Some("big.iso" | "big-again.iso"))
            })
            .unwrap();
        let report = trash(
            &mut tree,
            &[id],
            Some(&Guards::new(&h.home)),
            &Recorder::default(),
        );
        assert_eq!(report.moved_items, 1);
        assert_eq!(report.freed_bytes, 0);
    }

    #[test]
    fn a_root_inside_a_protected_folder_keeps_its_protection() {
        let h = home();
        let guards = Guards::new(&h.home);
        let tree = walk(&h.home.join("Pictures/Photos Library.photoslibrary"));
        assert_eq!(
            tree.protection(find(&tree, "database"), Some(&guards)),
            Some(Protection::MediaLibrary)
        );
        write(&h.home.join(".ssh/keys/old.txt"), 10);
        let tree = walk(&h.home.join(".ssh"));
        assert_eq!(
            tree.protection(find(&tree, "keys"), Some(&guards)),
            Some(Protection::Secrets)
        );
        let tree = walk(&h.home.join("Library/Application Support"));
        assert_eq!(
            tree.protection(find(&tree, "com.example.app"), Some(&guards)),
            Some(Protection::Library)
        );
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
        let mut tree = analyze_with(
            &h.home,
            &skip,
            &Control::default(),
            &quiet,
            NODE_BUDGET,
            false,
        )
        .unwrap();
        let guards = Guards::new(&h.home);
        assert_eq!(
            tree.protection(find(&tree, "Projects/app"), Some(&guards)),
            Some(Protection::Incomplete)
        );
        assert_eq!(
            tree.protection(find(&tree, "Projects"), Some(&guards)),
            Some(Protection::Incomplete)
        );
        assert_eq!(
            tree.protection(find(&tree, "Projects/app/src"), Some(&guards)),
            None
        );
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
        let report = trash(
            &mut tree,
            &[projects],
            Some(&Guards::new(&h.home)),
            &recorder,
        );
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 1);
        // A new library inside is refused too, even with nothing else changed.
        let mut tree = walk(&h.home);
        let projects = find(&tree, "Projects");
        std::fs::create_dir_all(h.home.join("Projects/app/src/Music.musiclibrary")).unwrap();
        let report = trash(
            &mut tree,
            &[projects],
            Some(&Guards::new(&h.home)),
            &recorder,
        );
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 1);
    }

    #[test]
    fn a_large_file_renamed_to_a_protected_name_blocks_its_folder() {
        let h = home();
        let mut tree = walk(&h.home);
        let projects = find(&tree, "Projects");
        let out = h.home.join("Projects/app/build/out.bin");
        std::fs::rename(&out, h.home.join("Projects/app/build/passwords.bin")).unwrap();
        let recorder = Recorder::default();
        let report = trash(&mut tree, &[projects], Some(&Guards::new(&h.home)), &recorder);
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 1);
    }

    #[test]
    fn large_files_past_the_budget_block_their_folder() {
        let h = home();
        for i in 0..4 {
            write(&h.home.join(format!("Media/clip{i}.mov")), 1_500_000);
        }
        // Enough nodes for the folders, not for every large file.
        let tree = analyze_with(&h.home, &[], &Control::default(), &quiet, 14, true).unwrap();
        assert!(tree.folded);
        let media = find(&tree, "Media");
        assert!(tree.node(media).has(FOLDED));
        assert_eq!(tree.protection(media, Some(&Guards::new(&h.home))), Some(Protection::Incomplete));
    }

    #[test]
    fn a_same_second_rewrite_is_caught() {
        let h = home();
        let out = h.home.join("Projects/app/build/out.bin");
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let file = std::fs::OpenOptions::new().write(true).open(&out).unwrap();
        file.set_modified(base + Duration::from_nanos(100)).unwrap();
        drop(file);
        let mut tree = walk(&h.home);
        let build = find(&tree, "Projects/app/build");
        // Same size, same second, only the nanoseconds differ.
        std::fs::write(&out, vec![9u8; 2_000_000]).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&out).unwrap();
        file.set_modified(base + Duration::from_nanos(900)).unwrap();
        drop(file);
        let recorder = Recorder::default();
        let report = trash(&mut tree, &[build], Some(&Guards::new(&h.home)), &recorder);
        assert!(recorder.0.lock().unwrap().is_empty());
        assert_eq!(report.rejected.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn folders_sharing_a_hard_link_still_verify() {
        // Whichever folder's worker met the shared file first, each folder verifies on an
        // unchanged disk.
        for pick in ["A", "B"] {
            let h = home();
            write(&h.home.join("A/own.bin"), 1_500_000);
            write(&h.home.join("A/shared.bin"), 1_200_000);
            write(&h.home.join("B/own.bin"), 1_500_000);
            std::fs::hard_link(h.home.join("A/shared.bin"), h.home.join("B/shared.bin")).unwrap();
            let mut tree = walk(&h.home);
            let id = find(&tree, pick);
            let report = trash(&mut tree, &[id], Some(&Guards::new(&h.home)), &Recorder::default());
            assert_eq!(report.moved_items, 1, "{pick}: {:?}", report.rejected);
        }
    }

    #[test]
    fn a_wide_folder_keeps_no_result_per_sub_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for i in 0..600 {
            std::fs::create_dir(root.join(format!("d{i}"))).unwrap();
        }
        let tree = analyze_with(&root, &[], &Control::default(), &quiet, 10, true).unwrap();
        assert!(tree.chunks.len() <= 2, "{} chunks", tree.chunks.len());
    }

    #[test]
    fn skipped_folders_are_not_opened() {
        let h = home();
        let skip = vec![h.home.join("Library/Application Support")];
        let tree = analyze_with(
            &h.home,
            &skip,
            &Control::default(),
            &quiet,
            NODE_BUDGET,
            false,
        )
        .unwrap();
        let support = find(&tree, "Library/Application Support");
        assert!(tree.node(support).has(UNREADABLE));
        assert!(tree.children(support).is_empty());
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
