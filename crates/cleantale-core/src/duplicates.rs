//! Duplicate finder: files with exactly the same content inside one folder the user granted (the
//! home folder or another folder), and moving chosen extra copies to the Trash.
//!
//! Finding: one read-only walk keeps a small record for every regular file of at least
//! [`MIN_SIZE`] bytes. Files are grouped by size; only sizes shared by two or more different files
//! are read. A BLAKE3 hash of each file's head and tail narrows them down, then a full BLAKE3 hash
//! decides the groups. Hard links of one file count once (they share their space).
//!
//! The walk never follows symlinks, never leaves the folder's volume and never enters:
//! `~/Library` (app data, iCloud Drive and other apps' containers live there), photo and music
//! libraries, secret-looking folders (the same guards as the space analyzer, checked on the whole
//! path), and below the chosen folder also hidden entries, packages (`.app`, `.framework`…) and
//! developer folders (`node_modules`…), where copies are usually there on purpose. Files whose
//! content lives only in iCloud (dataless) are skipped, so the search never downloads them.
//!
//! Removal ([`trash`]) only moves to the Trash and only takes file ids of the search in memory.
//! For each group it first proves one copy that stays (not chosen, same identity, same full hash);
//! without one, nothing in the group moves. Each chosen file must still be the same file (device,
//! inode, size, modification time, same real parent folder) with the same full hash, read through
//! a descriptor opened without following links. A request for every copy of a group is refused.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rayon::prelude::*;
use serde::Serialize;

use crate::analyze::{self, Control, Guards, Stamp};
use crate::clean::{Mode, Remover};

/// Files below this size are not compared (they free little and would make long lists).
pub const MIN_SIZE: u64 = 1_000_000;

/// Bytes hashed from the head and from the tail of a file in the first pass.
const EDGE: u64 = 64 * 1024;

/// Read buffer for full hashes.
const BUFFER: usize = 256 * 1024;

/// Most groups sent to the UI at once (largest first).
pub const VIEW_GROUPS: usize = 5000;

/// Folder extensions of packages: a folder Finder shows as one item (apps, plug-ins, libraries,
/// documents). Copies inside them belong to the package.
const PACKAGES: &[&str] = &[
    "app",
    "appex",
    "bundle",
    "component",
    "dsym",
    "fcpbundle",
    "framework",
    "imovielibrary",
    "kext",
    "key",
    "logicx",
    "lrdata",
    "lrlibrary",
    "mdimporter",
    "numbers",
    "pages",
    "photoslibrary",
    "plugin",
    "prefpane",
    "qlgenerator",
    "rtfd",
    "saver",
    "sparsebundle",
    "band",
    "xcarchive",
    "xcodeproj",
    "xcworkspace",
    "xpc",
];

/// Developer folders: copies there are usually intentional and removing one breaks a project.
const DEV_FOLDERS: &[&str] = &[
    "node_modules",
    "bower_components",
    "DerivedData",
    "__pycache__",
];

/// `SF_DATALESS` from `<sys/stat.h>`: the content lives in the cloud and reading it downloads it.
#[cfg(target_os = "macos")]
const SF_DATALESS: u32 = 0x4000_0000;

/// Why a search ended without a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindError {
    Cancelled,
    /// The folder is gone, cannot be read, or is not a folder.
    Unreadable,
}
use FindError::Cancelled;

/// What the search uses besides the folder itself.
#[derive(Debug, Clone)]
pub struct Options {
    /// Smallest file size compared, in bytes (at least 1).
    pub min_size: u64,
    /// Test seam: pretend the chosen folder sits on this device, so every folder inside it looks
    /// like another volume (tests cannot mount one).
    #[doc(hidden)]
    pub root_device: Option<u64>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            min_size: MIN_SIZE,
            root_device: None,
        }
    }
}

/// Where the search is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Listing folders.
    Listing,
    /// Reading files of the same size.
    Comparing,
}

/// Running totals for progress reports.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub phase: Phase,
    /// While comparing: 1 for the head-and-tail pass, 2 for the whole-file pass.
    pub pass: u8,
    pub folders: u64,
    /// Files of at least the minimum size seen so far.
    pub files: u64,
    /// Bytes to read while comparing, and bytes read so far.
    pub total_bytes: u64,
    pub done_bytes: u64,
    /// Name of the folder or file just read (a name, never a full path).
    pub current: String,
}

/// One file of the search. Only files that ended up in a group are kept.
#[derive(Debug, Clone)]
struct FileRec {
    dir: u32,
    name: OsString,
    size: u64,
    /// Allocated bytes at the walk (what moving it frees, unless the space is shared).
    allocated: u64,
    dev: u64,
    ino: u64,
    mtime: Stamp,
    /// Creation time in seconds (0 = unknown).
    created: u64,
    group: u32,
    removed: bool,
}

#[derive(Debug, Clone)]
struct GroupRec {
    size: u64,
    hash: [u8; 32],
    files: Vec<u32>,
}

/// The result of one search, kept on the Rust side. The UI only gets ids and display names.
#[derive(Debug)]
pub struct Search {
    root: PathBuf,
    dev: u64,
    /// Canonical folders that hold a file of a group.
    dirs: Vec<PathBuf>,
    files: Vec<FileRec>,
    groups: Vec<GroupRec>,
    pub scanned_files: u64,
    /// Folders not entered on purpose (protected, hidden, packages, other volumes).
    pub skipped_folders: u64,
    /// Files whose content is only in the cloud.
    pub cloud_files: u64,
    /// Entries that could not be read, and files that changed while being compared.
    pub errors: u64,
    /// The chosen folder itself is protected (inside ~/Library, a library or a secrets folder).
    pub root_protected: bool,
    pub duration: Duration,
}

/// A file as the UI sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    pub id: u32,
    pub name: String,
    /// Index into [`View::folders`].
    pub folder: u32,
    /// Seconds since the Unix epoch (0 = unknown).
    pub modified: u64,
    pub created: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupView {
    pub id: u32,
    /// Size of one copy, in bytes.
    pub size: u64,
    pub files: Vec<FileView>,
}

/// The groups still holding two or more copies, largest waste first.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub root_name: String,
    /// Folders relative to the chosen folder ("" is the folder itself), joined with "/".
    pub folders: Vec<String>,
    pub groups: Vec<GroupView>,
    /// Groups left out because of [`VIEW_GROUPS`].
    pub hidden_groups: u64,
    pub group_count: u64,
    /// Bytes the extra copies take (every copy but one per group).
    pub extra_bytes: u64,
    pub scanned_files: u64,
    pub skipped_folders: u64,
    pub cloud_files: u64,
    pub errors: u64,
    pub root_protected: bool,
    /// Moving to the Trash works on this platform (stable file identities).
    pub can_trash: bool,
    pub duration_ms: u64,
}

fn secs(t: std::io::Result<std::time::SystemTime>) -> u64 {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

#[cfg(target_os = "macos")]
fn dataless(meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    meta.st_flags() & SF_DATALESS != 0
}

#[cfg(not(target_os = "macos"))]
fn dataless(_meta: &std::fs::Metadata) -> bool {
    false
}

fn extension_lower(name: &OsStr) -> Option<String> {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
}

/// A name below the chosen folder that is never entered or compared: hidden entries, and for
/// folders also packages and developer folders.
fn excluded_name(name: &OsStr, is_dir: bool) -> bool {
    let lossy = name.to_string_lossy();
    if lossy.starts_with('.') {
        return true;
    }
    is_dir
        && (extension_lower(name).is_some_and(|e| PACKAGES.contains(&e.as_str()))
            || DEV_FOLDERS.contains(&lossy.as_ref()))
}

/// A protected name anywhere in a path: photo and music libraries, keys and credentials.
fn guarded_component(name: &OsStr) -> bool {
    analyze::is_media_name(&name.to_string_lossy().to_lowercase()) || analyze::guarded_name(name)
}

/// Why `path` (a canonical file or folder path) is off limits on its whole length, or None.
fn protected_path(path: &Path, guards: Option<&Guards>) -> Option<&'static str> {
    if let Some(g) = guards
        && g.libraries.iter().any(|l| path.starts_with(l))
    {
        return Some("inside Library");
    }
    if path
        .components()
        .any(|c| matches!(c, Component::Normal(n) if guarded_component(n)))
    {
        return Some("protected folder");
    }
    None
}

/// Why a file of the search may not move, checked again right before the move.
fn blocked(search: &Search, path: &Path, guards: Option<&Guards>) -> Option<&'static str> {
    if let Some(reason) = protected_path(path, guards) {
        return Some(reason);
    }
    let Ok(below) = path.strip_prefix(&search.root) else {
        return Some("outside the searched folder");
    };
    let parts: Vec<&OsStr> = below
        .components()
        .map(|c| match c {
            Component::Normal(n) => Some(n),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if parts.is_empty() {
        return Some("outside the searched folder");
    }
    let last = parts.len() - 1;
    if parts
        .iter()
        .enumerate()
        .any(|(i, n)| excluded_name(n, i < last))
    {
        return Some("hidden or inside a package");
    }
    None
}

/// What one worker found.
#[derive(Default)]
struct Found {
    dirs: Vec<PathBuf>,
    files: Vec<FileRec>,
    skipped_folders: u64,
    cloud_files: u64,
    errors: u64,
}

impl Found {
    fn append(&mut self, other: Found) {
        let base = self.dirs.len() as u32;
        self.dirs.extend(other.dirs);
        self.files.extend(other.files.into_iter().map(|mut f| {
            f.dir += base;
            f
        }));
        self.skipped_folders += other.skipped_folders;
        self.cloud_files += other.cloud_files;
        self.errors += other.errors;
    }
}

struct Walker<'a> {
    dev: u64,
    min_size: u64,
    guards: Option<&'a Guards>,
    control: &'a Control,
    progress: &'a (dyn Fn(&Progress) + Sync),
    folders: AtomicU64,
    files: AtomicU64,
}

impl Walker<'_> {
    fn report(&self, current: &OsStr) {
        (self.progress)(&Progress {
            phase: Phase::Listing,
            pass: 0,
            folders: self.folders.load(Ordering::Relaxed),
            files: self.files.load(Ordering::Relaxed),
            total_bytes: 0,
            done_bytes: 0,
            current: current.to_string_lossy().into_owned(),
        });
    }

    /// Lists one folder into `found`. Returns its sub-folders to visit.
    fn list(&self, dir: &Path, found: &mut Found) -> Vec<PathBuf> {
        let mut subdirs = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            found.errors += 1;
            return subdirs;
        };
        let mut dir_index = None;
        for entry in entries {
            let Ok(entry) = entry else {
                found.errors += 1;
                continue;
            };
            let name = entry.file_name();
            let path = dir.join(&name);
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                found.errors += 1;
                continue;
            };
            let file_type = meta.file_type();
            let (dev, ino) = analyze::dev_ino(&meta);
            if file_type.is_dir() {
                if dev != self.dev
                    || excluded_name(&name, true)
                    || guarded_component(&name)
                    || self
                        .guards
                        .is_some_and(|g| g.libraries.contains(&path))
                {
                    found.skipped_folders += 1;
                } else {
                    subdirs.push(path);
                }
            } else if file_type.is_file() {
                let size = meta.len();
                if size < self.min_size || excluded_name(&name, false) || guarded_component(&name)
                {
                    continue;
                }
                if dev != self.dev {
                    continue;
                }
                if dataless(&meta) {
                    found.cloud_files += 1;
                    continue;
                }
                self.files.fetch_add(1, Ordering::Relaxed);
                let at = *dir_index.get_or_insert_with(|| {
                    found.dirs.push(dir.to_path_buf());
                    found.dirs.len() as u32 - 1
                });
                found.files.push(FileRec {
                    dir: at,
                    name,
                    size,
                    allocated: analyze::allocated(&meta),
                    dev,
                    ino,
                    mtime: analyze::stamp(&meta),
                    created: secs(meta.created()),
                    group: u32::MAX,
                    removed: false,
                });
            }
            // Symlinks, sockets, devices: never followed, never compared.
        }
        self.folders.fetch_add(1, Ordering::Relaxed);
        self.report(dir.file_name().unwrap_or_default());
        subdirs
    }

    fn walk(&self, start: PathBuf) -> Option<Found> {
        let mut found = Found::default();
        let mut stack = vec![start];
        while let Some(dir) = stack.pop() {
            if self.control.is_cancelled() {
                return None;
            }
            let more = self.list(&dir, &mut found);
            stack.extend(more);
        }
        Some(found)
    }
}

/// Why a file could not be hashed.
enum HashError {
    Cancelled,
    /// Changed, replaced, unreadable or cloud-only.
    Changed,
}

/// Opens a file without following a link and checks it is still the recorded file.
fn open_checked(path: &Path, rec: &FileRec) -> Result<(File, std::fs::Metadata), HashError> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // No link is followed, and a FIFO swapped in does not block the open.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| HashError::Changed)?;
    let meta = file.metadata().map_err(|_| HashError::Changed)?;
    if !same_file(&meta, rec) {
        return Err(HashError::Changed);
    }
    Ok((file, meta))
}

/// The metadata still describes the recorded file: regular, same device, inode, size and exact
/// modification time, and its content is on this disk.
fn same_file(meta: &std::fs::Metadata, rec: &FileRec) -> bool {
    let (dev, ino) = analyze::dev_ino(meta);
    meta.file_type().is_file()
        && dev == rec.dev
        && ino == rec.ino
        && meta.len() == rec.size
        && analyze::stamp(meta) == rec.mtime
        && !dataless(meta)
}

/// Head and tail of the file (the whole file when it is small).
fn edge_hash(path: &Path, rec: &FileRec) -> Result<[u8; 32], HashError> {
    let (mut file, _) = open_checked(path, rec)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; EDGE as usize];
    let head = rec.size.min(EDGE) as usize;
    file.read_exact(&mut buf[..head])
        .map_err(|_| HashError::Changed)?;
    hasher.update(&buf[..head]);
    if rec.size > EDGE {
        let tail_from = rec.size.saturating_sub(EDGE).max(EDGE);
        let tail = (rec.size - tail_from) as usize;
        file.seek(SeekFrom::Start(tail_from))
            .map_err(|_| HashError::Changed)?;
        file.read_exact(&mut buf[..tail])
            .map_err(|_| HashError::Changed)?;
        hasher.update(&buf[..tail]);
    }
    let after = file.metadata().map_err(|_| HashError::Changed)?;
    if !same_file(&after, rec) {
        return Err(HashError::Changed);
    }
    Ok(*hasher.finalize().as_bytes())
}

/// BLAKE3 of the whole file, read through one descriptor opened without following links. The file
/// must hold exactly its recorded size and still be the recorded file after reading.
fn full_hash(
    path: &Path,
    rec: &FileRec,
    control: Option<&Control>,
    done: &AtomicU64,
) -> Result<[u8; 32], HashError> {
    let (mut file, _) = open_checked(path, rec)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; BUFFER];
    let mut total = 0u64;
    loop {
        if control.is_some_and(Control::is_cancelled) {
            return Err(HashError::Cancelled);
        }
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(HashError::Changed),
        };
        hasher.update(&buf[..n]);
        total += n as u64;
        done.fetch_add(n as u64, Ordering::Relaxed);
        if total > rec.size {
            return Err(HashError::Changed);
        }
    }
    let after = file.metadata().map_err(|_| HashError::Changed)?;
    if total != rec.size || !same_file(&after, rec) {
        return Err(HashError::Changed);
    }
    Ok(*hasher.finalize().as_bytes())
}

/// Searches `root` (a folder) for files with the same content. Returns `FindError::Cancelled` if
/// `control` was cancelled before the end.
pub fn find(
    root: &Path,
    options: &Options,
    guards: Option<&Guards>,
    control: &Control,
    progress: &(dyn Fn(&Progress) + Sync),
) -> Result<Search, FindError> {
    let started = Instant::now();
    let root = std::fs::canonicalize(root).map_err(|_| FindError::Unreadable)?;
    let meta = std::fs::symlink_metadata(&root).map_err(|_| FindError::Unreadable)?;
    let (real_dev, _) = analyze::dev_ino(&meta);
    let mut search = Search {
        dev: real_dev,
        root: root.clone(),
        dirs: Vec::new(),
        files: Vec::new(),
        groups: Vec::new(),
        scanned_files: 0,
        skipped_folders: 0,
        cloud_files: 0,
        errors: 0,
        root_protected: false,
        duration: Duration::ZERO,
    };
    if !meta.is_dir() || std::fs::read_dir(&root).is_err() {
        return Err(FindError::Unreadable);
    }
    if protected_path(&root, guards).is_some() {
        search.root_protected = true;
        search.duration = started.elapsed();
        return Ok(search);
    }
    let walker = Walker {
        dev: options.root_device.unwrap_or(real_dev),
        min_size: options.min_size.max(1),
        guards,
        control,
        progress,
        folders: AtomicU64::new(0),
        files: AtomicU64::new(0),
    };

    // The root's own listing runs here; each sub-folder is walked on its own worker.
    let mut found = Found::default();
    let subdirs = walker.list(&root, &mut found);
    let parts: Vec<Option<Found>> = subdirs.into_par_iter().map(|d| walker.walk(d)).collect();
    if control.is_cancelled() {
        return Err(Cancelled);
    }
    for part in parts {
        found.append(part.ok_or(Cancelled)?);
    }
    search.scanned_files = found.files.len() as u64;
    search.skipped_folders = found.skipped_folders;
    search.cloud_files = found.cloud_files;
    search.errors = found.errors;

    // Sizes shared by two or more different files (hard links of one file count once).
    let mut by_size: HashMap<u64, Vec<u32>> = HashMap::new();
    for (i, f) in found.files.iter().enumerate() {
        by_size.entry(f.size).or_default().push(i as u32);
    }
    let mut candidates: Vec<Vec<u32>> = Vec::new();
    for (_, mut ids) in by_size {
        if ids.len() < 2 {
            continue;
        }
        if cfg!(unix) {
            ids.sort_by(|a, b| {
                let (fa, fb) = (&found.files[*a as usize], &found.files[*b as usize]);
                (fa.dev, fa.ino, fa.dir, &fa.name).cmp(&(fb.dev, fb.ino, fb.dir, &fb.name))
            });
            ids.dedup_by(|a, b| {
                let (fa, fb) = (&found.files[*a as usize], &found.files[*b as usize]);
                (fa.dev, fa.ino) == (fb.dev, fb.ino)
            });
        }
        if ids.len() >= 2 {
            candidates.push(ids);
        }
    }

    let path_of = |f: &FileRec| found.dirs[f.dir as usize].join(&f.name);
    let total: u64 = candidates
        .iter()
        .flatten()
        .map(|&i| found.files[i as usize].size.min(EDGE * 2))
        .sum();
    let done = AtomicU64::new(0);
    let report = |pass: u8, done: &AtomicU64, total: u64, name: &OsStr| {
        progress(&Progress {
            phase: Phase::Comparing,
            pass,
            folders: walker.folders.load(Ordering::Relaxed),
            files: search.scanned_files,
            total_bytes: total,
            done_bytes: done.load(Ordering::Relaxed),
            current: name.to_string_lossy().into_owned(),
        })
    };
    let errors = AtomicU64::new(0);

    // First pass: head and tail.
    let edge: Vec<(u32, Option<[u8; 32]>)> = candidates
        .par_iter()
        .flatten()
        .map(|&i| {
            if control.is_cancelled() {
                return (i, None);
            }
            let f = &found.files[i as usize];
            let hash = edge_hash(&path_of(f), f).ok();
            if hash.is_none() {
                errors.fetch_add(1, Ordering::Relaxed);
            }
            done.fetch_add(f.size.min(EDGE * 2), Ordering::Relaxed);
            report(1, &done, total, &f.name);
            (i, hash)
        })
        .collect();
    if control.is_cancelled() {
        return Err(Cancelled);
    }
    let mut by_edge: HashMap<(u64, [u8; 32]), Vec<u32>> = HashMap::new();
    for (i, hash) in edge {
        if let Some(h) = hash {
            by_edge
                .entry((found.files[i as usize].size, h))
                .or_default()
                .push(i);
        }
    }
    let second: Vec<u32> = by_edge
        .into_values()
        .filter(|ids| ids.len() >= 2)
        .flatten()
        .collect();

    // Second pass: whole files.
    let total: u64 = second.iter().map(|&i| found.files[i as usize].size).sum();
    let done = AtomicU64::new(0);
    let full: Vec<(u32, Result<[u8; 32], HashError>)> = second
        .par_iter()
        .map(|&i| {
            let f = &found.files[i as usize];
            if control.is_cancelled() {
                return (i, Err(HashError::Cancelled));
            }
            let hash = full_hash(&path_of(f), f, Some(control), &done);
            report(2, &done, total, &f.name);
            (i, hash)
        })
        .collect();
    if control.is_cancelled() {
        return Err(Cancelled);
    }
    let mut by_hash: BTreeMap<(u64, [u8; 32]), Vec<u32>> = BTreeMap::new();
    for (i, hash) in full {
        match hash {
            Ok(h) => by_hash
                .entry((found.files[i as usize].size, h))
                .or_default()
                .push(i),
            Err(HashError::Cancelled) => return Err(Cancelled),
            Err(HashError::Changed) => {
                errors.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    search.errors += errors.load(Ordering::Relaxed);

    // Keep only the files of real groups, and only the folders holding them.
    let mut dir_map: HashMap<u32, u32> = HashMap::new();
    for ((size, hash), mut ids) in by_hash {
        if ids.len() < 2 {
            continue;
        }
        ids.sort_by(|a, b| {
            path_of(&found.files[*a as usize]).cmp(&path_of(&found.files[*b as usize]))
        });
        let group = search.groups.len() as u32;
        let mut members = Vec::with_capacity(ids.len());
        for i in ids {
            let mut f = found.files[i as usize].clone();
            let next = dir_map.len() as u32;
            let dir = *dir_map.entry(f.dir).or_insert(next);
            if dir == next {
                search.dirs.push(found.dirs[f.dir as usize].clone());
            }
            f.dir = dir;
            f.group = group;
            members.push(search.files.len() as u32);
            search.files.push(f);
        }
        search.groups.push(GroupRec {
            size,
            hash,
            files: members,
        });
    }
    search.duration = started.elapsed();
    Ok(search)
}

/// Why a move was refused or failed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub id: u32,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashReport {
    pub moved_files: u64,
    /// Allocated bytes of the moved files whose space was not shared with another link.
    pub freed_bytes: u64,
    pub moved_names: Vec<String>,
    pub rejected: Vec<Refusal>,
    pub failures: Vec<Refusal>,
}

impl Search {
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path_of(&self, id: u32) -> PathBuf {
        let f = &self.files[id as usize];
        self.dirs[f.dir as usize].join(&f.name)
    }

    /// A file of this search that was not moved yet.
    fn live(&self, id: u32) -> bool {
        (id as usize) < self.files.len() && !self.files[id as usize].removed
    }

    /// Full path of a file still in the search (for "Show in Finder").
    pub fn file_path(&self, id: u32) -> Option<PathBuf> {
        self.live(id).then(|| self.path_of(id))
    }

    /// Test seam: change the device recorded for a file, as if it had been found on another
    /// volume (tests cannot mount one).
    #[doc(hidden)]
    pub fn set_recorded_device(&mut self, id: u32, dev: u64) {
        if let Some(f) = self.files.get_mut(id as usize) {
            f.dev = dev;
        }
    }

    /// Groups that still hold two or more copies, largest waste first, at most `limit`.
    pub fn view(&self, limit: usize) -> View {
        let mut groups: Vec<(u64, GroupView)> = Vec::new();
        let mut extra_bytes = 0u64;
        for (gi, g) in self.groups.iter().enumerate() {
            let live: Vec<u32> = g.files.iter().copied().filter(|&i| self.live(i)).collect();
            if live.len() < 2 {
                continue;
            }
            let extra = g.size.saturating_mul(live.len() as u64 - 1);
            extra_bytes += extra;
            let files = live
                .iter()
                .map(|&i| {
                    let f = &self.files[i as usize];
                    FileView {
                        id: i,
                        name: f.name.to_string_lossy().into_owned(),
                        folder: f.dir,
                        modified: f.mtime.secs.max(0) as u64,
                        created: f.created,
                    }
                })
                .collect();
            groups.push((
                extra,
                GroupView {
                    id: gi as u32,
                    size: g.size,
                    files,
                },
            ));
        }
        groups.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
        let group_count = groups.len() as u64;
        let hidden_groups = group_count.saturating_sub(limit as u64);
        groups.truncate(limit);
        let folders = self
            .dirs
            .iter()
            .map(|d| {
                d.strip_prefix(&self.root)
                    .map(|p| {
                        p.components()
                            .map(|c| c.as_os_str().to_string_lossy())
                            .collect::<Vec<_>>()
                            .join("/")
                    })
                    .unwrap_or_default()
            })
            .collect();
        View {
            root_name: self
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.root.to_string_lossy().into_owned()),
            folders,
            groups: groups.into_iter().map(|(_, g)| g).collect(),
            hidden_groups,
            group_count,
            extra_bytes,
            scanned_files: self.scanned_files,
            skipped_folders: self.skipped_folders,
            cloud_files: self.cloud_files,
            errors: self.errors,
            root_protected: self.root_protected,
            can_trash: cfg!(unix),
            duration_ms: self.duration.as_millis() as u64,
        }
    }

    /// The file is still the recorded one, at the recorded place: not a link, same identity, and
    /// its parent folder resolves (without links) to the recorded folder.
    fn check_identity(&self, id: u32) -> Result<std::fs::Metadata, String> {
        let f = &self.files[id as usize];
        let path = self.path_of(id);
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|_| "no longer there; search again".to_string())?;
        if meta.file_type().is_symlink() {
            return Err("replaced by a link; search again".into());
        }
        if dataless(&meta) {
            return Err("only in the cloud now; search again".into());
        }
        if !same_file(&meta, f) || f.dev != self.dev {
            return Err(changed());
        }
        let parent = path.parent().ok_or_else(changed)?;
        match std::fs::canonicalize(parent) {
            Ok(real) if real == self.dirs[f.dir as usize] => Ok(meta),
            _ => Err("its folder moved or was replaced; search again".into()),
        }
    }

    /// Identity plus the full content: the hash read now equals the hash of the search.
    fn check_content(&self, id: u32) -> Result<std::fs::Metadata, String> {
        let meta = self.check_identity(id)?;
        let f = &self.files[id as usize];
        let hash = full_hash(&self.path_of(id), f, None, &AtomicU64::new(0)).map_err(|_| changed())?;
        if hash != self.groups[f.group as usize].hash {
            return Err(changed());
        }
        Ok(meta)
    }
}

fn changed() -> String {
    "changed since the search; search again".to_string()
}

/// Moves the chosen files to the Trash. Never deletes permanently. Per group: if every remaining
/// copy is chosen, nothing moves; otherwise one copy that is not chosen must still be the same
/// file with the same content (the kept copy), or nothing moves. Each chosen file must still be
/// the same file with the same content, outside protected places, read right before the move;
/// the kept copy is checked again before each move.
pub fn trash(
    search: &mut Search,
    ids: &[u32],
    guards: Option<&Guards>,
    remover: &dyn Remover,
) -> TrashReport {
    let mut report = TrashReport::default();
    let mut chosen: Vec<u32> = ids.to_vec();
    chosen.sort_unstable();
    chosen.dedup();
    let reject = |report: &mut TrashReport, id: u32, reason: &str| {
        report.rejected.push(Refusal {
            id,
            reason: reason.to_string(),
        })
    };
    if cfg!(not(unix)) || guards.is_none() {
        // No stable device and inode numbers (or no known home folder), so a replaced file could
        // not be detected.
        for id in chosen {
            reject(&mut report, id, "not available here");
        }
        return report;
    }
    let mut by_group: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for id in chosen {
        if !search.live(id) {
            reject(&mut report, id, "not in this search");
        } else {
            by_group
                .entry(search.files[id as usize].group)
                .or_default()
                .push(id);
        }
    }
    for (group, picked) in by_group {
        let picked_set: HashSet<u32> = picked.iter().copied().collect();
        let others: Vec<u32> = search.groups[group as usize]
            .files
            .iter()
            .copied()
            .filter(|&i| search.live(i) && !picked_set.contains(&i))
            .collect();
        if others.is_empty() {
            for id in picked {
                reject(&mut report, id, "every copy was chosen; one must stay");
            }
            continue;
        }
        // The copy that stays: not chosen, still the same file with the same content.
        let keeper = others.into_iter().find(|&k| {
            blocked(search, &search.path_of(k), guards).is_none() && search.check_content(k).is_ok()
        });
        let Some(keeper) = keeper else {
            for id in picked {
                reject(
                    &mut report,
                    id,
                    "no copy that stays could be checked; search again",
                );
            }
            continue;
        };
        let mut keeper_ok = true;
        for id in picked {
            if !keeper_ok {
                reject(&mut report, id, "the copy that stays changed; search again");
                continue;
            }
            let path = search.path_of(id);
            if let Some(reason) = blocked(search, &path, guards) {
                reject(&mut report, id, &format!("protected: {reason}"));
                continue;
            }
            let meta = match search.check_content(id) {
                Ok(meta) => meta,
                Err(reason) => {
                    reject(&mut report, id, &reason);
                    continue;
                }
            };
            // The kept copy must still be there right before this move.
            if search.check_identity(keeper).is_err() {
                keeper_ok = false;
                reject(&mut report, id, "the copy that stays changed; search again");
                continue;
            }
            let f = &search.files[id as usize];
            let name = f.name.to_string_lossy().into_owned();
            let freed = if analyze::hard_link(&meta) {
                0
            } else {
                f.allocated
            };
            match remover.remove(&path, false, Mode::Trash) {
                Ok(()) => {
                    report.moved_files += 1;
                    report.freed_bytes += freed;
                    report.moved_names.push(name);
                    search.files[id as usize].removed = true;
                }
                Err(reason) => report.failures.push(Refusal { id, reason }),
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excluded_names() {
        assert!(excluded_name(OsStr::new(".git"), true));
        assert!(excluded_name(OsStr::new(".DS_Store"), false));
        assert!(excluded_name(OsStr::new("Some.app"), true));
        assert!(excluded_name(OsStr::new("Thing.FRAMEWORK"), true));
        assert!(excluded_name(OsStr::new("node_modules"), true));
        assert!(!excluded_name(OsStr::new("Some.app"), false));
        assert!(!excluded_name(OsStr::new("photo.jpg"), false));
        assert!(!excluded_name(OsStr::new("Projects"), true));
    }

    #[test]
    fn guarded_components() {
        assert!(guarded_component(OsStr::new("Photos Library.photoslibrary")));
        assert!(guarded_component(OsStr::new("my-secrets")));
        assert!(guarded_component(OsStr::new(".ssh")));
        assert!(!guarded_component(OsStr::new("Pictures")));
    }
}
