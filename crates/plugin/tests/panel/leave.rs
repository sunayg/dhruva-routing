// SPDX-License-Identifier: GPL-3.0-or-later
//! The page "When to leave".

use super::*;

/// The model on the page.
fn on_page(env: &Env) -> Model {
    let mut m = Model::new();
    set_to(&mut m, env);
    open(&mut m, env, "leave");
    m
}

/// The control's moment and its hints.
fn when(m: &Model, env: &Env) -> (i64, Vec<(String, String)>) {
    let t = m.drawn(env);
    let n = find(&t, "when").expect("the control");
    let UiKind::DateTime(d) = &n.kind else {
        panic!("a date and time");
    };
    assert_eq!(d.label, "");
    (d.utc_ms, n.hints.clone())
}

fn hint(m: &Model, env: &Env, name: &str) -> Option<String> {
    let (_, hints) = when(m, env);
    hints.into_iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

fn pick(m: &mut Model, env: &Env, ms: i64) {
    m.act(env, "when", UiAction::SetDateTime(ms));
}

#[test]
fn the_page_is_one_control_the_app_draws() {
    let env = ready_env();
    let mut m = on_page(&env);
    let t = m.drawn(&env);
    assert_eq!(ids(&t), ["back", "when", "caption", "done"]);
    assert_eq!(button(&t, "back").label, "‹ When to leave");
    // now: the plugin's own moment
    assert_eq!(when(&m, &env).0, T0);
    assert_eq!(hint(&m, &env, "look").as_deref(), Some("when"));
    assert_eq!(hint(&m, &env, "now").as_deref(), Some("yes"));
    assert_eq!(hint(&m, &env, "first").as_deref(), Some("06:00"));
    pick(&mut m, &env, T0 + 31 * H);
    assert_eq!(m.plan().leave_ms, Some(T0 + 31 * H));
    assert_eq!(when(&m, &env).0, T0 + 31 * H);
    assert_eq!(hint(&m, &env, "now").as_deref(), Some("no"));
    m.act(&env, "done", UiAction::Press);
    assert!(has(&m.drawn(&env), "find"));
}

/// All the page holds, written out: a node has no `Debug`.
fn written(m: &Model, env: &Env) -> String {
    let t = m.drawn(env);
    let (title, line, warns) = caption_of(m, env);
    format!(
        "{:?} {} {:?} {title} {line} {warns}",
        ids(&t),
        button(&t, "back").label,
        when(m, env),
    )
}

#[test]
fn no_zone_is_worked_out_from_a_place() {
    let page = |lon_deg: f64| {
        let mut env = ready_env();
        env.boat_fix = Some(Pos {
            lat_deg: 36.0,
            lon_deg,
        });
        let mut m = on_page(&env);
        let now = written(&m, &env);
        pick(&mut m, &env, T0 + 31 * H);
        (now, written(&m, &env))
    };
    assert_eq!(page(0.0), page(150.0));
}

#[test]
fn a_moment_within_60_s_of_now_is_now() {
    let env = ready_env();
    let mut m = on_page(&env);
    for near in [T0, T0 - 60_000, T0 + 60_000] {
        pick(&mut m, &env, T0 + 31 * H);
        pick(&mut m, &env, near);
        assert_eq!(m.plan().leave_ms, None, "{}", near - T0);
    }
    pick(&mut m, &env, T0 + 61_000);
    assert_eq!(m.plan().leave_ms, Some(T0 + 61_000));
    pick(&mut m, &env, T0 - 61_000);
    assert_eq!(m.plan().leave_ms, Some(T0 - 61_000));
    assert_eq!(caption_of(&m, &env).0, "That time has passed");
}

#[test]
fn until_is_the_winds_end_and_absent_without_one() {
    let env = ready_env();
    let mut m = on_page(&env);
    let end = (T0 + 40 * H).to_string();
    assert_eq!(hint(&m, &env, "until"), Some(end.clone()));
    // a picked time past the end does not move it
    pick(&mut m, &env, T0 + 50 * H);
    assert_eq!(hint(&m, &env, "until"), Some(end));
    let mut none = env.clone();
    none.forecasts.clear();
    assert_eq!(hint(&m, &none, "until"), None);
}

/// The caption's row: its title, its detail and whether it warns.
fn caption_of(m: &Model, env: &Env) -> (String, String, bool) {
    let t = m.drawn(env);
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
    let mut m = on_page(&env);
    let end = T0 + 40 * H;
    let until = format!("Wind forecast until, <{end}>");
    // "Now" is on the button: not said again
    assert_eq!(caption_of(&m, &env), (String::new(), until.clone(), false));
    pick(&mut m, &env, T0 + 30 * H);
    assert_eq!(
        caption_of(&m, &env),
        ("In 30 h".into(), until.clone(), false)
    );
    // the wind ends before
    pick(&mut m, &env, T0 + 50 * H);
    assert_eq!(
        caption_of(&m, &env),
        (
            "Leave sooner, or pick a longer forecast".into(),
            until,
            true
        )
    );
    // gone by
    pick(&mut m, &env, T0 - H);
    assert_eq!(
        caption_of(&m, &env),
        ("That time has passed".into(), String::new(), true)
    );
    // minutes, and a wind with no end
    let mut none = env.clone();
    none.forecasts.clear();
    pick(&mut m, &none, T0 + H / 3);
    assert_eq!(
        caption_of(&m, &none),
        ("In 20 min".into(), String::new(), false)
    );
    // Now with no end to the wind: nothing to say
    pick(&mut m, &none, T0);
    assert_eq!(ids(&m.drawn(&none)), ["back", "when", "done"]);
}

#[test]
fn a_far_off_time_is_told_in_days() {
    use routing_plugin::text::in_time;
    assert_eq!(in_time(47 * 60), "In 47 h");
    assert_eq!(in_time(48 * 60), "In 2 days");
    assert_eq!(in_time(390 * 60), "In 16 days");
    assert_eq!(in_time(71 * 60), "In 3 days");
}
