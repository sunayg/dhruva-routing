// SPDX-License-Identifier: GPL-3.0-or-later
//! Run passage on a request and hold the answer to all the rules.

#![allow(dead_code)]

use super::charts::TestCharts;
use super::sky::Ctl;
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::motion::{Helm, LegEnd, Limits, Motion};
use isochrone::result::{Finish, Outcome};
use isochrone::run::Request;
use isochrone::weather::Weather;
use passage::{BlockCache, KeptBlocks, Tally, route_counted};

pub fn go(req: &Request, sky: &dyn Weather, charts: &TestCharts) -> (Outcome, Tally, f64) {
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: charts,
        kept: &kept,
    };
    let started = std::time::Instant::now();
    let (out, tally) = route_counted(req, sky, &under, &kept, &mut Ctl::default());
    (
        out.expect("an outcome"),
        tally,
        started.elapsed().as_secs_f64(),
    )
}

/// Reached, clear of everything, every leg sailable as drawn, and no two
/// tacks or gybes closer together than a boat can make them.
pub fn sound(req: &Request, sky: &dyn Weather, charts: &TestCharts, out: &Outcome) -> Vec<LatLon> {
    assert_eq!(out.finish, Finish::Reached);
    let path: Vec<LatLon> = out.route.iter().map(|p| p.at).collect();
    assert_eq!(charts.touches(&path), None);
    let motion = Motion::new(&req.config, sky, Limits::Walls);
    let mut helm = Helm {
        twa_deg: None,
        polar: None,
    };
    // how far the boat sails from one tack or gybe to the next
    let (mut boards, mut since): (Vec<f64>, Option<f64>) = (Vec::new(), None);
    for w in out.route.windows(2) {
        match motion.leg(w[0].at, w[1].at, w[0].time_ms, 300.0, helm) {
            LegEnd::Done(s) => {
                let nm = gc_distance_nm(w[0].at, w[1].at);
                if s.turns > 0 {
                    boards.extend(since.replace(nm));
                } else if let Some(sailed) = &mut since {
                    *sailed += nm;
                }
                helm = s.end;
            }
            other => panic!("{other:?}"),
        }
    }
    let least = boards.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(least > 0.024, "{least} nm from one turn to the next");
    path
}

pub fn hours(out: &Outcome, from_ms: i64) -> f64 {
    (out.arrival_ms.expect("arrival") - from_ms) as f64 / 3.6e6
}
