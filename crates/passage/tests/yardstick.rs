// SPDX-License-Identifier: GPL-3.0-or-later
//! Arrivals against the classic isochrone search with its own settings, on
//! drawn charts: never more than 1.5 % later. Trips of 20–150 nm over rocks and
//! shoals, with the wind on the beam, ahead and astern. A classic route that
//! can't be sailed as drawn is tacked where need be and sailed as ours are.
//!
//! `cargo test --release -p passage --test yardstick -- --include-ignored --nocapture`

mod common;

use common::charts::{Box4, Rng, TestCharts, ll, near_nm};
use common::go::{go, hours, sound};
use common::sky::{Ctl, Sky, T0, boat};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::hazards::CheckOptions;
use isochrone::motion::{Helm, LegEnd, Limits, Motion};
use isochrone::result::Finish;
use isochrone::run::{Request, route};
use passage::{Chart, Mended, mend};

/// The wind, off the bearing of the trip: reach, beat, run.
const WINDS: [(&str, f64); 3] = [("reach", 90.0), ("beat", 0.0), ("run", 180.0)];

/// Of the classic's route, mended by our own tacks where it can't be held: the
/// better those are, the harder this is to keep.
const MOST_LATER: f64 = 1.015;

fn trip(n: u64) -> (&'static str, LatLon, LatLon, TestCharts, Sky) {
    let mut r = Rng(n * 7919);
    let d = 20.0 + 130.0 * (n - 1) as f64 / 19.0;
    // at sea, clear of the coast
    let a = ll(r.between(12.0, 18.0), r.between(62.0, 66.0));
    let b = gc_destination(a, r.between(0.0, 360.0), d);
    let pad = 0.2 + d / 600.0;
    let area = Box4(
        a.lat_deg.min(b.lat_deg) - pad,
        a.lon_deg.min(b.lon_deg) - pad,
        a.lat_deg.max(b.lat_deg) + pad,
        a.lon_deg.max(b.lon_deg) + pad,
    );
    let mut charts = TestCharts::strewn(n, area, 20 + d as usize, 3 + d as usize / 20);
    let clear = |&(m, rad): &(LatLon, f64)| near_nm(m, a) > rad + 1.0 && near_nm(m, b) > rad + 1.0;
    charts.rocks.retain(clear);
    charts.shoals.retain(clear);
    let (name, off) = WINDS[(n % 3) as usize];
    let sky = Sky {
        from_deg: (gc_inverse(a, b).0 + off) % 360.0,
        kn: r.between(9.0, 20.0),
        swing_deg: 20.0,
        hours: 2000.0,
    };
    (name, a, b, charts, sky)
}

/// The hours a path takes sailed in 300 s slices, if it can be.
fn sailed(req: &Request, sky: &Sky, path: &[LatLon]) -> Option<f64> {
    let motion = Motion::new(&req.config, sky, Limits::Walls);
    let (mut at_ms, mut helm) = (
        T0,
        Helm {
            twa_deg: None,
            polar: None,
        },
    );
    for w in path.windows(2) {
        match motion.leg(w[0], w[1], at_ms, 300.0, helm) {
            LegEnd::Done(s) => (at_ms, helm) = (s.arrival_ms, s.end),
            _ => return None,
        }
    }
    Some((at_ms - T0) as f64 / 3.6e6)
}

fn run(trips: impl Iterator<Item = u64>) {
    let mut late = Vec::new();
    println!("trip    nm  wind   classic claims  sailed    new       new/classic");
    for n in trips {
        let (wind, a, b, charts, sky) = trip(n);
        let req = Request::new(a, b, T0, boat());
        let classic = route(&req, &sky, &charts, &mut Ctl::default()).expect("classic");
        let started = std::time::Instant::now();
        let (out, _, _) = go(&req, &sky, &charts);
        let s = started.elapsed().as_secs_f64();
        sound(&req, &sky, &charts, &out);
        let is = hours(&out, T0);
        if classic.finish != Finish::Reached {
            println!(
                "{n:4} {:5.0}  {wind:5}  no route                  {is:6.3} h",
                gc_distance_nm(a, b)
            );
            continue;
        }
        let claims = hours(&classic, T0);
        let theirs: Vec<LatLon> = classic.route.iter().map(|p| p.at).collect();
        // if not, the same route with tacks put where it can't be held
        let really = sailed(&req, &sky, &theirs).or_else(|| {
            let motion = Motion::new(&req.config, &sky, Limits::Walls);
            let options = CheckOptions {
                min_depth_m: req.config.hazard.min_depth_m,
                clearance_m: req.config.hazard.clearance_m,
            };
            let mut chart = Chart::new(&charts, options, false);
            match mend(&theirs, T0, &motion, &mut chart) {
                Ok(Mended::Route(path)) => sailed(&req, &sky, &path),
                _ => None,
            }
        });
        // a claim its own route does not make is no yardstick
        let beat = really.map_or(claims, |h| h.max(claims));
        println!(
            "{n:4} {:5.0}  {wind:5}  {claims:6.3} h        {}  {is:6.3} h  {:+.2} %  ({s:.1} s, {} points)",
            gc_distance_nm(a, b),
            really.map_or("    -   ".to_string(), |h| format!("{h:6.3} h")),
            (is / beat - 1.0) * 100.0,
            out.work.candidates,
        );
        if is > MOST_LATER * beat {
            late.push((n, (is / beat - 1.0) * 100.0));
        }
    }
    assert!(late.is_empty(), "too late: {late:?}");
}

#[test]
fn no_later_than_the_classic_search() {
    run([1, 2, 3, 8, 13].into_iter());
}

#[test]
#[ignore = "the rest of the twenty trips: run with --release"]
fn no_later_than_the_classic_search_on_the_other_trips() {
    run((1..=20).filter(|n| ![1, 2, 3, 8, 13].contains(n)));
}
