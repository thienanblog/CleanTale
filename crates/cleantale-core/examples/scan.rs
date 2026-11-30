//! Read-only: scans this machine with the built-in rules and prints the groups. Never removes.
//! Run: cargo run -p cleantale-core --example scan --release

use std::time::SystemTime;

use cleantale_core::catalog::{Catalog, Platform};
use cleantale_core::roots::Roots;
use cleantale_core::scan::{self, RunningApps};

fn main() {
    let platform = Platform::current().expect("supported platform");
    let report = scan::scan(&Catalog::builtin(), platform, &Roots::system(), &RunningApps::new(), SystemTime::now());
    for g in &report.groups {
        println!("{:>10} {:?} pre={} {}", g.bytes, g.tier, g.preselected, g.id);
    }
    println!("total {} bytes in {} groups, {} ms, unavailable {:?}", report.total_bytes, report.groups.len(), report.duration_ms, report.unavailable_rules);
}
