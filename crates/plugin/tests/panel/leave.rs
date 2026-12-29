// SPDX-License-Identifier: GPL-3.0-or-later
//! The page "When to leave".

use super::*;

/// The model on the page, with "Pick a time" chosen.
fn picking(env: &Env) -> Model {
    let mut m = Model::new();
    set_to(&mut m, env);
    open(&mut m, env, "leave");
    m.act(env, "mode", UiAction::SetChoice(1));
    m
}

fn days(m: &Model, env: &Env) -> Vec<i64> {
    list(&m.tree(env), "days")
        .rows
        .iter()
        .map(|r| match r.detail[..] {
            [Cell::Time(t)] => t,
            _ => panic!("a day is a time: {:?}", r.detail.len()),
        })
        .collect()
}

#[test]
fn now_is_first_and_asks_nothing_more() {
    let env = ready_env();
    let mut m = Model::new();
    open(&mut m, &env, "leave");
    let t = m.tree(&env);
    assert_eq!(ids(&t), ["back", "mode", "done"]);
    assert_eq!(button(&t, "back").label, "‹ When to leave");
    match &find(&t, "mode").unwrap().kind {
        UiKind::Choice(c) => {
            assert_eq!(c.options, ["Now", "Pick a time"]);
            assert_eq!(c.selected, 0);
        }
        _ => panic!("a choice"),
    }
    m.act(&env, "done", UiAction::Press);
    assert!(has(&m.tree(&env), "find"));
}

#[test]
fn picking_a_time_starts_at_tomorrow_six() {
    // 5° W is zone 0: 06:00 is 06:00 UTC
    let env = ready_env();
    let m = picking(&env);
    assert_eq!(m.plan().leave_ms, Some(T0 + 30 * H));
    let t = m.tree(&env);
    assert_eq!(
        ids(&t),
        ["back", "mode", "days", "time", "date", "caption", "done"]
    );
    // 30° E is two hours ahead
    let mut east = env.clone();
    east.boat_fix = Some(Pos {
        lat_deg: 36.0,
        lon_deg: 30.0,
    });
    assert_eq!(picking(&east).plan().leave_ms, Some(T0 + 28 * H));
}

#[test]
fn now_takes_the_picked_time_away() {
    let env = ready_env();
    let mut m = picking(&env);
    m.act(&env, "mode", UiAction::SetChoice(0));
    assert_eq!(m.plan().leave_ms, None);
    // and "Pick a time" again leaves a picked time as it is
    m.act(&env, "mode", UiAction::SetChoice(1));
    m.act(&env, "time", UiAction::SetDateTime(T0 + 31 * H));
    m.act(&env, "mode", UiAction::SetChoice(1));
    assert_eq!(m.plan().leave_ms, Some(T0 + 31 * H));
}

#[test]
fn day_chips_run_from_today_to_the_winds_end() {
    let env = ready_env();
    let mut m = picking(&env);
    // the wind ends 40 h from now: today's and tomorrow's 06:00
    assert_eq!(days(&m, &env), [T0 + 6 * H, T0 + 30 * H]);
    assert_eq!(
        list(&m.tree(&env), "days").selected,
        Some(format!("day{}", T0 + 30 * H))
    );
    m.act(
        &env,
        "days",
        UiAction::PickRow(format!("day{}", T0 + 6 * H)),
    );
    assert_eq!(m.plan().leave_ms, Some(T0 + 6 * H));
    // a longer wind gives more days, ten at most
    let mut long = env.clone();
    long.forecasts[0].last_valid_ms = T0 + 1000 * H;
    let d = days(&m, &long);
    assert_eq!(d.len(), 10);
    assert_eq!((d[0], d[9]), (T0 + 6 * H, T0 + (6 + 9 * 24) * H));
    // no day is gone by, at the time picked
    let mut later = long.clone();
    later.now_ms = T0 + 7 * H;
    assert_eq!(days(&m, &later)[0], T0 + 30 * H);
}

#[test]
fn days_are_rows_of_times_so_the_app_writes_them_in_the_persons_zone() {
    let env = ready_env();
    let m = picking(&env);
    let t = m.tree(&env);
    assert!(list(&t, "days").rows.iter().all(|r| r.title.is_empty()));
    let UiKind::DateTime(time) = &find(&t, "time").unwrap().kind else {
        panic!("a time");
    };
    assert_eq!((time.label.as_str(), time.utc_ms), ("Time", T0 + 30 * H));
    let UiKind::DateTime(date) = &find(&t, "date").unwrap().kind else {
        panic!("a date");
    };
    assert_eq!(date.label, "Any date");
}

/// The caption's row: its title, its detail and whether it warns.
fn caption_of(m: &Model, env: &Env) -> (String, String, bool) {
    let t = m.tree(env);
    let r = &list(&t, "caption").rows[0];
    (
        r.title.clone(),
        detail(&t, "caption", &r.id),
        r.level == Level::Warning,
    )
}

#[test]
fn the_caption_says_how_long_or_why_not() {
    let env = ready_env();
    let mut m = picking(&env);
    let end = T0 + 40 * H;
    assert_eq!(
        caption_of(&m, &env),
        (
            "In 30 h".into(),
            format!("Wind forecast until, <{end}>"),
            false
        )
    );
    // the wind ends before
    m.act(&env, "date", UiAction::SetDateTime(T0 + 50 * H));
    assert_eq!(
        caption_of(&m, &env),
        (
            "Leave before the wind ends, or pick other wind".into(),
            format!("Wind forecast until, <{end}>"),
            true
        )
    );
    // gone by
    m.act(&env, "date", UiAction::SetDateTime(T0 - H));
    assert_eq!(
        caption_of(&m, &env),
        ("That time has passed".into(), String::new(), true)
    );
    // minutes, and a wind with no end
    let mut none = env.clone();
    none.forecasts.clear();
    m.act(&none, "date", UiAction::SetDateTime(T0 + H / 3));
    assert_eq!(
        caption_of(&m, &none),
        ("In 20 min".into(), String::new(), false)
    );
}
