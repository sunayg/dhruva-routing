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
