// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §6.1, §6.2, gap G17); no
// upstream code. The classic plugin's land check is
// `RoutePoint::CrossesLand` (`PlugIn_GSHHS_CrossesLand`).

//! What the engine asks about land and depth, and who answers.
//!
//! The classic plugin asks OpenCPN whether a segment crosses land. Dhruva
//! asks the chart engine through `chart-query` (design §6). This module is
//! the engine's side of that: a trait the plugin implements with host
//! calls, and tests implement with drawn land.
//!
//! The shape follows G17: a batch of segments in, and for each one the
//! worst class along it and the first point where it failed; and a coarse
//! safety mask over the run's area, so segments that lie wholly in open
//! water need no call. Rules (G17 (e)): the worst class wins; **unknown is
//! never reported as clear**; chart datum.

use crate::geo::LatLon;

/// One candidate leg. Longitudes are −180…180.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub from: LatLon,
    pub to: LatLon,
}

/// What a check is asked for (`options` of `check-segments`, G17 (a)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CheckOptions {
    /// Depth the boat needs, metres at chart datum.
    pub min_depth_m: f64,
    /// Clearance from point dangers, metres.
    pub clearance_m: f64,
}

/// The answer for one segment, worst first when ordered by `rank`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentClass {
    /// All water, all charted, deep enough.
    Clear,
    /// Some part has no vector chart with depths (raster or base map only).
    Unknown,
    /// Crosses a depth area, danger or contour shallower than asked.
    Shallow,
    /// Touches land.
    Land,
}

impl SegmentClass {
    /// 0 clear … 3 land: the worst class wins.
    pub fn rank(self) -> u8 {
        match self {
            SegmentClass::Clear => 0,
            SegmentClass::Unknown => 1,
            SegmentClass::Shallow => 2,
            SegmentClass::Land => 3,
        }
    }
}

/// One answer of `check-segments` (G17 (b)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentCheck {
    pub class: SegmentClass,
    /// Where along the segment it first failed, for `Shallow` and `Land`
    /// (and `Unknown`: where the chart stops).
    pub first_failure: Option<LatLon>,
}

impl SegmentCheck {
    pub const CLEAR: SegmentCheck = SegmentCheck {
        class: SegmentClass::Clear,
        first_failure: None,
    };
}

/// One cell of the safety mask (G17 (c)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// All water, all charted, deeper than asked.
    Open,
    Land,
    /// Anything else: needs a `check-segments` call.
    Check,
    /// Water with no chart depths, farther than max(2 nm, the clearance)
    /// from base-map land (G17, agreed with the chart-query WIT). For the
    /// step and the fan of headings it is no hazard (the run may take long
    /// steps over it), but a leg that touches it is **never** waved through:
    /// it goes to `check-segments`, which answers `unknown`.
    OpenUncharted,
}

/// What the safety mask is asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskRequest {
    pub south_deg: f64,
    pub west_deg: f64,
    pub north_deg: f64,
    pub east_deg: f64,
    pub cell_deg: f64,
    pub options: CheckOptions,
    /// Start and end of the passage, longitudes in the frame of
    /// `west_deg`/`east_deg` where possible. A source that cannot answer
    /// the whole area at once answers near this line first.
    pub passage: (LatLon, LatLon),
}

pub use crate::mask::Mask;

/// Who answers. `Sync`-free and `&self`, so a host call or a test fake
/// can sit behind it.
pub trait Hazards {
    /// Does this source check anything? `false` lets the engine skip the
    /// work of building segments (the reference runs have land off).
    fn active(&self) -> bool {
        true
    }

    /// One answer per segment, in order. **A leg is a great circle** (the
    /// engine's own `ll_gc_ll` path, design §6.1): the host must check it
    /// as one, not as a straight line on the map. Until G17 says so, the
    /// engine's mask filter also needs the straight chord to be open before
    /// it skips this call. A shorter or longer answer is
    /// treated as a refusal by the engine (fail safe): the missing
    /// segments are rejected.
    fn check_segments(&self, segments: &[Segment], options: &CheckOptions) -> Vec<SegmentCheck>;

    /// `true` if a shape known by geometry forbids this leg (a mark's
    /// circle, a one-way gate). Cheap, exact and with no chart call, so a
    /// search can ask it of every leg it makes. `check_segments` must
    /// refuse the same legs; a wrapper passes on to what it wraps.
    fn keeps_out(&self, _segment: &Segment) -> bool {
        false
    }

    /// The safety mask over an area, or `None` if there is none (every
    /// segment is then checked).
    fn mask(&self, _request: &MaskRequest) -> Option<Mask> {
        None
    }

    /// The chart's safety depth, metres at chart datum (G17 (d)): the
    /// default for the depth a route needs, so the route check and the
    /// safety contour on screen agree. `None`: the source has none.
    fn safety_depth_m(&self) -> Option<f64> {
        None
    }
}

/// No land, no depths: every segment is clear. For reference runs.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHazards;

impl Hazards for NoHazards {
    fn active(&self) -> bool {
        false
    }

    fn check_segments(&self, segments: &[Segment], _options: &CheckOptions) -> Vec<SegmentCheck> {
        vec![SegmentCheck::CLEAR; segments.len()]
    }
}
