//! History of cleaning runs, stored as JSON lines in the app's own data folder.

use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::clean::{CleanReport, Mode};
use crate::Error;

const MAX_ENTRIES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    /// Seconds since the Unix epoch.
    pub at: u64,
    pub mode: Mode,
    pub freed_bytes: u64,
    pub removed_items: u64,
    pub removed_files: u64,
    pub failed_items: u64,
    pub groups: Vec<String>,
}

impl HistoryEntry {
    pub fn from_report(report: &CleanReport, at: u64) -> HistoryEntry {
        HistoryEntry {
            at,
            mode: report.mode,
            freed_bytes: report.freed_bytes,
            removed_items: report.removed_items,
            removed_files: report.removed_files,
            failed_items: report.failures.len() as u64,
            groups: report.cleaned_groups.clone(),
        }
    }
}

pub fn append(file: &Path, entry: &HistoryEntry) -> Result<(), Error> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut line = serde_json::to_string(entry).map_err(|e| Error::History(e.to_string()))?;
    line.push('\n');
    std::fs::OpenOptions::new().create(true).append(true).open(file)?.write_all(line.as_bytes())?;
    Ok(())
}

/// Newest first, at most the last 200 runs. Unreadable lines are skipped.
pub fn read(file: &Path) -> Result<Vec<HistoryEntry>, Error> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut entries: Vec<HistoryEntry> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    entries.reverse();
    entries.truncate(MAX_ENTRIES);
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_and_read_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/history.jsonl");
        let mut entry = HistoryEntry { at: 1, mode: Mode::Trash, freed_bytes: 10, removed_items: 1, removed_files: 1, failed_items: 0, groups: vec!["a".into()] };
        append(&file, &entry).unwrap();
        entry.at = 2;
        append(&file, &entry).unwrap();
        std::fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"not json\n").unwrap();
        let read = read(&file).unwrap();
        assert_eq!(read.iter().map(|e| e.at).collect::<Vec<_>>(), vec![2, 1]);
    }

    #[test]
    fn missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read(&dir.path().join("none.jsonl")).unwrap().is_empty());
    }
}
