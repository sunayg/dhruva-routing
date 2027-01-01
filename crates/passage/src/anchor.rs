// SPDX-License-Identifier: GPL-3.0-or-later
//! Waiting at anchor (design `2027-01-01-waiting-at-anchor-design.md`):
//! where the boat may lie, and for how long.

use crate::strip::{CHECK, COARSE, FINE, OPEN};
use crate::{Chart, Stop};
use isochrone::geo::LatLon;
use isochrone::hazards::{CheckOptions, Segment, SegmentClass};
use libm::floor;

/// A shorter stay is no stay, ms.
pub(crate) const MIN_WAIT_MS: i64 = 1_800_000;
/// The room to swing, in deepest depths.
const SWING: f64 = 5.0;

/// A stay at anchor on a way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wait {
    /// The number of the point where it lies.
    pub point: usize,
    /// When it leaves. A boat that gets there late leaves as it comes.
    pub leave_ms: i64,
}

/// When a boat there at `arrival_ms` leaves, if it waits at all.
pub(crate) fn leaves(waits: &[Wait], point: usize, arrival_ms: i64) -> Option<i64> {
    waits
        .iter()
        .find(|w| w.point == point)
        .map(|w| w.leave_ms)
        .filter(|l| l.saturating_sub(arrival_ms) >= MIN_WAIT_MS)
}

/// Is there water both deep enough and shallow enough? No, if either is not
/// a number.
fn deeper(deepest_m: f64, safe_m: f64) -> bool {
    deepest_m.is_finite() && safe_m.is_finite() && deepest_m > safe_m
}

impl Chart<'_> {
    /// May a search try anchoring here, as far as the masks say? The cell is
    /// open at the safe depth, and not so at `deepest_m`. A hint only:
    /// [`Chart::anchorage`] decides.
    pub fn may_anchor(&mut self, at: LatLon, deepest_m: f64) -> bool {
        if !self.active() || !deeper(deepest_m, self.options.min_depth_m) {
            return false;
        }
        self.code_at(at) == Some(OPEN) && self.deep(deepest_m).code_at(at) == Some(CHECK)
    }

    fn code_at(&mut self, at: LatLon) -> Option<u8> {
        let cell = |per: i64| {
            (
                floor(at.lon_deg * per as f64) as i64,
                floor(at.lat_deg * per as f64) as i64,
            )
        };
        let (x, y) = cell(COARSE.per);
        match self.cell(COARSE, x, y, true) {
            Some(CHECK) => {
                let (x, y) = cell(FINE.per);
                self.cell(FINE, x, y, true)
            }
            code => code,
        }
    }

    /// The mask of water no deeper than `deepest_m`, in blocks of its own.
    fn deep(&mut self, deepest_m: f64) -> &mut Self {
        let options = CheckOptions {
            min_depth_m: deepest_m,
            clearance_m: 0.0,
        };
        if self.deep.as_ref().is_none_or(|d| d.options != options) {
            self.deep = Some(Box::new(Chart::new(self.hazards, options, true)));
        }
        self.deep.as_mut().expect("just made")
    }

    /// May the boat lie at anchor here? Charted and clear at the safe depth
    /// all round the swing, and no deeper than `deepest_m` at the place.
    pub fn anchorage(&mut self, at: LatLon, deepest_m: f64) -> Result<bool, Stop> {
        let safe = self.options;
        if !self.active() || !deeper(deepest_m, safe.min_depth_m) {
            return Ok(false);
        }
        let ask = |options: CheckOptions| {
            let here = Segment { from: at, to: at };
            match self.hazards.check_segments(&[here], &options)[..] {
                [answer] => Ok(answer.class),
                _ => Err(Stop::NoAnswer),
            }
        };
        let swing = CheckOptions {
            clearance_m: safe.clearance_m.max(SWING * deepest_m),
            ..safe
        };
        let shallow = CheckOptions {
            min_depth_m: deepest_m,
            clearance_m: 0.0,
        };
        Ok(ask(swing)? == SegmentClass::Clear && ask(shallow)? == SegmentClass::Shallow)
    }
}
