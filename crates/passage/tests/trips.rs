// SPDX-License-Identifier: GPL-3.0-or-later
//! Random trips over rocks and shoals. `TestCharts::touches`, which shares
//! no code with the crate, judges them.

mod common;

use common::charts::{Box4, Rng, TestCharts, ll, near_nm};
use common::sky::{Ctl, Sky, T0, boat};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use isochrone::result::Finish;
use isochrone::run::Request;
use passage::{BlockCache, KeptBlocks, Land, Res, route_counted};

fn on_land(p: LatLon) -> bool {
    let row = ((p.lat_deg + 90.0) * 50.0).floor() as u32;
    let col = ((p.lon_deg + 180.0) * 50.0).floor() as u32;
    Land::world().is_land(Res::Fine, row, col)
}

fn trip(seed: u64) -> (LatLon, LatLon, TestCharts, Sky) {
    let mut r = Rng(seed * 977);
    let (a, b, d) = loop {
        // every third trip starts off the Indian coast, the rest at sea
        let a = if seed.is_multiple_of(3) {
            ll(r.between(12.0, 18.0), r.between(71.5, 73.5))
        } else {
            ll(r.between(12.0, 18.0), r.between(62.0, 66.0))
        };
        let d = 10.0 + r.between(0.0, 1.0).powi(2) * 290.0;
        let b = gc_destination(a, r.between(0.0, 360.0), d);
        if !on_land(a) && !on_land(b) && b.lon_deg < 76.0 {
            break (a, b, d);
        }
    };
    let pad = 0.2 + d / 600.0;
    let area = Box4(
        a.lat_deg.min(b.lat_deg) - pad,
        a.lon_deg.min(b.lon_deg) - pad,
        a.lat_deg.max(b.lat_deg) + pad,
        a.lon_deg.max(b.lon_deg) + pad,
    );
    let mut charts = TestCharts::strewn(seed, area, 20 + d as usize, 3 + d as usize / 20);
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
    let clear = |&(m, rad): &(LatLon, f64)| near_nm(m, a) > rad + 1.0 && near_nm(m, b) > rad + 1.0;
    charts.rocks.retain(clear);
    charts.shoals.retain(clear);
    let sky = Sky {
        from_deg: r.between(0.0, 360.0),
        kn: r.between(9.0, 20.0),
        swing_deg: 20.0,
        hours: 2000.0,
    };
    (a, b, charts, sky)
}

#[test]
fn thirty_random_trips_touch_nothing() {
    let mut lost = Vec::new();
    for seed in 1..=30 {
        let (a, b, charts, sky) = trip(seed);
        let kept = BlockCache::new();
        let under = KeptBlocks {
            inner: &charts,
            kept: &kept,
        };
        let req = Request::new(a, b, T0, boat());
        let started = std::time::Instant::now();
        let (out, tally) = route_counted(&req, &sky, &under, &kept, &mut Ctl::default());
        let out = out.expect("an outcome");
        println!(
            "{seed:2} {:4.0} nm {:?} {} points, {:?} {:.1} s, peak {} MiB",
            gc_distance_nm(a, b),
            matches!(out.finish, Finish::Reached),
            out.route.len(),
            tally,
            started.elapsed().as_secs_f64(),
            out.work.peak_bytes >> 20,
        );
        if out.finish == Finish::Reached {
            let path: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
            assert_eq!(charts.touches(&path), None, "seed {seed}");
            assert_eq!((path[0], path[path.len() - 1]), (a, b), "seed {seed}");
        } else {
            assert!(out.route.is_empty(), "seed {seed}");
            lost.push(seed);
        }
    }
    println!("no route: {lost:?}");
    assert!(lost.len() <= 3, "{lost:?}");
}
