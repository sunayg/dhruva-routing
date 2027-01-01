// SPDX-License-Identifier: GPL-3.0-or-later
//! Sail a drawn route leg by leg, as a judge of it.

#![allow(dead_code)]

use super::sky::T0;
use isochrone::geo::LatLon;
use isochrone::motion::{Helm, LegEnd, Motion};

/// Arrival time and turns, or the number of the first leg that cannot be
/// sailed in 5-minute slices.
pub fn sail(motion: &Motion, route: &[LatLon]) -> Result<(i64, u32), usize> {
    let mut helm = Helm {
        twa_deg: None,
        polar: None,
    };
    let (mut t, mut turns) = (T0, 0);
    for (i, w) in route.windows(2).enumerate() {
        match motion.leg(w[0], w[1], t, 300.0, helm) {
            LegEnd::Done(s) => {
                (t, helm) = (s.arrival_ms, s.end);
                turns += s.turns;
            }
            _ => return Err(i),
        }
    }
    Ok((t, turns))
}
