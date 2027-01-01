// SPDX-License-Identifier: GPL-3.0-or-later
//! Routing's search: sketch the trip on a small world land map, then read and
//! check the charts only along the sketch (design
//! `2026-12-31-routing-method-design.md`).
//!
//! The land map and the grid over it are hints. They never answer a safety
//! question.

mod hint;
mod land;

pub use hint::{Hint, HintGrid, Strip};
pub use land::{Land, Res};
