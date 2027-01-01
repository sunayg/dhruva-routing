// SPDX-License-Identifier: GPL-3.0-or-later
//! The routing plugin: the isochrone engine and trips, run as a job inside
//! the Dhruva plugin host (design routing-plugin §7, §11).
//!
//! Everything but the glue to the host API is plain Rust with native tests;
//! the glue (the guest exports) builds only for the component target.

pub mod boat_limits;
pub mod chart;
pub mod digest;
pub mod drafts;
pub mod fields;
pub mod forecast;
pub mod fronts;
pub mod gps;
pub mod job;
pub mod keep;
pub mod layers;
pub mod limits;
pub mod offers;
pub mod open_file;
pub mod opened;
pub mod panel;
#[cfg(any(test, feature = "test-probe"))]
pub mod probe;
pub mod progress;
pub mod rate;
pub mod routes;
pub mod share_files;
pub mod state;
pub mod text;
pub mod typical;
pub mod verdict;
pub mod way;

#[cfg(target_arch = "wasm32")]
mod plugin;
