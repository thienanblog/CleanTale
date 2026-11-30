//! A display-only summary of the last completed scan, saved in the app's data folder so the UI can
//! show it at launch.
//!
//! It is a separate type from [`ScanReport`] on purpose: it holds no paths and no folder
//! identities, and nothing converts it back into a report. `clean` only takes the in-memory
//! report of a fresh scan (see [`crate::session`]), so group ids read from this file are refused
//! until a new scan finds those groups again.

use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::catalog::Tier;
use crate::scan::{ScanMode, ScanReport};
use crate::Error;

/// Bumped when the format changes; other versions read as "no saved scan".
pub const VERSION: u32 = 1;

/// Keeps the file small on machines with very many cache folders. Totals still cover every group.
const MAX_GROUPS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSummary {
    pub version: u32,
    /// Seconds since the Unix epoch when the scan finished.
    pub at: u64,
    pub mode: ScanMode,
    /// The rules the scan covered.
    pub rule_ids: Vec<String>,
    pub total_bytes: u64,
    pub group_count: u64,
    pub duration_ms: u64,
    pub unavailable_rules: Vec<String>,
    /// Largest first, at most 1000.
    pub groups: Vec<SummaryGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryGroup {
    pub id: String,
    pub rule_id: String,
    pub child: Option<String>,
    pub tier: Tier,
    pub bytes: u64,
    pub files: u64,
    pub newest_modified: Option<u64>,
}

impl ScanSummary {
    pub fn from_report(report: &ScanReport, mode: ScanMode, rule_ids: Vec<String>, at: u64) -> ScanSummary {
        let mut groups: Vec<SummaryGroup> = report
            .groups
            .iter()
            .map(|g| SummaryGroup {
                id: g.id.clone(),
                rule_id: g.rule_id.clone(),
                child: g.child.clone(),
                tier: g.tier,
                bytes: g.bytes,
                files: g.files,
                newest_modified: g.newest_modified,
            })
            .collect();
        groups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
        groups.truncate(MAX_GROUPS);
        ScanSummary {
            version: VERSION,
            at,
            mode,
            rule_ids,
            total_bytes: report.total_bytes,
            group_count: report.groups.len() as u64,
            duration_ms: report.duration_ms,
            unavailable_rules: report.unavailable_rules.clone(),
            groups,
        }
    }
}

/// Writes the summary atomically: a reader sees the old file or the new one, never half of one.
pub fn save(file: &Path, summary: &ScanSummary) -> Result<(), Error> {
    let text = serde_json::to_vec(summary).map_err(|e| Error::Summary(e.to_string()))?;
    write_atomic(file, &text)
}

/// Writes `bytes` to `file` through a fresh temp file and a rename, so a reader never sees half a
/// file.
pub(crate) fn write_atomic(file: &Path, bytes: &[u8]) -> Result<(), Error> {
    let dir = file.parent().ok_or_else(|| Error::Summary("no parent folder".into()))?;
    std::fs::create_dir_all(dir)?;
    // A fresh name opened with create_new (O_EXCL): never follows a symlink planted at that name
    // and never shares a temp file with another writer.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = file.with_extension(format!("json.{}.{n}.tmp", std::process::id()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut out| out.write_all(bytes).and_then(|()| out.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(written?)
}

/// The saved summary, or None when there is none or it cannot be read (corrupt or another
/// version). Never an error: the UI then simply shows no previous scan.
pub fn load(file: &Path) -> Option<ScanSummary> {
    let text = std::fs::read(file).ok()?;
    serde_json::from_slice::<ScanSummary>(&text).ok().filter(|s| s.version == VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_corrupt_or_other_version_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("last-scan.json");
        assert!(load(&file).is_none());
        std::fs::write(&file, b"{not json").unwrap();
        assert!(load(&file).is_none());
        let mut summary = ScanSummary::from_report(&ScanReport::default(), ScanMode::Full, vec![], 1);
        summary.version = VERSION + 1;
        std::fs::write(&file, serde_json::to_vec(&summary).unwrap()).unwrap();
        assert!(load(&file).is_none());
        summary.version = VERSION;
        save(&file, &summary).unwrap();
        assert_eq!(load(&file), Some(summary));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temp file left");
    }

    #[cfg(unix)]
    #[test]
    fn saving_never_writes_through_a_planted_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim.txt");
        std::fs::write(&victim, b"keep me").unwrap();
        let file = dir.path().join("last-scan.json");
        // Plant links at temp names a writer might use.
        for n in 0..4 {
            let name = file.with_extension(format!("json.{}.{n}.tmp", std::process::id()));
            std::os::unix::fs::symlink(&victim, name).unwrap();
        }
        let summary = ScanSummary::from_report(&ScanReport::default(), ScanMode::Full, vec![], 1);
        for _ in 0..4 {
            let _ = save(&file, &summary);
        }
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    }
}
