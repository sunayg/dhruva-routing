// SPDX-License-Identifier: GPL-3.0-or-later
//! Routing's search: sketch the trip on a small world land map, then read and
//! check the charts only along the sketch (design
//! `2026-12-31-routing-method-design.md`).
//!
//! The land map and the grid over it are hints. They never answer a safety
//! question.

mod anchor;
mod fronts;
mod hint;
mod land;
mod proof;
mod rounds;
mod search;
mod straighten;
mod strip;
mod tacks;
mod trace;
mod water;

pub use anchor::Wait;
pub use fronts::{Arrivals, fronts};
pub use hint::{Hint, HintGrid, Strip};
pub use land::{Land, Res};
pub use proof::{Proved, ProvedLeg, Unproved, prove, prove_with};
pub use rounds::{Limited, OverLimits, Tally, route, route_counted, route_limited, route_with};
pub use search::{Found, HintClear, Judge, Steps, Track, Verdict, Watch, search};
pub use straighten::straighten;
pub use strip::{BlockCache, Chart, KeptBlocks, LegSays};
pub use tacks::{Mended, mend, tack};
pub use water::follow;

/// Why a search or a chart check gave up before it had an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    TooBig {
        needed_bytes: u64,
        limit_bytes: u64,
    },
    /// The charts did not answer, or answered for the wrong number of legs.
    NoAnswer,
}
