// SPDX-License-Identifier: GPL-3.0-or-later
//! B4: what is drawn on the chart. Pure functions: the isochrones (replaced
//! at most once a second), the route (unchecked legs dashed in `caution`),
//! the marks and gates.

mod common;

use common::*;
use dhruva_plugin_sdk::prelude::timed_layers::TimedFeature;
use dhruva_plugin_sdk::prelude::*;
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::result::{Isochrone, Ring};
use routing_plugin::fronts::{Front, Fronts};
use routing_plugin::job::{RoutePt, Summary, run_compute};
use routing_plugin::layers::{
    IsoLayer, Mark, Place, Throttle, limit_features, picture, place_features, routes_buttons,
    routes_features, so_far_features,
};
use routing_plugin::routes::{Found, Routes};

const H: i64 = 3_600_000;

fn ll(lat: f64, lon: f64) -> LatLon {
    LatLon {
        lat_deg: lat,
        lon_deg: lon,
    }
}

fn ring(n: usize, r: f64) -> Ring {
    let points = (0..n)
        .map(|i| {
            let a = i as f64 / n as f64 * std::f64::consts::TAU;
            ll(50.0 + r * a.sin(), -5.0 + r * a.cos())
        })
        .collect::<Vec<_>>();
    Ring {
        inverted: false,
        parent: None,
        nodes: vec![0; points.len()],
        points,
    }
}

fn iso(hours: i64, rings: Vec<Ring>) -> Isochrone {
    Isochrone {
        time_ms: T0 + hours * H,
        delta_s: 3600.0,
        rings,
    }
}

fn line_points(f: &Feature) -> usize {
    match &f.geometry {
        Geometry::Polyline(p) => p.points.len(),
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- throttle

#[test]
fn the_layer_is_replaced_at_most_once_a_second() {
    let mut t = Throttle::new(1.0);
    assert!(t.ready(0.0), "the first is always allowed");
    assert!(!t.ready(0.4));
    assert!(!t.ready(0.99));
    assert!(t.ready(1.0));
    assert!(!t.ready(1.5));
    assert!(t.ready(2.6));
}

// -------------------------------------------------------------- isochrones

#[test]
fn each_front_is_a_line() {
    let mut l = IsoLayer::new();
    l.push(&iso(0, vec![ring(8, 0.1)]));
    l.push(&iso(1, vec![ring(8, 0.2)]));
    l.push(&iso(3, vec![ring(8, 0.3)]));
    let f = l.features();
    assert_eq!(f.len(), 3);
    // a ring is closed
    assert_eq!(line_points(&f[0]), 9);
}

/// Role, style, width, label and id of a line.
fn look(f: &Feature) -> (ColourRole, LineStyle, f32, Option<String>, Option<String>) {
    match &f.geometry {
        Geometry::Polyline(p) => (f.role, p.style, p.width_mm, p.label.clone(), f.id.clone()),
        other => panic!("{other:?}"),
    }
}

/// Fronts of `n` hours; front `h` is the ring round 50°N of radius
/// `0.01 (h + 1)`.
fn fronts(n: i64) -> IsoLayer {
    let mut l = IsoLayer::new();
    for h in 0..n {
        l.push(&iso(h, vec![ring(4, 0.01 * (h + 1) as f64)]));
    }
    l
}

/// Which fronts of [`fronts`] are drawn, in the order drawn.
fn hours_drawn(f: &[Feature]) -> Vec<i64> {
    f.iter()
        .map(|f| match &f.geometry {
            // the second point of a ring of four is its northmost
            Geometry::Polyline(p) => ((p.points[1].lat_deg - 50.0) / 0.01).round() as i64 - 1,
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn the_newest_front_stands_out_and_the_older_ones_are_faint() {
    let f = fronts(20).features();
    let (newest, older) = f.split_last().unwrap();
    let (role, style, width, label, id) = look(newest);
    assert!(matches!(role, ColourRole::Secondary) && matches!(style, LineStyle::Solid));
    assert_eq!((width, label, id), (0.55, None, None));
    for o in older {
        let (role, style, width, label, id) = look(o);
        assert!(matches!(role, ColourRole::Muted) && matches!(style, LineStyle::Solid));
        assert_eq!((width, label, id), (0.25, None, None));
    }
}

#[test]
fn at_most_twelve_older_fronts_are_kept_every_kth_from_the_start() {
    let every = |k: i64, last_older: i64, newest: i64| {
        let mut v: Vec<i64> = (0..=last_older).step_by(k as usize).collect();
        v.push(newest);
        v
    };
    for (n, k) in [(1, 1), (13, 1), (14, 2), (25, 2), (26, 4), (49, 4), (50, 8)] {
        let drawn = hours_drawn(&fronts(n).features());
        assert_eq!(drawn, every(k, n - 2, n - 1), "{n} fronts");
        assert!(drawn.len() <= 13, "{n}");
    }
}

#[test]
fn the_best_way_so_far_is_one_dotted_line_on_top() {
    let mut l = fronts(3);
    let way = [ll(50.0, -5.0), ll(50.1, -4.9), ll(50.2, -4.8)];
    l.set_track(&way);
    let f = l.features();
    assert_eq!(f.len(), 4);
    let top = f.last().unwrap();
    let (role, style, width, label, id) = look(top);
    assert!(matches!(role, ColourRole::Primary) && matches!(style, LineStyle::Dot));
    assert_eq!((width, label, id), (0.7, None, None));
    assert_eq!(line_points(top), 3);
    // nothing else is dotted
    for o in &f[..3] {
        assert!(!matches!(look(o).1, LineStyle::Dot));
    }
}

#[test]
fn nothing_to_draw_is_no_features() {
    assert!(IsoLayer::new().features().is_empty());
    let mut l = IsoLayer::new();
    let mut hole = ring(6, 0.05);
    hole.inverted = true;
    l.push(&iso(0, vec![hole]));
    l.set_track(&[ll(50.0, -5.0)]);
    assert!(l.features().is_empty(), "a hole and one point");
    l.set_track(&[ll(50.0, -5.0), ll(50.1, -5.0)]);
    assert_eq!(l.features().len(), 1);
}

#[test]
fn a_new_front_is_never_drawn_with_an_old_way() {
    let mut l = fronts(1);
    l.set_track(&[ll(50.0, -5.0), ll(50.1, -5.0)]);
    assert_eq!(l.features().len(), 2);
    // the same front again keeps its way
    l.push(&iso(0, vec![ring(4, 0.01)]));
    assert_eq!(l.features().len(), 2);
    l.push(&iso(1, vec![ring(4, 0.02)]));
    let f = l.features();
    assert_eq!(f.len(), 2, "two fronts, no way yet");
    assert!(f.iter().all(|f| !matches!(look(f).1, LineStyle::Dot)));
}

#[test]
fn a_front_shown_twice_is_replaced_not_added() {
    let mut l = IsoLayer::new();
    l.push(&iso(1, vec![ring(6, 0.1)]));
    l.push(&iso(1, vec![ring(6, 0.2)]));
    assert_eq!(l.len(), 1);
}

#[test]
fn holes_are_left_out_and_big_rings_are_thinned() {
    let mut hole = ring(6, 0.05);
    hole.inverted = true;
    hole.parent = Some(0);
    let mut l = IsoLayer::new();
    l.push(&iso(0, vec![ring(5000, 0.5), hole]));
    let f = l.features();
    assert_eq!(f.len(), 1, "the hole is not drawn");
    assert!(line_points(&f[0]) <= 201);
    assert!(line_points(&f[0]) >= 100);
}

#[test]
fn a_front_with_many_rings_is_many_features() {
    let mut l = IsoLayer::new();
    l.push(&iso(0, vec![ring(8, 0.1), ring(8, 0.3)]));
    let f = l.features();
    assert_eq!(f.len(), 2);
}

// ------------------------------------------------------------------ routes

fn pt(i: i64, unchecked: bool) -> RoutePt {
    RoutePt {
        lat_deg: 50.0 + i as f64 * 0.1,
        lon_deg: -5.0,
        time_ms: T0 + i * H,
        depth_unchecked: unchecked,
        over: false,
        motor: false,
        motor_needed: false,
        anchored: false,
        tws_kn: None,
        twd_deg: None,
        twa_deg: None,
        sog_kn: None,
    }
}

fn base() -> Summary {
    let h = FakeHost::uniform_w();
    run_compute(&h, &uniform_w_spec("")).unwrap().summary
}

/// A route that arrives, along `route`, found at `T0`.
fn found(base: &Summary, route: Vec<RoutePt>) -> Found {
    let mut s = base.clone();
    s.status = "reached".into();
    s.departure_ms = route[0].time_ms;
    s.arrival_ms = route.last().map(|p| p.time_ms);
    s.short_nm = None;
    s.route = route;
    Found {
        letter: ' ',
        spec: serde_json::from_str(&uniform_w_spec("")).unwrap(),
        summary: s,
        boat: "Sailing boat 35 ft".into(),
        wind: "ICON 06Z".into(),
        wind_file: None,
        wind_run_ms: Some(T0),
        found_ms: T0,
        draft: None,
        saved: false,
    }
}

/// Routes with these legs unchecked (by the point they lead into).
fn routes(unchecked: &[&[i64]]) -> Routes {
    let base = base();
    let mut r = Routes::default();
    for u in unchecked {
        let line = (0..7).map(|i| pt(i, u.contains(&i))).collect();
        r.add(found(&base, line)).unwrap();
    }
    r
}

struct Line {
    id: Option<String>,
    role: ColourRole,
    dash: bool,
    width_mm: f32,
    lats: Vec<f64>,
}

fn lines(f: &[TimedFeature]) -> Vec<Line> {
    f.iter()
        .filter_map(|t| match &t.feature.geometry {
            Geometry::Polyline(p) => Some(Line {
                id: t.feature.id.clone(),
                role: t.feature.role,
                dash: matches!(p.style, LineStyle::Dash),
                width_mm: p.width_mm,
                lats: p.points.iter().map(|q| q.lat_deg).collect(),
            }),
            _ => None,
        })
        .collect()
}

/// The lines of one route: its own id and those made from it.
fn of(f: &[TimedFeature], letter: char) -> Vec<Line> {
    lines(f)
        .into_iter()
        .filter(|l| l.id.as_deref().is_some_and(|i| i.starts_with(letter)))
        .collect()
}

fn letters(f: &[TimedFeature]) -> Vec<String> {
    f.iter()
        .filter_map(|t| match &t.feature.geometry {
            Geometry::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_picked_route_is_bold_and_the_rest_thin_with_letters() {
    let mut r = routes(&[&[], &[], &[]]);
    r.pick('B');
    let f = routes_features(&r);
    let width = |l: char| of(&f, l)[0].width_mm;
    assert!(width('B') > width('A') && width('A') == width('C'));
    assert_eq!(of(&f, 'A')[0].id.as_deref(), Some("A"), "a row's id");
    assert!(matches!(of(&f, 'A')[0].role, ColourRole::Primary));
    // the picked one is drawn over the others
    assert_eq!(lines(&f).last().unwrap().id.as_deref(), Some("B"));
    let mut said = letters(&f);
    said.sort();
    assert_eq!(said, ["A", "B", "C"]);
    // the letters do not sit on one another, though the routes do
    let at: Vec<f64> = f
        .iter()
        .filter_map(|t| match &t.feature.geometry {
            Geometry::Text(t) => Some(t.at.lat_deg),
            _ => None,
        })
        .collect();
    assert!((at[0] - at[1]).abs() > 0.01, "{at:?}");
    // one route needs no letter, and no routes draw nothing
    assert!(letters(&routes_features(&routes(&[&[]]))).is_empty());
    assert!(routes_features(&Routes::default()).is_empty());
    // the lines are there at any time the person looks at, also before
    let line = f.iter().find(|t| t.feature.id.as_deref() == Some("A"));
    let line = line.unwrap();
    assert!(line.from_ms < T0 && line.to_ms > T0 + 1000 * H);
}

#[test]
fn unchecked_legs_stay_dashed_on_every_route() {
    // legs into points 3 and 4 of A, and into point 1 of B, are unchecked
    let mut r = routes(&[&[3, 4], &[1], &[]]);
    for picked in ['A', 'B', 'C'] {
        r.pick(picked);
        let f = routes_features(&r);
        for (letter, unchecked) in [('A', vec![3, 4]), ('B', vec![1]), ('C', vec![])] {
            let all = of(&f, letter);
            // a tap anywhere picks the route: one line, its own id, whole
            assert_eq!(all[0].id, Some(letter.to_string()));
            assert_eq!(all[0].lats.len(), 7);
            for i in 1..7 {
                let leg = [pt(i - 1, false).lat_deg, pt(i, false).lat_deg];
                let over = |l: &Line| l.lats.windows(2).any(|w| w == leg);
                let solid = all.iter().any(|l| !l.dash && over(l));
                let dashed = all
                    .iter()
                    .any(|l| l.dash && matches!(l.role, ColourRole::Caution) && over(l));
                if unchecked.contains(&i) {
                    assert!(dashed && !solid, "{letter} leg {i}");
                } else {
                    assert!(solid, "{letter} leg {i}");
                }
            }
        }
        // no two features share an id
        let mut ids: Vec<_> = f.iter().filter_map(|t| t.feature.id.clone()).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n, "{ids:?}");
    }
}

/// The boat drawn at `t`.
fn boat_at(f: &[TimedFeature], t: i64) -> Option<LatLon> {
    let mut at = f
        .iter()
        .filter(|x| x.from_ms <= t && t <= x.to_ms)
        .filter_map(|x| match &x.feature.geometry {
            Geometry::Point(p) => Some(ll(p.at.lat_deg, p.at.lon_deg)),
            _ => None,
        });
    let first = at.next();
    assert!(at.next().is_none(), "one boat");
    first
}

#[test]
fn the_boat_is_where_the_route_is_at_that_time() {
    let base = base();
    let mut r = Routes::default();
    // two long fast legs: 6 nm in an hour, then 30 nm in two
    let route = vec![
        pt(0, false),
        RoutePt {
            time_ms: T0 + H,
            ..pt(1, false)
        },
        RoutePt {
            time_ms: T0 + 3 * H,
            ..pt(6, false)
        },
    ];
    r.add(found(&base, route.clone())).unwrap();
    // another route has no boat of its own
    r.add(found(&base, (0..3).map(|i| pt(i, false)).collect()))
        .unwrap();
    let f = routes_features(&r);
    let near = |t: i64, lat: f64| {
        let at = boat_at(&f, t).unwrap_or_else(|| panic!("no boat at {t}"));
        let d = gc_distance_nm(at, ll(lat, -5.0));
        assert!(d <= 0.1, "{t}: {d} nm from {lat}");
    };
    near(T0, 50.0);
    near(T0 + H / 2, 50.05);
    near(T0 + 2 * H, 50.35);
    near(T0 + 3 * H, 50.6);
    for i in 0..=300 {
        near(T0 + H + i * 2 * H / 300, 50.1 + 0.5 * i as f64 / 300.0);
    }
    assert!(boat_at(&f, T0 - 1).is_none(), "not left yet");
    assert!(boat_at(&f, T0 + 3 * H + 1).is_none(), "arrived");
    // it goes with the picked route
    r.pick('B');
    let f = routes_features(&r);
    assert!(boat_at(&f, T0 + H + H / 2).is_some());
    assert!(boat_at(&f, T0 + 2 * H + 1).is_none());
}

#[test]
fn the_button_is_a_typed_time_and_fits() {
    let text = |b: &ChartButton| -> usize {
        b.label
            .iter()
            .map(|c| match c {
                Cell::Text(t) => t.chars().count(),
                _ => 0,
            })
            .sum()
    };
    assert!(routes_buttons(&Routes::default()).is_empty());
    for n in 1..=6 {
        let mut r = routes(&vec![&[][..]; n]);
        r.pick(if n > 1 { 'B' } else { 'A' });
        let b = routes_buttons(&r);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].id, "routes");
        assert_eq!(b[0].opens.as_deref(), Some("routing"));
        assert!(!b[0].outside_only);
        assert!(
            b[0].label.len() <= 4 && text(&b[0]) <= 40,
            "{:?}",
            b[0].label
        );
        match (n, b[0].label.as_slice()) {
            (1, [Cell::Text(t), Cell::Time(at)]) => {
                assert_eq!(t, "Arrives about");
                assert_eq!(*at, T0 + 6 * H);
            }
            (_, [Cell::Text(t), Cell::Time(at)]) => {
                assert_eq!(t, &format!("{n} routes, B arrives about"));
                assert_eq!(*at, T0 + 6 * H);
            }
            (_, other) => panic!("{other:?}"),
        }
    }
    // a route that stops short arrives nowhere, and says so
    let base = base();
    let mut short = found(&base, (0..7).map(|i| pt(i, false)).collect());
    short.summary.status = "forecast-ended".into();
    short.summary.arrival_ms = None;
    let mut r = Routes::default();
    r.add(short.clone()).unwrap();
    let b = routes_buttons(&r);
    assert!(matches!(b[0].label.as_slice(), [Cell::Text(t)] if t == "Route stops short"));
    assert!(matches!(b[0].level, Level::Warning));
    r.add(short).unwrap();
    let b = routes_buttons(&r);
    assert!(matches!(b[0].label.as_slice(), [Cell::Text(t)] if t == "2 routes, A stops short"));
}

#[test]
fn six_long_routes_fit_the_layer_limits() {
    let base = base();
    let mut r = Routes::default();
    // 12,000 points and 6,000 nm each, every other leg unchecked
    for _ in 0..6 {
        let line = (0..12_000)
            .map(|i| RoutePt {
                lat_deg: -50.0 + i as f64 / 120.0,
                time_ms: T0 + i * H / 12,
                ..pt(i, i % 2 == 0)
            })
            .collect();
        r.add(found(&base, line)).unwrap();
    }
    let f = routes_features(&r);
    assert!(f.len() < 100_000, "{}", f.len());
    let mut bytes = 0;
    for t in &f {
        bytes += 64;
        if let Geometry::Polyline(p) = &t.feature.geometry {
            assert!(p.points.len() <= 10_000, "{}", p.points.len());
            bytes += p.points.len() * 18;
        }
    }
    assert!(bytes < 16 << 20, "{bytes}");
}

// -------------------------------------------------- while more are searched

#[test]
fn routes_found_so_far_are_all_thin_each_with_its_letter_and_no_boat() {
    let mut r = routes(&[&[3, 4], &[]]);
    r.pick('B');
    let found: Vec<&Found> = r.all().iter().collect();
    let f = so_far_features(&found);
    assert!(lines(&f).iter().all(|l| l.width_mm <= 0.5), "none bold");
    assert_eq!(letters(&f), ["A", "B"]);
    assert!(
        !f.iter()
            .any(|t| matches!(t.feature.geometry, Geometry::Point(_))),
        "no boat"
    );
    // unchecked legs stay dashed
    assert!(
        of(&f, 'A')
            .iter()
            .any(|l| l.dash && matches!(l.role, ColourRole::Caution))
    );
    assert!(f.iter().all(|t| t.from_ms < T0 && t.to_ms > T0 + 1000 * H));
    // one route has its letter too, and only the routes given are drawn
    let one = so_far_features(&found[1..]);
    assert_eq!(letters(&one), ["B"]);
    assert!(of(&one, 'A').is_empty());
    assert!(so_far_features(&[]).is_empty());
}

// ------------------------------------------------------------ marks, gates

#[test]
fn a_circle_is_a_polygon_all_round_the_mark() {
    let f = limit_features(&[Mark::Circle {
        at: ll(50.0, -4.0),
        radius_nm: 1.0,
    }]);
    assert_eq!(f.len(), 1);
    match &f[0].geometry {
        Geometry::Polygon(p) => {
            assert!(p.points.len() >= 24);
            for q in &p.points {
                let d = gc_distance_nm(ll(50.0, -4.0), ll(q.lat_deg, q.lon_deg));
                assert!((d - 1.0).abs() < 0.01, "{d}");
            }
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_gate_is_a_line_between_its_ends() {
    let f = limit_features(&[Mark::Gate {
        a: ll(50.0, -4.0),
        b: ll(50.1, -4.0),
    }]);
    assert_eq!(f.len(), 1);
    assert_eq!(line_points(&f[0]), 2);
    assert!(limit_features(&[]).is_empty());
}

#[test]
fn a_place_is_a_symbol_with_its_name() {
    let f = place_features(&[Place {
        id: "to".into(),
        at: ll(50.0, -4.0),
        symbol: PluginSymbol::Flag,
        label: "To".into(),
        bad: false,
    }]);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].id.as_deref(), Some("to"));
    assert!(matches!(f[0].role, ColourRole::Primary));
    assert!(f[0].details.is_none());
    match &f[0].geometry {
        Geometry::Point(p) => {
            assert!(matches!(p.symbol, Symbol::Plugin(PluginSymbol::Flag)));
            assert_eq!((p.at.lat_deg, p.at.lon_deg), (50.0, -4.0));
            assert_eq!(p.label.as_deref(), Some("To"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_bad_place_is_in_danger() {
    let f = place_features(&[Place {
        id: "to".into(),
        at: ll(50.0, -4.0),
        symbol: PluginSymbol::Flag,
        label: "To: on land".into(),
        bad: true,
    }]);
    assert!(matches!(f[0].role, ColourRole::Danger));
}

// -------------------------------------------------------------- kept lines

/// The hour of [`fronts`] each kept line is of.
fn hours_kept(kept: &[Front]) -> Vec<i64> {
    kept.iter()
        .flatten()
        .map(|r| ((r[1][0] - 50.0) / 0.01).round() as i64 - 1)
        .collect()
}

#[test]
fn the_lines_kept_are_the_fronts_drawn_without_the_way() {
    let mut l = fronts(20);
    l.set_track(&[ll(50.0, -5.0), ll(50.1, -5.0)]);
    let mut drawn = l.features();
    drawn.pop();
    assert_eq!(hours_kept(&l.kept()), hours_drawn(&drawn));
    // a long ring is thinned as on the chart, and closed
    let mut l = IsoLayer::new();
    l.push(&iso(0, vec![ring(1000, 0.1)]));
    assert_eq!(l.kept()[0][0].len(), 201);
    assert_eq!(l.kept()[0][0].first(), l.kept()[0][0].last());
    assert!(IsoLayer::new().kept().is_empty());
}

/// Lines kept for each route, told apart by their latitude: A at 51, B at 52.
fn lines_of(r: &Routes) -> Fronts {
    let mut f = Fronts::default();
    for (i, x) in r.all().iter().enumerate() {
        let lat = 51.0 + i as f64;
        let ring = vec![[lat, -5.0], [lat, -4.9], [lat, -5.0]];
        f.put(x.letter, x.found_ms, &[vec![ring.clone()], vec![ring]]);
    }
    f
}

fn seen(f: &[TimedFeature]) -> String {
    format!("{f:?}")
}

#[test]
fn the_picked_routes_isochrones_lie_faint_under_the_routes() {
    let mut r = routes(&[&[], &[]]);
    let kept = lines_of(&r);
    for (pick, lat) in [('A', 51.0), ('B', 52.0)] {
        r.pick(pick);
        let on = picture(&r, &kept, true);
        let off = picture(&r, &kept, false);
        assert_eq!(
            seen(&off),
            seen(&routes_features(&r)),
            "off: only the routes"
        );
        assert_eq!(on.len(), off.len() + 2);
        assert_eq!(
            seen(&on[2..]),
            seen(&off),
            "the lines first, under the routes"
        );
        for t in &on[..2] {
            let (role, style, width, label, id) = look(&t.feature);
            assert!(matches!(role, ColourRole::Muted) && matches!(style, LineStyle::Solid));
            assert_eq!((width, label, id), (0.25, None, None));
            assert_eq!((t.from_ms, t.to_ms), (off[0].from_ms, off[0].to_ms));
            match &t.feature.geometry {
                Geometry::Polyline(p) => assert_eq!(p.points[0].lat_deg, lat),
                other => panic!("{other:?}"),
            }
        }
    }
    assert!(picture(&Routes::default(), &kept, true).is_empty());
}

#[test]
fn the_isochrones_have_no_layer_of_their_own() {
    let o = routing_plugin::offers::offers();
    let ids: Vec<_> = o.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["route", "limits"]);
}

// ------------------------------------------------------ over the limits

/// Legs into 2 and 3 are over, legs into 3 and 4 unchecked. Only colour
/// roles are sent, so Day, Dusk and Night are the app's own colours.
#[test]
fn over_legs_are_dotted_in_the_warning_colour_and_unchecked_ones_still_dashed() {
    let base = base();
    let line = (0..7)
        .map(|i| {
            let mut p = pt(i, i == 3 || i == 4);
            p.over = i == 2 || i == 3;
            p
        })
        .collect();
    let mut r = Routes::default();
    r.add(found(&base, line)).unwrap();
    let f = routes_features(&r);
    let all = of(&f, 'A');
    assert_eq!(all[0].id, Some("A".to_string()));
    assert_eq!(all[0].lats.len(), 7);
    let drawn: Vec<&Feature> = f
        .iter()
        .map(|t| &t.feature)
        .filter(|f| matches!(f.geometry, Geometry::Polyline(_)))
        .collect();
    let legs_of = |i: i64| {
        let leg = [pt(i - 1, false).lat_deg, pt(i, false).lat_deg];
        // above the thin line under the whole route
        drawn[1..]
            .iter()
            .filter_map(|f| match &f.geometry {
                Geometry::Polyline(p) => p
                    .points
                    .windows(2)
                    .any(|w| [w[0].lat_deg, w[1].lat_deg] == leg)
                    .then_some((f.role, p.style)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let kinds = |i| {
        legs_of(i)
            .iter()
            .map(|(r, s)| format!("{r:?} {s:?}"))
            .collect::<Vec<_>>()
    };
    let kind = |r: ColourRole, s: LineStyle| format!("{r:?} {s:?}");
    let dots = kind(ColourRole::Danger, LineStyle::Dot);
    let dash = kind(ColourRole::Caution, LineStyle::Dash);
    let solid = kind(ColourRole::Primary, LineStyle::Solid);
    assert_eq!(kinds(1), std::slice::from_ref(&solid));
    assert_eq!(kinds(2), std::slice::from_ref(&dots));
    assert_eq!(kinds(3), [dash.clone(), dots], "both: dashes under dots");
    assert_eq!(kinds(4), [dash]);
    assert_eq!(kinds(5), [solid]);
    // the line under the whole route says nothing by itself
    assert!(matches!(drawn[0].role, ColourRole::Muted));
    let mut ids: Vec<_> = f.iter().filter_map(|t| t.feature.id.clone()).collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n);
}
