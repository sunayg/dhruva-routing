// SPDX-License-Identifier: GPL-3.0-or-later
//! Golden tests: the Rust engine against the classic C++ reference
//! (`reference/runner.cpp`, the weather_routing_pi v1.15.45.7 router).
//!
//! - [`scenario`] reads `scenarios/NAME.json` and runs it with the engine;
//! - [`compare`] reads the reference output `golden/NAME.json[.gz]` and
//!   compares the two with the tolerances of design §9.3, and reports how
//!   close the two actually are.

pub mod compare;
pub mod json;
pub mod scenario;

use std::path::PathBuf;

/// The routing repo's root folder.
pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Where a failing comparison writes both rings.
pub fn diff_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(t) => PathBuf::from(t).join("golden-diff"),
        None => repo_root().join("target/golden-diff"),
    }
}
