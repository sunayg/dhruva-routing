// SPDX-License-Identifier: GPL-3.0-or-later
//! The isochrone routing engine, ported from weather_routing_pi v1.15.45.7.
//!
//! The engine does no file or clock access of its own: callers open files
//! and hand over bytes, and time comes in as UTC milliseconds.

mod boat_speed;
pub mod budget;
pub mod config;
pub mod end_line;
#[cfg(feature = "test-hazards")]
pub mod fake_hazards;
mod follow_water;
pub mod geo;
pub mod hazards;
pub mod mask;
pub mod merge;
pub mod motion;
pub mod position;
pub mod propagate;
pub mod reduce;
pub mod result;
pub mod ring;
pub mod run;
pub mod sun;
pub mod weather;
pub mod wgrid;
