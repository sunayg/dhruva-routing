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
    assert!(limited.over.is_none() && !limited.waves_unchecked);
    let (kn, at_ms) = limited.top_wind.expect("the most wind");
    assert!((kn - 14.0).abs() < 0.5 && at_ms >= T0, "{kn} {at_ms}");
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
    // every leg says its wind, over the limit or not
    let winds = out.route.iter().filter_map(|p| p.leg.map(|l| l.tws_kn));
    assert!(winds.clone().all(|kn| (kn - 36.0).abs() < 0.5));
    assert_eq!(winds.count(), out.route.len() - 1);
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

/// 38 kn east of `from_deg`, 14 kn west of it, for `sky.hours`.
struct Gale {
    sky: Sky,
    from_deg: f64,
}

impl Weather for Gale {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        let kn = if at.lon_deg > self.from_deg {
            38.0
        } else {
            14.0
        };
        Sky { kn, ..self.sky }.wind(at, t_ms)
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, t_ms: i64, c: bool) -> Coverage {
        self.sky.covers(t_ms, c)
    }
}

/// 58 nm east with a gale over the last of it.
fn into_a_gale(hours: f64, allow_over: bool) -> (Outcome, Limited) {
    let charts = TestCharts::open();
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: &charts,
        kept: &kept,
    };
    let mut cfg = boat();
    cfg.max_true_wind_kn = 30.0;
    let sea = Gale {
        sky: Sky {
            hours,
            ..Sky::steady(0.0, 14.0)
        },
        from_deg: 65.7,
    };
    let to = LatLon { lon_deg: 66.0, ..A };
    let req = Request::new(A, to, T0, cfg);
    route_limited(&req, &sea, &under, &kept, allow_over, &mut Ctl::default()).unwrap()
}

#[test]
fn a_short_forecast_does_not_hide_the_limits() {
    for hours in [14.0, 24.0, 48.0] {
        let (out, limited) = into_a_gale(hours, true);
        assert_eq!(out.finish, Finish::Reached, "{hours} h");
        let over = limited
            .over
            .unwrap_or_else(|| panic!("{hours} h: not said"));
        assert!((over.max_tws_kn - 38.0).abs() < 0.5);

        let (out, limited) = into_a_gale(hours, false);
        assert_ne!(out.finish, Finish::Reached, "{hours} h");
        assert!(limited.over.is_none());
        // and no route that sails away to wait for the forecast's end
        if let Some(last) = out.route.last() {
            assert!(last.at.lon_deg > 65.1, "{hours} h: ends {:?}", last.at);
        }
    }
}
