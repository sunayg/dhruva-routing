// SPDX-License-Identifier: GPL-3.0-or-later
//! The tool's own look at a route the job gave, sharing nothing the run kept:
//! every leg by the charts' exact check, and every leg sailed again.
use dhruva_engine::plugins::chart_query::{ChartData, ChartQuery, Limits};
use dhruva_plugin_protocol as p;
use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use isochrone::motion::{self, Helm, LegEnd, Motion};
use routing_plugin::fields::{FieldSource, FieldWeather, Want};
use routing_plugin::job::{RunSpec, Summary};
use routing_plugin::{boat_limits, job, limits, typical};
use std::sync::Arc;
use std::time::Duration;

/// Most legs in one call of the chart service.
const BATCH: usize = 10_000;
/// The slices a leg is sailed in, s.
const SLICE_S: f64 = 300.0;

#[derive(Default)]
pub struct Proof {
    /// The worst class a leg (of the route or of the draft) got.
    pub bad: Option<p::SegmentClass>,
    pub bad_legs: usize,
    pub unknown_legs: usize,
    /// Legs the boat cannot sail as the route has them.
    pub not_sailable: usize,
    pub turns: u32,
    /// The furthest a leg's end is from the route's own time, s.
    pub drift_s: f64,
    /// Positions of what is wrong, for `--where` only.
    pub at: Vec<String>,
}

impl Proof {
    pub fn charts(&self) -> String {
        match self.bad {
            None => "clear".into(),
            Some(c) => format!("BAD {}", format!("{c:?}").to_lowercase()),
        }
    }

    pub fn sailed(&self) -> &'static str {
        if self.not_sailable == 0 {
            "sailable"
        } else {
            "NOT"
        }
    }
}

fn settings(spec: &RunSpec) -> Result<Config, String> {
    let boat = match &spec.boat {
        job::BoatSpec::Typical(id) => {
            let t = typical::by_id(id).ok_or("no such boat")?;
            let polar = polar::Polar::open_bytes(&format!("{id}.pol"), t.pol.as_bytes())
                .map_err(|e| e.to_string())?;
            BoatModel::Sail(polar::Boat {
                polars: vec![polar],
            })
        }
        job::BoatSpec::Motor { cruise_kn } => BoatModel::Power(polar::PowerProfile {
            cruise_kn: *cruise_kn,
            burn_l_h: 0.0,
            wave_table: None,
            wind_table: None,
            max_hs_m: None,
            max_hs_head_m: None,
            max_hs_beam_m: None,
            max_tws_kn: None,
            tank_l: 0.0,
            reserve_l: 0.0,
        }),
        job::BoatSpec::File(_) => return Err("only typical boats".into()),
    };
    let mut cfg = job::config_for(spec, boat);
    boat_limits::set_walls(spec, &mut cfg);
    // as a last resort it motors outside its angles to the wind
    cfg.motor_past_range = true;
    let chart = Some(crate::charts::SAFETY_DEPTH_M);
    cfg.hazard.min_depth_m = limits::run_min_depth_m(cfg.hazard.min_depth_m, chart);
    Ok(cfg)
}

fn rank(c: p::SegmentClass) -> u8 {
    match c {
        p::SegmentClass::Clear => 0,
        p::SegmentClass::Unknown => 1,
        p::SegmentClass::Shallow => 2,
        p::SegmentClass::Land => 3,
    }
}

/// `data`: charts for the proof alone.
pub fn prove(
    spec: &RunSpec,
    summary: &Summary,
    data: Arc<dyn ChartData>,
    fields: &dyn FieldSource,
) -> Result<Proof, String> {
    let cfg = settings(spec)?;
    let mut out = Proof::default();
    let seg = |a: (f64, f64), b: (f64, f64)| p::ChartSegment {
        from: p::LatLon {
            lat_deg: a.0,
            lon_deg: a.1,
        },
        to: p::LatLon {
            lat_deg: b.0,
            lon_deg: b.1,
        },
    };
    // the route's legs, then the draft's: what would be saved
    let mut segments: Vec<p::ChartSegment> = job::legs(&summary.route)
        .map(|(_, a, b)| seg((a.lat_deg, a.lon_deg), (b.lat_deg, b.lon_deg)))
        .collect();
    segments.extend(
        summary
            .draft
            .points
            .windows(2)
            .map(|w| seg((w[0].lat_deg, w[0].lon_deg), (w[1].lat_deg, w[1].lon_deg))),
    );
    let free = Limits {
        budget_burst_ms: 1e12,
        budget_refill_ms_per_s: 1e9,
        call_deadline: Duration::from_secs(600),
        ..Limits::default()
    };
    let q = ChartQuery::with_limits(data, free);
    let options = p::ChartOptions {
        min_depth_m: cfg.hazard.min_depth_m,
        clearance_m: cfg.hazard.clearance_m,
    };
    for batch in segments.chunks(BATCH) {
        let answers = q
            .check_segments(batch, &options)
            .map_err(|e| format!("the exact check: {e:?}"))?;
        if answers.len() != batch.len() {
            return Err("the exact check answered short".into());
        }
        for (a, s) in answers.iter().zip(batch) {
            match a.class {
                p::SegmentClass::Clear => {}
                p::SegmentClass::Unknown if !spec.avoid_unknown => out.unknown_legs += 1,
                class => {
                    out.bad_legs += 1;
                    if out.bad.is_none_or(|b| rank(class) > rank(b)) {
                        out.bad = Some(class);
                    }
                    let at = a.first_fail.unwrap_or(s.from);
                    out.at
                        .push(format!("{class:?} at {:.5},{:.5}", at.lat_deg, at.lon_deg));
                }
            }
        }
    }

    // sailed again
    let (Some(first), Some(last)) = (summary.route.first(), summary.route.last()) else {
        return Ok(out);
    };
    let ll = |lat_deg, lon_deg| LatLon { lat_deg, lon_deg };
    let want = Want {
        currents: spec.currents,
        waves: true,
    };
    let weather = FieldWeather::load(
        fields,
        ll(first.lat_deg, first.lon_deg),
        ll(last.lat_deg, last.lon_deg),
        spec.departure_ms,
        want,
        None,
    )
    .map_err(|e| format!("weather: {e}"))?;
    let walls = Motion::new(&cfg, &weather, motion::Limits::Walls);
    let counted = Motion::new(&cfg, &weather, motion::Limits::Counted);
    let none = Helm {
        twa_deg: None,
        polar: None,
    };
    let mut helm = none;
    for w in summary.route.windows(2) {
        let (a, b) = (
            ll(w[0].lat_deg, w[0].lon_deg),
            ll(w[1].lat_deg, w[1].lon_deg),
        );
        if a == b {
            // a stop
            helm = none;
            continue;
        }
        // only a leg the route says is over a limit may be
        let boat = if w[1].over { &counted } else { &walls };
        match boat.leg(a, b, w[0].time_ms, SLICE_S, helm) {
            LegEnd::Done(s) => {
                helm = s.end;
                out.turns += s.turns;
                out.drift_s = out
                    .drift_s
                    .max((s.arrival_ms - w[1].time_ms).abs() as f64 / 1000.0);
            }
            end => {
                helm = none;
                out.not_sailable += 1;
                let why = match end {
                    LegEnd::Refused(r) => format!("{r:?}"),
                    _ => "the wind turned".into(),
                };
                out.at.push(format!(
                    "cannot sail ({why}) from {:.5},{:.5}",
                    a.lat_deg, a.lon_deg
                ));
            }
        }
    }
    Ok(out)
}

/// A way given by hand, leg by leg, on stderr: what the charts say of it, how
/// much room there is to each side, and whether the boat sails it in a steady
/// 12 kn. No positions.
pub fn along(
    spec: &RunSpec,
    way: &[LatLon],
    data: Arc<dyn ChartData>,
    wind_from_deg: f64,
) -> Result<(), String> {
    /// Room is looked for so far to a side, m, in steps of so much.
    const MOST_M: f64 = 300.0;
    const STEP_M: f64 = 5.0;
    let cfg = settings(spec)?;
    let free = Limits {
        budget_burst_ms: 1e12,
        budget_refill_ms_per_s: 1e9,
        call_deadline: Duration::from_secs(600),
        ..Limits::default()
    };
    let q = ChartQuery::with_limits(data, free);
    let options = p::ChartOptions {
        min_depth_m: cfg.hazard.min_depth_m,
        clearance_m: cfg.hazard.clearance_m,
    };
    let at = |l: LatLon| p::LatLon {
        lat_deg: l.lat_deg,
        lon_deg: l.lon_deg,
    };
    let check = |legs: &[(LatLon, LatLon)]| {
        let legs: Vec<_> = legs
            .iter()
            .map(|&(a, b)| p::ChartSegment {
                from: at(a),
                to: at(b),
            })
            .collect();
        q.check_segments(&legs, &options)
            .map_err(|e| format!("the exact check: {e:?}"))
    };
    for (i, w) in way.windows(2).enumerate() {
        let (course, nm) = gc_inverse(w[0], w[1]);
        let class = check(&[(w[0], w[1])])?[0].class;
        let steps = (MOST_M / STEP_M) as usize;
        let mut room = Vec::new();
        for k in 0..=10 {
            let here = gc_destination(w[0], course, nm * f64::from(k) / 10.0);
            let mut wide = 0.0;
            for side in [90.0, -90.0] {
                let places: Vec<_> = (1..=steps)
                    .map(|s| {
                        let to = gc_destination(here, course + side, s as f64 * STEP_M / 1852.0);
                        (to, to)
                    })
                    .collect();
                let clear = check(&places)?
                    .iter()
                    .take_while(|a| a.class == p::SegmentClass::Clear)
                    .count();
                wide += clear as f64 * STEP_M;
            }
            room.push(format!("{wide:.0}"));
        }
        let off = (wind_from_deg - course + 540.0).rem_euclid(360.0) - 180.0;
        eprintln!(
            "way: leg {i}, {nm:.3} nm on {course:.0}, wind {off:.0} off the bow: {class:?}; \
             m of room across, each tenth: {}",
            room.join(" ")
        );
    }
    Ok(())
}
