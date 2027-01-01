// SPDX-License-Identifier: GPL-3.0-or-later
//! Motor boats.

mod common;

use common::charts::TestCharts;
use common::go::{go, hours, sound};
use common::sky::{Ctl, Sky, T0, boat};
use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::result::Finish;
use isochrone::run::{Request, route};
use isochrone::weather::{Coverage, Waves, Weather};
use polar::PowerProfile;

const A: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.0,
};
const B: LatLon = LatLon {
    lat_deg: 15.2,
    lon_deg: 65.6,
};

fn motor(max_hs_m: Option<f64>) -> Config {
    Config::new_route_defaults(BoatModel::Power(PowerProfile {
        cruise_kn: 7.0,
        burn_l_h: 4.0,
        wave_table: None,
        wind_table: None,
        max_hs_m,
        max_hs_head_m: None,
        max_hs_beam_m: None,
        max_tws_kn: None,
        tank_l: 200.0,
        reserve_l: 20.0,
    }))
}

struct Sea(f64);

impl Weather for Sea {
    fn wind(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        Some((0.0, 0.0))
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        Some(Waves {
            hs_m: self.0,
            dir_from_deg: 90.0,
        })
    }
    fn covers(&self, _: i64, _: bool) -> Coverage {
        Coverage::Covered
    }
}

fn straight(path: &[LatLon]) -> bool {
    let sailed: f64 = path.windows(2).map(|w| gc_distance_nm(w[0], w[1])).sum();
    sailed < 1.001 * gc_distance_nm(path[0], path[path.len() - 1])
}

#[test]
fn power_boat_goes_straight_and_counts_fuel() {
    let charts = TestCharts::open();
    let sky = Sea(0.5);
    let req = Request::new(A, B, T0, motor(None));
    let (out, _, _) = go(&req, &sky, &charts);
    let path = sound(&req, &sky, &charts, &out);
    assert!(straight(&path), "{path:?}");
    let h = hours(&out, T0);
    assert!((h - gc_distance_nm(A, B) / 7.0).abs() < 0.01, "{h}");
    let fuel = out.route.last().unwrap().fuel_used_l.expect("fuel");
    assert!((fuel - 4.0 * h).abs() < 0.05, "{fuel}");
    let classic = route(&req, &sky, &charts, &mut Ctl::default()).unwrap();
    let was = classic.route.last().unwrap().fuel_used_l.expect("fuel");
    assert!((fuel / was - 1.0).abs() < 0.02, "{fuel} {was}");
}

#[test]
fn power_boat_slows_in_waves() {
    let charts = TestCharts::open();
    // the profile forbids this sea
    let req = Request::new(A, B, T0, motor(Some(1.0)));
    let (out, _, _) = go(&req, &Sea(2.0), &charts);
    assert!(out.finish != Finish::Reached && out.route.is_empty());
    // and its table slows it
    let mut cfg = motor(None);
    let BoatModel::Power(p) = &mut cfg.boat else {
        unreachable!()
    };
    p.wave_table = Some(
        polar::Table::parse("w.txt", "Hs\\ANGLE;0;90;180\n0;1;1;1\n2;0.7;0.8;0.9\n")
            .expect("table"),
    );
    let req = Request::new(A, B, T0, cfg);
    let (out, _, _) = go(&req, &Sea(2.0), &charts);
    sound(&req, &Sea(2.0), &charts, &out);
    assert!(hours(&out, T0) > 1.1 * gc_distance_nm(A, B) / 7.0);
}

#[test]
fn motor_sailer_motors_in_a_calm() {
    let charts = TestCharts::open();
    let sky = Sky::steady(0.0, 0.0);
    let mut cfg = boat();
    cfg.use_motor = true;
    cfg.motor_speed_kn = 6.0;
    cfg.motor_speed_threshold_kn = 3.0;
    let req = Request::new(A, B, T0, cfg);
    let (out, _, _) = go(&req, &sky, &charts);
    let path = sound(&req, &sky, &charts, &out);
    assert!(straight(&path), "{path:?}");
    assert!((hours(&out, T0) - gc_distance_nm(A, B) / 6.0).abs() < 0.02);
}

/// A fast motor boat on a short trip that ends where the land map has land
/// and the charts have water: the sketch's legs could not reach it, and it
/// tried all the sea there is (1.1 million points, then too big).
#[test]
fn motor_boat_reaches_a_harbour_on_hint_land_cheaply() {
    let charts = TestCharts::open();
    let mut cfg = motor(None);
    let BoatModel::Power(p) = &mut cfg.boat else {
        unreachable!()
    };
    p.cruise_kn = 20.0;
    let a = LatLon {
        lat_deg: 50.0,
        lon_deg: -5.0,
    };
    let b = LatLon {
        lat_deg: 50.0 + 14.0 / 60.0,
        lon_deg: -5.0,
    };
    let sky = Sea(0.5);
    let req = Request::new(a, b, T0, cfg);
    let (out, _, _) = go(&req, &sky, &charts);
    sound(&req, &sky, &charts, &out);
    assert!(out.work.candidates < 5_000, "{}", out.work.candidates);
}
