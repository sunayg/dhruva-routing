// SPDX-License-Identifier: GPL-3.0-or-later
//! Was the way checked? What the last look at the charts can honestly say
//! about a route. Unsure means the weaker line.

use crate::job::{self, RoutePt};
use isochrone::geo::{LatLon, gc_distance_nm};
use serde::{Deserialize, Serialize};

/// A route that met land or shallow water, or whose charts could not be
/// read, is no route at all: it never gets here.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// Every leg was checked on a detailed chart.
    Clear,
    /// Some legs have no known depth: this long together.
    DepthUnknown { nm: f64 },
    /// Only the world map, or no leg was checked.
    #[default]
    NotChecked,
}

/// What can be said about `route`, whose points say if the leg into them
/// was not checked. `base_map_only`: no detailed chart was under any of it.
pub fn way_of(route: &[RoutePt], base_map_only: bool) -> Way {
    let legs = || job::legs(route);
    if route.len() < 2 || base_map_only || legs().all(|(_, _, b)| b.depth_unchecked) {
        return Way::NotChecked;
    }
    if !legs().any(|(_, _, b)| b.depth_unchecked) {
        return Way::Clear;
    }
    let at = |p: &RoutePt| LatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    };
    let nm = legs()
        .filter(|(_, _, b)| b.depth_unchecked)
        .map(|(_, a, b)| gc_distance_nm(at(a), at(b)))
        .sum();
    Way::DepthUnknown { nm }
}
