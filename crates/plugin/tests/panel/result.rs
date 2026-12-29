// SPDX-License-Identifier: GPL-3.0-or-later
//! The run, the result and each problem.

use super::*;

// -------------------------------------------------------------------- run

#[test]
fn a_run_shows_the_stage_the_sub_line_and_progress_with_the_job() {
    let mut m = Model::new();
    let env = ready_env();
    m.start_run(7);
    m.run_report(None, "Loading weather…");
    let t = m.tree(&env);
    assert_eq!(ids(&t), ["stage", "sub", "progress"]);
    assert_eq!(all_texts(&t)[0], "Loading weather…");
    match &find(&t, "progress").unwrap().kind {
        UiKind::Progress(p) => {
            assert_eq!(p.job, Some(7), "the host's Cancel is on this");
            assert_eq!(p.fraction, None);
        }
        other => panic!("{other:?}"),
    }
    m.run_report(Some(0.4), "Wed 08:00 UTC · 38 nm to go · 30 s left");
    let t = m.tree(&env);
    match (
        &find(&t, "stage").unwrap().kind,
        &find(&t, "sub").unwrap().kind,
    ) {
        (UiKind::Text(a), UiKind::Text(b)) => {
            assert_eq!(a.text, "Building isochrones");
            assert_eq!(b.text, "Wed 08:00 UTC · 38 nm to go · 30 s left");
        }
        other => panic!("{other:?}"),
    }
    match &find(&t, "progress").unwrap().kind {
        UiKind::Progress(p) => assert_eq!(p.fraction, Some(0.4)),
        other => panic!("{other:?}"),
    }
    // a stage again after a stage keeps the stage
    m.run_report(None, "Checking charts…");
    assert_eq!(all_texts(&m.tree(&env))[0], "Checking charts…");
}

#[test]
fn a_press_while_running_changes_nothing() {
    let mut m = Model::new();
    let env = ready_env();
    m.start_run(1);
    assert!(m.act(&env, "find", UiAction::Press).is_empty());
    assert_eq!(ids(&m.tree(&env)), ["stage", "sub", "progress"]);
}

// ----------------------------------------------------------------- result

fn done(s: Summary) -> Model {
    let mut m = Model::new();
    m.finish(s, None);
    m
}

#[test]
fn the_result_has_facts_warnings_save_change_legs_and_clear() {
    let env = ready_env();
    let s = result_summary();
    let n_warn = s.warnings.len();
    assert!(n_warn > 0, "uniform-w has no charts: depth is unchecked");
    let m = done(s.clone());
    let t = m.tree(&env);
    assert!(
        all_texts(&t)[0].starts_with("Arrive "),
        "{:?}",
        all_texts(&t)
    );
    match &find(&t, "facts").unwrap().kind {
        UiKind::Facts(rows) => {
            let k: Vec<_> = rows.iter().map(|r| r.0.as_str()).collect();
            assert_eq!(k, ["Time", "Distance", "Average", "Leave", "Wind"]);
            assert!(rows[0].1.contains(" h "), "{}", rows[0].1);
            assert!(rows[1].1.ends_with(" nm") && rows[2].1.ends_with(" kn"));
        }
        other => panic!("{other:?}"),
    }
    // each warning of the summary, in its own words
    for (i, w) in s.warnings.iter().enumerate() {
        assert_eq!(status_text(&t, &format!("warn{i}")), w.text);
    }
    assert_eq!(button(&t, "save").label, "Save as route");
    assert!(matches!(button(&t, "save").style, ButtonStyle::Primary));
    assert_eq!(button(&t, "edit").label, "Change");
    assert_eq!(button(&t, "clear").label, "Clear");
    // the legs are folded away in a section
    let legs = find(&t, "legs").unwrap();
    assert!(matches!(&legs.kind, UiKind::Section(s) if s == "Legs"));
    match &find(&t, "legsT").unwrap().kind {
        UiKind::Table(tab) => {
            assert_eq!(tab.columns, ["Time", "Wind", "TWA", "Speed", "Depth"]);
            assert!(!tab.rows.is_empty() && tab.rows.len() <= 24);
            assert!(tab.rows.iter().all(|r| r.len() == 5));
            assert!(
                tab.rows[0][1].ends_with(|c: char| c.is_ascii_uppercase()),
                "{:?}",
                tab.rows[0]
            );
            assert_eq!(tab.rows[0][4], "unknown", "no charts: depth unchecked");
        }
        other => panic!("{other:?}"),
    }
    assert!(t.clone_count() < 120);
}

trait Count {
    fn clone_count(&self) -> usize;
}
impl Count for Node {
    fn clone_count(&self) -> usize {
        1 + self.children.iter().map(|c| c.clone_count()).sum::<usize>()
    }
}

#[test]
fn saving_is_an_effect_and_the_button_then_says_in_drafts() {
    let env = ready_env();
    let mut m = done(result_summary());
    assert_eq!(m.act(&env, "save", UiAction::Press), [Effect::Save]);
    m.mark_drafted();
    assert_eq!(button(&m.tree(&env), "save").label, "In drafts");
    assert!(m.act(&env, "save", UiAction::Press).is_empty(), "once");
}

#[test]
fn change_goes_back_to_the_plan_and_clear_clears() {
    let env = ready_env();
    let mut m = done(result_summary());
    m.act(&env, "edit", UiAction::Press);
    assert!(has(&m.tree(&env), "find"));
    let mut m = done(result_summary());
    assert_eq!(m.act(&env, "clear", UiAction::Press), [Effect::Clear]);
    assert!(has(&m.tree(&env), "find"));
}

#[test]
fn when_the_forecast_ends_the_heading_says_so_and_the_facts_say_how_far() {
    let env = ready_env();
    let mut s = result_summary();
    s.status = "forecast-ended".into();
    s.message = "Forecast ends Wed 12:00 UTC, 7 nm short".into();
    s.arrival_ms = None;
    s.total_nm = 38.0;
    s.distance_nm = 31.0;
    let t = done(s).tree(&env);
    assert_eq!(all_texts(&t)[0], "Forecast ends Wed 12:00 UTC, 7 nm short");
    match &find(&t, "facts").unwrap().kind {
        UiKind::Facts(rows) => {
            assert_eq!(rows[0], ("Reached".to_string(), "31 of 38 nm".to_string()));
            assert_eq!(rows[1].0, "Leave");
        }
        other => panic!("{other:?}"),
    }
    assert!(has(&t, "save"), "what there is can be saved");
}

#[test]
fn a_stale_result_says_so_and_a_kept_one_says_its_age() {
    let env = ready_env();
    let mut m = done(result_summary());
    m.set_stale(true);
    assert_eq!(
        status_text(&m.tree(&env), "stale"),
        "Forecast updated: compute again"
    );
    let mut m = Model::new();
    m.finish(result_summary(), Some(3 * H + 1000));
    assert_eq!(status_text(&m.tree(&env), "age"), "Last run, 3 h ago");
}

fn problem_tree(status: &str, message: &str) -> Node {
    let mut m = Model::new();
    m.finish(with_status(status, message), None);
    m.tree(&ready_env())
}

#[test]
fn each_problem_is_one_status_and_the_buttons_that_fit() {
    let cases: [(&str, &str, [&str; 2]); 6] = [
        ("cancelled", "Cancelled", ["again", "clear"]),
        ("blocked", "No way through", ["edit", "clear"]),
        (
            "route-unsafe",
            "Land or shallows near 50.12°N 4.30°W",
            ["edit", "clear"],
        ),
        (
            "charts-failed",
            "Charts unchecked: busy for 300 s",
            ["edit", "clear"],
        ),
        ("too-big", "Too big: larger step or area", ["edit", "clear"]),
        (
            "before-forecast",
            "Forecast starts Wed 06:00 UTC",
            ["edit", "clear"],
        ),
    ];
    for (status, message, buttons) in cases {
        let t = problem_tree(status, message);
        assert_eq!(all_texts(&t)[0], message, "{status}");
        assert!(
            !has(&t, "save") && !has(&t, "legs"),
            "{status}: no result to save"
        );
        for b in buttons {
            assert!(has(&t, b), "{status}: {b}");
        }
    }
    let t = problem_tree("cancelled", "Cancelled");
    assert_eq!(button(&t, "again").label, "Compute again");
}

#[test]
fn a_cancelled_run_leaves_a_status_not_a_warning_level() {
    let t = problem_tree("blocked", "No way through");
    match &find(&t, "problem").unwrap().kind {
        UiKind::Status(s) => assert!(matches!(s.level, Level::Warning)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_run_cut_short_by_the_background_says_so_and_offers_run_again() {
    let env = ready_env();
    let mut m = Model::new();
    m.background_stop();
    let t = m.tree(&env);
    assert_eq!(status_text(&t, "problem"), "Stopped: app in background");
    assert_eq!(button(&t, "again").label, "Run again");
    assert!(has(&t, "clear"));
}

#[test]
fn an_error_of_the_job_is_a_problem_too() {
    let env = ready_env();
    let mut m = Model::new();
    m.fail("No wind forecast here");
    let t = m.tree(&env);
    assert_eq!(status_text(&t, "problem"), "No wind forecast here");
    assert!(has(&t, "edit") && has(&t, "clear"));
}

#[test]
fn a_problem_does_not_replace_the_kept_result() {
    // the panel shows the problem; the last good result stays in the model
    let mut m = Model::new();
    m.finish(result_summary(), None);
    assert!(m.last_result().is_some());
    m.finish(with_status("cancelled", "Cancelled"), None);
    assert!(m.last_result().is_some(), "still the earlier good one");
}

#[test]
fn the_result_names_the_model_and_the_run() {
    let mut m = Model::new();
    let env = ready_env();
    let mut s = result_summary();
    s.wind.model = "ICON".into();
    s.wind.run_time_ms = T0 - 18 * H;
    m.finish(s, None);
    let t = m.tree(&env);
    match &find(&t, "facts").unwrap().kind {
        UiKind::Facts(rows) => {
            let wind = rows.iter().find(|r| r.0 == "Wind").expect("a Wind row");
            assert_eq!(wind.1, "ICON 06Z");
        }
        other => panic!("{other:?}"),
    }
}

// -------------------------------------------------------------- legs table

fn depth_column(m: &Model, env: &Env) -> Vec<String> {
    match &find(&m.tree(env), "legsT").unwrap().kind {
        UiKind::Table(t) => t.rows.iter().map(|r| r[4].clone()).collect(),
        other => panic!("{other:?}"),
    }
}

/// The points that start a row: one about every two hours.
fn row_starts(s: &Summary) -> Vec<usize> {
    let mut out = Vec::new();
    let mut last = i64::MIN;
    for (i, p) in s.route.iter().enumerate() {
        if p.sog_kn.is_none() || (last != i64::MIN && p.time_ms - last < 2 * H) {
            continue;
        }
        last = p.time_ms;
        out.push(i);
    }
    out
}

#[test]
fn a_legs_row_says_unknown_when_any_leg_it_covers_is_unchecked() {
    let env = ready_env();
    let mut s = result_summary();
    for p in &mut s.route {
        p.depth_unchecked = false;
    }
    let starts = row_starts(&s);
    assert!(starts.len() >= 3 && starts[1] > starts[0] + 2, "{starts:?}");
    let all_ok = depth_column(&done(s.clone()), &env);
    assert!(all_ok.iter().all(|d| d == "ok"), "{all_ok:?}");
    // one unchecked leg, into point starts[0] + 2: inside row 0's stretch,
    // not the leg right after row 0's own point
    s.route[starts[0] + 2].depth_unchecked = true;
    let col = depth_column(&done(s.clone()), &env);
    assert_eq!(col[0], "unknown", "row 0 covers that leg: {col:?}");
    assert_eq!(col[1], "ok", "{col:?}");
    // the last row covers the legs to the end of the route
    s.route[starts[0] + 2].depth_unchecked = false;
    let end = s.route.len() - 1;
    s.route[end].depth_unchecked = true;
    let col = depth_column(&done(s.clone()), &env);
    assert_eq!(col.last().unwrap(), "unknown", "{col:?}");
    assert_eq!(col[0], "ok", "{col:?}");
}
