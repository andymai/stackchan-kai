//! Gives `src/sntp.rs` the day of the build as its earliest date.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds in a day without a leap second.
const SECS_PER_DAY: u64 = 86_400;

/// 2026-12-31 in Unix seconds. A Nix shell sets `SOURCE_DATE_EPOCH` to
/// 1980, and a build computer can have a wrong clock.
const EARLIEST_DAY: u64 = 1_798_675_200;

fn main() {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src");
    // Each release changes the lock file, so it gets a new day.
    println!("cargo:rerun-if-changed=../../Cargo.lock");

    // `SOURCE_DATE_EPOCH` keeps a build reproducible.
    let now = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .or_else(|| {
            let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
            Some(since_epoch.as_secs())
        })
        .unwrap_or(0)
        .max(EARLIEST_DAY);
    let day = now - now % SECS_PER_DAY;
    println!("cargo:rustc-env=STACKCHAN_BUILD_DAY_UNIX_SECS={day}");
}
