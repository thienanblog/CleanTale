//! End-to-end safety tests for scan and clean. Everything runs inside temp folders; nothing touches
//! the real Trash or the real ~/Library.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use cleantale_core::catalog::{Catalog, Platform, RootKind, Tier};
use cleantale_core::clean::{self, Mode, Remover};
use cleantale_core::remover::SystemRemover;
use cleantale_core::roots::Roots;
use cleantale_core::breakdown;
use cleantale_core::scan::{self, Cancelled, Group, Options, Progress, RunningApps, ScanMode, ScanReport, Scope};
use cleantale_core::session::ScanSession;
use cleantale_core::summary::{self, ScanSummary};

const CATALOG: &str = r#"
[[rules]]
id = "t.caches"
platform = "macos"
root = "user-caches"
grouping = "per-child"
min_age_hours = 24
tier = "safe"
review_above_bytes = 1000000
quick = true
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

// ---- Scan scopes, progress, cancel, saved summary and breakdown ----

impl Fixture {
    fn scan_scope(&self, scope: &Scope, options: &Options) -> Result<ScanReport, Cancelled> {
        let rules = scope.rules(&self.catalog, P).unwrap();
        scan::scan_rules(&rules, &self.roots, &none(), SystemTime::now(), options)
    }

    fn breakdown(&self, report: &ScanReport, id: &str, limit: usize) -> Result<breakdown::Breakdown, String> {
        breakdown::group_breakdown(&breakdown::Request {
            catalog: &self.catalog,
            platform: P,
            roots: &self.roots,
            last_scan: report,
            group_id: id,
            limit,
            now: SystemTime::now(),
        })
    }

    /// Two cache groups and old logs, all old enough to clean.
    fn populate(&self) {
        write(&self.caches.join("com.example.one/a.bin"), 5000);
        write(&self.caches.join("com.example.two/b.bin"), 3000);
        write(&self.logs.join("old.log"), 2000);
        age_tree(&self.caches, 48);
        age_tree(&self.logs, 48);
    }
}

fn custom(ids: &[&str]) -> Scope {
    Scope { mode: ScanMode::Custom, rule_ids: ids.iter().map(|s| s.to_string()).collect() }
}

#[test]
fn scopes_pick_rules_by_id_only() {
    let f = Fixture::new();
    let ids = |scope: &Scope| scope.rules(&f.catalog, P).map(|r| r.iter().map(|r| r.id.clone()).collect::<Vec<_>>());
    assert_eq!(ids(&Scope::full()).unwrap(), vec!["t.caches", "t.logs"]);
    assert_eq!(ids(&Scope { mode: ScanMode::Quick, rule_ids: vec!["t.logs".into()] }).unwrap(), vec!["t.caches"], "quick ignores ids");
    assert_eq!(ids(&custom(&["t.logs"])).unwrap(), vec!["t.logs"]);
    assert!(ids(&custom(&[])).is_err(), "custom needs a pick");
    assert!(ids(&custom(&["t.logs", "../etc"])).is_err(), "unknown id");
    assert!(ids(&custom(&[f.caches.to_str().unwrap()])).is_err(), "a path is not an id");
    let windows = Catalog::parse(&CATALOG.replace("id = \"t.logs\"\nplatform = \"macos\"", "id = \"t.logs\"\nplatform = \"windows\"")).unwrap();
    assert!(Scope { mode: ScanMode::Custom, rule_ids: vec!["t.logs".into()] }.rules(&windows, P).is_err(), "other platform");

    f.populate();
    let quick = f.scan_scope(&Scope { mode: ScanMode::Quick, rule_ids: vec![] }, &Options::default()).unwrap();
    assert!(quick.groups.iter().all(|g| g.rule_id == "t.caches") && quick.groups.len() == 2);
    let logs = f.scan_scope(&custom(&["t.logs"]), &Options::default()).unwrap();
    assert_eq!(logs.groups.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), vec!["t.logs"]);

    // A quick scan's report cannot clean a location it did not cover.
    let rec = Recorder::default();
    let out = f.clean(&quick, &["t.logs"], &rec, &none());
    assert_eq!(out.rejected.len(), 1);
    assert!(f.logs.join("old.log").exists());
}

#[test]
fn locations_report_availability() {
    let f = Fixture::new();
    let mut roots = Roots::default();
    assert!(roots.insert(RootKind::UserCaches, &f.caches));
    let locations = scan::locations(&f.catalog, P, &roots);
    let state: Vec<(&str, bool, bool)> = locations.iter().map(|l| (l.id.as_str(), l.quick, l.available)).collect();
    assert_eq!(state, vec![("t.caches", true, true), ("t.logs", false, false)]);
    let json = serde_json::to_string(&locations).unwrap();
    assert!(!json.contains(f.base.to_str().unwrap()), "locations carry no paths");
}

#[test]
fn progress_counts_every_group_and_ends_at_the_total() {
    let f = Fixture::new();
    f.populate();
    write(&f.caches.join("empty-ish/fresh.bin"), 10); // measured but not cleanable
    let seen = Mutex::new(Vec::<Progress>::new());
    let progress = |p: &Progress| seen.lock().unwrap().push(p.clone());
    let report = f.scan_scope(&Scope::full(), &Options { cancel: None, progress: Some(&progress) }).unwrap();
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 4);
    assert!(seen.iter().all(|p| p.total == 4));
    assert_eq!(seen.iter().map(|p| p.done).max(), Some(4));
    assert_eq!(seen.iter().map(|p| p.bytes_found).max(), Some(report.total_bytes));
    assert_eq!(report.groups.len(), 3);
}

#[test]
fn a_cancelled_scan_returns_no_report() {
    let f = Fixture::new();
    f.populate();
    let cancel = std::sync::atomic::AtomicBool::new(true);
    assert_eq!(f.scan_scope(&Scope::full(), &Options { cancel: Some(&cancel), progress: None }).unwrap_err(), Cancelled);

    // Cancelled from inside the scan, after the first group was measured.
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let progress = |_: &Progress| cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(f.scan_scope(&Scope::full(), &Options { cancel: Some(&cancel), progress: Some(&progress) }).unwrap_err(), Cancelled);
}

#[test]
fn a_cancelled_scan_in_a_session_leaves_nothing_to_clean() {
    let f = Fixture::new();
    f.populate();
    let session = ScanSession::default();
    let first = session.begin().unwrap();
    let flag = first.cancel_flag();
    let done = f.scan_scope(&Scope::full(), &Options { cancel: Some(&flag), progress: None });
    session.finish(first, done).unwrap();

    // A second scan is cancelled; the first report must not survive it.
    let second = session.begin().unwrap();
    let flag = second.cancel_flag();
    session.cancel();
    let result = f.scan_scope(&Scope::full(), &Options { cancel: Some(&flag), progress: None });
    assert!(session.finish(second, result).is_err());
    let report = session.take_for_clean(None).unwrap_or_default();
    let rec = Recorder::default();
    let out = f.clean(&report, &["t.caches:com.example.one", "t.logs"], &rec, &none());
    assert_eq!(out.rejected.len(), 2, "{out:?}");
    assert!(rec.removed.lock().unwrap().is_empty());
    assert!(f.caches.join("com.example.one/a.bin").exists());
}

#[test]
fn a_saved_summary_cannot_feed_clean() {
    let f = Fixture::new();
    f.populate();
    let report = f.scan(&none());
    let file = f.base.join("data/last-scan.json");
    summary::save(&file, &ScanSummary::from_report(&report, ScanMode::Full, vec!["t.caches".into(), "t.logs".into()], 1)).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains(f.base.to_str().unwrap()), "the summary holds no paths");
    let saved = summary::load(&file).unwrap();
    assert_eq!(saved.group_count, 3);
    let ids: Vec<&str> = saved.groups.iter().map(|g| g.id.as_str()).collect();

    // After a relaunch there is no in-memory scan: every saved id is refused.
    let rec = Recorder::default();
    let out = f.clean(&ScanReport::default(), &ids, &rec, &none());
    assert_eq!(out.rejected.len(), 3, "{out:?}");
    assert!(out.rejected.iter().all(|r| r.reason == "not in the last scan"));

    // Even a report rebuilt by hand from the saved data has no folder identities and is refused.
    let rebuilt = ScanReport {
        groups: saved
            .groups
            .iter()
            .map(|g| Group {
                id: g.id.clone(),
                rule_id: g.rule_id.clone(),
                child: g.child.clone(),
                path: match &g.child {
                    Some(c) => f.caches.join(c),
                    None => f.logs.clone(),
                },
                tier: g.tier,
                preselected: true,
                owner_running: false,
                bytes: g.bytes,
                files: g.files,
                items: 1,
                kept_recent: 0,
                skipped_links: 0,
                errors: 0,
                newest_modified: g.newest_modified,
                dir_identity: None,
            })
            .collect(),
        ..ScanReport::default()
    };
    let out = f.clean(&rebuilt, &ids, &rec, &none());
    assert_eq!(out.rejected.len(), 3, "{out:?}");
    assert!(out.rejected.iter().all(|r| r.reason == "scan has no folder identity"), "{out:?}");
    assert!(rec.removed.lock().unwrap().is_empty());
    assert!(f.caches.join("com.example.one/a.bin").exists() && f.logs.join("old.log").exists());
}

#[test]
fn a_stale_report_is_refused_after_its_folder_was_replaced() {
    let f = Fixture::new();
    f.populate();
    let stale = f.scan(&none());
    // Between the scan and the clean, the folder is deleted and a new one with the same name appears.
    std::fs::remove_dir_all(f.caches.join("com.example.one")).unwrap();
    write(&f.caches.join("com.example.one/new.bin"), 100);
    age_tree(&f.caches.join("com.example.one"), 48);
    let rec = Recorder::default();
    let out = f.clean(&stale, &["t.caches:com.example.one"], &rec, &none());
    assert_eq!(out.rejected.len(), 1);
    assert!(f.caches.join("com.example.one/new.bin").exists());
}

#[test]
fn breakdown_lists_top_entries_without_following_links() {
    let f = Fixture::new();
    let app = f.caches.join("com.example.app");
    write(&app.join("big/a.bin"), 40_000);
    write(&app.join("big/fresh.bin"), 10);
    write(&app.join("mid.bin"), 20_000);
    write(&app.join("small/b.bin"), 5_000);
    write(&app.join("tiny.bin"), 1_000);
    write(&f.outside.join("secret.bin"), 90_000);
    age_tree(&app, 48);
    std::fs::write(app.join("big/fresh.bin"), b"now").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&f.outside, app.join("link")).unwrap();

    let report = f.scan(&none());
    let id = "t.caches:com.example.app";
    let out = f.breakdown(&report, id, 2).unwrap();
    let names: Vec<&str> = out.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["big", "mid.bin"]);
    assert!(out.entries[0].is_dir && out.entries[0].kept_recent == 1 && out.entries[0].files == 1);
    assert!(out.entries[0].newest_modified.is_some());
    assert_eq!(out.rest.count, 2);
    let group = report.group(id).unwrap();
    assert_eq!(out.entries.iter().map(|e| e.bytes).sum::<u64>() + out.rest.bytes, group.bytes, "adds up to the group");
    #[cfg(unix)]
    assert_eq!(out.skipped, 1, "the symlink is counted, not followed");
    let json = serde_json::to_string(&out).unwrap();
    assert!(!json.contains(f.base.to_str().unwrap()), "names only, no paths");

    // Unknown ids, ids outside the scan, and a replaced folder are refused.
    assert!(f.breakdown(&report, "t.caches:../Documents", 10).is_err());
    assert!(f.breakdown(&ScanReport::default(), id, 10).is_err());
    std::fs::remove_dir_all(&app).unwrap();
    std::fs::create_dir(&app).unwrap();
    assert!(f.breakdown(&report, id, 10).is_err());
}

#[test]
fn breakdown_is_read_only() {
    let f = Fixture::new();
    f.populate();
    let report = f.scan(&none());
    let before = f.scan(&none()).total_bytes;
    for g in &report.groups {
        f.breakdown(&report, &g.id, 0).unwrap();
    }
    assert_eq!(f.scan(&none()).total_bytes, before);
    assert!(f.caches.join("com.example.one/a.bin").exists());
}

#[test]
fn a_selection_from_an_older_scan_cannot_clean_a_replaced_folder() {
    let f = Fixture::new();
    f.populate();
    let session = ScanSession::default();
    let run = |session: &ScanSession| {
        let ticket = session.begin().unwrap();
        let flag = ticket.cancel_flag();
        let result = f.scan_scope(&Scope::full(), &Options { cancel: Some(&flag), progress: None });
        session.finish(ticket, result).unwrap()
    };
    let a = run(&session);
    // The folder is replaced, then a second scan finishes before the first selection arrives.
    std::fs::remove_dir_all(f.caches.join("com.example.one")).unwrap();
    write(&f.caches.join("com.example.one/replacement.bin"), 100);
    age_tree(&f.caches.join("com.example.one"), 48);
    let b = run(&session);
    assert!(b.group("t.caches:com.example.one").is_some());
    assert!(session.take_for_clean(Some(a.scan_id)).is_err(), "selection from scan A refused");
    assert!(f.caches.join("com.example.one/replacement.bin").exists());
    // The newer scan is still there for a selection made on it.
    let current = session.take_for_clean(Some(b.scan_id)).unwrap();
    assert_eq!(current.scan_id, b.scan_id);
}
