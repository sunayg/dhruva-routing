// SPDX-License-Identifier: GPL-3.0-or-later
//! Times real trips through the routing plugin's own job over the app's chart
//! service, and checks every route again.
mod charts;
mod host;
mod proof;
mod trips;

use charts::{Real, Synth, World};
use dhruva_engine::plugins::chart_query::{ChartData, ChartQuery, Limits};
use dhruva_plugin_protocol as p;
use host::{Counts, Host};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use routing_plugin::job::{
    self, BatchSpec, BoatSpec, Done, MotorSpec, Pos, RunSpec, WaypointSpec, WindSpec,
};
use serde_json::{Value, json};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "usage: trip-timer synth|cm93 <trip>|all [--leaving N (1-6, default 3)]
  [--boat sail|motor|both] [--anchor M (deepest to anchor)] [--out FILE]
  [--time-limit S (default 900)]
  [--depth M (least depth)] [--wind-from DEG (breakwater only, default 225)]
  [--tile-ms MS (synth only, default 6.5)] [--where]";

/// Between two leaving times.
const LEAVING_MS: i64 = 6 * 3_600_000;
/// How far off land, m (the panel's 0.1 nm).
const CLEARANCE_M: f64 = 185.2;
/// The boat's limits the panel starts with.
const MOST_WIND_KN: f64 = 30.0;
const HIGHEST_WAVES_M: f64 = 4.0;
const MOTOR_KN: f64 = 6.0;

struct Args {
    real: bool,
    trips: Vec<String>,
    leaving: usize,
    motor: bool,
    /// A sailing boat that motors in light wind.
    both: bool,
    /// A sailing boat that may anchor in water no deeper than this, m.
    anchor: Option<f64>,
    depth: Option<f64>,
    wind_from: f64,
    out: Option<String>,
    limit_s: f64,
    tile_ms: f64,
    places: bool,
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        real: false,
        trips: Vec::new(),
        leaving: 3,
        motor: false,
        both: false,
        anchor: None,
        depth: None,
        wind_from: 225.0,
        out: None,
        limit_s: 900.0,
        tile_ms: 6.5,
        places: false,
    };
    let mut positional = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        if arg == "--where" {
            a.places = true;
            continue;
        }
        if !arg.starts_with("--") {
            positional.push(arg);
            continue;
        }
        let v = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
        let number = || {
            v.parse::<f64>()
                .map_err(|_| format!("{arg}: {v} is no number"))
        };
        match arg.as_str() {
            "--leaving" => {
                a.leaving = v
                    .parse()
                    .ok()
                    .filter(|n| (1..=job::MAX_RUNS).contains(n))
                    .ok_or("--leaving is 1 to 6")?;
            }
            "--boat" => {
                a.motor = match v.as_str() {
                    "sail" => false,
                    "motor" => true,
                    "both" => {
                        a.both = true;
                        false
                    }
                    _ => return Err("--boat is sail, motor or both".into()),
                };
            }
            "--anchor" => a.anchor = Some(number()?),
            "--depth" => a.depth = Some(number()?),
            "--wind-from" => a.wind_from = number()?,
            "--out" => a.out = Some(v),
            "--time-limit" => a.limit_s = number()?,
            "--tile-ms" => a.tile_ms = number()?,
            _ => return Err(format!("unknown option {arg}")),
        }
    }
    let [charts, trip] = positional.as_slice() else {
        return Err("two arguments are needed".into());
    };
    a.real = match charts.as_str() {
        "synth" => false,
        "cm93" => true,
        _ => return Err("the charts are synth or cm93".into()),
    };
    a.trips = match trip.as_str() {
        "all" => trips::NAMES.iter().map(|s| s.to_string()).collect(),
        t if t == trips::BREAKWATER || trips::NAMES.contains(&t) => vec![t.to_string()],
        t => {
            return Err(format!(
                "no trip {t}; there are: {}",
                trips::NAMES.join(" ")
            ));
        }
    };
    Ok(a)
}

/// A fresh set of charts, so that no run finds another's cells in memory.
fn open(args: &Args, world: &Arc<World>, tile_ms: f64) -> Result<Arc<dyn ChartData>, String> {
    Ok(if args.real {
        Arc::new(Real::open(world.clone())?)
    } else {
        Arc::new(Synth {
            world: world.clone(),
            tile_ms,
        })
    })
}

/// The nearest place to `p` with open water all round it: the trips' places
/// are rough ones.
fn nudge(world: &World, probe: &ChartQuery, p: LatLon) -> Result<LatLon, String> {
    let opts = p::ChartOptions {
        min_depth_m: charts::SAFETY_DEPTH_M,
        clearance_m: CLEARANCE_M,
    };
    for ring in 0..400 {
        let n = (ring * 6).max(1);
        for k in 0..n {
            let q = if ring == 0 {
                p
            } else {
                gc_destination(p, 360.0 * k as f64 / n as f64, ring as f64 * 0.3)
            };
            let land = (-1..=1).any(|i| {
                (-1..=1).any(|j| {
                    world.land_fine(q.lat_deg + i as f64 * 0.01, q.lon_deg + j as f64 * 0.01)
                })
            });
            if land || !world.in_ocean(q.lat_deg, q.lon_deg) {
                continue;
            }
            let area = p::MaskArea {
                south_deg: q.lat_deg - 0.004,
                west_deg: q.lon_deg - 0.004,
                north_deg: q.lat_deg + 0.004,
                east_deg: q.lon_deg + 0.004,
            };
            let g = loop {
                match probe.safety_mask(&area, 0.002, &opts) {
                    Ok(g) => break g,
                    Err(p::HostError::Busy) => std::thread::sleep(Duration::from_millis(50)),
                    Err(e) => return Err(format!("placing a trip: {e:?}")),
                }
            };
            let open = (0..(g.columns * g.rows) as usize)
                .filter(|i| i % (g.columns as usize) < 4 && i / (g.columns as usize) < 4)
                .all(|i| (g.cells[i / 4] >> ((i % 4) * 2)) & 3 >= 2);
            if open {
                return Ok(q);
            }
        }
    }
    Err("no open water near a trip's place".into())
}

fn counts_json(c: Counts) -> Value {
    json!({
        "check_calls": c.check_calls, "segments": c.segments,
        "mask_calls": c.mask_calls, "mask_cells": c.mask_cells, "depth_calls": c.depth_calls,
        "busy": c.busy, "rate_limited": c.refused,
        "chart_s": round(c.chart_s), "wait_s": round(c.wait_s),
    })
}

fn round(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// What one trip came to.
struct Timed {
    row: String,
    json: Value,
    wrong: bool,
    /// A leaving time was not reached (over limits is reached).
    short: bool,
}

fn run_trip(args: &Args, world: &Arc<World>, name: &str) -> Result<Timed, String> {
    let breakwater = name == trips::BREAKWATER;
    let trip = if breakwater {
        trips::breakwater(args.wind_from)
    } else {
        trips::get(name).ok_or("no such trip")?
    };
    let free = Limits {
        budget_burst_ms: 1e12,
        budget_refill_ms_per_s: 1e9,
        ..Limits::default()
    };
    let probe = ChartQuery::with_limits(open(args, world, 0.0)?, free);
    let pos = |p: LatLon| -> Result<(Pos, f64), String> {
        let q = if breakwater {
            p
        } else {
            nudge(world, &probe, p)?
        };
        Ok((
            Pos {
                lat_deg: q.lat_deg,
                lon_deg: q.lon_deg,
            },
            gc_distance_nm(p, q),
        ))
    };
    let (start, moved_start) = pos(trip.from)?;
    let (end, moved_end) = pos(trip.to)?;
    let mut moved_nm = moved_start.max(moved_end);
    let mut waypoints = Vec::new();
    if let Some(at) = trip.stop {
        let (at, moved) = pos(at)?;
        moved_nm = moved_nm.max(moved);
        waypoints.push(WaypointSpec::Stop {
            at,
            name: None,
            stay_h: 1.0,
        });
    }
    let boat = if args.motor {
        BoatSpec::Motor {
            cruise_kn: MOTOR_KN,
        }
    } else {
        BoatSpec::Typical("sail-35".into())
    };
    let runs: Vec<RunSpec> = (0..args.leaving)
        .map(|k| RunSpec {
            start,
            end,
            departure_ms: trips::T0 + k as i64 * LEAVING_MS,
            left_now: false,
            from_boat: false,
            from_name: None,
            boat: boat.clone(),
            via: Vec::new(),
            waypoints: waypoints.clone(),
            delta_time_s: None,
            motor: args.both.then_some(MotorSpec {
                below_kn: 3.0,
                kn: 5.0,
            }),
            currents: trip.currents,
            waves: false,
            wind: WindSpec::Best,
            min_depth_m: args.depth,
            clearance_m: Some(CLEARANCE_M),
            avoid_unknown: false,
            end_name: None,
            max_wind_kn: Some(MOST_WIND_KN),
            max_waves_m: Some(HIGHEST_WAVES_M),
            tack_s: None,
            gybe_s: None,
            downwind_deg: None,
            needed_motor_kn: None,
            anchor: args.anchor.filter(|_| !args.motor),
        })
        .collect();
    let batch = BatchSpec { runs: runs.clone() };
    let spec = serde_json::to_string(&batch).map_err(|e| e.to_string())?;

    if breakwater {
        let way = trips::BREAKWATER_WAY.map(|(lat_deg, lon_deg)| LatLon { lat_deg, lon_deg });
        proof::along(&runs[0], &way, open(args, world, 0.0)?, args.wind_from)?;
    }
    let data = open(args, world, args.tile_ms)?;
    let host = Host::new(data, trip.forecast.clone(), args.limit_s);
    let mut done: Vec<Option<Done>> = vec![None; args.leaving];
    let ran = job::run_batch(&host, &spec, &mut |i, d| done[i] = Some(d.clone()))
        .map_err(|e| e.to_string())?;
    let timings = host.runs();
    let timed_out = host.timed_out();
    let total = host.counts();
    let tiles = host.tiles_built();

    // outside the timings
    let proof_data = open(args, world, 0.0)?;
    let mut wrong = false;
    let mut leavings = Vec::new();
    let mut seconds = Vec::new();
    let (mut peak, mut unproved) = (0u64, Vec::new());
    let mut first = None;
    let mut charts_say = String::from("-");
    let mut sail_says = "-";
    for (i, spec) in runs.iter().enumerate() {
        let Some((s, counts)) = timings.get(i).copied() else {
            break;
        };
        seconds.push(s);
        let mut entry = json!({ "seconds": round(s), "counts": counts_json(counts) });
        let Some(d) = &done[i] else {
            let why = ran
                .failed
                .iter()
                .find(|f| f.0 == i)
                .map_or("not run".to_string(), |f| f.1.to_string());
            entry["status"] = json!("failed");
            if args.places {
                entry["message"] = json!(why);
            }
            leavings.push(entry);
            continue;
        };
        let sum = &d.summary;
        peak = peak.max(d.peak_bytes);
        let hours = sum
            .arrival_ms
            .map(|a| (a - spec.departure_ms) as f64 / 3_600_000.0);
        let mut status = sum.status.clone();
        if status == "cancelled" && timed_out {
            status = "time-limit".into();
        }
        entry["status"] = json!(status);
        let waits = job::waits(&sum.route);
        let anchored_ms: i64 = waits.iter().map(|w| w.to_ms - w.from_ms).sum();
        let anchor_hours = anchored_ms as f64 / 3_600_000.0;
        entry["waits"] = json!(waits.len());
        entry["anchor_hours"] = json!(round(anchor_hours));
        entry["distance_nm"] = json!(round(sum.distance_nm));
        entry["hours"] = json!(hours.map(round));
        entry["points"] = json!(sum.route.len());
        entry["draft_points"] = json!(sum.draft.points.len());
        entry["peak_mib"] = json!(round(d.peak_bytes as f64 / 1_048_576.0));
        entry["over_hours"] = json!(sum.over.map(|o| round(o.hours)));
        if args.places {
            entry["message"] = json!(sum.message);
        }
        let mut turns = None;
        if !sum.route.is_empty() {
            let proof = proof::prove(spec, sum, proof_data.clone(), &host)?;
            turns = Some(proof.turns);
            let (c, s) = (proof.charts(), proof.sailed());
            entry["charts"] = json!(c);
            entry["sailed"] = json!(s);
            entry["bad_legs"] = json!(proof.bad_legs);
            entry["unknown_legs"] = json!(proof.unknown_legs);
            entry["not_sailable_legs"] = json!(proof.not_sailable);
            entry["turns"] = json!(proof.turns);
            entry["time_drift_s"] = json!(round(proof.drift_s));
            wrong |= proof.bad.is_some() || proof.not_sailable > 0;
            // the worst of the leaving times is shown
            if charts_say == "-" || proof.bad.is_some() {
                charts_say = c;
            }
            if sail_says != "NOT" {
                sail_says = s;
            }
            if args.places {
                entry["where"] = json!(proof.at);
                unproved.extend(proof.at);
            }
        }
        if first.is_none() {
            first = Some((
                status,
                sum.distance_nm,
                hours,
                turns,
                sum.route.len(),
                sum.over.is_some(),
                (waits.len(), anchor_hours),
            ));
        }
        leavings.push(entry);
    }

    let (status, nm, hours, turns, points, over, (waits, anchor_hours)) =
        first.unwrap_or(("failed".into(), 0.0, None, None, 0, false, (0, 0.0)));
    let text = |v: Option<String>| v.unwrap_or_else(|| "-".into());
    let next = seconds
        .iter()
        .skip(1)
        .map(|s| format!("{s:.1}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut row = format!(
        "{name:<13} {:>7} {:<14} {:>6} {:>6} {:>5} {:>4} {:>5} {:>7.1} {:>7.1} {:>6} {:>5} {:>6} {waits:>5} {anchor_hours:>6.1}  {}{} {charts_say} {sail_says}",
        text(seconds.first().map(|s| format!("{s:.1}"))),
        if next.is_empty() { "-" } else { &next },
        total.check_calls,
        total.mask_calls,
        total.depth_calls,
        total.busy,
        total.refused,
        peak as f64 / 1_048_576.0,
        nm,
        text(hours.map(|h| format!("{h:.1}"))),
        text(turns.map(|t| t.to_string())),
        points,
        status,
        if over { " (over limits)" } else { "" },
    );
    // a later leaving time that gave no route is said too
    for (i, l) in leavings.iter().enumerate().skip(1) {
        let s = l["status"].as_str().unwrap_or("failed");
        if s != "reached" {
            row += &format!(" [leaving {}: {s}]", i + 1);
        }
    }
    if leavings.len() < runs.len() {
        row += &format!(
            " [{} leaving time(s) not run{}]",
            runs.len() - leavings.len(),
            if timed_out { ": time limit" } else { "" }
        );
    }
    for p in unproved {
        row += &format!("\n    {p}");
    }
    let json = json!({
        "trip": name,
        "charts": if args.real { "cm93" } else { "synth" },
        "boat": if args.motor { "motor" } else if args.both { "both" } else { "sail" },
        "moved_nm": round(moved_nm),
        "tiles_built": tiles,
        "calls": counts_json(total),
        // the search's tally is not handed out by the job
        "tally": Value::Null,
        "leaving": leavings,
    });
    let short = leavings.len() < runs.len() || leavings.iter().any(|l| l["status"] != "reached");
    Ok(Timed {
        row,
        json,
        wrong,
        short,
    })
}

fn main() {
    let args = args().unwrap_or_else(|e| {
        eprintln!("{e}\n{USAGE}\ntrips: {}", trips::NAMES.join(" "));
        std::process::exit(2);
    });
    let fail = |e: String| -> ! {
        eprintln!("trip-timer: {e}");
        std::process::exit(2);
    };
    let world = Arc::new(World::new().unwrap_or_else(|e| fail(e)));
    let mut file = args
        .out
        .as_ref()
        .map(|p| std::fs::File::create(p).unwrap_or_else(|e| fail(format!("{p}: {e}"))));
    println!(
        "{:<13} {:>7} {:<14} {:>6} {:>6} {:>5} {:>4} {:>5} {:>7} {:>7} {:>6} {:>5} {:>6} {:>5} {:>6}  finish charts sailed",
        "trip",
        "first_s",
        "next_s",
        "check",
        "mask",
        "depth",
        "busy",
        "rate",
        "peakMiB",
        "nm",
        "hours",
        "turns",
        "points",
        "waits",
        "anch_h",
    );
    let mut wrong = false;
    let mut broken = false;
    for name in &args.trips {
        match run_trip(&args, &world, name) {
            Ok(t) => {
                println!("{}", t.row);
                wrong |= t.wrong || t.short;
                if let Some(f) = &mut file {
                    writeln!(f, "{}", t.json).unwrap_or_else(|e| fail(format!("--out: {e}")));
                }
            }
            Err(e) => {
                println!("{name:<13} error: {e}");
                broken = true;
            }
        }
    }
    std::process::exit(if wrong {
        1
    } else if broken {
        2
    } else {
        0
    });
}
