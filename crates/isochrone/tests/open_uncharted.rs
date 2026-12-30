// SPDX-License-Identifier: GPL-3.0-or-later
//
// The 4th mask value, `open-uncharted` (G17, agreed with stage 4): water
// with no chart depths, farther than max(2 nm, clearance) from base-map
// land. No hazard for the step and the fan, but a leg in it is always
// asked about (the answer is `unknown`).

use isochrone::config::{BoatModel, Config, Step};
use isochrone::fake_hazards::FakeHazards;
use isochrone::geo::LatLon;
use isochrone::hazards::{
    Cell, CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use isochrone::mask::{DistanceGrid, Mask};
use isochrone::result::{NoControl, Outcome};
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar};
use std::cell::Cell as StdCell;
use std::path::PathBuf;

const T0: i64 = 1_798_761_600_000;
const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn wind(hours: usize) -> GridWeather {
    let (cols, rows) = (41u32, 41u32);
    let mut values = Vec::new();
    for _ in 0..=hours {
        values.extend(std::iter::repeat_n(-6.0f32, (cols * rows) as usize));
        values.extend(std::iter::repeat_n(0.0f32, (cols * rows) as usize));
    }
    let times = (0..=hours as i64).map(|h| T0 + h * HOUR_MS).collect();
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

fn config(start: LatLon, end: LatLon) -> Config {
    let name = "flat-6kn.pol";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/polars")
        .join(name);
    let bytes = std::fs::read(path).expect("polar file");
    let mut cfg = Config::new(BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes(name, &bytes).expect("polar")],
    }));
    cfg.by_deg = 10.0;
    cfg.step = Step::FollowWater {
        min_s: 300.0,
        max_s: 10_800.0,
    };
    cfg.set_route(start, end);
    cfg
}

/// A host with no chart at all: every cell of its mask is `cell`, and every
/// leg asked about is `unknown`.
struct NoChart {
    cell: Cell,
    asked: StdCell<usize>,
}

impl Hazards for NoChart {
    fn check_segments(&self, s: &[Segment], _: &CheckOptions) -> Vec<SegmentCheck> {
        self.asked.set(self.asked.get() + s.len());
        vec![
            SegmentCheck {
                class: SegmentClass::Unknown,
                first_failure: None,
            };
            s.len()
        ]
    }
    fn mask(&self, r: &MaskRequest) -> Option<Mask> {
        let cols = ((r.east_deg - r.west_deg) / r.cell_deg).ceil() as u32;
        let rows = ((r.north_deg - r.south_deg) / r.cell_deg).ceil() as u32;
        let mut m = Mask::new(r.south_deg, r.west_deg, r.cell_deg, cols, rows).ok()?;
        for row in 0..rows {
            for col in 0..cols {
                m.set(col, row, self.cell);
            }
        }
        Some(m)
    }
}

fn run(hz: &NoChart) -> Outcome {
    let start = ll(50.0, -5.0);
    let end = ll(50.5, -5.0);
    let req = Request::new(start, end, T0, config(start, end));
    route(&req, &wind(40), hz, &mut NoControl).expect("a run")
}

#[test]
fn open_uncharted_cells_give_long_steps_offshore() {
    let none = run(&NoChart {
        cell: Cell::Check,
        asked: StdCell::new(0),
    });
    let open = run(&NoChart {
        cell: Cell::OpenUncharted,
        asked: StdCell::new(0),
    });
    // with every cell to be checked a hazard is always at hand: the
    // shortest step. With open uncharted water the step is long.
    assert!(
        none.isochrones[1].delta_s <= 600.0,
        "{:?}",
        none.isochrones[1].delta_s
    );
    assert!(
        open.isochrones[1].delta_s >= 1_200.0,
        "{:?}",
        open.isochrones[1].delta_s
    );
    assert!(open.work.isochrones < none.work.isochrones / 2);
    // the grid itself: no hazard in it but the land column
    let mut m = Mask::new(50.0, -5.0, 0.05, 40, 40).expect("mask");
    for r in 0..40 {
        for c in 0..40 {
            m.set(
                c,
                r,
                if c == 0 {
                    Cell::Land
                } else {
                    Cell::OpenUncharted
                },
            );
        }
    }
    let g = DistanceGrid::from_mask(&m);
    assert!(
        g.distance_nm(ll(50.5, -3.5)) > 40.0,
        "{}",
        g.distance_nm(ll(50.5, -3.5))
    );
}

#[test]
fn leg_in_open_uncharted_still_checked() {
    let hz = NoChart {
        cell: Cell::OpenUncharted,
        asked: StdCell::new(0),
    };
    let out = run(&hz);
    // the mask cleared none of them: every leg went to the host
    assert_eq!(out.work.segments_masked_open, 0);
    assert!(out.work.segments_asked > 0);
    assert!(hz.asked.get() as u64 >= out.work.segments_asked);
    // and the host's `unknown` was seen
    assert!(out.route.iter().any(|p| p.depth_unchecked));
    // the mask itself never vouches for such a leg
    let mut m = Mask::new(50.0, -5.0, 0.01, 20, 20).expect("mask");
    for r in 0..20 {
        for c in 0..20 {
            m.set(c, r, Cell::OpenUncharted);
        }
    }
    assert!(!m.segment_is_open(ll(50.02, -4.98), ll(50.1, -4.9)));
    assert!(!m.segment_is_open(ll(50.02, -4.98), ll(50.03, -4.97)));
}

#[test]
fn open_uncharted_near_base_map_land_is_not_given() {
    // charted water 49–50 N; base-map land at 50.50–50.60 N, outside the
    // chart; everything between and beyond is uncharted
    let world = r#"{"type":"FeatureCollection","features":[
 {"type":"Feature","properties":{"kind":"coverage"},
  "geometry":{"type":"Polygon","coordinates":[[[-6.0,49.0],[-4.0,49.0],[-4.0,50.0],[-6.0,50.0],[-6.0,49.0]]]}},
 {"type":"Feature","properties":{"kind":"land","source":"basemap"},
  "geometry":{"type":"Polygon","coordinates":[[[-5.5,50.50],[-5.4,50.50],[-5.4,50.60],[-5.5,50.60],[-5.5,50.50]]]}}
]}"#;
    let hz = FakeHazards::from_geojson(world).expect("geojson");
    let mask_with = |clearance_m: f64| {
        hz.mask(&MaskRequest {
            south_deg: 48.5,
            west_deg: -6.0,
            north_deg: 51.0,
            east_deg: -4.0,
            cell_deg: 0.01,
            options: CheckOptions {
                min_depth_m: 0.0,
                clearance_m,
            },
            passage: (
                isochrone::geo::LatLon {
                    lat_deg: 48.5,
                    lon_deg: -6.0,
                },
                isochrone::geo::LatLon {
                    lat_deg: 51.0,
                    lon_deg: -4.0,
                },
            ),
        })
        .expect("a mask")
    };
    let at = |m: &Mask, lat: f64, lon: f64| {
        let (c, r) = m.cell_at(ll(lat, lon)).expect("in the mask");
        m.get(c, r).expect("a cell")
    };
    let m = mask_with(0.0);
    // charted and clear: open
    assert_eq!(at(&m, 49.5, -5.0), Cell::Open);
    // uncharted, far from the base map's land (12 nm): open-uncharted
    assert_eq!(at(&m, 50.30, -5.0), Cell::OpenUncharted);
    assert_eq!(at(&m, 50.455, -5.45), Cell::OpenUncharted); // 2.4 nm south of it
    // uncharted and within 2 nm of it: check
    assert_eq!(at(&m, 50.475, -5.45), Cell::Check); // 1.5 nm
    assert_eq!(at(&m, 50.55, -5.2), Cell::OpenUncharted); // 12 nm east of it
    assert_eq!(at(&m, 50.55, -5.38), Cell::Check); // 1.2 nm east of it
    // the land itself
    assert_eq!(at(&m, 50.55, -5.45), Cell::Land);
    // a clearance over 2 nm widens the ring: 5 nm
    let wide = mask_with(5.0 * 1852.0);
    assert_eq!(at(&wide, 50.455, -5.45), Cell::Check);
    assert_eq!(at(&wide, 50.30, -5.0), Cell::OpenUncharted);
    // and a leg in such a cell is `unknown`, never clear or land
    let c = hz.check_segments(
        &[Segment {
            from: ll(50.29, -5.05),
            to: ll(50.31, -4.95),
        }],
        &CheckOptions {
            min_depth_m: 0.0,
            clearance_m: 0.0,
        },
    );
    assert_eq!(c[0].class, SegmentClass::Unknown);
}
