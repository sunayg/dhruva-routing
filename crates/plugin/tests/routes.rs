// SPDX-License-Identifier: GPL-3.0-or-later
//! R7: the routes of a trip, kept and compared.

mod common;

use common::*;
use routing_plugin::job::{BoatSpec, RunSpec, Summary, WindSpec, run_compute};
use routing_plugin::keep::{Boats, Files, MemFiles};
use routing_plugin::routes::{Found, MAX_ROUTES, Routes, Tag, more_times};

const H: i64 = 3_600_000;

fn spec(extra: &str) -> RunSpec {
    serde_json::from_str(&uniform_w_spec(extra)).unwrap()
}

fn summary() -> Summary {
    let h = FakeHost::uniform_w();
    run_compute(&h, &uniform_w_spec("")).unwrap().summary
}

/// A route that left at `leave_h` and took `took_h`, with `top_kn` of wind.
fn found(base: &Summary, leave_h: i64, took_h: i64, top_kn: f64) -> Found {
    let mut s = base.clone();
    s.departure_ms = T0 + leave_h * H;
    s.arrival_ms = Some(T0 + (leave_h + took_h) * H);
    for p in &mut s.route {
        p.tws_kn = Some(top_kn);
    }
    Found {
        letter: ' ',
        spec: spec(""),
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

fn letters(r: &Routes) -> Vec<char> {
    r.all().iter().map(|f| f.letter).collect()
}

#[test]
fn letters_stay_after_a_removal() {
    let s = summary();
    let mut r = Routes::default();
    for i in 0..3 {
        r.add(found(&s, i, 8, 12.0)).unwrap();
    }
    assert_eq!(letters(&r), ['A', 'B', 'C']);
    r.pick('B');
    r.remove('B');
    assert_eq!(letters(&r), ['A', 'C']);
    assert_eq!(r.picked().unwrap().letter, 'A');
    assert_eq!(r.add(found(&s, 4, 8, 12.0)).unwrap(), 'B');
    assert_eq!(letters(&r), ['A', 'B', 'C'], "listed by letter");
}

#[test]
fn the_seventh_is_refused() {
    let s = summary();
    let mut r = Routes::default();
    for i in 0..MAX_ROUTES as i64 {
        r.add(found(&s, i, 8, 12.0)).unwrap();
    }
    assert_eq!(MAX_ROUTES, 6);
    assert!(r.add(found(&s, 9, 8, 12.0)).is_err());
    assert_eq!(r.all().len(), 6);
}

#[test]
fn another_stop_or_place_is_another_trip() {
    let s = summary();
    let mut r = Routes::default();
    assert!(r.same_trip(&spec("")), "nothing yet: any trip");
    r.add(found(&s, 0, 8, 12.0)).unwrap();
    let base = spec("");
    for same in [
        spec(r#","currents":true,"clearance_m":900.0,"wind":"none""#),
        RunSpec {
            departure_ms: base.departure_ms + 5 * H,
            ..base.clone()
        },
        // the boat swinging at anchor
        {
            let mut x = base.clone();
            x.start.lat_deg += 0.002;
            x
        },
    ] {
        assert!(r.same_trip(&same), "{same:?}");
    }
    let mut far = base.clone();
    far.start.lat_deg += 0.1;
    let mut to = base.clone();
    to.end.lon_deg += 0.001;
    let stop = spec(r#","waypoints":[{"kind":"via","at":{"lat_deg":50.0,"lon_deg":-3.9}}]"#);
    for other in [far, to, stop] {
        assert!(!r.same_trip(&other), "{other:?}");
    }
}

#[test]
fn one_tag_a_route_and_none_when_there_is_one() {
    let s = summary();
    let mut r = Routes::default();
    r.add(found(&s, 0, 8, 20.0)).unwrap();
    assert!(r.tags().is_empty());
    r.add(found(&s, 3, 7, 18.0)).unwrap(); // B: quickest, arrives at 10
    r.add(found(&s, 1, 8, 10.0)).unwrap(); // C: arrives 9, least wind
    assert_eq!(
        r.tags(),
        [
            ('A', Tag::ArrivesFirst),
            ('B', Tag::Quickest),
            ('C', Tag::LeastWind)
        ]
    );
}

#[test]
fn ties_give_the_tag_to_the_first() {
    let s = summary();
    let mut r = Routes::default();
    r.add(found(&s, 0, 8, 12.0)).unwrap();
    r.add(found(&s, 0, 8, 12.0)).unwrap();
    // A takes the first; the others' winner is A too, so they go unsaid
    assert_eq!(r.tags(), [('A', Tag::Quickest)]);
}

#[test]
fn a_route_cut_short_gets_no_tag() {
    let s = summary();
    let mut r = Routes::default();
    r.add(found(&s, 0, 8, 12.0)).unwrap();
    let mut short = found(&s, 0, 2, 2.0);
    short.summary.status = "forecast-ended".into();
    short.summary.arrival_ms = None;
    r.add(short).unwrap();
    assert!(r.tags().is_empty(), "one whole route: {:?}", r.tags());
    r.add(found(&s, 1, 9, 14.0)).unwrap();
    assert!(r.tags().iter().all(|(l, _)| *l != 'B'));
}

#[test]
fn more_times_skips_what_is_there_and_the_past_and_the_end() {
    let six = T0;
    assert_eq!(
        more_times(&[six], six, 3, six - H, Some(six + 8 * H), 5),
        [six + 3 * H, six + 6 * H]
    );
    // what is there, what is past, and no more than 4 or the room
    assert_eq!(
        more_times(&[six + H], six, 1, six + 2 * H, None, 5),
        [3, 4, 5, 6].map(|h| six + h * H)
    );
    assert_eq!(more_times(&[], six, 24, six, None, 1), [six + 24 * H]);
    assert!(more_times(&[], six, 0, six, None, 4).is_empty());
    assert!(more_times(&[], six, 1, i64::MAX, None, 4).is_empty());
}

#[test]
fn routes_come_back_after_a_restart() {
    let files = MemFiles::new();
    assert!(Routes::load(&files).all().is_empty());
    let s = summary();
    let mut r = Routes::default();
    r.add(found(&s, 0, 8, 12.0)).unwrap();
    r.add(found(&s, 1, 8, 12.0)).unwrap();
    r.pick('B');
    r.save(&files).unwrap();
    let back = Routes::load(&files);
    assert_eq!(back, r);
    assert_eq!(back.picked().map(|f| f.letter), Some('B'));
}

#[test]
fn a_draft_is_answered_by_its_id_and_approved_is_kept() {
    let files = MemFiles::new();
    let mut r = Routes::default();
    r.add(found(&summary(), 0, 8, 12.0)).unwrap();
    r.add(found(&summary(), 1, 8, 12.0)).unwrap();
    r.set_draft('A', "d1".into());
    r.set_draft('B', "d2".into());
    // a draft that is not a route's changes nothing
    assert!(!r.draft_answered("d9", true));
    assert!(r.draft_answered("d1", true));
    assert!(r.draft_answered("d2", false));
    assert!(!r.draft_answered("d2", true), "once");
    let of = |r: &Routes| {
        r.all()
            .iter()
            .map(|f| (f.draft.clone(), f.saved))
            .collect::<Vec<_>>()
    };
    // an approved one's id stays, for an undo
    assert_eq!(of(&r), [(Some("d1".to_string()), true), (None, false)]);
    r.set_draft('B', "d3".into());
    r.save(&files).unwrap();
    // drafts are gone with a restart; what was approved is still saved
    assert_eq!(of(&Routes::load(&files)), [(None, true), (None, false)]);
}

#[test]
fn a_cut_file_gives_no_routes_not_half() {
    let files = MemFiles::new();
    let mut r = Routes::default();
    r.add(found(&summary(), 0, 8, 12.0)).unwrap();
    r.save(&files).unwrap();
    let whole = files.read("routes.json").unwrap();
    files
        .write("routes.json", &whole[..whole.len() / 2])
        .unwrap();
    assert!(Routes::load(&files).all().is_empty());
}

#[test]
fn a_newer_wind_marks_only_the_routes_that_used_the_older() {
    let s = summary();
    let (publisher, model) = (s.wind.publisher.clone(), s.wind.model.clone());
    let mut r = Routes::default();
    r.add(found(&s, 0, 8, 12.0)).unwrap(); // A: run T0
    let mut newer = found(&s, 1, 8, 12.0);
    newer.wind_run_ms = Some(T0 + 6 * H);
    r.add(newer).unwrap();
    let mut hand = found(&s, 2, 8, 12.0);
    hand.wind_run_ms = None;
    r.add(hand).unwrap();
    assert_eq!(r.used_older_wind(&publisher, &model, T0 + 6 * H), ['A']);
    assert!(
        r.used_older_wind(&publisher, "other", T0 + 6 * H)
            .is_empty()
    );
}

#[test]
fn a_new_result_is_kept_picked_and_named() {
    let s = summary();
    let files = MemFiles::new();
    let boats = Boats::load(&files);
    let mut sp = spec("");
    sp.boat = BoatSpec::Typical("sail-35".into());
    let f = Found::of(sp.clone(), s.clone(), &boats, T0);
    assert_eq!(f.boat, "Sailing boat 35 ft");
    assert_eq!(
        f.wind,
        format!("{} {:02}Z", s.wind.model, (s.wind.run_time_ms / H) % 24)
    );
    assert_eq!(f.wind_run_ms, Some(s.wind.run_time_ms));
    sp.boat = BoatSpec::Motor { cruise_kn: 6.5 };
    sp.wind = WindSpec::Hand {
        tws_kn: 10.0,
        from_deg: 90.0,
    };
    let hand = Found::of(sp.clone(), s.clone(), &boats, T0);
    assert_eq!(
        (hand.boat.as_str(), hand.wind.as_str(), hand.wind_run_ms),
        ("Motor boat 6.5 kn", "Set by hand", None)
    );

    // the newest is the one shown; a full list loses its oldest
    let mut r = Routes::default();
    for i in 0..7 {
        let mut f = Found::of(spec(""), s.clone(), &boats, T0 + i);
        f.summary.departure_ms = T0 + i;
        let l = r.keep(f);
        assert_eq!(r.picked().unwrap().letter, l);
    }
    assert_eq!(r.all().len(), 6);
    assert_eq!(r.picked().unwrap().letter, 'A', "the oldest's letter again");
    // another trip starts again
    let mut other = spec("");
    other.end.lat_deg += 1.0;
    r.keep(Found::of(other, s, &boats, T0));
    assert_eq!(letters(&r), ['A']);
}

/// Two routes found again as one run become one route.
#[test]
fn one_run_for_two_routes_leaves_one() {
    let s = summary();
    let mut r = Routes::default();
    for i in 0..3 {
        r.add(found(&s, i, 8, 12.0)).unwrap();
    }
    r.pick('B');
    r.replace_group("AB", found(&s, 9, 8, 12.0));
    assert_eq!(letters(&r), ['A', 'C']);
    assert_eq!(r.all()[0].summary.departure_ms, T0 + 9 * H);
    assert_eq!(r.picked().unwrap().letter, 'A');
}

#[test]
fn an_approved_draft_can_be_undone_until_a_restart() {
    let files = MemFiles::new();
    let mut r = Routes::default();
    r.add(found(&summary(), 0, 8, 12.0)).unwrap();
    r.set_draft('A', "d1".into());
    assert!(r.draft_answered("d1", true));
    r.save(&files).unwrap();
    // the id is not kept: after a restart the route stays saved
    let mut back = Routes::load(&files);
    assert!(!back.draft_answered("d1", false));
    assert!(back.all()[0].saved);
    // another draft's end changes nothing
    assert!(!r.draft_answered("d2", false));
    assert!(r.all()[0].saved);
    assert!(r.draft_answered("d1", false));
    assert!(!r.all()[0].saved && r.all()[0].draft.is_none());
}
