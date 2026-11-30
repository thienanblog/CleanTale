//! Size and free space of a volume, for the sidebar meter. Read-only.

use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskSpace {
    pub total_bytes: u64,
    /// Space available to the user now. On macOS this leaves out purgeable space, so it can be
    /// lower than the "available" figure Finder shows.
    pub available_bytes: u64,
}

/// The volume that holds `path`.
#[cfg(target_os = "macos")]
pub fn space(path: &Path) -> std::io::Result<DiskSpace> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: `c` is a valid NUL-terminated string and `st` is a valid out pointer.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let block = u64::from(st.f_bsize);
    Ok(DiskSpace { total_bytes: st.f_blocks.saturating_mul(block), available_bytes: st.f_bavail.saturating_mul(block) })
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn space(path: &Path) -> std::io::Result<DiskSpace> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: `c` is a valid NUL-terminated string and `st` is a valid out pointer.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let block = st.f_frsize as u64;
    Ok(DiskSpace { total_bytes: (st.f_blocks as u64).saturating_mul(block), available_bytes: (st.f_bavail as u64).saturating_mul(block) })
}

/// Windows support comes with phase 4 (`GetDiskFreeSpaceExW`).
#[cfg(not(unix))]
pub fn space(_path: &Path) -> std::io::Result<DiskSpace> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "disk space is not supported on this platform yet"))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn temp_volume_has_space() {
        let dir = tempfile::tempdir().unwrap();
        let space = super::space(dir.path()).unwrap();
        assert!(space.total_bytes > 0);
        assert!(space.available_bytes <= space.total_bytes);
        assert!(super::space(&dir.path().join("missing")).is_err());
    }
}
