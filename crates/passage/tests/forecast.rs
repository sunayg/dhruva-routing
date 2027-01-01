// SPDX-License-Identifier: GPL-3.0-or-later
//! Trips down and round India in a real forecast (`testdata/README.md`). Off
//! the west coast the wind is light and the sea breeze turns it right round
//! within hours, which made-up winds do not do: legs found could not be held,
//! no tacks fitted, and the answer was "no way".

mod common;

use common::charts::{Box4, TestCharts, ll, near_nm};
use common::go::{go, sound};
use common::sky::{T0, boat};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::hazards::CheckOptions;
use isochrone::motion::{Limits, Motion};
use isochrone::result::Finish;
use isochrone::run::Request;
use isochrone::weather::GridWeather;
use isochrone::wgrid::Grid;
use passage::{Chart, prove};

const HOUR_MS: i64 = 3_600_000;
/// The forecast goes on for ten days.
const LASTS_MS: i64 = 240 * HOUR_MS;
const MUMBAI: LatLon = LatLon {
    lat_deg: 18.85,
    lon_deg: 72.75,
};

fn forecast() -> GridWeather {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/wgrid/gfs-india-2027-01-01.wgrid"
    );
    let bytes = std::fs::read(path).expect("the forecast");
    GridWeather::new(Grid::parse(&bytes).expect("a grid")).expect("weather")
}

fn charts(to: LatLon) -> TestCharts {
    let mut charts = TestCharts::strewn(7, Box4(5.0, 70.0, 19.0, 84.0), 1500, 150);
    charts.coast = true;
    let clear =
        |&(m, rad): &(LatLon, f64)| near_nm(m, MUMBAI) > rad + 1.0 && near_nm(m, to) > rad + 1.0;
    charts.rocks.retain(clear);
    charts.shoals.retain(clear);
    charts
}

/// Sails to `to`, leaving so many hours into the forecast. Says if it was
/// reached; if not, it must be that the forecast really ends.
fn sails(to: LatLon, leaving_h: f64) -> bool {
    let (sky, charts) = (forecast(), charts(to));
    let leave = T0 + (leaving_h * HOUR_MS as f64) as i64;
    let req = Request::new(MUMBAI, to, leave, boat());
    let (out, _, tally) = go(&req, &sky, &charts);
    println!("{to:?} {leaving_h} h: {:?} {tally:?}", out.finish);
    match out.finish {
        Finish::Reached => {
            sound(&req, &sky, &charts, &out);
            true
        }
        Finish::ForecastEnded { short_by_nm, at_ms } => {
            assert!(at_ms > T0 + LASTS_MS - 2 * HOUR_MS, "{at_ms}");
            let path: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
            assert_eq!(charts.touches(&path), None);
            let motion = Motion::new(&req.config, &sky, Limits::Walls);
            let options = CheckOptions {
                min_depth_m: req.config.hazard.min_depth_m,
                clearance_m: req.config.hazard.clearance_m,
            };
            let mut chart = Chart::new(&charts, options, false);
            assert!(prove(&path, leave, &motion, &mut chart).is_ok());
            assert!(short_by_nm < gc_distance_nm(MUMBAI, to));
            false
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn to_goa_and_mangalore() {
    for leaving_h in [2.0, 11.5] {
        assert!(sails(ll(15.45, 73.65), leaving_h));
        assert!(sails(ll(13.0, 74.6), leaving_h));
    }
}

#[test]
fn to_kochi() {
    for leaving_h in [2.0, 8.0, 11.5] {
        assert!(sails(ll(9.95, 76.1), leaving_h));
    }
}

#[test]
fn round_to_chennai() {
    assert!(sails(ll(13.1, 80.35), 2.0));
}

/// There the forecast ends before it, and not a day out of Mumbai where the
/// wind first turns.
#[test]
fn round_to_chennai_too_late() {
    assert!(!sails(ll(13.1, 80.35), 40.0));
}
