// SPDX-License-Identifier: GPL-3.0-or-later
//! B4: Save as route. The summary becomes named points with times for
//! `route-drafts.propose-route`. Nothing is activated.

mod common;

use common::*;
use dhruva_plugin_sdk::dhruva::plugin::chart_query::Segment as WitSegment;
use dhruva_plugin_sdk::dhruva::plugin::types::LatLon as WitLatLon;
use routing_plugin::drafts::{MAX_NOTE_CHARS, route_draft};
use routing_plugin::job::run_compute;
use routing_plugin::way::Way;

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
    let d = route_draft(&s).expect("a draft");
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
    let d = route_draft(&s).unwrap();
    assert_eq!(d.name, "Weather route to End, 3 legs");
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
    assert!(route_draft(&s).is_none());
}

#[test]
fn the_turns_are_unnamed_points() {
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    let d = route_draft(&s).unwrap();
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
    let d = route_draft(&s).expect("what there is can be saved");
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

#[test]
fn the_ends_name_is_in_the_drafts_name_instead_of_end() {
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec(r#","end_name":"Cowes""#))
        .unwrap()
        .summary;
    let d = route_draft(&s).unwrap();
    assert_eq!(d.name, "Weather route to Cowes");
    assert_eq!(d.points.last().unwrap().name.as_deref(), Some("Cowes"));
    // without one it is still "End"
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    let d = route_draft(&s).unwrap();
    assert_eq!(d.name, "Weather route to End");
}

#[test]
fn the_draft_note_says_the_same_about_the_way() {
    let mut s = stop_summary();
    for way in [Way::Clear, Way::DepthUnknown { nm: 4.2 }, Way::NotChecked] {
        s.way = way;
        let d = route_draft(&s).expect("a draft");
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
    let d = route_draft(&s).unwrap();
    assert!(d.note.starts_with("4 nm short · "), "{}", d.note);
    assert_eq!(
        routing_plugin::text::stops_short_of(3.4),
        "stops 4 nm short"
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
    assert!(route_draft(&s).is_none());
}

#[test]
fn a_draft_leg_the_charts_do_not_answer_offers_nothing() {
    let s = draft_leg_turns_bad(true);
    assert_eq!(s.status, "charts-failed", "{}", s.message);
    assert!(route_draft(&s).is_none());
}
