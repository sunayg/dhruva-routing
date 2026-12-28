// SPDX-License-Identifier: GPL-3.0-or-later
//! The boat's position and "now" from the latest fix (review item 5).
//!
//! The engine keeps the last fix after the signal is lost. So a fix is the
//! boat's position only while it is fresh; "now" is the plugin's own wall
//! clock, except for a simulated fix, which brings the simulator's time.

use crate::job::Pos;

/// A real fix older than this is not the boat's position (the engine's
/// GPS-lost rule, 30 s).
pub const FIX_MAX_AGE_MS: i64 = 30_000;

/// The latest fix, as far as this module needs it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fix {
    pub at: Pos,
    pub utc_ms: i64,
    pub simulated: bool,
}

/// What the plugin takes from the fix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boat {
    /// The boat's position, if there is a usable fix.
    pub at: Option<Pos>,
    pub now_ms: i64,
    /// A real fix exists but is too old to use.
    pub old: bool,
}

/// The boat and "now" from the latest fix and the wall clock.
///
/// - A simulated fix brings the simulator's time: "now" is its time, and it
///   is always fresh.
/// - A real fix is the boat's position only if it is at most
///   [`FIX_MAX_AGE_MS`] old by the wall clock; "now" is the wall clock.
/// - No usable fix: no boat, and "now" is the wall clock.
pub fn boat_and_now(fix: Option<Fix>, wall_ms: i64) -> Boat {
    match fix {
        Some(f) if f.simulated => Boat {
            at: Some(f.at),
            now_ms: f.utc_ms,
            old: false,
        },
        Some(f) if wall_ms - f.utc_ms <= FIX_MAX_AGE_MS => Boat {
            at: Some(f.at),
            now_ms: wall_ms,
            old: false,
        },
        Some(_) => Boat {
            at: None,
            now_ms: wall_ms,
            old: true,
        },
        None => Boat {
            at: None,
            now_ms: wall_ms,
            old: false,
        },
    }
}
