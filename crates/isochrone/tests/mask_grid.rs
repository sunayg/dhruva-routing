// SPDX-License-Identifier: GPL-3.0-or-later
//! The safety mask a run asks for lies on fixed lines and fixed cell sizes,
//! so that passages in the same waters ask for the same chart blocks.

use isochrone::config::{BoatModel, Config};
use isochrone::geo::LatLon;
use isochrone::hazards::{CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck};
use isochrone::mask::{MAX_MASK_CELLS, Mask};
use isochrone::result::NoControl;
use isochrone::run::{End, Request, route};
use isochrone::weather::{Coverage, Waves, Weather};
use polar::{Boat, Polar};
use std::cell::Cell;
use std::path::PathBuf;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

struct Calm;

impl Weather for Calm {
    fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, _: i64, _: bool) -> Coverage {
        Coverage::Covered
    }
}

/// Keeps what the mask was asked for.
#[derive(Default)]
struct Capture(Cell<Option<MaskRequest>>);

impl Hazards for Capture {
    fn check_segments(&self, _: &[Segment], _: &CheckOptions) -> Vec<SegmentCheck> {
        Vec::new()
    }
    fn mask(&self, request: &MaskRequest) -> Option<Mask> {
        self.0.set(Some(*request));
        None
    }
}

fn boat() -> BoatModel {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/polars/flat-6kn.pol");
    let bytes = std::fs::read(path).expect("polar file");
    BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes("flat-6kn.pol", &bytes).expect("polar")],
    })
}

/// The request `route` makes, and the start and end as it sees them.
fn asked(start: LatLon, end: End) -> Option<MaskRequest> {
    let mut req = Request::new(start, start, 0, Config::new(boat())).with_end(end);
    req.max_steps = 1;
    let got = Capture::default();
    // only the request matters, not how the run ends
    let _ = route(&req, &Calm, &got, &mut NoControl);
    got.0.get()
}

struct Rng(u64);

impl Rng {
    fn between(&mut self, a: f64, b: f64) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        a + (b - a) * ((self.0 >> 11) as f64 / (1u64 << 53) as f64)
    }
}

fn wrap(lon: f64) -> f64 {
    (lon + 180.0).rem_euclid(360.0) - 180.0
}

const LADDER: [f64; 8] = [0.01, 0.0125, 0.02, 0.025, 0.05, 0.1, 0.25, 0.5];

/// The box as it was before the grid was fixed: south, west, north, east.
/// The margin is the passage's size, at least half a degree.
fn free_box(points: &[LatLon]) -> [f64; 4] {
    // longitudes the near way round from the first
    let lon0 = points[0].lon_deg;
    let lons: Vec<f64> = points
        .iter()
        .map(|p| lon0 + wrap(p.lon_deg - lon0))
        .collect();
    let min = |v: &mut dyn Iterator<Item = f64>| v.fold(f64::INFINITY, f64::min);
    let max = |v: &mut dyn Iterator<Item = f64>| v.fold(f64::NEG_INFINITY, f64::max);
    let (s, n) = (
        min(&mut points.iter().map(|p| p.lat_deg)),
        max(&mut points.iter().map(|p| p.lat_deg)),
    );
    let (w, e) = (
        min(&mut lons.iter().copied()),
        max(&mut lons.iter().copied()),
    );
    let k = ((s + n) / 2.0).to_radians().cos().max(0.05);
    let margin = (n - s).max((e - w) * k).max(0.5);
    [
        (s - margin).max(-89.9),
        w - margin / k,
        (n + margin).min(89.9),
        e + margin / k,
    ]
}

/// `points`: the passage's ends, then an end line's.
fn check(r: &MaskRequest, points: &[LatLon], what: &str) {
    let [s, w, n, e] = free_box(points);
    let cell = r.cell_deg;
    assert!(LADDER.contains(&cell), "{what}: {r:?}");
    let want = (n - s).max(e - w) / 100.0;
    let first = [
        (0.01125, 0.01),
        (0.01625, 0.0125),
        (0.0225, 0.02),
        (0.0375, 0.025),
    ]
    .iter()
    .find(|(up_to, _)| want <= *up_to)
    .map_or(0.05, |(_, cell)| *cell);
    let count = |c: f64| ((n - s) / c).round() * ((e - w) / c).round();
    if count(first) <= MAX_MASK_CELLS as f64 * 0.99 {
        assert_eq!(cell, first, "{what}: {r:?}");
    }
    // on cell lines, counted from 0 degrees
    for x in [r.south_deg, r.west_deg, r.north_deg, r.east_deg] {
        assert!(
            (x / cell - (x / cell).round()).abs() < 1e-6,
            "{what}: {r:?}"
        );
    }
    // and no more than half a cell from the free box, in any lap
    let near = |a: f64, b: f64| wrap(a - b).abs() <= cell / 2.0 + 1e-9;
    assert!(
        (r.south_deg - s).abs() <= cell / 2.0 + 1e-9,
        "{what}: {r:?} {s}"
    );
    assert!(
        (r.north_deg - n).abs() <= cell / 2.0 + 1e-9,
        "{what}: {r:?} {n}"
    );
    assert!(near(r.west_deg, w), "{what}: {r:?} {w}");
    assert!(near(r.east_deg, e), "{what}: {r:?} {e}");
    let cells =
        ((r.north_deg - r.south_deg) / cell).round() * ((r.east_deg - r.west_deg) / cell).round();
    assert!(cells <= MAX_MASK_CELLS as f64, "{what}: {r:?}");
}

#[test]
fn every_passage_asks_its_box_on_cell_lines_with_a_cell_from_the_ladder() {
    let mut rng = Rng(1);
    let mut seen = Vec::new();
    for case in 0..600 {
        let size = [0.02, 0.3, 1.0, 4.0, 15.0][case % 5];
        let lat = match case % 3 {
            0 => rng.between(-89.0, -80.0),
            1 => rng.between(80.0, 89.0),
            _ => rng.between(-60.0, 60.0),
        };
        let lon = match case % 4 {
            0 => 180.0 - rng.between(0.0, size),
            1 => -180.0 + rng.between(0.0, size),
            _ => rng.between(-170.0, 170.0),
        };
        let a = ll(lat, wrap(lon));
        let near = |rng: &mut Rng| {
            ll(
                (lat + rng.between(-size, size) / 4.0).clamp(-89.2, 89.2),
                wrap(lon + rng.between(-size, size)),
            )
        };
        let b = near(&mut rng);
        let what = format!("case {case}: {a:?} {b:?}");
        let r = asked(a, End::Point(b)).expect(&what);
        check(&r, &[a, b], &what);
        seen.push(r.cell_deg);

        // to a line: its ends are inside too
        let (p, q) = (near(&mut rng), near(&mut rng));
        let end = End::Line {
            a: p,
            b: q,
            forward_deg: 90.0,
        };
        if let Some(r) = asked(a, end) {
            check(&r, &[a, p, q], &format!("{what} line {p:?} {q:?}"));
        }
    }
    for cell in [0.01, 0.0125, 0.02, 0.025, 0.05] {
        assert!(seen.contains(&cell), "{cell} never asked");
    }
}

#[test]
fn a_very_wide_passage_gets_a_coarser_cell_from_the_ladder() {
    let (a, b) = (ll(-40.0, -100.0), ll(40.0, 20.0));
    let r = asked(a, End::Point(b)).expect("a mask");
    check(&r, &[a, b], "wide");
    assert!(r.cell_deg >= 0.1, "{r:?}");
}
