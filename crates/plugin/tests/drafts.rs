// SPDX-License-Identifier: GPL-3.0-or-later
//! B4: Save as route. The summary becomes named points with times for
//! `route-drafts.propose-route`. Nothing is activated.

mod common;

use common::*;
use dhruva_plugin_sdk::dhruva::plugin::chart_query::Segment as WitSegment;
use dhruva_plugin_sdk::dhruva::plugin::types::LatLon as WitLatLon;
use routing_plugin::drafts::{DraftRoute, MAX_NOTE_CHARS, route_draft};
use routing_plugin::job::{Pos, RunSpec, Summary, run_compute};
use routing_plugin::way::Way;

fn spec(extra: &str) -> RunSpec {
    serde_json::from_str(&uniform_w_spec(extra)).unwrap()
}

/// The draft of a run of the plain request.
fn draft(s: &Summary) -> Option<DraftRoute> {
    route_draft(s, &spec(""))
}

fn stop_summary() -> routing_plugin::job::Summary {
    let h = FakeHost::uniform_w();
    let spec = uniform_w_spec(
        r#","waypoints":[
        {"kind":"stop","at":{"lat_deg":50.0,"lon_deg":-4.4},"name":"Cowes","stay_h":12.0},
        {"kind":"via","at":{"lat_deg":50.0,"lon_deg":-3.9}}]"#,
    );
    let s = run_compute(&h, &spec).unwrap().summary;
    assert_eq!(s.status, "reached", "{}", s.message);
    s
}

#[test]
fn stops_are_named_with_their_stay_and_every_point_has_a_time() {
    let s = stop_summary();
    let d = draft(&s).expect("a draft");
    let names: Vec<_> = d.points.iter().filter_map(|p| p.name.as_deref()).collect();
    assert!(names.contains(&"Cowes, stop 12 h"), "{names:?}");
    assert!(names.contains(&"Via 2"), "{names:?}");
    assert_eq!(d.points.first().unwrap().name.as_deref(), Some("Start"));
    assert_eq!(d.points.last().unwrap().name.as_deref(), Some("End"));
    assert!(d.points.iter().all(|p| p.eta_ms.is_some()));
    assert_eq!(d.points[0].eta_ms, Some(T0));
    assert!(d.points.windows(2).all(|w| w[0].eta_ms <= w[1].eta_ms));
}

#[test]
fn the_draft_has_a_name_and_a_short_note() {
    let s = stop_summary();
    let d = draft(&s).unwrap();
    assert_eq!(d.name, "To 49°59′N 3°27′W, Fri 00:00 UTC");
    assert!(d.note.starts_with(char::is_numeric), "{}", d.note);
    assert!(d.note.contains(" min · "), "{}", d.note);
    assert!(d.note.chars().count() <= MAX_NOTE_CHARS);
}

#[test]
fn a_run_with_no_route_has_no_draft() {
    let h = FakeHost::uniform_w();
    let mut s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    s.route.clear();
    s.draft = Default::default();
    assert!(draft(&s).is_none());
}

#[test]
fn the_turns_are_unnamed_points() {
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    let d = draft(&s).unwrap();
    assert!(d.points.len() >= 2);
    for p in &d.points[1..d.points.len() - 1] {
        assert_eq!(p.name, None);
    }
}

fn short_summary() -> routing_plugin::job::Summary {
    let mut h = FakeHost::uniform_w();
    // the forecast ends about 3 h into an 11 h run
    let times = vec![T0 - 3_600_000, T0 + 3 * 3_600_000];
    h.fields[0].meta.valid_times_ms = times.clone();
    h.sets[0].1.valid_times_ms = times;
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    assert_eq!(s.status, "forecast-ended", "{}", s.message);
    s
}

#[test]
fn a_route_cut_by_the_forecast_says_it_stops_short_and_not_that_it_arrives() {
    let s = short_summary();
    let d = draft(&s).expect("what there is can be saved");
    assert!(d.note.contains(" nm short · "), "{}", d.note);
    assert!(
        !d.note.contains("arrive"),
        "no arrival time for a route that does not arrive: {}",
        d.note
    );
    // the same distance the panel says
    let nm = |t: &str| {
        t.split(" nm short")
            .next()
            .unwrap()
            .rsplit(' ')
            .next()
            .unwrap()
            .to_string()
    };
    assert_eq!(nm(&d.note), nm(&s.message), "{} / {}", d.note, s.message);
    // the last point is where the forecast ends, not "End"
    assert_eq!(
        d.points.last().unwrap().name.as_deref(),
        Some("Forecast end")
    );
    assert!(d.note.chars().count() <= MAX_NOTE_CHARS);
}

/// The draft's name for a request with these names and this end.
fn name_of(from: Option<&str>, to: Option<&str>, end: (f64, f64)) -> String {
    let mut spec = spec("");
    spec.from_name = from.map(str::to_string);
    spec.end_name = to.map(str::to_string);
    spec.end = Pos {
        lat_deg: end.0,
        lon_deg: end.1,
    };
    route_draft(&stop_summary(), &spec).unwrap().name
}

/// Named by where it goes and when it leaves, so that two routes to one
/// place differ.
#[test]
fn the_drafts_name_says_where_to_and_when() {
    let end = (50.75, -1.3);
    let (from, to) = (Some("Cowes"), Some("Yarmouth"));
    assert_eq!(name_of(from, to, end), "To Yarmouth, Fri 00:00 UTC");
    assert_eq!(name_of(None, None, end), "To 50°45′N 1°18′W, Fri 00:00 UTC");
    // blank is no name
    assert_eq!(
        name_of(from, Some(""), end),
        "To 50°45′N 1°18′W, Fri 00:00 UTC"
    );
    let mut later = spec(r#","end_name":"Yarmouth""#);
    later.departure_ms += (24 + 6) * 3_600_000 + 5 * 60_000;
    let d = route_draft(&stop_summary(), &later).unwrap();
    assert_eq!(d.name, "To Yarmouth, Sat 06:05 UTC");
}

#[test]
fn a_nameless_end_is_said_in_whole_minutes() {
    let at = |lat, lon| name_of(None, None, (lat, lon));
    let to = |s: &str| format!("To {s}, Fri 00:00 UTC");
    // 60 minutes are the next degree
    assert_eq!(at(50.9999, -1.9999), to("51°00′N 2°00′W"));
    assert_eq!(at(-33.875, 151.2), to("33°53′S 151°12′E"));
    assert_eq!(at(0.0, 0.0), to("0°00′N 0°00′E"));
    // nothing is south or west of nothing
    assert_eq!(at(-0.001, -0.001), to("0°00′N 0°00′E"));
    assert_eq!(at(5.05, 181.5), to("5°03′N 178°30′W"));
}

#[test]
fn a_route_that_stops_short_still_ends_at_the_forecasts_end() {
    let mut spec = spec(r#","end_name":"Cowes""#);
    spec.from_name = None;
    let d = route_draft(&short_summary(), &spec).unwrap();
    assert_eq!(d.name, "To Cowes, Fri 00:00 UTC");
    assert_eq!(
        d.points.last().unwrap().name.as_deref(),
        Some("Forecast end")
    );
}

#[test]
fn the_note_says_the_real_trip_time() {
    let mut s = stop_summary();
    s.draft.points.last_mut().unwrap().time_ms = s.departure_ms + 33 * 60_000 + 29_000;
    assert!(draft(&s).unwrap().note.starts_with("33 min · "));
}

#[test]
fn the_draft_note_says_the_same_about_the_way() {
    let mut s = stop_summary();
    for way in [Way::Clear, Way::DepthUnknown { nm: 4.2 }, Way::NotChecked] {
        s.way = way;
        let d = draft(&s).expect("a draft");
        let line = routing_plugin::text::way_line(&way);
        assert!(d.note.ends_with(&line), "{}", d.note);
        assert!(
            d.note.ends_with("Not for primary navigation."),
            "{}",
            d.note
        );
        assert!(d.note.chars().count() <= MAX_NOTE_CHARS);
    }
}

/// The list, the draft and the job say one figure (dhruva-nav #275).
#[test]
fn how_far_short_is_rounded_the_same_everywhere() {
    let mut s = short_summary();
    s.short_nm = Some(3.4);
    let d = draft(&s).unwrap();
    assert!(d.note.starts_with("4 nm short · "), "{}", d.note);
    assert_eq!(
        routing_plugin::text::stops_short_of(3.4),
        "stops 4 nm short, wind forecast ends"
    );
}

// The draft's own legs are checked before a route is said or offered: a
// draft leg joins points that are not neighbours on the route.

fn draft_leg_turns_bad(silent: bool) -> routing_plugin::job::Summary {
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    let route: Vec<(f64, f64)> = s.route.iter().map(|p| (p.lat_deg, p.lon_deg)).collect();
    // a chord of the draft that is not a leg of the route
    let chord = s
        .draft
        .points
        .windows(2)
        .map(|w| [(w[0].lat_deg, w[0].lon_deg), (w[1].lat_deg, w[1].lon_deg)])
        .find(|c| !route.windows(2).any(|r| r == c))
        .expect("a thinned chord");
    let [from, to] = chord.map(|(lat_deg, lon_deg)| WitLatLon { lat_deg, lon_deg });
    let h = FakeHost::uniform_w();
    h.turns_bad.set(Some((WitSegment { from, to }, silent)));
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    assert!(
        h.turns_bad_asked.get() > 1,
        "the draft leg was not asked again"
    );
    s
}

#[test]
fn a_draft_leg_over_land_offers_no_route_and_no_draft() {
    let s = draft_leg_turns_bad(false);
    assert_eq!(s.status, "route-unsafe", "{}", s.message);
    assert!(!s.is_offered());
    assert!(draft(&s).is_none());
}

#[test]
fn a_draft_leg_the_charts_do_not_answer_offers_nothing() {
    let s = draft_leg_turns_bad(true);
    assert_eq!(s.status, "charts-failed", "{}", s.message);
    assert!(draft(&s).is_none());
}
