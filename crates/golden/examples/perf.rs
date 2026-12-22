// SPDX-License-Identifier: GPL-3.0-or-later
//! Task A12 (design §7.2): the three timing cases, one at a time, on the
//! host. `cargo run --release -p golden --example perf -- coastal|coast300|passage|ocean`
//! prints the wall time and the Work counts. Only a guide: a budget tablet
//! is about 6–12 times slower (see `docs/perf-notes.md`).

use isochrone::config::{BoatModel, Config, Step};
use isochrone::fake_hazards::FakeHazards;
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use isochrone::hazards::{Hazards, NoHazards};
use isochrone::result::NoControl;
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar};
use std::path::PathBuf;
use std::time::Instant;

const T0: i64 = 1_798_761_600_000;
const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

/// Wind of 12–16 kn from the west-south-west, veering a little with place
/// and time, hourly steps every `every_h` hours for `hours`.
fn wind(bbox: [f64; 4], res_deg: f64, hours: usize, every_h: usize) -> GridWeather {
    let cols = ((bbox[3] - bbox[1]) / res_deg).round() as u32 + 1;
    let rows = ((bbox[2] - bbox[0]) / res_deg).round() as u32 + 1;
    let n = hours / every_h + 1;
    let mut values = Vec::with_capacity(2 * n * (cols * rows) as usize);
    for k in 0..n {
        for c in 0..2 {
            for r in 0..rows {
                for q in 0..cols {
                    let la = bbox[0] + r as f64 * res_deg;
                    let lo = bbox[1] + q as f64 * res_deg;
                    let from = (250.0 + 0.3 * lo + 0.5 * la + 1.5 * (k * every_h) as f64 / 6.0)
                        .to_radians();
                    let kn = 14.0 + 2.0 * (0.2 * la).sin();
                    let ms = kn * 0.514444;
                    let (u, v) = (-ms * from.sin(), -ms * from.cos());
                    values.push([u, v][c] as f32);
                }
            }
        }
    }
    let times = (0..n as i64)
        .map(|k| T0 + k * every_h as i64 * HOUR_MS)
        .collect();
    let g = Grid::new(Quantity::Wind, bbox, cols, rows, times, values).expect("grid");
    GridWeather::new(g).expect("weather")
}

fn rect(lat0: f64, lon0: f64, lat1: f64, lon1: f64) -> String {
    format!("[[{lon0},{lat0}],[{lon1},{lat0}],[{lon1},{lat1}],[{lon0},{lat1}],[{lon0},{lat0}]]")
}

/// A coast with an island, a headland and a shoal in the way.
fn coastal_hazards() -> FakeHazards {
    let poly = |props: &str, ring: String| {
        format!(
            r#"{{"type":"Feature","properties":{props},"geometry":{{"type":"Polygon","coordinates":[{ring}]}}}}"#
        )
    };
    let feats = [
        poly(r#"{"kind":"land"}"#, rect(50.30, -5.12, 50.36, -4.95)), // island
        poly(r#"{"kind":"land"}"#, rect(50.45, -5.60, 50.52, -5.02)), // headland
        poly(r#"{"kind":"land"}"#, rect(49.80, -4.60, 51.00, -4.30)), // east coast
        poly(
            r#"{"kind":"depth","drval1_m":3.0}"#,
            rect(50.15, -5.35, 50.25, -5.15),
        ),
        poly(r#"{"kind":"coverage"}"#, rect(49.0, -7.0, 51.5, -4.0)),
    ];
    FakeHazards::from_geojson(&format!(
        r#"{{"type":"FeatureCollection","features":[{}]}}"#,
        feats.join(",")
    ))
    .expect("geojson")
}

/// A long coast with three headlands, two islets and a shoal off it.
fn long_coast_hazards() -> FakeHazards {
    let poly = |props: &str, ring: String| {
        format!(
            r#"{{"type":"Feature","properties":{props},"geometry":{{"type":"Polygon","coordinates":[{ring}]}}}}"#
        )
    };
    let land = r#"{"kind":"land"}"#;
    let feats = [
        poly(land, rect(45.0, -4.80, 52.0, -3.00)),   // the coast
        poly(land, rect(47.00, -5.40, 47.30, -4.80)), // headlands
        poly(land, rect(48.60, -5.60, 48.80, -4.80)),
        poly(land, rect(50.20, -5.50, 50.50, -4.80)),
        poly(land, rect(46.20, -5.70, 46.30, -5.50)), // islets
        poly(land, rect(49.40, -5.90, 49.50, -5.70)),
        poly(
            r#"{"kind":"depth","drval1_m":3.0}"#,
            rect(48.00, -6.20, 48.20, -5.90),
        ),
        poly(r#"{"kind":"coverage"}"#, rect(44.0, -12.0, 53.0, -2.0)),
    ];
    FakeHazards::from_geojson(&format!(
        r#"{{"type":"FeatureCollection","features":[{}]}}"#,
        feats.join(",")
    ))
    .expect("geojson")
}

/// The step and the points of the isochrones: median and most.
fn iso_stats(isos: &[isochrone::result::Isochrone]) {
    let mut pts: Vec<usize> = isos
        .iter()
        .map(|i| i.rings.iter().map(|r| r.points.len()).sum())
        .collect();
    pts.sort_unstable();
    let mut steps: Vec<f64> = isos.iter().map(|i| i.delta_s).collect();
    steps.sort_by(f64::total_cmp);
    if let (Some(&p), Some(&q)) = (pts.get(pts.len() / 2), pts.last()) {
        println!(
            "points per isochrone: median {p}, most {q}; step median {:.0} s",
            steps[steps.len() / 2]
        );
    }
}

fn main() {
    let case = std::env::args().nth(1).unwrap_or_default();
    let name = "cruiser-35ft.pol";
    let bytes = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/polars")
            .join(name),
    )
    .expect("polar");
    let boat = BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes(name, &bytes).expect("polar")],
    });
    let mut cfg = Config::new_route_defaults(boat);
    cfg.hazard.clearance_m = 185.2;
    let (start, end, w, hz, max_h): (LatLon, LatLon, GridWeather, Box<dyn Hazards>, f64) =
        match case.as_str() {
            // about 40 nm north through the hazards, one day, steps 5 min–3 h
            "coastal" => {
                let s = ll(49.95, -5.20);
                let e = ll(50.62, -5.25);
                (
                    s,
                    e,
                    wind([49.0, -7.0, 51.5, -4.0], 0.1, 36, 1),
                    Box::new(coastal_hazards()),
                    3.0,
                )
            }
            // 300 nm north along a coast with headlands, islets and a shoal
            "coast300" => {
                let s = ll(45.60, -5.95);
                let e = ll(50.60, -5.95);
                (
                    s,
                    e,
                    wind([44.0, -12.0, 53.0, -2.0], 0.25, 96, 3),
                    Box::new(long_coast_hazards()),
                    3.0,
                )
            }
            // 300 nm in open water, three days
            "passage" => {
                let s = ll(35.0, -40.0);
                let e = gc_destination(s, 80.0, 300.0);
                (
                    s,
                    e,
                    wind([25.0, -48.0, 45.0, -25.0], 0.25, 96, 3),
                    Box::new(NoHazards),
                    3.0,
                )
            }
            // 1,500 nm in open water, ten days
            "ocean" => {
                let s = ll(35.0, -60.0);
                let e = gc_destination(s, 80.0, 1500.0);
                (
                    s,
                    e,
                    wind([20.0, -70.0, 55.0, -5.0], 0.5, 12 * 24, 3),
                    Box::new(NoHazards),
                    3.0,
                )
            }
            _ => {
                eprintln!("usage: perf coastal|coast300|passage|ocean [min_step_min]");
                std::process::exit(2);
            }
        };
    cfg.step = Step::FollowWater {
        min_s: 60.0
            * std::env::args()
                .nth(2)
                .and_then(|a| a.parse::<f64>().ok())
                .unwrap_or(5.0),
        max_s: max_h * 3600.0,
    };
    let dist = gc_inverse(start, end).1;
    let mut req = Request::new(start, end, T0, cfg);
    // `PERF_OLD=1`: the fine fan within two longest steps and no raised
    // shortest step, as before the work in docs/perf-notes.md
    if std::env::var("PERF_OLD").is_ok() {
        req.fine_reach_steps = f64::INFINITY;
        req.step_floor_isochrones = f64::INFINITY;
    }
    if let Some(n) = std::env::var("MAX_POINTS")
        .ok()
        .and_then(|x| x.parse().ok())
    {
        req.max_points = n;
    }
    let t = Instant::now();
    let out = match route(&req, &w, hz.as_ref(), &mut NoControl) {
        Ok(o) => o,
        Err(isochrone::result::Error::TooBig {
            step,
            needed_bytes,
            limit_bytes,
            partial,
        }) => {
            iso_stats(&partial.isochrones);
            println!(
                "case {case}: out of memory budget at isochrone {step}: needs {} MiB, limit {} MiB, after {:.2} s",
                needed_bytes >> 20,
                limit_bytes >> 20,
                t.elapsed().as_secs_f64()
            );
            return;
        }
        Err(e) => panic!("a run: {e:?}"),
    };
    let secs = t.elapsed().as_secs_f64();
    iso_stats(&out.isochrones);
    println!("case {case}: distance {dist:.0} nm, {:?}", out.finish);
    println!("wall {secs:.2} s");
    println!("work {:?}", out.work);
    println!(
        "arrival {:?} h, route points {}, warnings {}",
        out.arrival_ms.map(|a| (a - T0) as f64 / HOUR_MS as f64),
        out.route.len(),
        out.warnings.len()
    );
}
