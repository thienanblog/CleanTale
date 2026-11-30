//! Resolves rule roots to real folders.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::catalog::RootKind;

/// The folders rules may look in, keyed by kind. Every path is canonical (no symlinks), so later
/// checks can compare paths textually.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    map: HashMap<RootKind, PathBuf>,
}

impl Roots {
    /// Roots for this machine. Kinds whose folder is missing or unreadable are left out.
    pub fn system() -> Roots {
        let mut roots = Roots::default();
        // Canonicalize the home once; every root below must then already be canonical, so a
        // symlinked ~/Library (or Caches, Logs) is refused instead of followed.
        if let Some(home) = real_home_dir().and_then(|h| std::fs::canonicalize(h).ok())
            && cfg!(target_os = "macos")
        {
            roots.insert(RootKind::UserCaches, home.join("Library/Caches"));
            roots.insert(RootKind::UserLogs, home.join("Library/Logs"));
        }
        roots
    }

    /// Adds a root. The path must be absolute, a real directory, and already canonical: if any
    /// component (including an ancestor such as ~/Library) is a symlink, it is refused rather
    /// than followed. Returns false and adds nothing in that case.
    pub fn insert(&mut self, kind: RootKind, path: impl AsRef<Path>) -> bool {
        let path = path.as_ref();
        if !path.is_absolute() {
            return false;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
        if !meta.is_dir() {
            return false;
        }
        match std::fs::canonicalize(path) {
            Ok(canonical) if canonical == path => {
                self.map.insert(kind, canonical);
                true
            }
            _ => false,
        }
    }

    pub fn get(&self, kind: RootKind) -> Option<&Path> {
        self.map.get(&kind).map(PathBuf::as_path)
    }
}

/// The user's real home folder.
///
/// Not `$HOME` or `dirs::home_dir()`: in a Mac App Store (sandboxed) build those point into the
/// app's own container (`~/Library/Containers/<bundle id>/Data`), so every scan would find almost
/// nothing. The password database still returns the real home, which the user grants access to.
#[cfg(unix)]
pub fn real_home_dir() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;

    let mut buf = vec![0u8; 4096];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    loop {
        // SAFETY: all pointers are valid for the call; `buf` outlives every use of `pwd`.
        let rc = unsafe {
            libc::getpwuid_r(libc::getuid(), &mut pwd, buf.as_mut_ptr().cast(), buf.len(), &mut result)
        };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() || pwd.pw_dir.is_null() {
            return None;
        }
        // SAFETY: getpwuid_r succeeded, so pw_dir points to a NUL-terminated string inside `buf`.
        let dir = unsafe { CStr::from_ptr(pwd.pw_dir) };
        let path = PathBuf::from(OsStr::from_bytes(dir.to_bytes()));
        return path.is_absolute().then_some(path);
    }
}

#[cfg(not(unix))]
pub fn real_home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_canonicalizes_and_rejects_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let real = base.join("real");
        std::fs::create_dir(&real).unwrap();
        let mut roots = Roots::default();
        assert!(roots.insert(RootKind::UserCaches, &real));
        assert_eq!(roots.get(RootKind::UserCaches).unwrap(), real);
        assert!(!roots.insert(RootKind::UserLogs, base.join("real/../real")), "non-canonical");

        #[cfg(unix)]
        {
            let link = base.join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(!roots.insert(RootKind::UserLogs, &link));
            // A real folder reached through a symlinked ancestor (like a symlinked ~/Library).
            std::fs::create_dir(real.join("Logs")).unwrap();
            assert!(!roots.insert(RootKind::UserLogs, link.join("Logs")));
            assert!(roots.get(RootKind::UserLogs).is_none());
        }
        assert!(!roots.insert(RootKind::UserLogs, dir.path().join("missing")));
    }

    #[cfg(unix)]
    #[test]
    fn real_home_is_absolute() {
        assert!(real_home_dir().unwrap().is_absolute());
    }
}
