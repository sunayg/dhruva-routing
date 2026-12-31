// SPDX-License-Identifier: GPL-3.0-or-later
mod chartmap;
mod fast;
mod gate;
mod host;
mod new;
mod polish;
mod scenarios;
mod sail;
mod tack;
mod world;

use dhruva_engine::plugins::chart_query::{ChartData, ChartQuery, Limits};
use dhruva_plugin_protocol as p;
use host::{Counts, GIVE_UP_S, Host, OPTS};
use isochrone::config::{BoatModel, Config, Step};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use isochrone::result::{Control, Error, Finish, Progress};
use isochrone::run::{Request, route};
use polar::{Boat, Polar};
use routing_plugin::chart::{ChartHazards, Policy};
use sail::{Env, Rng, T0, Wind, referee};
use std::sync::Arc;
use std::time::Instant;
use world::{Real, Synth, World};

const POLAR: &[u8] = include_bytes!("../../testdata/polars/cruiser-35ft.pol");

struct Ctl { t: Instant }
impl Control for Ctl {
    fn cancelled(&mut self) -> bool { self.t.elapsed().as_secs_f64() > GIVE_UP_S }
    fn progress(&mut self, _: &Progress) {}
}

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon { LatLon { lat_deg, lon_deg } }
fn pl(a: LatLon) -> p::LatLon { p::LatLon { lat_deg: a.lat_deg, lon_deg: a.lon_deg } }

/// The nearest place to `p` whose surroundings are open.
fn nudge(world: &World, probe: &ChartQuery, p: LatLon) -> LatLon {
    for ring in 0..400 {
        let n = (ring * 6).max(1);
        for k in 0..n {
            let q = if ring == 0 { p } else { gc_destination(p, 360.0 * k as f64 / n as f64, ring as f64 * 0.3) };
            if !world.in_ocean(q.lat_deg, q.lon_deg) { continue; }
            if (-1..=1).any(|i| (-1..=1).any(|j| world.land_fine(q.lat_deg + i as f64 * 0.01, q.lon_deg + j as f64 * 0.01))) { continue; }
            let a = p::MaskArea { south_deg: q.lat_deg - 0.004, west_deg: q.lon_deg - 0.004, north_deg: q.lat_deg + 0.004, east_deg: q.lon_deg + 0.004 };
            let g = loop { match probe.safety_mask(&a, 0.002, &OPTS) { Ok(g) => break g, Err(p::HostError::Busy) => std::thread::sleep(std::time::Duration::from_millis(50)), Err(e) => panic!("{e:?}") } };
            if (0..(g.columns * g.rows) as usize).filter(|i| (i % g.columns as usize) < 4 && (i / g.columns as usize) < 4).all(|i| (g.cells[i / 4] >> ((i % 4) * 2)) & 3 >= 2) { return q; }
        }
    }
    panic!("no open water near {p:?}");
}

/// Random sea-to-sea trips along or across coasts.
fn random_trips(world: &World, n: usize, seed: u64, lo: f64, hi: f64) -> Vec<(String, LatLon, LatLon)> {
    let mut r = Rng(seed.wrapping_mul(1009) ^ (lo as u64));
    let mut out = Vec::new();
    let sea = |p: LatLon| p.lat_deg.abs() < 58.0 && p.lon_deg.abs() < 165.0 && world.in_ocean(p.lat_deg, p.lon_deg) && !world.land_fine(p.lat_deg, p.lon_deg);
    while out.len() < n {
        let a = ll(r.range(-55.0, 60.0), r.range(-165.0, 165.0));
        if !sea(a) || !world.land_within(a.lat_deg, a.lon_deg, 30.0) { continue; }
        let mut tries = 0;
        while tries < 40 {
            tries += 1;
            let d = r.range(lo, hi);
            let b = gc_destination(a, r.range(0.0, 360.0), d);
            if !sea(b) || !world.land_within(b.lat_deg, b.lon_deg, 60.0) { continue; }
            if !reachable(world, a, b, 1.8 * d) { continue; }
            out.push((format!("rnd{lo:.0}-{}", out.len() + 1), a, b));
            break;
        }
    }
    out
}

/// A way over water on the 0.1 degree grid, no longer than `cap` nm?
fn reachable(world: &World, a: LatLon, b: LatLon, cap: f64) -> bool {
    use std::cmp::Reverse;
    let cell = |p: LatLon| (((p.lat_deg + 90.0) * 10.0) as i64, ((p.lon_deg + 180.0) * 10.0) as i64);
    let goal = cell(b);
    let mut best = std::collections::HashMap::from([(cell(a), 0.0f32)]);
    let h = |c: (i64, i64)| gc_distance_nm(ll((c.0 as f64 + 0.5) / 10.0 - 90.0, (c.1 as f64 + 0.5) / 10.0 - 180.0), b) as f32;
    let mut q = std::collections::BinaryHeap::from([Reverse((0u32, cell(a)))]);
    while let Some(Reverse((_, c))) = q.pop() {
        if c == goal { return true; }
        let d = best[&c];
        let k = (((c.0 as f64) / 10.0 - 90.0).to_radians()).cos();
        for (dr, dc) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let n = (c.0 + dr, c.1 + dc);
            if n.0 < 0 || n.0 >= 1800 || n.1 < 0 || n.1 >= 3600 || !world.ocean[(n.0 * 3600 + n.1) as usize] { continue; }
            let nd = d + ((dr as f64).hypot(dc as f64 * k) * 6.0) as f32;
            if f64::from(nd + h(n)) > cap * 1.05 || best.get(&n).is_some_and(|&v| v <= nd) { continue; }
            best.insert(n, nd);
            q.push(Reverse(((nd + h(n)).to_bits(), n)));
        }
    }
    false
}

fn pts_json(v: &[LatLon]) -> String {
    format!("[{}]", v.iter().map(|p| format!("[{:.5},{:.5}]", p.lat_deg, p.lon_deg)).collect::<Vec<_>>().join(","))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut pos = Vec::new();
    let mut opt = std::collections::HashMap::new();
    let mut i = 0;
    while i < args.len() {
        if let Some(k) = args[i].strip_prefix("--") { 
            const KNOWN: [&str; 30] = ["straight", "strict", "tack", "gate", "shut-palk", "mid-reefs", "bucket", "stream", "wind-json", "polish", "max-wind", "max-wave", "wait", "motor", "motor-below", "beyond", "seed", "departures", "days", "coast-lmin", "tile-ms", "weight", "sketch-div", "refine-div", "lmin", "corridor-steps", "trust-nm", "json", "only", "cache"];
            assert!(KNOWN.contains(&k), "unknown option --{k}");
            opt.insert(k.to_string(), args[i + 1].clone()); i += 2; }
        else { pos.push(args[i].clone()); i += 1; }
    }
    if pos.len() < 3 {
        eprintln!("scenarios: {}", scenarios::NAMES);
        eprintln!("usage: <synth|cm93> <1..5|random N SEED LO-HI> <old|new|both> [--seed n] [--departures n] [--days n] [--coast-lmin nm] [--tile-ms x] [--weight w] [--sketch-div n] [--refine-div n] [--lmin nm] [--corridor-steps n] [--trust-nm d] [--json path]");
        std::process::exit(2);
    }
    let num = |k: &str, d: f64| opt.get(k).map_or(d, |v| v.parse().expect("number"));
    let seed = num("seed", 1.0) as u64;
    let departures = num("departures", 1.0) as usize;
    let tile_ms = num("tile-ms", 6.5);
    let (walls, shoal_reefs) = scenarios::shoals(&pos[1]);
    let d = new::Params::default();
    let par = new::Params { weight: num("weight", d.weight), sketch_div: num("sketch-div", d.sketch_div), refine_div: num("refine-div", d.refine_div), lmin: num("lmin", d.lmin), coast_lmin: num("coast-lmin", d.coast_lmin), corridor_steps: num("corridor-steps", d.corridor_steps), trust_nm: num("trust-nm", if walls.is_empty() && !pos[1].ends_with("-harbour") && !pos[1].ends_with("-strait") && !pos[1].ends_with("-narrows") { d.trust_nm } else { 0.0 }), wait: num("wait", 0.0) != 0.0, polish: num("polish", 1.0) != 0.0, bucket_h: num("bucket", d.bucket_h), gate: num("gate", 1.0) != 0.0, strict: opt.get("strict").map(|_| num("strict", 1.0) != 0.0), tack: num("tack", 1.0) != 0.0, straight: num("straight", 0.0) != 0.0 };
    let palk = num("shut-palk", 0.0) as u8;
    let mid_reefs = num("mid-reefs", 0.0) != 0.0;
    let (max_wind, max_wave) = (num("max-wind", f64::INFINITY), num("max-wave", f64::INFINITY));
    let (motor, motor_below) = (num("motor", 0.0), num("motor-below", 2.0));
    let beyond = match opt.get("beyond").map(String::as_str) { None => false, Some("average") => true, Some(x) => panic!("unknown --beyond {x}") };
    sail::DAYS.store(num("days", 16.0) as i64, std::sync::atomic::Ordering::Relaxed);
    let world = Arc::new(World::new());
    let data = |delay: f64, reefs: &[(f64, f64, f64)]| -> Arc<dyn ChartData> {
        match pos[0].as_str() {
            "synth" => Arc::new(Synth { world: world.clone(), tile_ms: delay, palk, reefs: reefs.to_vec(), walls: walls.clone() }),
            "cm93" => Arc::new(Real::open(world.clone())),
            x => panic!("unknown charts {x}"),
        }
    };
    let fixed = [
        ("harbour", ll(18.85, 72.80), ll(18.65, 72.82)),
        ("coastal", ll(18.9075, 72.80), ll(16.568, 73.25)),
        ("crossing", ll(18.85, 72.75), ll(23.70, 58.65)),
        ("ocean", ll(-33.85, 18.35), ll(-8.05, -34.80)),
        ("around", ll(18.85, 72.75), ll(13.10, 80.35)),
    ];
    let scenario = scenarios::get(&world, &pos[1], num("stream", 1.0));
    let (trips, method_at): (Vec<(String, LatLon, LatLon)>, usize) = if let Some(s) = &scenario {
        (vec![(s.name.clone(), s.from, s.to)], 2)
    } else if pos[1] == "random" {
        let (lo, hi) = pos[4].split_once('-').expect("LO-HI");
        (random_trips(&world, pos[2].parse().unwrap(), pos[3].parse().unwrap(), lo.parse().unwrap(), hi.parse().unwrap()), 5)
    } else {
        let v = pos[1].split(',').map(|s| { let t = fixed[s.parse::<usize>().expect("trip 1-5") - 1]; (t.0.to_string(), t.1, t.2) }).collect();
        (v, 2)
    };
    let method = pos[method_at].as_str();
    let only: Option<usize> = opt.get("only").map(|v| v.parse().unwrap());
    let polar = Polar::open_bytes("cruiser-35ft.pol", POLAR).expect("polar");
    let probe = ChartQuery::with_limits(data(0.0, &[]), Limits { budget_burst_ms: 1e12, budget_refill_ms_per_s: 1e9, ..Limits::default() });
    let mk_referee = |reefs: &[(f64, f64, f64)]| ChartQuery::with_limits(data(0.0, reefs), Limits { budget_burst_ms: 1e12, budget_refill_ms_per_s: 1e9, call_deadline: std::time::Duration::from_secs(600), ..Limits::default() });
    let mut json = Vec::new();
    if let (Some(path), Some(s)) = (opt.get("wind-json"), &scenario) {
        let mut days = Vec::new();
        for day in [2, 4, 6, 8] {
            let mut v = Vec::new();
            for la in (5..=55).step_by(2) {
                for lo in (-75..=-15).step_by(2) {
                    if let Some((kn, from)) = s.wind.at(ll(f64::from(la), f64::from(lo)), f64::from(day * 24)) { v.push(format!("[{la},{lo},{kn:.1},{from:.0}]")); }
                }
            }
            days.push(format!("{{\"day\":{day},\"lat_lon_kn_from\":[{}]}}", v.join(",")));
        }
        std::fs::write(path, format!("[{}]", days.join(","))).expect("wind json");
    }
    for (ti, (name, a, b)) in trips.iter().enumerate() {
        if only.is_some_and(|n| n != ti + 1) { continue; }
        let start = nudge(&world, &probe, *a);
        let end = nudge(&world, &probe, *b);
        let own_wind;
        let wind: &Wind = match &scenario {
            Some(s) => &s.wind,
            None => { own_wind = sail::wind(start, end, seed.wrapping_add(if pos[1] == "random" { ti as u64 * 31 } else { 0 })); &own_wind }
        };
        let mut wind_beyond;
        let wind: &Wind = if beyond {
            wind_beyond = Wind { weather: wind.weather.clone(), ..*wind };
            wind_beyond.beyond = true;
            &wind_beyond
        } else { wind };
        let env = Env { wind, polar: &polar, max_wind, max_wave, motor, motor_below };
        let vmax = (0..=160).map(|k| { let tws = (wind.max_kn + wind.max_current_kn).max(18.0) * k as f64 / 160.0; (40..=160).map(|a| sail::speed(&polar, a as f64, tws)).fold(0.0, f64::max) }).fold(0.0, f64::max).max(motor) + wind.max_current_kn;
        println!("# trip {name}: {:.4},{:.4} -> {:.4},{:.4} (nudged {:.1} / {:.1} nm), {:.0} nm direct, wind seed {seed}, max {:.0} kn, vmax {vmax:.1}",
            start.lat_deg, start.lon_deg, end.lat_deg, end.lon_deg, gc_distance_nm(*a, start), gc_distance_nm(*b, end), gc_distance_nm(start, end), wind.max_kn);
        // reefs on the unhindered route, far from land
        let mut reefs: Vec<(f64, f64, f64)> = shoal_reefs.clone();
        let mut clear_h = f64::NAN;
        if mid_reefs {
            let host = Host::new(data(tile_ms, &[]));
            host.t0.set(Instant::now());
            let r = new::route(&world, env, vmax, &host, &mut chartmap::ChartMap::default(), start, end, 0.0, par);
            let pts = gate::samples(r.route.as_deref().expect("unhindered route"), 2.0);
            clear_h = referee(r.route.as_deref().unwrap(), &r.waits, 0.0, &env).arrival_h;
            let far: Vec<LatLon> = pts.iter().copied().filter(|p| !world.land_within(p.lat_deg, p.lon_deg, 40.0)).collect();
            for (k, rad) in [(0.2, 0.5), (0.4, 2.5), (0.6, 1.0), (0.8, 2.0)] {
                if let Some(p) = far.get((far.len() as f64 * k) as usize) { reefs.push((p.lat_deg, p.lon_deg, rad)); }
            }
            println!("# unhindered {clear_h:.2} h, reefs {reefs:?}");
        }
        let referee_q = mk_referee(&reefs);
        for m in ["old", "new"] {
            if method != "both" && method != m { continue; }
            let host = Host::new(data(tile_ms, &reefs));
            let mut chart = chartmap::ChartMap::default();
            for dep in 0..departures {
                let dep_h = dep as f64 * 6.0;
                let before: Counts = host.counts();
                let blocks_before = chart.coarse.len() + chart.fine.len();
                let t = Instant::now();
                host.t0.set(t);
                let (route_pts, search_h, cands, peak, rounds, note, extra);
                let mut waits: Vec<f64> = Vec::new();
                let mut gate_s = 0.0;
                let (mut tacks, mut cut, mut untacked, mut tack_s) = (0, 0u32, 0, 0.0);
                let mut turns_total = 0;
                let (mut polish_s, mut unpolished_h) = (0.0, f64::NAN);
                let mut extra_json = String::new();
                if m == "old" {
                    let boat = BoatModel::Sail(Boat { polars: vec![polar.clone()] });
                    let mut cfg = Config::new_route_defaults(boat);
                    cfg.hazard.min_depth_m = 5.0;
                    if max_wind.is_finite() { cfg.max_true_wind_kn = max_wind; }
                    if max_wave.is_finite() { cfg.max_swell_m = max_wave; }
                    cfg.currents = wind.has_current;
                    if motor > 0.0 { cfg.use_motor = true; cfg.motor_speed_kn = motor; cfg.motor_speed_threshold_kn = motor_below; }
                    cfg.hazard.clearance_m = 185.2;
                    cfg.step = Step::FollowWater { min_s: 300.0, max_s: 10800.0 };
                    let mut req = Request::new(start, end, T0 + (dep_h * sail::HOUR_MS) as i64, cfg);
                    req.budget_bytes = 160 * 1024 * 1024;
                    let hz = ChartHazards::open(&host, &host, Policy::default()).unwrap_or_else(|e| panic!("{e}"));
                    let out = route(&req, &wind.weather, &hz, &mut Ctl { t });
                    rounds = 0;
                    extra = String::new();
                    match out {
                        Ok(o) => {
                            route_pts = match o.finish { Finish::Reached => Some(o.route.iter().map(|p| p.at).collect::<Vec<_>>()), _ => None };
                            search_h = o.arrival_ms.map_or(f64::NAN, |ms| (ms - req.departure_ms) as f64 / sail::HOUR_MS);
                            cands = o.work.candidates;
                            peak = o.work.peak_bytes as usize;
                            note = match o.finish {
                                Finish::Reached => hz.failure().unwrap_or_default(),
                                Finish::ForecastEnded { short_by_nm, .. } => format!("forecast ended {short_by_nm:.0} nm short"),
                                Finish::Blocked { step, reason, .. } => format!("blocked at isochrone {step} ({reason:?}), {:.1} nm short", o.route.last().map_or(f64::NAN, |p| gc_distance_nm(p.at, end))),
                                Finish::StepLimit { .. } => "step limit".into(),
                            };
                        }
                        Err(e) => {
                            route_pts = None; search_h = f64::NAN;
                            (cands, peak) = match &e { Error::Cancelled(p) => (p.work.candidates, p.work.peak_bytes as usize), Error::TooBig { partial, needed_bytes, .. } => (partial.work.candidates, *needed_bytes as usize), _ => (0, 0) };
                            note = match e { Error::Cancelled(_) => "gave up after 15 min".into(), e => e.to_string() };
                        }
                    }
                } else {
                    let r = new::route(&world, env, vmax, &host, &mut chart, start, end, dep_h, par);
                    waits = r.waits.clone();
                    (tacks, cut, untacked, tack_s) = (r.tacks, r.cut, r.untacked, r.tack_s);
                    polish_s = r.polish_s;
                    gate_s = r.gate_s;
                    unpolished_h = r.unpolished_h;
                    route_pts = r.route.clone();
                    search_h = r.arrival_h;
                    cands = r.stats.labels;
                    peak = r.stats.peak_bytes;
                    rounds = r.rounds;
                    note = r.note.clone();
                    extra = format!(" popped={} sketch_h={:.2} hint={} prove_fail={} W={:?} trusted={}", r.stats.popped, r.sketch_h, r.res, r.prove_failures, r.corridor_nm.iter().map(|w| w.round()).collect::<Vec<_>>(), chart.trusted);
                    for l in &r.log { println!("#   {l}"); }
                    let blocks: Vec<String> = chart.coarse.keys().map(|k| format!("[{:.2},{:.2},0.25]", k.1 as f64 * 0.25, k.0 as f64 * 0.25)).chain(chart.fine.keys().map(|k| format!("[{:.2},{:.2},0.05]", k.1 as f64 * 0.05, k.0 as f64 * 0.05))).collect();
                    let unasked: Vec<String> = chart.unasked.iter().map(|k| format!("[{:.2},{:.2},0.25]", k.1 as f64 * 0.25, k.0 as f64 * 0.25)).collect();
                    let blocks: Vec<String> = blocks.into_iter().filter(|b| !unasked.contains(b)).collect();
                    extra_json = format!(",\"sketch\":{},\"corridor_nm\":{:?},\"blocks\":[{}],\"not_needed\":[{}],\"reefs\":{:?}", pts_json(&r.sketch), r.corridor_nm, blocks.join(","), unasked.join(","), reefs.iter().map(|r| [r.0, r.1, r.2]).collect::<Vec<_>>());
                }
                let total = t.elapsed().as_secs_f64();
                let c = host.counts().since(before);
                // referee and recheck, outside the timings
                let (mut ref_h, mut dist, mut legs) = (f64::NAN, f64::NAN, "no route".to_string());
                let mut more = String::new();
                if let Some(pts) = &route_pts {
                    let judge = match scenario.as_ref().and_then(|s| s.changed.as_ref()) {
                        // planned on one forecast, sailed in another
                        Some(w) => Env { wind: w, max_wind: if max_wind.is_finite() { max_wind } else { 30.0 }, ..env },
                        None => env,
                    };
                    let r = referee(pts, &waits, dep_h, &judge);
                    turns_total = r.turns;
                    ref_h = r.arrival_h; dist = r.dist_nm;
                    more = format!(" clamped={} past_forecast={} beyond_h={:.1} beyond_nm={:.0} wait_h={:.1} motor_h={:.1} max_wind={:.1} max_wave={:.1} over_h={:.2}", r.clamped, r.past, r.past_h, r.past_nm, r.wait_h, r.motor_h, r.max_wind, r.max_wave, r.over_h);
                    if let Some((la, lo, t)) = r.over_at { more += &format!(" worst_over={:.0}% at {la:.2},{lo:.2} +{:.0}h", 100.0 * (r.excess - 1.0), t - dep_h); }
                    let segs: Vec<p::ChartSegment> = pts.windows(2).map(|w| p::ChartSegment { from: pl(w[0]), to: pl(w[1]) }).collect();
                    let res = referee_q.check_segments(&segs, &OPTS).expect("recheck");
                    let count = |c| res.iter().filter(|r| r.class == c).count();
                    let (la, sh, un) = (count(p::SegmentClass::Land), count(p::SegmentClass::Shallow), count(p::SegmentClass::Unknown));
                    legs = if la + sh == 0 { format!("clear({} legs,{un} unknown)", segs.len()) } else { format!("BAD(land {la},shallow {sh} of {})", segs.len()) };
                                    }
                println!("RESULT trip={name} method={m} dep=+{dep_h:.0}h total_s={total:.2} own_s={:.2} chart_s={:.2} wait_s={:.2} check_calls={} segments={} mask_calls={} mask_cells={} tiles={} busy={} refused={} cands={cands} peak_MiB={:.1} dist_nm={dist:.1} search_h={search_h:.2} referee_h={ref_h:.2} rounds={rounds} polish_s={polish_s:.2} gate_s={gate_s:.2} unhindered_h={clear_h:.2} unpolished_h={unpolished_h:.2} legs={legs}{more} tacks={tacks} turns_total={turns_total} cut={cut} untacked={untacked} tack_s={tack_s:.2}{extra} note=\"{note}\" blocks_new={}",
                    total - c.chart_s - c.wait_s, c.chart_s, c.wait_s, c.check_calls, c.segments, c.mask_calls, c.mask_cells, c.tiles, c.busy, c.refused, peak as f64 / 1048576.0, chart.coarse.len() + chart.fine.len() - blocks_before);
                json.push(format!("{{\"trip\":\"{name}\",\"method\":\"{m}\",\"departure_h\":{dep_h},\"route\":{}{extra_json}}}", pts_json(route_pts.as_deref().unwrap_or(&[]))));
            }
        }
    }
    if let Some(p) = opt.get("json") { std::fs::write(p, format!("[{}]", json.join(","))).expect("json"); }
}
