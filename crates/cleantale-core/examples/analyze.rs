//! Read-only space analysis of a folder (default: the home folder). Never removes anything.
//! Prints totals, timing and the tree's memory only, so the output can be shared as counts and sizes.
//!
//! cargo run -p cleantale-core --example analyze --release [-- <folder>]

use cleantale_core::analyze::{self, Control, Progress};

fn main() {
    let root = std::env::args().nth(1).map(std::path::PathBuf::from).or_else(cleantale_core::roots::real_home_dir).expect("folder");
    let quiet = |_: &Progress| {};
    let tree = analyze::analyze(&root, &[], &Control::default(), &quiet).expect("analysis");
    println!(
        "{:.1} GB in {} files, {} nodes, tree {} MB, {} skipped, {} unreadable, folded {}, {} ms",
        tree.total_bytes() as f64 / 1e9,
        tree.total_files(),
        tree.len(),
        tree.memory_bytes() / 1_000_000,
        tree.skipped,
        tree.errors,
        tree.folded,
        tree.duration.as_millis()
    );
}
