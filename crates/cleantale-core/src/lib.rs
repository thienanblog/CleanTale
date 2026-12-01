//! CleanTale engine: finds app caches and logs that are safe to remove, and removes them.
//!
//! Flow: [`scan::scan`] measures groups without touching the disk; the UI shows them; the user
//! picks group ids; [`clean::clean`] checks those ids again and removes a freshly planned set of
//! old entries, by default to the Trash.

pub mod analyze;
pub mod breakdown;
pub mod catalog;
pub mod clean;
pub mod disk;
pub mod duplicates;
pub mod history;
pub mod remover;
pub mod roots;
pub mod scan;
pub mod session;
pub mod summary;
pub mod walk;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("rule catalog: {0}")]
    Catalog(String),
    #[error("history: {0}")]
    History(String),
    #[error("saved scan: {0}")]
    Summary(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
