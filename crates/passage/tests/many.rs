// SPDX-License-Identifier: GPL-3.0-or-later
//! Two hundred random trips of 10–300 nm over rocks, shoals and the land
//! map's coast, in mixed winds (design `2026-12-31-routing-method-design.md`
//! §11). Every route touches nothing, sails in 5-minute slices and arrives
//! when it says it will. A trip with no route must be one where this file's
//! own look at the charts finds no water way either.
//!
//! In four parts, which run side by side:
//!
//! `cargo test --release -p passage --test many -- --ignored --nocapture`
//!
//! `MANY_SEEDS=5-14` runs only those seeds.

mod common;

use common::charts::{Box4, Rng, TestCharts, ll, near_nm};
use common::go::go;
use common::sail::sail;
use common::sky::{Sky, T0, boat};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::motion::{Limits, Motion};
use isochrone::result::{Finish, Outcome};
use isochrone::run::Request;

/// Nearer than this to the end point, the charts' coast is not asked where
/// the trip starts and ends: a rock on an end is not a trip.
const CLEAR_NM: f64 = 1.0;

/// The trip of this seed, and what kind of wind it has.
fn trip(seed: u64) -> (&'static str, LatLon, LatLon, Box4, TestCharts, Sky) {
    let mut r = Rng(seed * 7_907 + 11);
    let mut charts = TestCharts::open();
    charts.coast = true;
    // 10 to 300 nm, more short than long
    let d = 10.0 + r.between(0.0, 1.0).powi(2) * 290.0;
    let (a, b) = loop {
        // every third trip starts off the Indian coast, the rest at sea
        let a = if seed.is_multiple_of(3) {
            ll(r.between(9.0, 19.0), r.between(71.0, 74.0))
        } else {
            ll(r.between(10.0, 19.0), r.between(61.0, 68.0))
        };
        let b = gc_destination(a, r.between(0.0, 360.0), d);
        // both ends a mile off the coast at least
        let at_sea = |p: LatLon| {
            (0..8).all(|k| {
                let q = gc_destination(p, f64::from(k) * 45.0, CLEAR_NM);
                charts.touches(&[p, q]).is_none()
            })
        };
        if at_sea(a) && at_sea(b) && b.lon_deg < 77.0 {
            break (a, b);
        }
    };
    let pad = 0.2 + d / 600.0;
    let area = Box4(
        a.lat_deg.min(b.lat_deg) - pad,
        a.lon_deg.min(b.lon_deg) - pad,
        a.lat_deg.max(b.lat_deg) + pad,
        a.lon_deg.max(b.lon_deg) + pad,
    );
    charts = TestCharts::strewn(seed, area, 20 + d as usize, 3 + d as usize / 20);
    charts.coast = true;
    // some right on the way
    for k in 1..4 {
        let f = f64::from(k) / 4.0;
        let on = ll(
            a.lat_deg + (b.lat_deg - a.lat_deg) * f,
            a.lon_deg + (b.lon_deg - a.lon_deg) * f,
        );
        charts.rocks.push((on, r.between(0.05, 0.3)));
    }
    let clear = |&(m, rad): &(LatLon, f64)| {
        near_nm(m, a) > rad + CLEAR_NM && near_nm(m, b) > rad + CLEAR_NM
    };
    charts.rocks.retain(clear);
    charts.shoals.retain(clear);
    let bearing = gc_inverse(a, b).0;
    let kn = r.between(9.0, 20.0);
    let any = r.between(0.0, 360.0);
    let (wind, from_deg, swing_deg) = match seed % 5 {
        0 => ("ahead", bearing, 0.0),
        1 => ("astern", (bearing + 180.0) % 360.0, 10.0),
        2 => ("beam", (bearing + 90.0) % 360.0, 20.0),
        _ => ("any", any, 20.0),
    };
    let sky = Sky {
        from_deg,
        kn,
        swing_deg,
        hours: 2000.0,
    };
    (wind, a, b, area, charts, sky)
}

/// Is there water from `a` to `b` inside `area` grown by a degree? A flood
/// fill on cells of 0.005°, each judged by its middle.
fn water_way(charts: &TestCharts, area: Box4, a: LatLon, b: LatLon) -> bool {
    const CELL: f64 = 0.005;
    let (south, west) = (area.0 - 1.0, area.1 - 1.0);
    let rows = ((area.2 + 1.0 - south) / CELL).ceil() as i64;
    let cols = ((area.3 + 1.0 - west) / CELL).ceil() as i64;
    let cell = |p: LatLon| {
        (
            ((p.lat_deg - south) / CELL) as i64,
            ((p.lon_deg - west) / CELL) as i64,
        )
    };
    let wet = |(y, x): (i64, i64)| {
        let p = ll(
            south + (y as f64 + 0.5) * CELL,
            west + (x as f64 + 0.5) * CELL,
        );
        charts.touches(&[p, p]).is_none()
    };
    let (from, to) = (cell(a), cell(b));
    let mut seen = vec![false; (rows * cols) as usize];
    let mut open = vec![from];
    while let Some((y, x)) = open.pop() {
        if (y, x) == to {
            return true;
        }
        for (dy, dx) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (v, u) = (y + dy, x + dx);
            if v < 0 || u < 0 || v >= rows || u >= cols || seen[(v * cols + u) as usize] {
                continue;
            }
            seen[(v * cols + u) as usize] = true;
            if wet((v, u)) {
                open.push((v, u));
            }
        }
    }
    false
}

/// What is wrong with a route that reached, if anything.
fn wrong(req: &Request, sky: &Sky, charts: &TestCharts, out: &Outcome) -> Option<String> {
    let path: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
    let (first, last) = (*path.first()?, *path.last()?);
    if gc_distance_nm(first, req.start) > 0.01 {
        return Some(format!("does not start at the start: {first:?}"));
    }
    let isochrone::end_line::End::Point(end) = req.end else {
        return Some("not a point trip".into());
    };
    if gc_distance_nm(last, end) > 0.01 {
        return Some(format!("does not end at the end: {last:?}"));
    }
    if let Some(at) = charts.touches(&path) {
        return Some(format!("touches at {at:?}"));
    }
    let motion = Motion::new(&req.config, sky, Limits::Walls);
    let (sailed_ms, _) = match sail(&motion, &path) {
        Ok(s) => s,
        Err(leg) => return Some(format!("leg {leg} of {} cannot be sailed", path.len() - 1)),
    };
    let claimed = out.arrival_ms? - T0;
    let sailed = sailed_ms - T0;
    let off = (claimed - sailed).abs() as f64 / sailed as f64;
    (off > 0.01).then(|| format!("claims {claimed} ms, sails {sailed} ms"))
}

fn part(seeds: std::ops::RangeInclusive<u64>) {
    let only = std::env::var("MANY_SEEDS").ok().map(|s| {
        let (a, b) = s.split_once('-').expect("MANY_SEEDS=from-to");
        a.parse::<u64>().expect("from")..=b.parse::<u64>().expect("to")
    });
    let mut failed = Vec::new();
    for seed in seeds.filter(|s| only.as_ref().is_none_or(|o| o.contains(s))) {
        let (wind, a, b, area, charts, sky) = trip(seed);
        let req = Request::new(a, b, T0, boat());
        println!("seed {seed} {:.0} nm {wind} …", gc_distance_nm(a, b));
        let (out, _, secs) = go(&req, &sky, &charts);
        let bad = if out.finish == Finish::Reached {
            wrong(&req, &sky, &charts, &out)
        } else if !out.route.is_empty() {
            Some(format!("{:?} with a route", out.finish))
        } else if matches!(out.finish, Finish::Blocked { .. })
            && !water_way(&charts, area, a, b)
        {
            None
        } else {
            Some(format!("no route though there is water: {:?}", out.finish))
        };
        println!(
            "seed {seed}: {} in {secs:.1} s, {} legs{}",
            if out.finish == Finish::Reached {
                "reached"
            } else {
                "no route"
            },
            out.route.len().saturating_sub(1),
            bad.as_deref().map_or(String::new(), |b| format!(" FAILED: {b}")),
        );
        if let Some(why) = bad {
            failed.push((seed, why));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
#[ignore = "slow: run with --release"]
fn many_trips_part_1() {
    part(1..=50);
}

#[test]
#[ignore = "slow: run with --release"]
fn many_trips_part_2() {
    part(51..=100);
}

#[test]
#[ignore = "slow: run with --release"]
fn many_trips_part_3() {
    part(101..=150);
}

#[test]
#[ignore = "slow: run with --release"]
fn many_trips_part_4() {
    part(151..=200);
}
