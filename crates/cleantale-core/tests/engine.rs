//! End-to-end safety tests for scan and clean. Everything runs inside temp folders; nothing touches
//! the real Trash or the real ~/Library.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use cleantale_core::catalog::{Catalog, Platform, RootKind, Tier};
use cleantale_core::clean::{self, Mode, Remover};
use cleantale_core::remover::SystemRemover;
use cleantale_core::roots::Roots;
use cleantale_core::scan::{self, RunningApps, ScanReport};

const CATALOG: &str = r#"
[[rules]]
id = "t.caches"
platform = "macos"
root = "user-caches"
grouping = "per-child"
min_age_hours = 24
tier = "safe"
review_above_bytes = 1000000
title = { en = "c", vi = "c" }
why = { en = "c", vi = "c" }
deny = ["com.apple.*", "*secret*"]

[[rules]]
id = "t.logs"
platform = "macos"
root = "user-logs"
grouping = "whole"
min_age_hours = 24
tier = "safe"
title = { en = "l", vi = "l" }
why = { en = "l", vi = "l" }
"#;

const P: Platform = Platform::Macos;

struct Fixture {
    _dir: tempfile::TempDir,
    base: PathBuf,
    caches: PathBuf,
    logs: PathBuf,
    outside: PathBuf,
    catalog: Catalog,
    roots: Roots,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let caches = base.join("Caches");
        let logs = base.join("Logs");
        let outside = base.join("Documents");
        for d in [&caches, &logs, &outside] {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut roots = Roots::default();
        assert!(roots.insert(RootKind::UserCaches, &caches));
        assert!(roots.insert(RootKind::UserLogs, &logs));
        Fixture { _dir: dir, base, caches, logs, outside, catalog: Catalog::parse(CATALOG).unwrap(), roots }
    }

    fn scan(&self, running: &RunningApps) -> ScanReport {
        scan::scan(&self.catalog, P, &self.roots, running, SystemTime::now())
    }

    fn clean(&self, report: &ScanReport, ids: &[&str], remover: &dyn Remover, running: &RunningApps) -> clean::CleanReport {
        let running = running.clone();
        self.clean_with(report, ids, remover, &move || running.clone())
    }

    fn clean_with(&self, report: &ScanReport, ids: &[&str], remover: &dyn Remover, running: &dyn Fn() -> RunningApps) -> clean::CleanReport {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        clean::clean(&clean::Request {
            catalog: &self.catalog,
            platform: P,
            roots: &self.roots,
            last_scan: report,
            group_ids: &ids,
            mode: Mode::Delete,
            remover,
            running,
            now: SystemTime::now(),
        })
    }
}

/// Deletes for real (inside the temp folder) and records what it was asked to remove.
#[derive(Default)]
struct Recorder {
    removed: Mutex<Vec<PathBuf>>,
}

impl Remover for Recorder {
    fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String> {
        self.removed.lock().unwrap().push(path.to_path_buf());
        SystemRemover::new().remove(path, is_dir, mode)
    }
}

fn write(path: &Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![7u8; bytes]).unwrap();
}

fn age(path: &Path, hours: u64) {
    let t = SystemTime::now() - Duration::from_secs(hours * 3600);
    std::fs::set_times_nofollow(path, std::fs::FileTimes::new().set_accessed(t).set_modified(t)).unwrap();
}

/// Ages files first, then folders bottom-up (adding entries refreshes a folder's mtime).
fn age_tree(root: &Path, hours: u64) {
    let mut dirs = vec![root.to_path_buf()];
    let mut all_dirs = Vec::new();
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                dirs.push(p);
            } else if m.is_file() {
                age(&p, hours);
            }
        }
        all_dirs.push(d);
    }
    for d in all_dirs.iter().rev() {
        age(d, hours);
    }
}

fn none() -> RunningApps {
    RunningApps::new()
}

#[test]
fn old_files_are_removed_and_recent_ones_kept() {
    let f = Fixture::new();
    let app = f.caches.join("com.example.app");
    write(&app.join("old/a.bin"), 100);
    write(&app.join("old/deep/b.bin"), 100);
    write(&app.join("mixed/c.bin"), 100);
    write(&app.join("mixed/fresh.bin"), 100);
    write(&app.join("top.bin"), 100);
    age_tree(&app, 48);
    std::fs::write(app.join("mixed/fresh.bin"), b"new").unwrap();

    let report = f.scan(&none());
    let group = report.group("t.caches:com.example.app").expect("group found");
    assert_eq!(group.files, 4);
    assert_eq!(group.kept_recent, 1);
    assert!(group.preselected);

    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:com.example.app"], &rec, &none());
    assert!(out.rejected.is_empty() && out.failures.is_empty(), "{out:?}");
    assert_eq!(out.removed_files, 4);
    // The fully old folder goes as one item; the mixed folder is entered.
    let removed = rec.removed.lock().unwrap().clone();
    assert!(removed.contains(&app.join("old")));
    assert!(removed.contains(&app.join("mixed/c.bin")));
    assert!(!removed.contains(&app.join("mixed")));
    assert!(app.is_dir(), "the group folder itself stays");
    assert!(app.join("mixed/fresh.bin").exists());
    assert!(!app.join("old").exists());
    assert!(!app.join("top.bin").exists());
}

#[cfg(unix)]
#[test]
fn symlinks_are_never_followed_or_removed() {
    let f = Fixture::new();
    let precious = f.outside.join("precious.txt");
    write(&precious, 10);
    age(&precious, 100);
    let app = f.caches.join("com.example.app");
    write(&app.join("old.bin"), 10);
    std::os::unix::fs::symlink(&f.outside, app.join("docs-link")).unwrap();
    std::os::unix::fs::symlink(&precious, app.join("file-link")).unwrap();
    age_tree(&app, 48);
    age(&app.join("docs-link"), 48);

    let report = f.scan(&none());
    let group = report.group("t.caches:com.example.app").unwrap();
    assert_eq!(group.skipped_links, 2);
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:com.example.app"], &rec, &none());
    assert_eq!(out.removed_files, 1);
    assert!(precious.exists());
    assert!(app.join("docs-link").symlink_metadata().is_ok(), "links stay");
    assert_eq!(rec.removed.lock().unwrap().clone(), vec![app.join("old.bin")]);
}

#[cfg(unix)]
#[test]
fn a_group_folder_that_is_a_symlink_is_never_cleaned() {
    let f = Fixture::new();
    write(&f.outside.join("precious.txt"), 10);
    age_tree(&f.outside, 48);
    std::os::unix::fs::symlink(&f.outside, f.caches.join("evil")).unwrap();
    let report = f.scan(&none());
    assert!(report.group("t.caches:evil").is_none(), "symlinked folders are not groups");

    // Swap a real, scanned group for a symlink between scan and clean.
    let app = f.caches.join("com.example.app");
    write(&app.join("old.bin"), 10);
    age_tree(&app, 48);
    let report = f.scan(&none());
    assert!(report.group("t.caches:com.example.app").is_some());
    std::fs::remove_dir_all(&app).unwrap();
    std::os::unix::fs::symlink(&f.outside, &app).unwrap();
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:com.example.app"], &rec, &none());
    assert_eq!(out.rejected.len(), 1);
    assert!(rec.removed.lock().unwrap().is_empty());
    assert!(f.outside.join("precious.txt").exists());
}

#[cfg(unix)]
#[test]
fn a_root_swapped_for_a_symlink_after_scan_is_refused() {
    let f = Fixture::new();
    let app = f.caches.join("com.example.app");
    write(&app.join("old.bin"), 10);
    age_tree(&app, 48);
    let report = f.scan(&none());
    // Build a decoy with the same group name elsewhere and point the root at it.
    let decoy = f.base.join("decoy");
    write(&decoy.join("com.example.app/precious.txt"), 10);
    age_tree(&decoy, 48);
    std::fs::rename(&f.caches, f.base.join("moved")).unwrap();
    std::os::unix::fs::symlink(&decoy, &f.caches).unwrap();
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:com.example.app"], &rec, &none());
    assert_eq!(out.removed_items, 0, "{out:?}");
    assert!(decoy.join("com.example.app/precious.txt").exists());
}

#[test]
fn denied_folders_are_not_scanned_and_forged_requests_are_rejected() {
    let f = Fixture::new();
    for name in ["com.apple.Safari", "docker-secrets-engine"] {
        write(&f.caches.join(name).join("old.bin"), 10);
    }
    age_tree(&f.caches, 48);
    let report = f.scan(&none());
    assert!(report.groups.is_empty(), "{:?}", report.groups);

    // Forge a scan entry for a denied folder.
    let mut forged = f.scan(&none());
    let mut template = {
        write(&f.caches.join("ok/old.bin"), 10);
        age_tree(&f.caches.join("ok"), 48);
        f.scan(&none()).group("t.caches:ok").unwrap().clone()
    };
    template.id = "t.caches:com.apple.Safari".into();
    template.child = Some("com.apple.Safari".into());
    template.path = f.caches.join("com.apple.Safari");
    forged.groups.push(template);
    let rec = Recorder::default();
    let out = f.clean(&forged, &["t.caches:com.apple.Safari"], &rec, &none());
    assert_eq!(out.rejected.len(), 1);
    assert!(f.caches.join("com.apple.Safari/old.bin").exists());
}

#[test]
fn unknown_and_tampered_groups_are_rejected() {
    let f = Fixture::new();
    write(&f.caches.join("app/old.bin"), 10);
    write(&f.outside.join("precious.txt"), 10);
    age_tree(&f.base, 48);
    let report = f.scan(&none());
    let good = report.group("t.caches:app").unwrap().clone();

    let mut tampered = report.clone();
    // Path pointing elsewhere.
    let mut g = good.clone();
    g.id = "t.caches:app2".into();
    g.child = Some("app2".into());
    g.path = f.outside.clone();
    tampered.groups.push(g);
    // Folder name escaping the root.
    let mut g = good.clone();
    g.id = "t.caches:../Documents".into();
    g.child = Some("../Documents".into());
    g.path = f.caches.join("../Documents");
    tampered.groups.push(g);
    // Rule id swapped to a whole-root rule.
    let mut g = good.clone();
    g.id = "t.logs:app".into();
    g.rule_id = "t.logs".into();
    tampered.groups.push(g);

    let rec = Recorder::default();
    let out = f.clean(&tampered, &["nope", "t.caches:app2", "t.caches:../Documents", "t.logs:app"], &rec, &none());
    assert_eq!(out.rejected.len(), 4, "{:?}", out.rejected);
    assert!(rec.removed.lock().unwrap().is_empty());
    assert!(f.outside.join("precious.txt").exists());
}

#[test]
fn caches_of_running_apps_are_skipped() {
    let f = Fixture::new();
    write(&f.caches.join("com.Example.Running/old.bin"), 10);
    age_tree(&f.caches, 48);
    let running: RunningApps = ["com.example.running".to_string()].into();
    let report = f.scan(&running);
    let group = report.group("t.caches:com.Example.Running").unwrap();
    assert!(group.owner_running && !group.preselected);
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:com.Example.Running"], &rec, &running);
    assert_eq!(out.rejected.len(), 1);
    assert!(f.caches.join("com.Example.Running/old.bin").exists());
}

#[test]
fn files_changed_after_the_scan_are_kept() {
    let f = Fixture::new();
    let app = f.caches.join("app");
    write(&app.join("dir/a.bin"), 10);
    write(&app.join("dir/b.bin"), 10);
    age_tree(&app, 48);
    let report = f.scan(&none());
    std::fs::write(app.join("dir/b.bin"), b"touched").unwrap();
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:app"], &rec, &none());
    assert_eq!(out.removed_files, 1);
    assert!(app.join("dir/b.bin").exists());
    assert!(!app.join("dir/a.bin").exists());
}

#[test]
fn large_groups_need_review_and_loose_root_files_are_ignored() {
    let f = Fixture::new();
    write(&f.caches.join("big/blob.bin"), 2_000_000);
    write(&f.caches.join("loose.sqlite"), 10);
    age_tree(&f.caches, 48);
    let report = f.scan(&none());
    let big = report.group("t.caches:big").unwrap();
    assert_eq!(big.tier, Tier::Review);
    assert!(!big.preselected);
    assert_eq!(report.groups.len(), 1);
}

#[test]
fn whole_root_rule_cleans_inside_the_root_only() {
    let f = Fixture::new();
    write(&f.logs.join("DiagnosticReports/crash.ips"), 10);
    write(&f.logs.join("app.log"), 10);
    age_tree(&f.logs, 48);
    let report = f.scan(&none());
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.logs"], &rec, &none());
    assert_eq!(out.removed_files, 2, "{out:?}");
    assert!(f.logs.is_dir(), "the root itself stays");
}

#[test]
fn duplicate_ids_are_cleaned_once() {
    let f = Fixture::new();
    write(&f.caches.join("app/old.bin"), 10);
    age_tree(&f.caches, 48);
    let report = f.scan(&none());
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:app", "t.caches:app"], &rec, &none());
    assert_eq!(out.removed_items, 1);
    assert!(out.failures.is_empty());
}

#[test]
fn caches_named_after_a_running_app_vendor_or_name_are_skipped() {
    let f = Fixture::new();
    for name in ["Google", "Microsoft Edge", "Homebrew"] {
        write(&f.caches.join(name).join("old.bin"), 10);
    }
    age_tree(&f.caches, 48);
    let mut running = RunningApps::new();
    scan::add_running_app(&mut running, Some("com.google.Chrome"), Some("Google Chrome"));
    scan::add_running_app(&mut running, Some("com.microsoft.edgemac"), Some("Microsoft Edge"));
    let report = f.scan(&running);
    assert!(report.group("t.caches:Google").unwrap().owner_running);
    assert!(report.group("t.caches:Microsoft Edge").unwrap().owner_running);
    assert!(!report.group("t.caches:Homebrew").unwrap().owner_running);
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:Google", "t.caches:Microsoft Edge", "t.caches:Homebrew"], &rec, &running);
    assert_eq!(out.rejected.len(), 2);
    assert_eq!(out.cleaned_groups, vec!["t.caches:Homebrew".to_string()]);
    assert!(f.caches.join("Google/old.bin").exists());
}

#[test]
fn a_replaced_group_folder_is_refused() {
    let f = Fixture::new();
    let app = f.caches.join("app");
    write(&app.join("old.bin"), 10);
    age_tree(&app, 48);
    let report = f.scan(&none());
    std::fs::remove_dir_all(&app).unwrap();
    write(&app.join("other.bin"), 10);
    age_tree(&app, 48);
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:app"], &rec, &none());
    assert_eq!(out.rejected.len(), 1, "{out:?}");
    assert!(app.join("other.bin").exists());
}

#[test]
fn a_group_that_grew_after_review_is_refused() {
    let f = Fixture::new();
    let app = f.caches.join("app");
    write(&app.join("old.bin"), 10);
    age_tree(&app, 48);
    let report = f.scan(&none());
    write(&app.join("big/moved-in.bin"), 20 * 1024 * 1024);
    age_tree(&app.join("big"), 48);
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:app"], &rec, &none());
    assert_eq!(out.rejected.len(), 1, "{out:?}");
    assert!(app.join("big/moved-in.bin").exists());
    assert!(app.join("old.bin").exists());
}

#[test]
fn running_apps_are_checked_again_for_every_group() {
    let f = Fixture::new();
    for name in ["a.first", "b.second"] {
        write(&f.caches.join(name).join("old.bin"), 10);
    }
    age_tree(&f.caches, 48);
    let report = f.scan(&none());
    // The second app starts while the first group is being cleaned.
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let running = || {
        let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n == 0 { RunningApps::new() } else { ["b.second".to_string()].into() }
    };
    let rec = Recorder::default();
    let out = f.clean_with(&report, &["t.caches:a.first", "t.caches:b.second"], &rec, &running);
    assert_eq!(out.cleaned_groups, vec!["t.caches:a.first".to_string()]);
    assert_eq!(out.rejected.len(), 1);
    assert!(f.caches.join("b.second/old.bin").exists());
}
