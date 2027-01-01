// SPDX-License-Identifier: GPL-3.0-or-later
//! Waiting at anchor (design `2027-01-01-waiting-at-anchor-design.md`):
//! where the boat may lie, and for how long.

use crate::strip::{CHECK, COARSE, FINE, OPEN};
use crate::{Chart, Stop};
use isochrone::geo::{LatLon, gc_destination};
use isochrone::hazards::{CheckOptions, Segment, SegmentClass};
use libm::floor;

/// A shorter stay is no stay, ms.
pub(crate) const MIN_WAIT_MS: i64 = 1_800_000;
/// The room to swing, in deepest depths.
const SWING: f64 = 5.0;
/// It is shallow enough this far round the place too, m.
const ROUND_M: f64 = 30.0;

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

    /// The mask of depth areas that begin shallower than `deepest_m`, in blocks of its own.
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
    /// all round the swing, no shape in it, and in a depth area that
    /// begins shallower than `deepest_m`, at the place and round it (a wreck
    /// in deep water is no anchorage). The area may end deeper: the charts
    /// give no more than where it begins, so the sailor checks the depth.
    pub fn anchorage(&mut self, at: LatLon, deepest_m: f64) -> Result<bool, Stop> {
        let safe = self.options;
        if !self.active() || !deeper(deepest_m, safe.min_depth_m) {
            return Ok(false);
        }
        let ask = |legs: &[Segment], options: CheckOptions, class: SegmentClass| {
            let answers = self.hazards.check_segments(legs, &options);
            if answers.len() != legs.len() {
                return Err(Stop::NoAnswer);
            }
            Ok(answers.iter().all(|a| a.class == class))
        };
        let round =
            |m: f64| (0..8).map(move |k| gc_destination(at, 45.0 * f64::from(k), m / 1852.0));
        let swing_m = safe.clearance_m.max(SWING * deepest_m);
        let here = Segment { from: at, to: at };
        let swing = CheckOptions {
            clearance_m: swing_m,
            ..safe
        };
        if !ask(&[here], swing, SegmentClass::Clear)? {
            return Ok(false);
        }
        // a shape tests the leg itself, and takes no distance off it
        let spokes: Vec<Segment> = round(swing_m).map(|to| Segment { from: at, to }).collect();
        let bare = CheckOptions {
            clearance_m: 0.0,
            ..safe
        };
        if spokes.iter().any(|s| self.keeps_out(s.from, s.to))
            || !ask(&spokes, bare, SegmentClass::Clear)?
        {
            return Ok(false);
        }
        let mut places = vec![here];
        places.extend(round(ROUND_M).map(|p| Segment { from: p, to: p }));
        let shallow = CheckOptions {
            min_depth_m: deepest_m,
            clearance_m: 0.0,
        };
        ask(&places, shallow, SegmentClass::Shallow)
    }
}
