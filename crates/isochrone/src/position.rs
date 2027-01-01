// SPDX-License-Identifier: GPL-3.0-or-later
//
// Ported from weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043): include/Position.h,
// src/Position.cpp (the `Position` constructors), include/RoutePoint.h
// (`RoutePoint`, `DataMask`), include/ConstraintChecker.h
// (`PropagationError`):
//   Copyright (C) 2015, 2016 by OpenCPN development team
//   (GPL-3.0-or-later).
//
//! A point of an isochrone, and what it remembers about how it got there.

use crate::geo::LatLon;
use libm::round;

/// Positions are snapped to this many degrees (`EPSILON` in
/// `Position.cpp`), so points that should coincide do.
const EPSILON: f64 = 2e-11;

/// Where the weather at a step came from, and what the step used
/// (`DataMask`). Bits as the classic's; the climatology ones are never set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataMask(pub u32);

impl DataMask {
    pub const NONE: DataMask = DataMask(0);
    pub const GRIB_WIND: DataMask = DataMask(1);
    pub const DATA_DEFICIENT_WIND: DataMask = DataMask(4);
    pub const GRIB_CURRENT: DataMask = DataMask(8);
    pub const NIGHT_TIME: DataMask = DataMask(64);
    pub const MOTOR_USED: DataMask = DataMask(128);
    /// Motored for the way lies outside the boat's angles to the wind.
    pub const MOTOR_NEEDED: DataMask = DataMask(512);
    /// Power boat: the profile has a wave table or wave limits but the
    /// weather has no wave height at the point. New; the classic has no
    /// power boats.
    pub const WAVES_MISSING: DataMask = DataMask(256);

    pub fn contains(self, other: DataMask) -> bool {
        self.0 & other.0 != 0
    }
}

impl core::ops::BitOr for DataMask {
    type Output = DataMask;
    fn bitor(self, rhs: DataMask) -> DataMask {
        DataMask(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for DataMask {
    fn bitor_assign(&mut self, rhs: DataMask) {
        self.0 |= rhs.0;
    }
}

/// Why a point or a heading was refused (`PropagationError`, same order and
/// numbers as the classic where there is a twin).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PropagationError {
    #[default]
    NoError = 0,
    AlreadyPropagated = 1,
    ExceededMaxSwell = 2,
    ExceededMaxLatitude = 3,
    WindDataFailed = 4,
    ExceededMaxWind = 5,
    ExceededWindVsCurrent = 6,
    AngleOutsideSearchLimits = 7,
    PolarConstraints = 8,
    BoatSpeedComputationFailed = 9,
    ExceededApparentWind = 10,
    /// Fewer than three children (`PROPAGATION_ANGLE_ERROR`, "No valid
    /// angles found").
    NoValidAngles = 15,
    /// A power boat's limit (wave height, wind, table) forbids the heading.
    /// New; the classic has no power boats.
    PowerLimit = 16,
}

/// One point of an isochrone: `Position` of the classic code, with the
/// parent as an index instead of a pointer and no ring links (the ring is
/// the order of the `Vec` it lives in).
#[derive(Clone, Debug)]
pub struct Position {
    /// Where it is, degrees; longitude 0…360 when the run uses
    /// `positive_longitudes`.
    pub at: LatLon,
    /// Index of the parent in the previous isochrone's points. `None` for
    /// the start. The code that stores the points sets it; [`propagate`]
    /// fills it with the `index` it is given.
    ///
    /// [`propagate`]: crate::propagate::propagate
    pub parent: Option<usize>,
    /// Where the parent is (the classic reads `parent->lat`, `parent->lon`
    /// for the search-angle rule). `None` for the start.
    pub parent_at: Option<LatLon>,
    /// The angle to the wind sailed from the parent, degrees, relative to
    /// the wind, signed by tack (`parent_heading`; NaN for the start). For
    /// a power boat: the true heading.
    pub parent_heading_deg: f64,
    /// The course through water from the parent, degrees true, not wrapped
    /// (`parent_bearing`, the classic `ctw`; NaN for the start).
    pub parent_bearing_deg: f64,
    /// Index of the polar in use; `None` before any (the start).
    pub polar: Option<usize>,
    /// Tacks, jibes and sail-plan changes from the start to here.
    pub tacks: u32,
    pub jibes: u32,
    pub sail_plan_changes: u32,
    /// The leg from the parent tacked, jibed or changed sail plan.
    pub tacked: bool,
    pub jibed: bool,
    pub sail_plan_changed: bool,
    pub data_mask: DataMask,
    /// `grib_is_data_deficient`.
    pub data_deficient: bool,
    /// Already stepped from (the classic `propagated`). The "behind the
    /// lines" point added by the search-angle rule is born propagated.
    pub propagated: bool,
    /// The last error recorded for this point (`propagation_error`).
    pub error: PropagationError,
    /// The leg from the parent was kept although the safety check could
    /// not say whether the depth is enough ("unknown", design §6.2). New;
    /// the classic has no depth check.
    pub depth_unchecked: bool,
}

impl Position {
    /// The classic constructor `Position(lat, lon, parent, pheading,
    /// pbearing, polar, tacks, jibes, sail_plan_changes, data_mask,
    /// data_deficient)`: the place is snapped, the flags start false.
    /// `parent` is the parent's index and place.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        at: LatLon,
        parent: Option<(usize, LatLon)>,
        parent_heading_deg: f64,
        parent_bearing_deg: f64,
        polar: Option<usize>,
        tacks: u32,
        jibes: u32,
        sail_plan_changes: u32,
        data_mask: DataMask,
        data_deficient: bool,
    ) -> Position {
        Position {
            at: Position::snap(at),
            parent: parent.map(|p| p.0),
            parent_at: parent.map(|p| p.1),
            parent_heading_deg,
            parent_bearing_deg,
            polar,
            tacks,
            jibes,
            sail_plan_changes,
            tacked: false,
            jibed: false,
            sail_plan_changed: false,
            data_mask,
            data_deficient,
            propagated: false,
            error: PropagationError::NoError,
            depth_unchecked: false,
        }
    }

    /// The start point (`Position(lat, lon)`): snapped like every point.
    pub fn start(at: LatLon) -> Position {
        Position {
            at: Position::snap(at),
            parent: None,
            parent_at: None,
            parent_heading_deg: f64::NAN,
            parent_bearing_deg: f64::NAN,
            polar: None,
            tacks: 0,
            jibes: 0,
            sail_plan_changes: 0,
            tacked: false,
            jibed: false,
            sail_plan_changed: false,
            data_mask: DataMask::NONE,
            data_deficient: false,
            propagated: false,
            error: PropagationError::NoError,
            depth_unchecked: false,
        }
    }

    /// `EPSILON * round(x / EPSILON)` for both coordinates.
    pub fn snap(at: LatLon) -> LatLon {
        LatLon {
            lat_deg: EPSILON * round(at.lat_deg / EPSILON),
            lon_deg: EPSILON * round(at.lon_deg / EPSILON),
        }
    }
}
