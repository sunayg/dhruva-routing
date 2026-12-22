// SPDX-License-Identifier: GPL-3.0-or-later
//! The isochrone routing engine, ported from weather_routing_pi v1.15.45.7.
//!
//! The engine does no file or clock access of its own: callers open files
//! and hand over bytes, and time comes in as UTC milliseconds.

pub mod geo;
pub mod merge;
pub mod reduce;
pub mod ring;
pub mod weather;
pub mod wgrid;
