//! The scan held in memory between a scan and a clean.
//!
//! `clean` only accepts groups from the report kept here, and that report only ever comes from a
//! scan that finished without being cancelled. Rules:
//! - Starting a scan drops the previous report, so nothing can be cleaned while a scan runs or
//!   after it was cancelled; the user scans again.
//! - Only one scan runs at a time.
//! - A cancel that arrives at any moment before the scan's result is stored wins: the result is
//!   thrown away. The check and the store happen under one lock.
//! - Cleaning takes the report out, so every clean needs a new scan, and it must name the scan
//!   the selection came from: a selection made on an older scan is refused.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::scan::{Cancelled, ScanReport};

#[derive(Default)]
pub struct ScanSession {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    report: Option<ScanReport>,
    running: Option<Running>,
    last_generation: u64,
}

struct Running {
    generation: u64,
    cancel: Arc<AtomicBool>,
}

/// Handed to the scan that [`ScanSession::begin`] started; give it back to
/// [`ScanSession::finish`].
#[derive(Debug)]
pub struct Ticket {
    generation: u64,
    cancel: Arc<AtomicBool>,
}

impl Ticket {
    /// Numbers scans so the UI can tell progress events of an old scan apart.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The flag the scan must watch.
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }
}

/// Another scan is already running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

impl ScanSession {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Nothing panics while the lock is held, so a poisoned lock still holds consistent state.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts a scan: drops the current report and hands out a ticket with a fresh cancel flag.
    pub fn begin(&self) -> Result<Ticket, Busy> {
        let mut inner = self.lock();
        if inner.running.is_some() {
            return Err(Busy);
        }
        inner.report = None;
        inner.last_generation += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        inner.running = Some(Running { generation: inner.last_generation, cancel: Arc::clone(&cancel) });
        Ok(Ticket { generation: inner.last_generation, cancel })
    }

    /// Asks the running scan to stop. Returns false when no scan is running.
    pub fn cancel(&self) -> bool {
        let inner = self.lock();
        match &inner.running {
            Some(running) => {
                running.cancel.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    pub fn is_scanning(&self) -> bool {
        self.lock().running.is_some()
    }

    /// Ends the scan of `ticket`. The report is kept only when the scan finished and was not
    /// cancelled (checked here, under the lock, so a late cancel still wins). Returns what the
    /// caller may show.
    pub fn finish(&self, ticket: Ticket, result: Result<ScanReport, Cancelled>) -> Result<ScanReport, Cancelled> {
        let mut inner = self.lock();
        if inner.running.as_ref().is_some_and(|r| r.generation == ticket.generation) {
            inner.running = None;
        }
        let current = inner.last_generation == ticket.generation;
        match result {
            Ok(mut report) if current && !ticket.cancel.load(Ordering::Relaxed) => {
                report.scan_id = ticket.generation;
                inner.report = Some(report.clone());
                Ok(report)
            }
            _ => Err(Cancelled),
        }
    }

    /// Takes the report for a clean; the next clean needs a new scan. Refused while a scan runs,
    /// when there is no report, and when `scan_id` names another scan than the current one (the
    /// report is then left in place). `None` skips the scan check, for callers that predate it.
    pub fn take_for_clean(&self, scan_id: Option<u64>) -> Result<ScanReport, &'static str> {
        let mut inner = self.lock();
        if inner.running.is_some() {
            return Err("a scan is running");
        }
        let report = inner.report.as_ref().ok_or("no scan")?;
        if scan_id.is_some_and(|id| id != report.scan_id) {
            return Err("the selection is from an older scan");
        }
        inner.report.take().ok_or("no scan")
    }

    /// Reads the current report without taking it (for read-only views such as a breakdown).
    pub fn with_report<R>(&self, f: impl FnOnce(&ScanReport) -> R) -> Option<R> {
        let inner = self.lock();
        inner.report.as_ref().map(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(bytes: u64) -> ScanReport {
        ScanReport { total_bytes: bytes, ..ScanReport::default() }
    }

    #[test]
    fn finished_scan_is_kept_until_a_clean_takes_it() {
        let session = ScanSession::default();
        let ticket = session.begin().unwrap();
        assert!(session.is_scanning());
        assert_eq!(session.finish(ticket, Ok(report(5))).unwrap().total_bytes, 5);
        assert!(!session.is_scanning());
        assert_eq!(session.with_report(|r| r.total_bytes), Some(5));
        assert_eq!(session.with_report(|r| r.total_bytes), Some(5), "reading does not take it");
        assert_eq!(session.take_for_clean(Some(1)).unwrap().total_bytes, 5);
        assert!(session.take_for_clean(None).is_err(), "a second clean needs a new scan");
    }

    #[test]
    fn starting_a_scan_drops_the_previous_report() {
        let session = ScanSession::default();
        let ticket = session.begin().unwrap();
        session.finish(ticket, Ok(report(5))).unwrap();
        let _running = session.begin().unwrap();
        assert!(session.with_report(|_| ()).is_none());
        assert!(session.take_for_clean(None).is_err(), "nothing to clean while a scan runs");
    }

    #[test]
    fn cancelled_scan_leaves_nothing_to_clean() {
        let session = ScanSession::default();
        let first = session.begin().unwrap();
        session.finish(first, Ok(report(5))).unwrap();

        let ticket = session.begin().unwrap();
        assert!(session.cancel());
        assert!(ticket.cancel_flag().load(Ordering::Relaxed));
        assert_eq!(session.finish(ticket, Err(Cancelled)).unwrap_err(), Cancelled);
        assert!(session.take_for_clean(None).is_err());
        assert!(!session.cancel(), "nothing left to cancel");
    }

    #[test]
    fn a_cancel_that_races_a_finished_scan_still_wins() {
        let session = ScanSession::default();
        let ticket = session.begin().unwrap();
        // The scan completed, but the user pressed cancel before the result was stored.
        session.cancel();
        assert_eq!(session.finish(ticket, Ok(report(5))).unwrap_err(), Cancelled);
        assert!(session.take_for_clean(None).is_err());
    }

    #[test]
    fn a_selection_from_an_older_scan_is_refused_and_keeps_the_new_report() {
        let session = ScanSession::default();
        let a = session.begin().unwrap();
        let a_id = session.finish(a, Ok(report(5))).unwrap().scan_id;
        let b = session.begin().unwrap();
        let b_id = session.finish(b, Ok(report(7))).unwrap().scan_id;
        assert_ne!(a_id, b_id);
        assert!(session.take_for_clean(Some(a_id)).is_err());
        assert_eq!(session.with_report(|r| r.total_bytes), Some(7), "the newer scan stays");
        assert_eq!(session.take_for_clean(Some(b_id)).unwrap().total_bytes, 7);
    }

    #[test]
    fn only_one_scan_runs_at_a_time() {
        let session = ScanSession::default();
        let ticket = session.begin().unwrap();
        assert_eq!(session.begin().unwrap_err(), Busy);
        session.finish(ticket, Err(Cancelled)).unwrap_err();
        let next = session.begin().unwrap();
        assert_eq!(next.generation(), 2);
    }

    #[test]
    fn a_stale_ticket_cannot_store_or_end_a_newer_scan() {
        let session = ScanSession::default();
        let old = session.begin().unwrap();
        let old_copy = Ticket { generation: old.generation, cancel: old.cancel_flag() };
        session.finish(old, Err(Cancelled)).unwrap_err();
        let _new = session.begin().unwrap();
        // A forged or duplicated old ticket neither stores its report nor ends the new scan.
        assert_eq!(session.finish(old_copy, Ok(report(9))).unwrap_err(), Cancelled);
        assert!(session.is_scanning());
        assert!(session.with_report(|_| ()).is_none());
    }
}
