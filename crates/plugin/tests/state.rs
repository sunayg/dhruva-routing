// SPDX-License-Identifier: GPL-3.0-or-later
//! B3: a result goes stale when a field the run read is replaced or dropped
//! ("Compute again?"), and only then.

use routing_plugin::state::{Freshness, ResultState};

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn before_any_run_there_is_no_result() {
    let s = ResultState::new();
    assert_eq!(s.freshness(), Freshness::None);
    assert_eq!(s.status_text(), "none");
    assert_eq!(s.panel_line(), "No route yet.");
}

#[test]
fn a_finished_run_is_fresh() {
    let mut s = ResultState::new();
    s.finished(ids(&["w1"]));
    assert_eq!(s.freshness(), Freshness::Fresh);
    assert_eq!(s.panel_line(), "Route ready.");
}

#[test]
fn a_replaced_field_the_run_read_makes_the_result_stale() {
    let mut s = ResultState::new();
    s.finished(ids(&["w1", "c1"]));
    assert!(s.field_replaced("c1"));
    assert_eq!(s.freshness(), Freshness::Stale);
    assert_eq!(s.status_text(), "stale");
    assert_eq!(
        s.panel_line(),
        "The forecast has been updated. Compute again?"
    );
}

#[test]
fn a_dropped_field_the_run_read_makes_the_result_stale() {
    let mut s = ResultState::new();
    s.finished(ids(&["w1"]));
    assert!(s.field_dropped("w1"));
    assert_eq!(s.freshness(), Freshness::Stale);
}

#[test]
fn a_field_the_run_did_not_read_leaves_the_result_alone() {
    let mut s = ResultState::new();
    s.finished(ids(&["w1"]));
    assert!(!s.field_replaced("other"));
    assert!(!s.field_dropped("other"));
    assert_eq!(s.freshness(), Freshness::Fresh);
}

#[test]
fn events_before_any_result_change_nothing() {
    let mut s = ResultState::new();
    assert!(!s.field_replaced("w1"));
    assert_eq!(s.freshness(), Freshness::None);
}

#[test]
fn computing_again_makes_it_fresh_for_the_new_fields() {
    let mut s = ResultState::new();
    s.finished(ids(&["w1"]));
    s.field_replaced("w1");
    s.finished(ids(&["w2"]));
    assert_eq!(s.freshness(), Freshness::Fresh);
    assert!(!s.field_replaced("w1"), "the old field no longer matters");
    assert!(s.field_replaced("w2"));
}

#[test]
fn stale_stays_stale_until_the_next_run() {
    let mut s = ResultState::new();
    s.finished(ids(&["w1"]));
    s.field_replaced("w1");
    s.field_replaced("nothing");
    assert_eq!(s.freshness(), Freshness::Stale);
}
