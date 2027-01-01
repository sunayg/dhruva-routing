// SPDX-License-Identifier: GPL-3.0-or-later
//! The boat's limits: walls first, then, if allowed, a route that says it is
//! over them.

mod common;

use common::charts::TestCharts;
use common::sky::{Ctl, Sky, T0, boat};
use isochrone::geo::LatLon;
use isochrone::result::{Error, Finish, Outcome};
use isochrone::run::Request;
use isochrone::weather::{Coverage, Waves, Weather};
use passage::{BlockCache, KeptBlocks, Limited, route_limited};

const A: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.0,
};
const B: LatLon = LatLon {
    lat_deg: 15.0,
    lon_deg: 65.5,
};

/// Wind on the beam, with waves of `hs_m` if there are any, east of
/// `waves_to_deg` only none.
struct Sea {
    sky: Sky,
    hs_m: Option<f64>,
    waves_to_deg: f64,
}

impl Sea {
    fn new(kn: f64, hs_m: Option<f64>) -> Sea {
        Sea {
            sky: Sky::steady(0.0, kn),
            hs_m,
            waves_to_deg: 180.0,
        }
    }
}

impl Weather for Sea {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        self.sky.wind(at, t_ms)
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, at: LatLon, _: i64) -> Option<Waves> {
        let hs_m = self.hs_m.filter(|_| at.lon_deg <= self.waves_to_deg)?;
        Some(Waves {
            hs_m,
            dir_from_deg: 0.0,
        })
    }
    fn covers(&self, t_ms: i64, c: bool) -> Coverage {
        self.sky.covers(t_ms, c)
    }
}

fn go(sea: &Sea, allow_over: bool, ctl: &mut Ctl) -> Result<(Outcome, Limited), Error> {
    let charts = TestCharts::open();
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: &charts,
        kept: &kept,
    };
    let mut cfg = boat();
    cfg.max_true_wind_kn = 30.0;
    cfg.max_swell_m = 4.0;
    let req = Request::new(A, B, T0, cfg);
    route_limited(&req, sea, &under, &kept, allow_over, ctl)
}

#[test]
fn within_the_limits_nothing_is_said() {
    let (out, limited) = go(&Sea::new(14.0, Some(1.0)), true, &mut Ctl::default()).unwrap();
    assert_eq!(out.finish, Finish::Reached);
    assert_eq!(limited, Limited::default());
}

#[test]
fn wind_over_the_limit_is_a_wall_unless_allowed() {
    let sea = Sea::new(36.0, Some(1.0));
    let (out, limited) = go(&sea, false, &mut Ctl::default()).unwrap();
    assert!(matches!(out.finish, Finish::Blocked { .. }) && out.route.is_empty());
    assert!(limited.over.is_none());

    let mut ctl = Ctl::default();
    let (out, limited) = go(&sea, true, &mut ctl).unwrap();
    assert_eq!(out.finish, Finish::Reached);
    let over = limited.over.expect("says it is over");
    let hours = (out.arrival_ms.unwrap() - T0) as f64 / 3.6e6;
    assert!((over.hours - hours).abs() < 0.01, "{} {hours}", over.hours);
    assert!((over.max_tws_kn - 36.0).abs() < 0.5);
    assert_eq!(over.max_hs_m, Some(1.0));
    assert_eq!(over.at_ms, T0);
    assert_eq!(over.legs.len(), out.route.len() - 1);
    assert!(!limited.waves_unchecked);
    assert!(ctl.fractions.windows(2).all(|w| w[1] >= w[0]));
}

#[test]
fn waves_over_the_limit_are_said() {
    let (out, limited) = go(&Sea::new(14.0, Some(5.0)), true, &mut Ctl::default()).unwrap();
    assert_eq!(out.finish, Finish::Reached);
    assert_eq!(limited.over.expect("over").max_hs_m, Some(5.0));
}

#[test]
fn a_leg_with_no_wave_height_is_said() {
    let (_, limited) = go(&Sea::new(14.0, None), true, &mut Ctl::default()).unwrap();
    assert!(limited.waves_unchecked);
    let half = Sea {
        waves_to_deg: 65.25,
        ..Sea::new(14.0, Some(1.0))
    };
    let (_, limited) = go(&half, true, &mut Ctl::default()).unwrap();
    assert!(limited.waves_unchecked);
}

#[test]
fn a_short_forecast_or_a_stop_is_not_tried_again() {
    let mut sea = Sea::new(14.0, None);
    sea.sky.hours = 1.0;
    let (out, limited) = go(&sea, true, &mut Ctl::default()).unwrap();
    assert!(matches!(out.finish, Finish::ForecastEnded { .. }));
    assert!(limited.over.is_none());
    let mut stop = Ctl {
        stop_after: Some(1),
        ..Ctl::default()
    };
    assert!(matches!(
        go(&Sea::new(36.0, None), true, &mut stop),
        Err(Error::Cancelled(_))
    ));
}

#[test]
fn a_calm_is_no_way_either_way() {
    let (out, limited) = go(&Sea::new(0.0, None), true, &mut Ctl::default()).unwrap();
    assert!(matches!(out.finish, Finish::Blocked { .. }) && out.route.is_empty());
    assert_eq!(limited, Limited::default());
}
