// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A9 tests (design §9.4): the step that follows the water, the safety
// mask, and the land and depth check, against `FakeHazards`. No classic
// reference exists for any of it.

use isochrone::config::{BoatModel, Config, Step};
use isochrone::fake_hazards::FakeHazards;
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use isochrone::hazards::{CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass};
use isochrone::mask::Mask;
use isochrone::result::{Finish, NoControl, Outcome, Warning};
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar};
use std::cell::Cell;
use std::path::PathBuf;

const T0: i64 = 1_798_761_600_000; // 2027-01-01T00:00:00Z
const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

fn flat_boat() -> BoatModel {
    let name = "flat-6kn.pol";
    let bytes = std::fs::read(testdata().join("polars").join(name)).expect("polar file");
    BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes(name, &bytes).expect("polar")],
    })
}

/// 6 m/s from the east over 47–53°N, 9°W–0°, hourly for `hours`.
fn wind(hours: usize) -> GridWeather {
    let (cols, rows) = (41u32, 41u32);
    let (u, v) = (-6.0f64, 0.0f64);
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

fn follow_water() -> Step {
    Step::FollowWater {
        min_s: 300.0,
        max_s: 10_800.0,
    }
}

fn config(start: LatLon, end: LatLon, step: Step) -> Config {
    let mut cfg = Config::new(flat_boat());
    cfg.by_deg = 10.0;
    cfg.hazard.clearance_m = 185.2;
    cfg.step = step;
    cfg.set_route(start, end);
    cfg
}

fn run(start: LatLon, end: LatLon, cfg: Config, w: &GridWeather, hz: &dyn Hazards) -> Outcome {
    let req = Request::new(start, end, T0, cfg);
    route(&req, w, hz, &mut NoControl).expect("a run")
}

// ---------------------------------------------------------- GeoJSON ----

/// A polygon feature: `ring` is (lat, lon) pairs; closed here.
fn polygon(props: &str, ring: &[(f64, f64)]) -> String {
    polygon_with_holes(props, &[ring])
}

/// The first ring is the outside, the rest are holes.
fn polygon_with_holes(props: &str, rings: &[&[(f64, f64)]]) -> String {
    let rings: Vec<String> = rings
        .iter()
        .map(|r| {
            let mut pts: Vec<String> = r.iter().map(|&(la, lo)| format!("[{lo},{la}]")).collect();
            pts.push(pts[0].clone());
            format!("[{}]", pts.join(","))
        })
        .collect();
    format!(
        r#"{{"type":"Feature","properties":{props},"geometry":{{"type":"Polygon","coordinates":[{}]}}}}"#,
        rings.join(",")
    )
}

fn rect(lat0: f64, lon0: f64, lat1: f64, lon1: f64) -> Vec<(f64, f64)> {
    vec![(lat0, lon0), (lat0, lon1), (lat1, lon1), (lat1, lon0)]
}

fn collection(features: &[String]) -> String {
    format!(
        r#"{{"type":"FeatureCollection","features":[{}]}}"#,
        features.join(",")
    )
}

fn fake(features: &[String]) -> FakeHazards {
    FakeHazards::from_geojson(&collection(features)).expect("geojson")
}

const LAND: &str = r#"{"kind":"land","source":"vector"}"#;
const BASEMAP_LAND: &str = r#"{"kind":"land","source":"basemap"}"#;

fn legs(out: &Outcome) -> Vec<Segment> {
    out.route
        .windows(2)
        .map(|p| Segment {
            from: p[0].at,
            to: p[1].at,
        })
        .collect()
}

fn options(min_depth_m: f64) -> CheckOptions {
    CheckOptions {
        min_depth_m,
        clearance_m: 185.2,
    }
}

// ---------------------------------------------------------- scenarios ----

/// A wall of land 12 nm thick across the way, with one channel 0.3 nm
/// wide through it on a bearing of 10°. Start and end are 45 nm off it.
fn channel_world() -> (FakeHazards, LatLon, LatLon) {
    let w = 0.3 / 60.0 / 50f64.to_radians().cos(); // the channel's width in degrees of longitude
    let shift = 12.0 * 10f64.to_radians().tan() / 60.0 / 50f64.to_radians().cos();
    let west = vec![
        (49.9, -9.5),
        (49.9, -5.0 - w / 2.0),
        (50.1, -5.0 + shift - w / 2.0),
        (50.1, -9.5),
    ];
    let east = vec![
        (49.9, -5.0 + w / 2.0),
        (49.9, -0.5),
        (50.1, -0.5),
        (50.1, -5.0 + shift + w / 2.0),
    ];
    let hz = fake(&[polygon(LAND, &west), polygon(LAND, &east)]);
    (hz, ll(49.15, -5.0), ll(50.85, -5.0 + shift))
}

#[test]
fn channel_0_3_nm_found_with_follow_water_missed_with_fixed_1h() {
    let (hz, start, end) = channel_world();
    let w = wind(60);
    let followed = run(start, end, config(start, end, follow_water()), &w, &hz);
    assert_eq!(followed.finish, Finish::Reached, "{:?}", followed.finish);
    // every leg of the route is clear, and it crosses the wall
    for s in legs(&followed) {
        let c = hz.check_segments(&[s], &options(0.0))[0];
        assert_eq!(c.class, SegmentClass::Clear, "{s:?}");
    }
    assert!(
        followed
            .route
            .iter()
            .any(|p| p.at.lat_deg > 49.9 && p.at.lat_deg < 50.1),
        "no route point inside the channel"
    );
    // a fixed 1 h step cannot thread it
    let fixed = run(start, end, config(start, end, Step::Fixed(3600.0)), &w, &hz);
    assert_ne!(fixed.finish, Finish::Reached, "fixed 1 h got through");
}

/// A basin 2 nm across, open to the north, in a coast.
fn harbour_world() -> (FakeHazards, LatLon) {
    // basin: 50.00..50.0333 N, about 2 nm wide, round 5°W
    let wlon = 1.0 / 60.0 / 50f64.to_radians().cos();
    let feats = [
        polygon(
            LAND,
            &rect(49.95, -5.0 - wlon - 0.05, 50.0, -5.0 + wlon + 0.05),
        ),
        polygon(LAND, &rect(50.0, -5.0 - wlon - 0.05, 50.0333, -5.0 - wlon)),
        polygon(LAND, &rect(50.0, -5.0 + wlon, 50.0333, -5.0 + wlon + 0.05)),
    ];
    (fake(&feats), ll(50.0167, -5.0))
}

#[test]
fn first_steps_near_harbour_under_20_min() {
    let (hz, start) = harbour_world();
    let end = gc_destination(start, 0.0, 60.0);
    let w = wind(40);
    let out = run(start, end, config(start, end, follow_water()), &w, &hz);
    assert_eq!(out.finish, Finish::Reached, "{:?}", out.finish);
    for (i, iso) in out.isochrones.iter().take(4).enumerate() {
        assert!(
            iso.delta_s < 1200.0,
            "isochrone {i} steps {} s, not under 20 min",
            iso.delta_s
        );
    }
    // the same passage from open water starts with the classic's 10% of the
    // longest step; the harbour does better than that: it is the water
    // that shortens the step, not the classic rule
    let open = ll(51.0, -5.0);
    let open_end = gc_destination(open, 0.0, 60.0);
    let far = fake(&[polygon(LAND, &rect(52.5, -2.0, 52.9, -1.0))]);
    let out_open = run(
        open,
        open_end,
        config(open, open_end, follow_water()),
        &w,
        &far,
    );
    assert_eq!(out_open.isochrones[0].delta_s, 1080.0);
    assert_eq!(out.isochrones[0].delta_s, 300.0);
}

#[test]
fn open_water_fewer_steps_than_fixed_1h_arrival_within_1_percent() {
    let start = ll(49.0, -5.0);
    let end = ll(51.5, -5.0); // 150 nm due north
    let w = wind(60);
    // land a long way off, so there is a mask and a distance grid
    let hz = fake(&[polygon(LAND, &rect(50.0, -1.5, 51.0, -1.0))]);
    let followed = run(start, end, config(start, end, follow_water()), &w, &hz);
    let fixed = run(start, end, config(start, end, Step::Fixed(3600.0)), &w, &hz);
    assert_eq!(followed.finish, Finish::Reached);
    assert_eq!(fixed.finish, Finish::Reached);
    assert!(
        followed.isochrones.len() < fixed.isochrones.len(),
        "{} steps against {}",
        followed.isochrones.len(),
        fixed.isochrones.len()
    );
    let a = followed.arrival_ms.expect("arrival") - T0;
    let b = fixed.arrival_ms.expect("arrival") - T0;
    assert!(
        ((a - b) as f64).abs() / (b as f64) < 0.01,
        "arrival {a} ms against {b} ms"
    );
    // a longer step is used in the open: some isochrone steps over 1 h
    assert!(followed.isochrones.iter().any(|i| i.delta_s > 3600.0));
}

fn shoal_world() -> (FakeHazards, LatLon, LatLon) {
    let shoal = polygon(
        r#"{"kind":"depth","drval1_m":1.5}"#,
        &rect(49.95, -5.3, 50.05, -4.7),
    );
    (fake(&[shoal]), ll(49.0, -5.0), ll(51.0, -5.0))
}

#[test]
fn shoal_shallower_than_depth_avoided() {
    let (hz, start, end) = shoal_world();
    let w = wind(60);
    // a boat that draws 1 m goes straight over it
    let mut cfg = config(start, end, follow_water());
    cfg.hazard.min_depth_m = 1.0;
    let over = run(start, end, cfg, &w, &hz);
    assert_eq!(over.finish, Finish::Reached);
    assert_eq!(over.counts.shallow, 0);
    // one that needs 3 m goes round
    let mut cfg = config(start, end, follow_water());
    cfg.hazard.min_depth_m = 3.0;
    let round = run(start, end, cfg, &w, &hz);
    assert_eq!(round.finish, Finish::Reached);
    assert!(round.counts.shallow > 0, "{:?}", round.counts);
    assert!(round.arrival_ms > over.arrival_ms, "no detour");
    for s in legs(&round) {
        let c = hz.check_segments(&[s], &options(3.0))[0];
        assert_eq!(c.class, SegmentClass::Clear, "{s:?}");
    }
    let rc = round.route_check.as_ref().expect("a route check");
    assert!(rc.complete && rc.first_failure.is_none(), "{rc:?}");
    assert_eq!(rc.min_depth_m, 3.0);
    // the chart's safety depth is the default (G17 (d)): same detour with
    // the setting left at 0
    let hz3 = hz.clone().with_safety_depth_m(3.0);
    let via_chart = run(start, end, config(start, end, follow_water()), &w, &hz3);
    assert_eq!(via_chart.arrival_ms, round.arrival_ms);
    assert_eq!(
        via_chart.route_check.as_ref().expect("check").min_depth_m,
        3.0
    );
    // the setting can raise it, never lower it
    let mut cfg = config(start, end, follow_water());
    cfg.hazard.min_depth_m = 1.0;
    let raised = run(start, end, cfg, &w, &hz3);
    assert_eq!(raised.route_check.as_ref().expect("check").min_depth_m, 3.0);
}

/// Charted everywhere except a band across the way.
fn unknown_world() -> (FakeHazards, LatLon, LatLon) {
    let outer = rect(48.0, -7.0, 52.0, -3.0);
    let band = rect(49.95, -7.0, 50.05, -3.0);
    // the band touches the edge, so it is a notch: two coverage pieces
    let _ = (&outer, &band);
    let south = polygon(r#"{"kind":"coverage"}"#, &rect(48.0, -7.0, 49.95, -3.0));
    let north = polygon(r#"{"kind":"coverage"}"#, &rect(50.05, -7.0, 52.0, -3.0));
    (fake(&[south, north]), ll(49.0, -5.0), ll(51.0, -5.0))
}

#[test]
fn unknown_kept_and_listed() {
    let (hz, start, end) = unknown_world();
    let w = wind(60);
    let out = run(start, end, config(start, end, follow_water()), &w, &hz);
    assert_eq!(out.finish, Finish::Reached);
    let flagged = out.route.iter().filter(|p| p.depth_unchecked).count() as u32;
    assert!(flagged > 0, "nothing listed as unchecked");
    assert!(
        out.warnings
            .contains(&Warning::DepthNotChecked { legs: flagged })
    );
    assert_eq!(out.counts.unknown_depth, 0);
    // kept, not avoided: about as quick as with everything charted (the
    // steps differ, so the arrival does by a little), and it crosses the band
    let free = run(
        start,
        end,
        config(start, end, follow_water()),
        &w,
        &fake(&[]),
    );
    let (a, b) = (out.arrival_ms.unwrap() - T0, free.arrival_ms.unwrap() - T0);
    assert!(
        ((a - b) as f64).abs() / (b as f64) < 0.02,
        "{a} against {b}"
    );
    assert!(
        out.route
            .windows(2)
            .any(|p| p[0].at.lat_deg < 49.95 && p[1].at.lat_deg > 50.05
                || p[0].at.lat_deg < 50.05 && p[1].at.lat_deg > 49.95),
        "the route does not cross the band"
    );
    let rc = out.route_check.as_ref().expect("check");
    assert_eq!(rc.unchecked_legs, flagged);
    assert!(rc.first_failure.is_none());
}

#[test]
fn unknown_avoided_with_setting() {
    let (hz, start, end) = unknown_world();
    let w = wind(60);
    let kept = run(start, end, config(start, end, follow_water()), &w, &hz);
    let mut cfg = config(start, end, follow_water());
    cfg.hazard.avoid_unknown = true;
    let out = run(start, end, cfg, &w, &hz);
    // there is no way round a band that spans the chart: the run cannot get
    // through, and says why
    assert_ne!(out.finish, Finish::Reached);
    assert!(out.counts.unknown_depth > 0, "{:?}", out.counts);
    assert!(out.route.iter().all(|p| !p.depth_unchecked));
    // and with a gap in the band the route finds it
    let gap_south = polygon(r#"{"kind":"coverage"}"#, &rect(48.0, -7.0, 49.95, -3.0));
    let gap_north = polygon(r#"{"kind":"coverage"}"#, &rect(50.05, -7.0, 52.0, -3.0));
    let gap = polygon(r#"{"kind":"coverage"}"#, &rect(49.9, -4.2, 50.1, -3.6));
    let hz2 = fake(&[gap_south, gap_north, gap]);
    let mut cfg = config(start, end, follow_water());
    cfg.hazard.avoid_unknown = true;
    let round = run(start, end, cfg, &w, &hz2);
    assert_eq!(round.finish, Finish::Reached, "{:?}", round.finish);
    assert!(round.route.iter().all(|p| !p.depth_unchecked));
    assert!(round.arrival_ms > kept.arrival_ms);
}

/// An islet about 2 km across on the straight line.
fn islet_world() -> (FakeHazards, LatLon, LatLon, LatLon) {
    let centre = ll(50.0, -5.0);
    let r_nm = 0.54; // 1 km
    let ring: Vec<(f64, f64)> = (0..8)
        .map(|i| {
            let p = gc_destination(centre, f64::from(i) * 45.0, r_nm);
            (p.lat_deg, p.lon_deg)
        })
        .collect();
    (
        fake(&[polygon(LAND, &ring)]),
        ll(49.0, -5.0),
        ll(51.0, -5.0),
        centre,
    )
}

/// A host whose mask says everything is open (a bad mask).
struct OpenMask<'a>(&'a FakeHazards);
impl Hazards for OpenMask<'_> {
    fn check_segments(&self, s: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
        self.0.check_segments(s, o)
    }
    fn mask(&self, r: &MaskRequest) -> Option<Mask> {
        let cols = ((r.east_deg - r.west_deg) / r.cell_deg).ceil() as u32;
        let rows = ((r.north_deg - r.south_deg) / r.cell_deg).ceil() as u32;
        let mut m = Mask::new(r.south_deg, r.west_deg, r.cell_deg, cols, rows).ok()?;
        for row in 0..rows {
            for col in 0..cols {
                m.set(col, row, isochrone::hazards::Cell::Open);
            }
        }
        Some(m)
    }
}

#[test]
fn islet_hit_even_inside_open_looking_cells() {
    let (hz, start, end, centre) = islet_world();
    let w = wind(60);
    // the fake's own mask never calls a cell with an islet in it open, even
    // when the islet is a small part of a big cell
    let req = MaskRequest {
        south_deg: 48.0,
        west_deg: -6.0,
        north_deg: 52.0,
        east_deg: -4.0,
        cell_deg: 0.05,
        options: options(0.0),
        passage: (
            isochrone::geo::LatLon {
                lat_deg: 48.0,
                lon_deg: -6.0,
            },
            isochrone::geo::LatLon {
                lat_deg: 52.0,
                lon_deg: -4.0,
            },
        ),
    };
    let m = hz.mask(&req).expect("a mask");
    let col = ((centre.lon_deg - m.west_deg()) / m.cell_deg()) as u32;
    let row = ((centre.lat_deg - m.south_deg()) / m.cell_deg()) as u32;
    assert_ne!(m.get(col, row), Some(isochrone::hazards::Cell::Open));
    // the run goes round it
    let out = run(start, end, config(start, end, follow_water()), &w, &hz);
    assert_eq!(out.finish, Finish::Reached);
    assert!(out.counts.land > 0, "{:?}", out.counts);
    for s in legs(&out) {
        assert_eq!(
            hz.check_segments(&[s], &options(0.0))[0].class,
            SegmentClass::Clear,
            "{s:?}"
        );
    }
    // with a mask that says open over the islet the route would cross it:
    // the islet is on the way, and it is the mask that keeps the run off it
    let bad = OpenMask(&hz);
    let blind = run(start, end, config(start, end, follow_water()), &w, &bad);
    assert!(
        legs(&blind)
            .iter()
            .any(|s| hz.check_segments(&[*s], &options(0.0))[0].class == SegmentClass::Land),
        "the blind run did not cross the islet"
    );
}

#[test]
fn final_route_check_names_first_failing_point() {
    let (hz, start, end, centre) = islet_world();
    let w = wind(60);
    // the bad mask lets the route cross the islet; the final check does
    // not use the mask
    let bad = OpenMask(&hz);
    let out = run(start, end, config(start, end, follow_water()), &w, &bad);
    let rc = out.route_check.as_ref().expect("a route check");
    let f = rc.first_failure.expect("the islet is on the route");
    assert_eq!(f.class, SegmentClass::Land);
    // the point named is where that leg first touches land, and the leg is
    // the first that does
    let ls = legs(&out);
    assert_eq!(ls[f.leg as usize].from, f.from);
    assert_eq!(ls[f.leg as usize].to, f.to);
    let want = hz.check_segments(&[ls[f.leg as usize]], &options(0.0))[0];
    assert_eq!(Some(f.at), want.first_failure);
    assert!(gc_inverse(f.at, centre).1 < 0.54 + 0.1 + 0.01, "{:?}", f.at);
    for s in &ls[..f.leg as usize] {
        assert_eq!(
            hz.check_segments(&[*s], &options(0.0))[0].class,
            SegmentClass::Clear
        );
    }
    assert!(out.warnings.iter().any(|w| matches!(
        w,
        Warning::RouteHitsHazard { leg, class: SegmentClass::Land, .. } if *leg == f.leg
    )));
    // finish is not changed by it
    assert_eq!(out.finish, Finish::Reached);
}

/// A peninsula with its south tip across the way, charted by vector or by
/// the base map only.
fn peninsula(props: &str) -> FakeHazards {
    fake(&[polygon(props, &rect(50.0, -5.1, 51.0, -4.9))])
}

fn nearest_land_nm(hz: &FakeHazards, out: &Outcome) -> f64 {
    legs(out)
        .iter()
        .map(|s| hz.land_distance_nm(*s))
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn base_map_coast_gets_2_nm() {
    let start = ll(50.5, -6.0);
    let end = ll(50.5, -4.0);
    let w = wind(60);
    let vector = peninsula(LAND);
    let basemap = peninsula(BASEMAP_LAND);
    let a = run(start, end, config(start, end, follow_water()), &w, &vector);
    let b = run(start, end, config(start, end, follow_water()), &w, &basemap);
    assert_eq!(a.finish, Finish::Reached, "{:?}", a.finish);
    assert_eq!(b.finish, Finish::Reached, "{:?}", b.finish);
    // charted by vector: the route may pass close
    let near = nearest_land_nm(&vector, &a);
    assert!(near < 2.0, "vector route kept {near} nm off");
    // base map only: never nearer than 2 nm
    let far = nearest_land_nm(&basemap, &b);
    assert!(far >= 2.0 - 1e-6, "base-map route came within {far} nm");
    assert!(b.arrival_ms > a.arrival_ms);
}

// -------------------------------------------------------- the mask ----

/// Counts what the run asks of the hazards.
struct Counting<'a> {
    inner: &'a FakeHazards,
    calls: Cell<u32>,
    segments: Cell<u64>,
    with_mask: bool,
}
impl Hazards for Counting<'_> {
    fn check_segments(&self, s: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
        self.calls.set(self.calls.get() + 1);
        self.segments.set(self.segments.get() + s.len() as u64);
        assert!(s.len() <= 10_000, "a batch of {}", s.len());
        self.inner.check_segments(s, o)
    }
    fn mask(&self, r: &MaskRequest) -> Option<Mask> {
        self.with_mask.then(|| self.inner.mask(r)).flatten()
    }
}

#[test]
fn mask_skips_check_segments_for_open_cells() {
    // land a long way off the route: the mask is open all along it
    let hz = fake(&[polygon(LAND, &rect(50.0, -1.5, 51.0, -1.0))]);
    let start = ll(49.0, -6.0);
    let end = ll(51.0, -6.0);
    let w = wind(60);
    // a fixed step, so both runs make the very same legs (the step that
    // follows the water would differ with no mask: no distances)
    let cfg = || config(start, end, Step::Fixed(3600.0));
    let with = Counting {
        inner: &hz,
        calls: Cell::new(0),
        segments: Cell::new(0),
        with_mask: true,
    };
    let out = run(start, end, cfg(), &w, &with);
    assert_eq!(out.finish, Finish::Reached);
    // only the final check of the route asked
    assert_eq!(with.calls.get(), 1, "calls");
    assert_eq!(with.segments.get(), out.route.len() as u64 - 1);
    assert_eq!(out.work.segments_asked, 0);
    assert!(out.work.segments_masked_open > 100);
    // the same run with no mask asks about every one of them
    let without = Counting {
        inner: &hz,
        calls: Cell::new(0),
        segments: Cell::new(0),
        with_mask: false,
    };
    let out2 = run(start, end, cfg(), &w, &without);
    assert!(without.calls.get() > 10, "{}", without.calls.get());
    assert_eq!(out2.work.segments_asked, out.work.segments_masked_open);
    assert_eq!(out2.work.segments_masked_open, 0);
    // and the mask changes nothing in the answer
    assert_eq!(out.arrival_ms, out2.arrival_ms);
    assert_eq!(out.route.len(), out2.route.len());
}

/// Writes down the options of every ask.
struct Recorder {
    depths: std::cell::RefCell<Vec<f64>>,
}
impl Hazards for Recorder {
    fn check_segments(&self, s: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
        self.depths.borrow_mut().push(o.min_depth_m);
        vec![SegmentCheck::CLEAR; s.len()]
    }
    fn mask(&self, r: &MaskRequest) -> Option<Mask> {
        self.depths.borrow_mut().push(r.options.min_depth_m);
        None
    }
}

#[test]
fn an_unlimited_depth_setting_is_a_large_depth_not_zero() {
    let (start, end) = (ll(49.0, -6.0), ll(49.5, -6.0));
    let w = wind(60);
    for setting in [f64::INFINITY, f64::NAN, 1e30] {
        let mut cfg = config(start, end, Step::Fixed(3600.0));
        cfg.hazard.min_depth_m = setting;
        let rec = Recorder {
            depths: std::cell::RefCell::new(Vec::new()),
        };
        run(start, end, cfg, &w, &rec);
        let seen = rec.depths.borrow();
        assert!(!seen.is_empty());
        assert!(
            seen.iter().all(|&d| d == 10_000.0),
            "setting {setting}: asked for {:?}",
            {
                let mut u = seen.clone();
                u.sort_by(f64::total_cmp);
                u.dedup();
                u
            }
        );
    }
}
