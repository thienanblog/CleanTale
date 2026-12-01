//! Read-only duplicate search of a folder (default: the home folder). Never removes anything.
//! Prints counts, sizes and timing only, so the output can be shared without file names.
//!
//! cargo run -p cleantale-core --example duplicates --release [-- <folder>]

use cleantale_core::analyze::{Control, Guards};
use cleantale_core::duplicates::{self, Options, Progress};

fn main() {
    let home = cleantale_core::roots::real_home_dir().expect("home folder");
    let root = std::env::args().nth(1).map(std::path::PathBuf::from).unwrap_or_else(|| home.clone());
    let quiet = |_: &Progress| {};
    let guards = Guards::new(&home);
    let search = duplicates::find(&root, &Options::default(), Some(&guards), &Control::default(), &quiet).expect("search");
    let view = search.view(usize::MAX);
    let copies: usize = view.groups.iter().map(|g| g.files.len()).sum();
    println!(
        "{} files of 1 MB or more, {} groups with {} copies, {:.2} GB in extra copies, {} folders skipped, {} cloud-only, {} errors, {} ms",
        search.scanned_files,
        view.group_count,
        copies,
        view.extra_bytes as f64 / 1e9,
        search.skipped_folders,
        search.cloud_files,
        search.errors,
        search.duration.as_millis()
    );
}
