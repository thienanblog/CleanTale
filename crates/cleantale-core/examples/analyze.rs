//! Read-only space analysis of a folder (default: the home folder). Never removes anything.
//! Prints totals and timing only, so the output can be shared as counts and sizes.
//!
//! cargo run -p cleantale-core --example analyze --release [-- <folder>]

use cleantale_core::analyze::{self, Control, Progress};

fn main() {
    let root = std::env::args().nth(1).map(std::path::PathBuf::from).or_else(cleantale_core::roots::real_home_dir).expect("folder");
    let quiet = |_: &Progress| {};
    let tree = analyze::analyze(&root, &[], &Control::default(), &quiet).expect("analysis");
    let root_node = &tree.nodes[0];
    println!(
        "{:.1} GB in {} files, {} nodes, {} skipped, {} unreadable, {} ms",
        root_node.bytes as f64 / 1e9,
        root_node.files,
        tree.nodes.len(),
        tree.skipped,
        tree.errors,
        tree.duration.as_millis()
    );
}
