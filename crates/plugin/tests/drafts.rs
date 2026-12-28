// SPDX-License-Identifier: GPL-3.0-or-later
//! B4: Save as route. The summary becomes named points with times for
//! `route-drafts.propose-route`. Nothing is activated.

mod common;

use common::*;
use routing_plugin::drafts::{MAX_NOTE_CHARS, route_draft};
use routing_plugin::job::run_compute;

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
fn the_draft_has_a_name_and_a_short_note_with_the_times() {
    let s = stop_summary();
    let d = route_draft(&s).unwrap();
    assert!(d.name.starts_with("Weather route to "), "{}", d.name);
    assert!(d.note.starts_with("Leave "), "{}", d.note);
    assert!(d.note.contains(" · arrive "), "{}", d.note);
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
    assert!(d.note.starts_with("Leave "), "{}", d.note);
    assert!(d.note.contains(" nm short"), "{}", d.note);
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
fn a_route_with_unchecked_legs_says_depth_unknown_in_the_note() {
    let mut s = stop_summary();
    s.unchecked_legs = 31;
    let d = route_draft(&s).unwrap();
    assert!(d.note.ends_with("31 legs depth unknown"), "{}", d.note);
    assert!(d.note.contains(" · arrive "), "{}", d.note);
    s.unchecked_legs = 1;
    assert!(
        route_draft(&s)
            .unwrap()
            .note
            .ends_with("1 leg depth unknown")
    );
    s.unchecked_legs = 0;
    let note = route_draft(&s).unwrap().note;
    assert!(!note.contains("depth"), "{note}");
    // a short route with unchecked legs says both
    let mut short = short_summary();
    short.unchecked_legs = 4;
    let note = route_draft(&short).unwrap().note;
    assert!(
        note.contains("nm short") && note.ends_with("4 legs depth unknown"),
        "{note}"
    );
}

#[test]
fn the_ends_name_is_in_the_drafts_name_instead_of_end() {
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec(r#","end_name":"Cowes""#))
        .unwrap()
        .summary;
    let d = route_draft(&s).unwrap();
    assert!(d.name.starts_with("Weather route to Cowes "), "{}", d.name);
    assert_eq!(d.points.last().unwrap().name.as_deref(), Some("Cowes"));
    // without one it is still "End"
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    let d = route_draft(&s).unwrap();
    assert!(d.name.starts_with("Weather route to End "), "{}", d.name);
}
