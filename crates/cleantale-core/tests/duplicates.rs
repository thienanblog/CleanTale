//! Safety tests for the duplicate finder (AGENTS.md invariant 9). Everything runs inside temp
//! folders; the remover here deletes inside the temp folder instead of using the real Trash.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cleantale_core::analyze::{Control, Guards};
use cleantale_core::clean::{Mode, Remover};
use cleantale_core::duplicates::{self, Options, Search, View};

struct Recorder(Mutex<Vec<(PathBuf, Mode)>>);

impl Recorder {
    fn new() -> Recorder {
        Recorder(Mutex::new(Vec::new()))
    }
    fn paths(&self) -> Vec<PathBuf> {
        self.0.lock().unwrap().iter().map(|(p, _)| p.clone()).collect()
    }
}

impl Remover for Recorder {
    fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String> {
        assert!(!is_dir, "the duplicate finder only moves files");
        self.0.lock().unwrap().push((path.to_path_buf(), mode));
        std::fs::remove_file(path).map_err(|e| e.to_string())
    }
}

struct Failing;

impl Remover for Failing {
    fn remove(&self, _path: &Path, _is_dir: bool, _mode: Mode) -> Result<(), String> {
        Err("cannot".into())
    }
}

/// A fake home folder inside a temp folder (whose own name starts with a dot on macOS, which must
/// not hide anything: hidden names only count below the searched folder).
struct Home {
    _dir: tempfile::TempDir,
    home: PathBuf,
    guards: Guards,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let guards = Guards::new(&home);
        Home {
            _dir: dir,
            home,
            guards,
        }
    }

    fn put(&self, rel: &str, content: &[u8]) -> PathBuf {
        let path = self.home.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    fn search(&self) -> Search {
        self.search_in(&self.home)
    }

    fn search_in(&self, root: &Path) -> Search {
        self.search_with(root, &options())
    }

    fn search_with(&self, root: &Path, options: &Options) -> Search {
        duplicates::find(root, options, Some(&self.guards), &Control::default(), &|_| {}).unwrap()
    }
}

fn options() -> Options {
    Options {
        min_size: 4,
        ..Options::default()
    }
}

const A: &[u8] = b"the same content in every copy";
const B: &[u8] = b"the same content in every copx";

/// File names per group, sorted.
fn names(view: &View) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = view
        .groups
        .iter()
        .map(|g| {
            let mut n: Vec<String> = g
                .files
                .iter()
                .map(|f| {
                    let folder = &view.folders[f.folder as usize];
                    if folder.is_empty() {
                        f.name.clone()
                    } else {
                        format!("{folder}/{}", f.name)
                    }
                })
                .collect();
            n.sort();
            n
        })
        .collect();
    out.sort();
    out
}

/// The id of the file at `rel` (relative to the searched folder).
fn id_of(view: &View, rel: &str) -> u32 {
    for g in &view.groups {
        for f in &g.files {
            let folder = &view.folders[f.folder as usize];
            let full = if folder.is_empty() {
                f.name.clone()
            } else {
                format!("{folder}/{}", f.name)
            };
            if full == rel {
                return f.id;
            }
        }
    }
    panic!("{rel} not in the view");
}

#[test]
fn finds_exact_copies_only() {
    let h = Home::new();
    h.put("Documents/a.bin", A);
    h.put("Downloads/a copy.bin", A);
    h.put("Downloads/old/a.bin", A);
    // Same size, different content.
    h.put("Documents/b.bin", B);
    // Below the minimum size.
    h.put("Documents/s1", b"abc");
    h.put("Documents/s2", b"abc");
    // Empty files never count.
    h.put("Documents/e1", b"");
    h.put("Documents/e2", b"");
    let view = h.search().view(100);
    assert_eq!(
        names(&view),
        vec![vec!["Documents/a.bin", "Downloads/a copy.bin", "Downloads/old/a.bin"]]
    );
    assert_eq!(view.extra_bytes, 2 * A.len() as u64);
    assert_eq!(view.group_count, 1);
}

#[test]
fn same_head_and_tail_but_different_middle_is_not_a_copy() {
    let h = Home::new();
    let mut one = vec![7u8; 300 * 1024];
    let mut two = one.clone();
    one[150 * 1024] = 1;
    two[150 * 1024] = 2;
    h.put("x/one", &one);
    h.put("y/two", &two);
    assert!(h.search().view(100).groups.is_empty());
}

#[test]
fn default_minimum_is_one_megabyte() {
    let h = Home::new();
    h.put("a/small", &[1u8; 500_000]);
    h.put("b/small", &[1u8; 500_000]);
    h.put("a/large", &[2u8; 1_000_000]);
    h.put("b/large", &[2u8; 1_000_000]);
    let view = h.search_with(&h.home, &Options::default()).view(100);
    assert_eq!(names(&view), vec![vec!["a/large", "b/large"]]);
}

#[cfg(unix)]
#[test]
fn hard_links_count_once() {
    let h = Home::new();
    let a = h.put("one/a.bin", A);
    std::fs::hard_link(&a, h.home.join("one/link.bin")).unwrap();
    assert!(h.search().view(100).groups.is_empty());
    h.put("two/copy.bin", A);
    let view = h.search().view(100);
    assert_eq!(view.groups.len(), 1);
    assert_eq!(view.groups[0].files.len(), 2);
}

#[cfg(unix)]
#[test]
fn symlinks_are_never_followed() {
    let h = Home::new();
    let a = h.put("one/a.bin", A);
    let elsewhere = h.home.parent().unwrap().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("copy.bin"), A).unwrap();
    std::os::unix::fs::symlink(&a, h.home.join("one/link.bin")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, h.home.join("linked-folder")).unwrap();
    assert!(h.search().view(100).groups.is_empty());
}

#[test]
fn other_volumes_are_not_entered() {
    let h = Home::new();
    h.put("one/a.bin", A);
    h.put("two/a.bin", A);
    h.put("a.bin", A);
    assert_eq!(h.search().view(100).groups.len(), 1);
    // Test seam: the searched folder pretends to be on another device than everything inside.
    let options = Options {
        root_device: Some(u64::MAX - 7),
        ..options()
    };
    let search = h.search_with(&h.home, &options);
    assert!(search.view(100).groups.is_empty());
    assert!(search.skipped_folders >= 2);
}

#[test]
fn guarded_and_excluded_places_are_skipped() {
    let h = Home::new();
    h.put("Documents/keep.bin", A);
    for rel in [
        "Library/Caches/a.bin",
        "Library/Mobile Documents/com~apple~CloudDocs/a.bin",
        ".hidden/a.bin",
        "Documents/.a.bin",
        "Applications/Some.app/Contents/a.bin",
        "Code/project/node_modules/pkg/a.bin",
        "Code/project/.git/objects/a.bin",
        "my-secrets/a.bin",
        "Documents/passwords.bin",
        ".ssh/a.bin",
        "Pictures/Photos Library.photoslibrary/originals/a.bin",
        "Music/Music Library.musiclibrary/a.bin",
    ] {
        h.put(rel, A);
    }
    let search = h.search();
    assert!(search.view(100).groups.is_empty(), "{:?}", names(&search.view(100)));
    // A real copy elsewhere is found, and only it.
    h.put("Downloads/keep copy.bin", A);
    assert_eq!(
        names(&h.search().view(100)),
        vec![vec!["Documents/keep.bin", "Downloads/keep copy.bin"]]
    );
}

#[test]
fn a_protected_folder_is_not_searched() {
    let h = Home::new();
    h.put("Library/Caches/x/a.bin", A);
    h.put("Library/Caches/x/b.bin", A);
    let search = h.search_in(&h.home.join("Library/Caches"));
    assert!(search.root_protected);
    assert!(search.view(100).groups.is_empty());
    h.put("tokens/a.bin", A);
    h.put("tokens/b.bin", A);
    assert!(h.search_in(&h.home.join("tokens")).root_protected);
}

#[test]
fn hidden_names_only_count_below_the_searched_folder() {
    let h = Home::new();
    h.put(".config/app/a.bin", A);
    h.put(".config/app/b.bin", A);
    // Searching the hidden folder itself works.
    let view = h.search_in(&h.home.join(".config")).view(100);
    assert_eq!(names(&view), vec![vec!["app/a.bin", "app/b.bin"]]);
}

#[test]
fn cancel_stops_the_search() {
    let h = Home::new();
    h.put("a/a.bin", A);
    h.put("b/a.bin", A);
    let control = Control::default();
    control.cancel();
    assert!(duplicates::find(&h.home, &options(), Some(&h.guards), &control, &|_| {}).is_err());
}

#[test]
fn moves_chosen_copies_and_keeps_the_rest() {
    let h = Home::new();
    let keep = h.put("Documents/a.bin", A);
    let b = h.put("Downloads/a.bin", A);
    let c = h.put("Desktop/a.bin", A);
    let mut search = h.search();
    let view = search.view(100);
    let ids = [id_of(&view, "Downloads/a.bin"), id_of(&view, "Desktop/a.bin")];
    let rec = Recorder::new();
    let report = duplicates::trash(&mut search, &ids, Some(&h.guards), &rec);
    assert_eq!(report.moved_files, 2, "{report:?}");
    assert!(report.rejected.is_empty());
    assert!(keep.exists() && !b.exists() && !c.exists());
    assert!(rec.0.lock().unwrap().iter().all(|(_, m)| *m == Mode::Trash));
    // The group is gone from the view: one copy is left.
    assert!(search.view(100).groups.is_empty());
    // A moved file cannot be chosen again.
    let again = duplicates::trash(&mut search, &ids, Some(&h.guards), &rec);
    assert_eq!(again.moved_files, 0);
    assert_eq!(again.rejected.len(), 2);
}

#[test]
fn every_copy_chosen_is_refused() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let view = search.view(100);
    let ids: Vec<u32> = view.groups[0].files.iter().map(|f| f.id).collect();
    let rec = Recorder::new();
    let report = duplicates::trash(&mut search, &ids, Some(&h.guards), &rec);
    assert_eq!(report.moved_files, 0);
    assert_eq!(report.rejected.len(), 2);
    assert!(report.rejected.iter().all(|r| r.reason.contains("one must stay")));
    assert!(a.exists() && b.exists());
    assert!(rec.paths().is_empty());
}

#[test]
fn keeper_that_vanished_blocks_the_group() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let view = search.view(100);
    let id_b = id_of(&view, "y/a.bin");
    std::fs::remove_file(&a).unwrap();
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0);
    assert_eq!(report.rejected.len(), 1);
    assert!(report.rejected[0].reason.contains("no copy that stays"));
    assert!(b.exists(), "the last copy must stay");
}

/// Rewrites a file with other content of the same size and puts its modification time back.
fn rewrite_keeping_time(path: &Path, content: &[u8]) {
    let before = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::write(path, content).unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(before)
        .unwrap();
}

#[test]
fn keeper_rewritten_blocks_the_group() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let id_b = id_of(&search.view(100), "y/a.bin");
    rewrite_keeping_time(&a, B);
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0);
    assert!(report.rejected[0].reason.contains("no copy that stays"));
    assert!(b.exists(), "the only copy of A must stay");
}

#[test]
fn chosen_file_rewritten_is_refused() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let id_b = id_of(&search.view(100), "y/a.bin");
    rewrite_keeping_time(&b, B);
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0);
    assert_eq!(report.rejected.len(), 1);
    assert!(report.rejected[0].reason.contains("changed"), "{report:?}");
    assert!(a.exists() && b.exists());
    // Rewritten with a new time: refused too.
    std::fs::write(&b, A).unwrap();
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0);
}

#[cfg(unix)]
#[test]
fn chosen_file_replaced_by_a_link_is_refused() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let id_b = id_of(&search.view(100), "y/a.bin");
    std::fs::remove_file(&b).unwrap();
    std::os::unix::fs::symlink(&a, &b).unwrap();
    let rec = Recorder::new();
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &rec);
    assert_eq!(report.moved_files, 0);
    assert!(report.rejected[0].reason.contains("link"), "{report:?}");
    assert!(rec.paths().is_empty());
    assert!(a.exists());
}

#[cfg(unix)]
#[test]
fn chosen_file_replaced_by_a_hard_link_of_the_keeper_is_refused() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let id_b = id_of(&search.view(100), "y/a.bin");
    std::fs::remove_file(&b).unwrap();
    std::fs::hard_link(&a, &b).unwrap();
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0);
    assert!(report.rejected[0].reason.contains("changed"), "{report:?}");
    assert!(a.exists() && b.exists());
}

#[cfg(unix)]
#[test]
fn parent_folder_replaced_by_a_link_is_refused() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let id_b = id_of(&search.view(100), "y/a.bin");
    // The folder moves away and a link with its name points at it: same file, other place.
    let moved = h.home.join("y-moved");
    std::fs::rename(h.home.join("y"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, h.home.join("y")).unwrap();
    let rec = Recorder::new();
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &rec);
    assert_eq!(report.moved_files, 0, "{report:?}");
    assert!(report.rejected[0].reason.contains("folder"), "{report:?}");
    assert!(rec.paths().is_empty());
    assert!(a.exists() && moved.join("a.bin").exists() && !b.is_symlink());
}

#[test]
fn unknown_ids_are_refused() {
    let h = Home::new();
    h.put("x/a.bin", A);
    h.put("y/a.bin", A);
    let mut search = h.search();
    let report = duplicates::trash(&mut search, &[9999, u32::MAX], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0);
    assert_eq!(report.rejected.len(), 2);
    assert!(report.rejected.iter().all(|r| r.reason.contains("not in this search")));
}

#[test]
fn a_file_recorded_on_another_volume_is_refused() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let id_b = id_of(&search.view(100), "y/a.bin");
    // Test seam: as if the file had been recorded on another device.
    search.set_recorded_device(id_b, u64::MAX - 7);
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0);
    assert!(report.rejected[0].reason.contains("changed"), "{report:?}");
    assert!(a.exists() && b.exists());
}

#[test]
fn nothing_moves_without_a_known_home() {
    let h = Home::new();
    h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let id_b = id_of(&search.view(100), "y/a.bin");
    let report = duplicates::trash(&mut search, &[id_b], None, &Recorder::new());
    assert_eq!(report.moved_files, 0);
    assert!(report.rejected[0].reason.contains("not available"));
    assert!(b.exists());
}

#[test]
fn a_failed_move_keeps_the_file_listed() {
    let h = Home::new();
    h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut search = h.search();
    let id_b = id_of(&search.view(100), "y/a.bin");
    let report = duplicates::trash(&mut search, &[id_b], Some(&h.guards), &Failing);
    assert_eq!(report.failures.len(), 1);
    assert!(b.exists());
    assert_eq!(search.view(100).groups.len(), 1);
}

#[test]
fn several_groups_are_checked_on_their_own() {
    let h = Home::new();
    let a1 = h.put("x/a.bin", A);
    let a2 = h.put("y/a.bin", A);
    let b1 = h.put("x/b.bin", B);
    let b2 = h.put("y/b.bin", B);
    let mut search = h.search();
    let view = search.view(100);
    let ids = [id_of(&view, "y/a.bin"), id_of(&view, "x/b.bin"), id_of(&view, "y/b.bin")];
    let report = duplicates::trash(&mut search, &ids, Some(&h.guards), &Recorder::new());
    // Group A loses its extra copy; group B had every copy chosen and keeps both.
    assert_eq!(report.moved_files, 1);
    assert_eq!(report.rejected.len(), 2);
    assert!(a1.exists() && !a2.exists() && b1.exists() && b2.exists());
}

#[test]
fn a_missing_folder_is_an_error_not_a_cancel() {
    let h = Home::new();
    let gone = h.home.join("gone");
    let result = duplicates::find(&gone, &options(), Some(&h.guards), &Control::default(), &|_| {});
    assert_eq!(result.err(), Some(duplicates::FindError::Unreadable));
}

#[test]
fn ordinary_folder_names_are_searched() {
    let h = Home::new();
    h.put("Music/Pods/a.mp3", A);
    h.put("Music/pods/b.mp3", A);
    assert_eq!(h.search().view(100).groups.len(), 1);
}

/// Rewrites the kept copy (same size, time put back) during the first move.
struct RewriteKeeperOnFirstMove {
    keeper: PathBuf,
    inner: Recorder,
}

impl Remover for RewriteKeeperOnFirstMove {
    fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String> {
        let first = self.inner.paths().is_empty();
        let result = self.inner.remove(path, is_dir, mode);
        if first {
            rewrite_keeping_time(&self.keeper, B);
        }
        result
    }
}

#[test]
fn keeper_rewritten_between_moves_keeps_the_last_original() {
    let h = Home::new();
    let keep = h.put("a/x.bin", A);
    h.put("b/x.bin", A);
    h.put("c/x.bin", A);
    let mut search = h.search();
    let view = search.view(100);
    let ids = [id_of(&view, "b/x.bin"), id_of(&view, "c/x.bin")];
    let remover = RewriteKeeperOnFirstMove { keeper: keep, inner: Recorder::new() };
    let report = duplicates::trash(&mut search, &ids, Some(&h.guards), &remover);
    assert_eq!(report.moved_files, 1, "{report:?}");
    let left: Vec<bool> = ["b/x.bin", "c/x.bin"].iter().map(|r| h.home.join(r).exists()).collect();
    assert_eq!(left.iter().filter(|e| **e).count(), 1, "one original must stay");
    assert_eq!(std::fs::read(h.home.join(if left[0] { "b/x.bin" } else { "c/x.bin" })).unwrap(), A);
}

/// Waits a little inside every move, so two removals would overlap without the lock.
struct Slow(Recorder);

impl Remover for Slow {
    fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String> {
        std::thread::sleep(std::time::Duration::from_millis(50));
        self.0.remove(path, is_dir, mode)
    }
}

#[test]
fn two_searches_cannot_move_each_others_kept_copy() {
    let h = Home::new();
    let a = h.put("x/a.bin", A);
    let b = h.put("y/a.bin", A);
    let mut one = h.search();
    let mut two = h.search();
    let pick_one = id_of(&one.view(100), "y/a.bin");
    let pick_two = id_of(&two.view(100), "x/a.bin");
    let guards = &h.guards;
    std::thread::scope(|s| {
        s.spawn(|| duplicates::trash(&mut one, &[pick_one], Some(guards), &Slow(Recorder::new())));
        s.spawn(|| duplicates::trash(&mut two, &[pick_two], Some(guards), &Slow(Recorder::new())));
    });
    assert!(a.exists() || b.exists(), "the last copy must stay");
}

#[test]
fn folders_named_like_packages_are_skipped() {
    let h = Home::new();
    h.put("Documents/a.bin", A);
    h.put("Documents/Report.mydoc/media/a.bin", A);
    h.put("Documents/Album.photosproj/a.bin", A);
    assert!(h.search().view(100).groups.is_empty());
    // A folder whose "extension" is only digits is a plain folder.
    h.put("Documents/v1.2/a.bin", A);
    assert_eq!(h.search().view(100).groups.len(), 1);
}

#[cfg(target_os = "macos")]
fn run(cmd: &str, args: &[&str]) {
    assert!(std::process::Command::new(cmd).args(args).status().unwrap().success());
}

#[cfg(target_os = "macos")]
#[test]
fn finder_hidden_items_are_skipped_and_refused() {
    let h = Home::new();
    h.put("a/x.bin", A);
    let hidden_file = h.put("b/x.bin", A);
    let hidden_dir = h.home.join("c");
    h.put("c/x.bin", A);
    run("chflags", &["hidden", hidden_file.to_str().unwrap()]);
    run("chflags", &["hidden", hidden_dir.to_str().unwrap()]);
    assert!(h.search().view(100).groups.is_empty());
    // Hidden after the search: refused.
    let d = h.put("d/x.bin", A);
    let mut search = h.search();
    let id_d = id_of(&search.view(100), "d/x.bin");
    run("chflags", &["hidden", h.home.join("d").to_str().unwrap()]);
    let report = duplicates::trash(&mut search, &[id_d], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0, "{report:?}");
    assert!(d.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn files_with_a_resource_fork_are_skipped_and_refused() {
    let h = Home::new();
    h.put("a/x.bin", A);
    let forked = h.put("b/x.bin", A);
    run("xattr", &["-w", "com.apple.ResourceFork", "other bytes", forked.to_str().unwrap()]);
    assert!(h.search().view(100).groups.is_empty());
    // A fork added after the search: refused.
    let c = h.put("c/x.bin", A);
    let mut search = h.search();
    let id_c = id_of(&search.view(100), "c/x.bin");
    run("xattr", &["-w", "com.apple.ResourceFork", "other bytes", c.to_str().unwrap()]);
    let report = duplicates::trash(&mut search, &[id_c], Some(&h.guards), &Recorder::new());
    assert_eq!(report.moved_files, 0, "{report:?}");
    assert!(c.exists());
}
