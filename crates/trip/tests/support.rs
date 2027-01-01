// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared by the trip tests: weather, boat, drawn land, small geometry.
#![allow(dead_code)]

use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, Mask, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar};
use std::path::PathBuf;
use trip::Settings;

/// 2027-01-01T00:00:00Z
pub const T0: i64 = 1_798_761_600_000;
pub const HOUR_MS: i64 = 3_600_000;

pub fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

pub fn flat_boat() -> BoatModel {
    let name = "flat-6kn.pol";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/polars")
        .join(name);
    let bytes = std::fs::read(path).expect("polar file");
    BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes(name, &bytes).expect("polar")],
    })
}

/// Dhruva's own new-route settings, 1 h steps.
pub fn settings() -> Settings {
    Settings::new(Config::new_route_defaults(flat_boat()))
}

/// The same wind everywhere over 47–53°N, 9°W–0°, `hours + 1` hourly steps
/// from `T0`.
pub fn uniform_wind(speed_ms: f64, from_deg: f64, hours: usize) -> GridWeather {
    let (cols, rows) = (41u32, 41u32);
    let a = from_deg.to_radians();
    let (u, v) = (-speed_ms * a.sin(), -speed_ms * a.cos());
    let steps = hours + 1;
    let mut values = Vec::new();
    for _ in 0..steps {
        values.extend(std::iter::repeat_n(u as f32, (cols * rows) as usize));
        values.extend(std::iter::repeat_n(v as f32, (cols * rows) as usize));
    }
    let times = (0..steps as i64).map(|h| T0 + h * HOUR_MS).collect();
    let grid = Grid::new(
        Quantity::Wind,
        [47.0, -9.0, 53.0, 0.0],
        cols,
        rows,
        times,
        values,
    )
    .expect("grid");
    GridWeather::new(grid).expect("weather")
}

/// Land drawn as lat/lon boxes: `[south, west, north, east]`.
pub struct BoxLand(pub Vec<[f64; 4]>);

fn clip(p: LatLon, q: LatLon, b: &[f64; 4]) -> Option<f64> {
    // Liang–Barsky in lat/lon: the first t in 0…1 inside the box.
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    let d = [q.lon_deg - p.lon_deg, q.lat_deg - p.lat_deg];
    let lo = [b[1], b[0]];
    let hi = [b[3], b[2]];
    let o = [p.lon_deg, p.lat_deg];
    for k in 0..2 {
        if d[k] == 0.0 {
            if o[k] < lo[k] || o[k] > hi[k] {
                return None;
            }
        } else {
            let (mut a, mut c) = ((lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
            if a > c {
                std::mem::swap(&mut a, &mut c);
            }
            t0 = t0.max(a);
            t1 = t1.min(c);
            if t0 > t1 {
                return None;
            }
        }
    }
    Some(t0)
}

/// A mask with land in the cells any of the boxes touches: the search asks
/// for one, and takes water without one for closed.
pub fn box_mask(boxes: &[[f64; 4]], r: &MaskRequest) -> Option<Mask> {
    let cell = r.cell_deg;
    let cells = |span: f64| (span / cell - 1e-6).ceil().max(1.0) as u32;
    let columns = cells((r.east_deg - r.west_deg).rem_euclid(360.0));
    let rows = cells(r.north_deg - r.south_deg);
    let mut m = Mask::new(r.south_deg, r.west_deg, cell, columns, rows).ok()?;
    for row in 0..rows {
        for col in 0..columns {
            let s = r.south_deg + f64::from(row) * cell;
            let w = r.west_deg + f64::from(col) * cell;
            let land = boxes
                .iter()
                .any(|b| s + cell >= b[0] && s <= b[2] && w + cell >= b[1] && w <= b[3]);
            m.set(col, row, if land { Cell::Check } else { Cell::Open });
        }
    }
    Some(m)
}

impl Hazards for BoxLand {
    fn mask(&self, r: &MaskRequest) -> Option<Mask> {
        box_mask(&self.0, r)
    }

    fn check_segments(&self, segments: &[Segment], _o: &CheckOptions) -> Vec<SegmentCheck> {
        segments
            .iter()
            .map(|s| {
                let first = self
                    .0
                    .iter()
                    .filter_map(|b| clip(s.from, s.to, b))
                    .fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t))));
                match first {
                    None => SegmentCheck::CLEAR,
                    Some(t) => SegmentCheck {
                        class: SegmentClass::Land,
                        first_failure: Some(ll(
                            s.from.lat_deg + t * (s.to.lat_deg - s.from.lat_deg),
                            s.from.lon_deg + t * (s.to.lon_deg - s.from.lon_deg),
                        )),
                    },
                }
            })
            .collect()
    }
}

/// The least distance, nm, from `m` to the polyline (every segment, not
/// only the points).
pub fn min_dist_nm(pts: &[LatLon], m: LatLon) -> f64 {
    let mut best = f64::MAX;
    for w in pts.windows(2) {
        // sample finely: 1 nm apart is plenty at clearances of 0.2 nm and up
        let len = gc_distance_nm(w[0], w[1]);
        let n = (len / 0.02).ceil().max(1.0) as usize;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let p = ll(
                w[0].lat_deg + t * (w[1].lat_deg - w[0].lat_deg),
                w[0].lon_deg + t * (w[1].lon_deg - w[0].lon_deg),
            );
            best = best.min(gc_distance_nm(p, m));
        }
    }
    best
}
