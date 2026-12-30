// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A9 tests: the fake chart engine itself (classes, first failing
// point, the base-map rule).

use isochrone::fake_hazards::FakeHazards;
use isochrone::geo::{LatLon, gc_inverse};
use isochrone::hazards::{CheckOptions, Hazards, Segment, SegmentClass};

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn seg(a: LatLon, b: LatLon) -> Segment {
    Segment { from: a, to: b }
}

fn o(min_depth_m: f64, clearance_m: f64) -> CheckOptions {
    CheckOptions {
        min_depth_m,
        clearance_m,
    }
}

/// A shoal (1.5 m) from 50.10 to 50.20 N and a rock-bound island from
/// 50.30 N, a wreck at 50.05, the whole thing charted except north of 50.5.
const WORLD: &str = r#"{"type":"FeatureCollection","features":[
 {"type":"Feature","properties":{"kind":"depth","drval1_m":1.5},
  "geometry":{"type":"Polygon","coordinates":[[[-5.1,50.10],[-4.9,50.10],[-4.9,50.20],[-5.1,50.20],[-5.1,50.10]]]}},
 {"type":"Feature","properties":{"kind":"land","source":"vector"},
  "geometry":{"type":"Polygon","coordinates":[[[-5.1,50.30],[-4.9,50.30],[-4.9,50.40],[-5.1,50.40],[-5.1,50.30]]]}},
 {"type":"Feature","properties":{"kind":"danger","depth_m":0.5},
  "geometry":{"type":"Point","coordinates":[-5.0,50.05]}},
 {"type":"Feature","properties":{"kind":"coverage"},
  "geometry":{"type":"Polygon","coordinates":[[[-6.0,49.0],[-4.0,49.0],[-4.0,50.5],[-6.0,50.5],[-6.0,49.0]]]}}
]}"#;

fn world() -> FakeHazards {
    FakeHazards::from_geojson(WORLD).expect("geojson")
}

#[test]
fn classes_land_shallow_unknown_clear_and_the_worst_wins() {
    let hz = world();
    let one = |a: LatLon, b: LatLon, d: f64| hz.check_segments(&[seg(a, b)], &o(d, 0.0))[0];
    // open charted water
    assert_eq!(
        one(ll(49.5, -5.0), ll(49.9, -5.0), 3.0).class,
        SegmentClass::Clear
    );
    // over the shoal: shallow for 3 m, fine for 1 m
    assert_eq!(
        one(ll(50.08, -5.05), ll(50.25, -5.05), 3.0).class,
        SegmentClass::Shallow
    );
    assert_eq!(
        one(ll(50.12, -5.05), ll(50.18, -5.05), 1.0).class,
        SegmentClass::Clear
    );
    // into the island: land
    assert_eq!(
        one(ll(50.25, -5.0), ll(50.35, -5.0), 0.0).class,
        SegmentClass::Land
    );
    // past the end of the chart: unknown
    assert_eq!(
        one(ll(50.45, -5.5), ll(50.6, -5.5), 0.0).class,
        SegmentClass::Unknown
    );
    // shallow and land on one leg: land
    assert_eq!(
        one(ll(50.08, -5.0), ll(50.35, -5.0), 3.0).class,
        SegmentClass::Land
    );
    // shallow and unknown: shallow; unknown never reads as clear
    assert_eq!(
        one(ll(50.15, -5.5), ll(50.15, -3.5), 3.0).class,
        SegmentClass::Shallow
    );
    assert_ne!(
        one(ll(50.45, -5.5), ll(50.6, -5.5), 0.0).class,
        SegmentClass::Clear
    );
}

#[test]
fn first_failure_is_where_the_reported_class_begins() {
    let hz = world();
    // south to north at 5.05°W: the shoal starts at 50.10, land at 50.30
    let s = seg(ll(50.0, -5.05), ll(50.35, -5.05));
    let r = hz.check_segments(&[s], &o(3.0, 0.0))[0];
    assert_eq!(r.class, SegmentClass::Land);
    let at = r.first_failure.expect("a point");
    // the land, not the earlier shoal
    assert!((at.lat_deg - 50.30).abs() < 1e-6, "{at:?}");
    // the shoal alone: its entry
    let r = hz.check_segments(&[seg(ll(50.0, -5.05), ll(50.25, -5.05))], &o(3.0, 0.0))[0];
    assert_eq!(r.class, SegmentClass::Shallow);
    assert!((r.first_failure.unwrap().lat_deg - 50.10).abs() < 1e-6);
    // going the other way, from the north: where it is reached first
    let r = hz.check_segments(&[seg(ll(50.25, -5.05), ll(50.0, -5.05))], &o(3.0, 0.0))[0];
    assert!((r.first_failure.unwrap().lat_deg - 50.20).abs() < 1e-6);
    // unknown: where the chart stops
    let r = hz.check_segments(&[seg(ll(50.45, -5.5), ll(50.6, -5.5))], &o(0.0, 0.0))[0];
    assert_eq!(r.class, SegmentClass::Unknown);
    assert!((r.first_failure.unwrap().lat_deg - 50.5).abs() < 1e-6);
    // clear: no point
    assert_eq!(
        hz.check_segments(&[seg(ll(49.5, -5.0), ll(49.9, -5.0))], &o(3.0, 0.0))[0].first_failure,
        None
    );
}

#[test]
fn a_point_danger_is_met_inside_the_clearance_and_only_if_shallow_enough() {
    let hz = world();
    // passes 0.3 nm east of the wreck (50.05 N, 5.0 W; 0.5 m deep)
    let east = 0.3 / 60.0 / 50.05f64.to_radians().cos();
    let s = seg(ll(50.0, -5.0 + east), ll(50.1, -5.0 + east));
    // 0.1 nm clearance: clear. 0.5 nm: shallow, and the point is where it
    // first comes within 0.5 nm
    assert_eq!(
        hz.check_segments(&[s], &o(1.0, 185.2))[0].class,
        SegmentClass::Clear
    );
    let r = hz.check_segments(&[s], &o(1.0, 926.0))[0];
    assert_eq!(r.class, SegmentClass::Shallow);
    let at = r.first_failure.unwrap();
    assert!(
        (gc_inverse(at, ll(50.05, -5.0)).1 - 0.5).abs() < 0.01,
        "{at:?}"
    );
    // a boat that needs only 0.3 m is not troubled by a rock 0.5 m down
    assert_eq!(
        hz.check_segments(&[s], &o(0.3, 926.0))[0].class,
        SegmentClass::Clear
    );
}

#[test]
fn clearance_applies_to_land_and_base_map_land_gets_2_nm() {
    let vector = world();
    let base = FakeHazards::from_geojson(&WORLD.replace("\"vector\"", "\"basemap\"")).unwrap();
    // 1 nm south of the island's south coast, going east-west
    let south = 50.30 - 1.0 / 60.0;
    let s = seg(ll(south, -5.3), ll(south, -4.7));
    assert_eq!(
        vector.check_segments(&[s], &o(0.0, 185.2))[0].class,
        SegmentClass::Clear
    );
    // a clearance of 1.5 nm touches it
    assert_eq!(
        vector.check_segments(&[s], &o(0.0, 2778.0))[0].class,
        SegmentClass::Land
    );
    // base map: 2 nm whatever the setting
    assert_eq!(
        base.check_segments(&[s], &o(0.0, 0.0))[0].class,
        SegmentClass::Land
    );
    let s2 = seg(ll(50.30 - 2.1 / 60.0, -5.3), ll(50.30 - 2.1 / 60.0, -4.7));
    assert_eq!(
        base.check_segments(&[s2], &o(0.0, 0.0))[0].class,
        SegmentClass::Clear
    );
    // the land distance helper agrees
    assert!((vector.land_distance_nm(s) - 1.0).abs() < 0.01);
}

#[test]
fn geojson_that_is_wrong_is_an_error_not_a_panic() {
    for bad in [
        "",
        "[]",
        "{",
        r#"{"type":"FeatureCollection"}"#,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"kind":"land"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,1]]]}}]}"#,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"kind":"mystery"},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"kind":"land"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,1],[1,"x"]]]}}]}"#,
    ] {
        assert!(FakeHazards::from_geojson(bad).is_err(), "{bad}");
    }
    // very deep nesting is refused, not a stack overflow
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(FakeHazards::from_geojson(&deep).is_err());
}

#[test]
fn the_mask_of_an_area_over_the_antimeridian_has_land_where_the_land_is() {
    use isochrone::hazards::{Cell, MaskRequest};
    // land from 180.2 to 180.5 (written -179.8 to -179.5), and a mask that
    // runs from 179E to 181E, so its eastern half is written in the west
    let land = r#"{"type":"FeatureCollection","features":[
     {"type":"Feature","properties":{"kind":"land","source":"vector"},
      "geometry":{"type":"Polygon","coordinates":[[[-179.8,10.0],[-179.5,10.0],[-179.5,10.5],[-179.8,10.5],[-179.8,10.0]]]}}]}"#;
    let hz = FakeHazards::from_geojson(land).expect("geojson");
    let m = hz
        .mask(&MaskRequest {
            south_deg: 9.0,
            west_deg: 179.0,
            north_deg: 11.0,
            east_deg: 181.0,
            cell_deg: 0.1,
            options: o(0.0, 0.0),
            passage: (
                isochrone::geo::LatLon {
                    lat_deg: 9.0,
                    lon_deg: 179.0,
                },
                isochrone::geo::LatLon {
                    lat_deg: 11.0,
                    lon_deg: 181.0,
                },
            ),
        })
        .expect("mask");
    let at = |lat, lon| {
        let (c, r) = m.cell_at(ll(lat, lon)).expect("inside");
        m.get(c, r).unwrap()
    };
    assert_eq!(at(10.25, -179.65), Cell::Land, "inside the land");
    assert_eq!(
        at(10.25, 179.5),
        Cell::Open,
        "the same longitude, written east, is not land"
    );
    assert_eq!(at(9.5, -179.65), Cell::Open, "south of it");
}
