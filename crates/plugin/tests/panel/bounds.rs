// SPDX-License-Identifier: GPL-3.0-or-later
//! The host refuses a whole panel over one limit: every tree stays within
//! them, and [`fit`] cuts what would not.

use super::*;
use dhruva_plugin_testkit::protocol as host;
use routing_plugin::panel::fit;
use routing_plugin::probe::broken_tree;

/// Two routes on which every note of the list is said at once.
pub(super) fn every_note() -> Env {
    let mut env = result::env_of(2);
    let mut all = env.routes.all().to_vec();
    for f in &mut all {
        let arrive = f.summary.arrival_ms.unwrap();
        for (code, at) in [
            ("night-departure", f.summary.departure_ms),
            ("night-arrival", arrive),
        ] {
            f.summary.warnings.push(routing_plugin::job::WarningOut {
                code: code.into(),
                text: code.into(),
                time_ms: Some(at),
                leg: None,
                lat_deg: None,
                lon_deg: None,
            });
        }
        f.summary.over = Some(Over {
            hours: 2.0,
            max_wind_kn: 40.0,
            max_waves_m: None,
            at: here(),
            at_ms: T0,
        });
        f.spec.tack_s = Some(600.0);
    }
    // another boat, wind and distance
    all[1].boat = "Other boat".into();
    all[1].wind = "ICON 06Z".into();
    all[1].summary.distance_nm += 10.0;
    env.routes = Routes::default();
    for f in all {
        env.routes.add(f).unwrap();
    }
    env
}

#[test]
fn a_row_with_every_note_keeps_within_six_cells() {
    let env = every_note();
    let t = result::shown().drawn(&env);
    let row = row_of(&t, "routes", "A");
    assert_eq!(row.detail.len(), 6, "{:?}", row.detail);
    // leave, arrive, time first; the warning alone and last
    assert!(matches!(row.detail[0], Cell::Time(_)));
    assert!(matches!(row.detail[1], Cell::Time(_)));
    let words: Vec<&str> = row.detail[3..]
        .iter()
        .map(|c| match c {
            Cell::Text(t) => t.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    // the notes that did not fit share a cell
    let all = words.join("|");
    // none is lost
    let said = all.contains("nm") && all.contains(&env.routes.all()[0].boat);
    assert!(said && all.contains("Other limits"), "{all}");
    assert!(words[2].contains("dark"), "{all}");
    assert_eq!(row.level, Level::Warning);
}

#[test]
fn a_tree_that_breaks_every_limit_is_cut_to_fit() {
    assert!(over_limits(&broken_tree()).is_some());
    let cut = fit(broken_tree());
    assert_eq!(over_limits(&cut), None);
}

#[test]
fn a_tree_within_the_limits_is_left_alone() {
    for env in [result::env_of(1), result::env_of(3), every_note()] {
        let page = || format!("{:?}", result::shown().drawn(&env).flatten());
        let fitted = fit(result::shown().drawn(&env));
        assert_eq!(format!("{:?}", fitted.flatten()), page());
    }
}

/// The first of the host's limits for a panel that `tree` is over: the
/// host's own numbers, and none of the plugin's.
pub(super) fn over_limits(tree: &Node) -> Option<String> {
    let mut ids = std::collections::HashSet::new();
    let (mut todo, mut nodes, mut bytes) = (vec![(tree, 1)], 0, 0);
    while let Some((n, depth)) = todo.pop() {
        nodes += 1;
        let bad = |what: &str| Some(format!("{}: {what}", n.id));
        let id_ok = |id: &str| host::check_id(id, "id").is_ok();
        if depth > host::MAX_PANEL_DEPTH || nodes > host::MAX_PANEL_NODES {
            return bad("too deep or too many nodes");
        }
        if !id_ok(&n.id) || !ids.insert(n.id.clone()) {
            return bad("id");
        }
        let off = n.off.as_deref().unwrap_or("");
        if off.chars().count() > host::MAX_OFF_CHARS || n.hints.len() > host::MAX_HINTS {
            return bad("off or hints");
        }
        if n.hints.iter().any(|(k, v)| {
            k.len() > host::MAX_HINT_NAME_BYTES || v.len() > host::MAX_HINT_VALUE_BYTES
        }) {
            return bad("a hint");
        }
        bytes += n.id.len() + off.len();
        let time = |ms: i64| (0..=253_402_300_799_999).contains(&ms);
        let place = |p: &LatLon| p.lat_deg.abs() <= 90.0 && p.lon_deg.abs() <= 180.0;
        let cell = |c: &Cell| match c {
            Cell::Number((v, q)) => {
                v.is_finite() && (!matches!(q, Quantity::TimeUtc) || time(*v as i64))
            }
            Cell::Time(ms) => time(*ms),
            Cell::Age(a) => time(a.since_ms),
            Cell::Position(p) => place(p),
            Cell::FieldHere(f) => f.len() <= host::MAX_FIELD_HERE_IDS,
            Cell::Text(_) => true,
        };
        let series = |s: &[Series]| {
            s.len() <= host::MAX_SERIES
                && s.iter().all(|s| {
                    s.points.len() <= host::MAX_SERIES_POINTS
                        && s.points.iter().all(|p| p.0.is_finite() && p.1.is_finite())
                })
        };
        let cols = host::MAX_TABLE_COLUMNS;
        let ok = match &n.kind {
            UiKind::Text(t) => {
                bytes += t.text.len();
                true
            }
            UiKind::Value(v) => v.number.is_finite(),
            UiKind::Facts(f) => f.len() <= host::MAX_FACTS_ROWS,
            UiKind::Table(t) => {
                t.columns.len() <= cols
                    && t.rows.len() <= host::MAX_TABLE_ROWS
                    && t.rows.iter().all(|r| r.len() <= cols)
            }
            UiKind::DataTable(t) => {
                t.columns.len() <= cols
                    && t.rows.len() <= host::MAX_TABLE_ROWS
                    && t.rows.iter().all(|r| r.len() <= cols && r.iter().all(cell))
            }
            UiKind::Chart(c) => series(&c.series),
            UiKind::DataChart(c) => series(&c.series),
            UiKind::Rows(r) => {
                let mut had = std::collections::HashSet::new();
                for row in &r.rows {
                    bytes += row.title.len() + row.id.len();
                }
                r.rows.len() <= host::MAX_UI_ROWS
                    && r.rows.iter().all(|row| {
                        id_ok(&row.id)
                            && had.insert(&row.id)
                            && row.detail.len() <= host::MAX_ROW_CELLS
                            && row.detail.iter().chain(&row.value).all(cell)
                    })
            }
            UiKind::Choice(c) => c.options.len() <= host::MAX_CHOICE_OPTIONS,
            UiKind::TextField(t) => t.value.chars().count() <= host::MAX_TEXT_FIELD_CHARS,
            UiKind::Number(x) => [x.value, x.min, x.max, x.step]
                .iter()
                .all(|v| v.is_finite()),
            UiKind::DateTime(d) => time(d.utc_ms),
            UiKind::Progress(p) => p.fraction.is_none_or(|f| (0.0..=1.0).contains(&f)),
            UiKind::Position(p) => {
                let name = p.name.as_deref().unwrap_or("");
                name.chars().count() <= host::MAX_LABEL_CHARS && p.at.as_ref().is_none_or(place)
            }
            UiKind::Area(a) => a.at.as_ref().is_none_or(|b| b.south_deg <= b.north_deg),
            _ => true,
        };
        if !ok {
            return bad("what is in it");
        }
        todo.extend(n.children.iter().map(|c| (c, depth + 1)));
    }
    (bytes > 256 * 1024).then(|| "too big".to_string())
}
