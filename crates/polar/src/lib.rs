// SPDX-License-Identifier: GPL-3.0-or-later
//! Polar tables, boat files and power-boat profiles.
//!
//! - [`Table`] reads the classic polar text format (and the `Hs\ANGLE` /
//!   `Tws\ANGLE` tables of power profiles), from text, `.gz` or `.bz2`.
//! - [`Polar`] is a sail polar with the classic interpolation, estimated
//!   cells and best-VMG angles.
//! - [`Boat`] is a boat XML file with several polars and cross-over contours.
//! - [`PowerProfile`] is the speed model of a power boat.
//!
//! Angles named `twa_deg` are **relative to the wind** (true wind angle,
//! 0 = head to wind, 180 = dead downwind), never true or magnetic bearings.
//! Directions named `*_from_deg` are true bearings the wind or waves come
//! from. Speeds are in knots (`_kn`), wave heights in metres (`_m`).
//!
//! The readers never panic on any input; they return an error that names
//! the file and the line.
//!
//! Ported from weather_routing_pi (see PORTING.md).

mod boat;
mod polar;
mod power;
mod region;
mod table;
mod util;

pub use boat::Boat;
pub use polar::{Polar, SpeedStatus};
pub use power::{PowerProfile, WaveClass, angle_off_bow_deg, wave_class};
pub use region::Region;
pub use table::{MAX_INPUT_BYTES, ParseError, Table, TableKind};
