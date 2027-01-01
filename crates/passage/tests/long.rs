// SPDX-License-Identifier: GPL-3.0-or-later
//! Long ways round.

mod common;

use common::charts::{TestCharts, ll, near_nm};
use common::sky::{Ctl, Sky, T0, boat};
use isochrone::geo::LatLon;
use isochrone::result::Finish;
use isochrone::run::Request;
use passage::{BlockCache, KeptBlocks, route_counted};

fn round_india(seed: u64, shut: bool) {
    let area = common::charts::Box4(5.0, 70.0, 19.0, 84.0);
    let mut charts = TestCharts::strewn(seed, area, 2000, 200);
    charts.coast = true;
    let (from, to) = (ll(18.8, 72.4), ll(13.1, 80.6));
    let clear =
        |&(m, rad): &(LatLon, f64)| near_nm(m, from) > rad + 1.0 && near_nm(m, to) > rad + 1.0;
    charts.rocks.retain(clear);
    charts.shoals.retain(clear);
    if shut {
        // from India to Sri Lanka
        charts
            .walls
            .push(common::charts::Box4(9.1, 78.0, 9.12, 80.4));
    }
    let sky = Sky {
        from_deg: 300.0,
        kn: 15.0,
        swing_deg: 20.0,
        hours: 2000.0,
    };
    let req = Request::new(from, to, T0, boat());
    let kept = BlockCache::new();
    let h = KeptBlocks {
        inner: &charts,
        kept: &kept,
    };
    let (out, tally) = route_counted(&req, &sky, &h, &kept, &mut Ctl::default());
    let out = out.unwrap();
    println!("{seed} {tally:?} {:?} {}", out.finish, out.route.len());
    assert_eq!(out.finish, Finish::Reached, "{seed}");
    let route: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
    assert_eq!(charts.touches(&route), None, "{seed}");
    let south = route.iter().map(|p| p.lat_deg).fold(90.0, f64::min);
    assert_eq!(south < 6.2, shut, "{seed}: {south}");
}

#[test]
fn round_india_through_rocks() {
    round_india(1, false);
}

/// The land map shows water between India and Sri Lanka, where these charts
/// have none: the way is round Sri Lanka.
#[test]
fn round_india_when_the_short_way_is_shut() {
    round_india(2, true);
}
