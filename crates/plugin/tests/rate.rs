// SPDX-License-Identifier: GPL-3.0-or-later
//! #214: a call over the engine's limit is made again, not lost.

use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use routing_plugin::rate::patiently;

#[test]
fn a_call_over_the_limit_is_made_again_until_the_second_is_over() {
    let (mut now_ms, mut calls) = (0, 0);
    let clock = std::cell::Cell::new(0u64);
    let r = patiently(
        |ms| {
            now_ms += ms;
            clock.set(now_ms);
        },
        || {
            calls += 1;
            if clock.get() < 1_000 {
                Err(HostError::RateLimited)
            } else {
                Ok("shown")
            }
        },
    );
    assert_eq!(r.unwrap(), "shown");
    assert_eq!((now_ms, calls), (1_000, 11));
}

#[test]
fn a_limit_that_does_not_pass_ends_well_inside_a_quick_calls_two_seconds() {
    let mut slept = 0;
    let r: Result<(), _> = patiently(|ms| slept += ms, || Err(HostError::RateLimited));
    assert!(matches!(r, Err(HostError::RateLimited)));
    assert!((1_000..=1_500).contains(&slept), "{slept}");
}

#[test]
fn any_other_answer_comes_back_at_once() {
    let r: Result<(), _> = patiently(|_| panic!("no wait"), || Err(HostError::Busy));
    assert!(matches!(r, Err(HostError::Busy)));
}
