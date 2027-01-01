// SPDX-License-Identifier: GPL-3.0-or-later
//! What holds on every page of the panel.

use super::*;
use routing_plugin::job::BoatSpec;
use routing_plugin::panel::Miss;

/// Every page, with as much on it as it can have.
fn every_page() -> Vec<(&'static str, Node)> {
    let mut env = ready_env();
    env.boats
        .choose_spec(&MemFiles::new(), BoatSpec::Motor { cruise_kn: 6.0 })
        .unwrap();
    let mut m = Model::new();
    set_to(&mut m, &env);
    m.act(&env, "from", named(50.1, -5.1, None));
    m.act(&env, "addStop", named(50.0, -4.0, None));
    m.act(&env, "back", UiAction::Press);
    env.bad = refused(m.plan().places(), Verdict::OnLand);
    let mut out = vec![("plan", m.drawn(&env))];
    let mut none = env.clone();
    none.forecasts.clear();
    none.boats = ready_env().boats;
    out.push(("plan without wind", m.drawn(&none)));
    for page in ["leave", "boat", "wind", "limits"] {
        open(&mut m, &env, page);
        if page == "leave" {
            m.act(&env, "when", UiAction::SetDateTime(T0 + 30 * H));
        }
        if page == "wind" {
            m.act(&env, "winds", UiAction::PickRow("hand".into()));
        }
        out.push((page, m.drawn(&env)));
        m.act(&env, "back", UiAction::Press);
    }
    m.act(&env, "stops", UiAction::PickRow("stop0".into()));
    for k in ["stop", "port", "gate"] {
        m.act(&env, "kind", UiAction::PickRow(k.into()));
        out.push(("stop", m.drawn(&env)));
    }
    out
}

/// Every word a node and those under it show.
fn words_of(n: &Node, out: &mut Vec<String>) {
    let cells = |c: &[Cell], out: &mut Vec<String>| {
        out.extend(c.iter().filter_map(|c| match c {
            Cell::Text(t) => Some(t.clone()),
            _ => None,
        }));
    };
    match &n.kind {
        UiKind::Text(t) => out.push(t.text.clone()),
        UiKind::Status(s) => out.push(s.text.clone()),
        UiKind::Button(b) => out.push(b.label.clone()),
        UiKind::Toggle(t) => out.push(t.label.clone()),
        UiKind::Number(x) => out.push(x.label.clone()),
        UiKind::Choice(c) => {
            out.push(c.label.clone());
            out.extend(c.options.clone());
        }
        UiKind::DateTime(d) => out.push(d.label.clone()),
        UiKind::Position(p) => out.push(p.label.clone()),
        UiKind::Rows(r) => {
            out.push(r.label.clone());
            for row in &r.rows {
                out.push(row.title.clone());
                cells(&row.detail, out);
            }
        }
        _ => {}
    }
    out.extend(n.off.clone());
    n.children.iter().for_each(|c| words_of(c, out));
}

#[test]
fn no_page_names_a_plugin() {
    for (page, t) in every_page() {
        let mut all = Vec::new();
        words_of(&t, &mut all);
        for w in all {
            // "a weather plugin" is a kind of plugin, not one by name
            assert!(!w.contains("Weather"), "{page}: {w}");
            assert!(!w.contains("org."), "{page}: {w}");
        }
    }
}

/// With every hint ignored each control still says what it is, and each
/// list's lines still say something.
#[test]
fn every_page_reads_without_hints() {
    fn check(page: &str, n: &Node) {
        let labelled = match &n.kind {
            UiKind::Button(b) => !b.label.is_empty(),
            UiKind::Toggle(t) => !t.label.is_empty(),
            UiKind::Number(x) => !x.label.is_empty(),
            UiKind::Choice(c) => !c.label.is_empty() && c.options.iter().all(|o| !o.is_empty()),
            UiKind::DateTime(d) => !d.label.is_empty(),
            UiKind::Position(p) => !p.label.is_empty(),
            UiKind::Rows(r) => r
                .rows
                .iter()
                .all(|row| !row.title.is_empty() || !row.detail.is_empty()),
            _ => true,
        };
        // alone under a back line with the page's name, so with no label
        let named_by_back = matches!(n.id.as_str(), "when" | "every");
        assert!(labelled || named_by_back, "{page}: {}", n.id);
        n.children.iter().for_each(|c| check(page, c));
    }
    for (page, t) in every_page() {
        check(page, &t);
    }
}

/// Every page asks the app to draw on the chart only while the panel is
/// open: one hint, on the root of the tree and nowhere below it.
#[test]
fn every_page_asks_to_be_on_the_chart_only_while_open() {
    fn below(page: &str, n: &Node) {
        for c in &n.children {
            assert!(
                c.hints.iter().all(|(k, _)| k != "on-chart"),
                "{page}: {}",
                c.id
            );
            below(page, c);
        }
    }
    let mut pages = every_page();

    let mut m = Model::new();
    m.start_run(1);
    pages.push(("running", m.drawn(&ready_env())));

    let env = result::env_of(2);
    let mut m = result::shown();
    pages.push(("one route", m.drawn(&result::env_of(1))));
    pages.push(("list", m.drawn(&env)));
    pages.push(("routes gone", m.drawn(&ready_env())));
    m.act(&env, "details", UiAction::Press);
    pages.push(("details", m.drawn(&env)));
    pages.push(("details gone", m.drawn(&ready_env())));
    let env = result::env_of(1);
    let mut m = result::shown();
    m.act(&env, "more", UiAction::PickRow("compare".into()));
    pages.push(("compare", m.drawn(&env)));
    assert!(has(&pages.last().unwrap().1, "every"), "the compare page");

    let mut m = Model::new();
    let miss = Miss {
        status: "blocked".into(),
        message: "No way through".into(),
        detail: None,
        at: None,
    };
    m.finish(false, &[miss], false);
    pages.push(("problem", m.drawn(&ready_env())));

    for (page, t) in &pages {
        let said: Vec<&str> = t
            .hints
            .iter()
            .filter(|(k, _)| k == "on-chart")
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(said, ["while-open"], "{page}");
        below(page, t);
    }
}

/// Every page, the routes' own too.
fn pages_and_routes() -> Vec<(&'static str, Node)> {
    let mut out = every_page();
    let env = result::env_of(2);
    let mut m = result::shown();
    out.push(("list", m.drawn(&env)));
    m.act(&env, "details", UiAction::Press);
    out.push(("details", m.drawn(&env)));
    let one = result::env_of(1);
    let mut m = result::shown();
    out.push(("one route", m.drawn(&one)));
    m.act(&one, "more", UiAction::PickRow("compare".into()));
    out.push(("compare", m.drawn(&one)));
    let mut saved = ready_env();
    let mut f = one.routes.all()[0].clone();
    f.saved = true;
    saved.routes.add(f).unwrap();
    out.push(("saved", result::shown().drawn(&saved)));
    out
}

fn each(n: &Node, f: &mut dyn FnMut(&Node)) {
    f(n);
    n.children.iter().for_each(|c| each(c, f));
}

fn hinted(n: &Node, name: &str, value: &str) -> bool {
    n.hints.iter().any(|(k, v)| k == name && v == value)
}

/// The app draws the way back in its header, deleting in red, what is done
/// as done, and lines that are only facts as nothing to press.
#[test]
fn hints_say_what_each_thing_is() {
    let facts = ["caption", "figures", "stopsat", "wind", "hourrows", "times"];
    let mut seen = std::collections::BTreeSet::new();
    for (page, t) in pages_and_routes() {
        each(&t, &mut |n| match &n.kind {
            UiKind::Button(b) if n.id == "back" => {
                assert!(hinted(n, "nav", "back"), "{page}: {}", b.label);
                seen.insert("back");
            }
            UiKind::Button(b) if n.id == "rm" || n.id.starts_with("remove") => {
                assert!(matches!(b.style, ButtonStyle::Danger), "{page}: {}", n.id);
                seen.insert("delete");
            }
            UiKind::Button(b) if b.label == "Saved" => {
                assert!(hinted(n, "look", "done"), "{page}");
                seen.insert("done");
            }
            UiKind::Rows(_) => {
                let fact = facts.contains(&base(&n.id));
                assert_eq!(hinted(n, "look", "facts"), fact, "{page}: {}", n.id);
                if fact {
                    seen.insert("facts");
                }
            }
            _ => {}
        });
    }
    assert_eq!(seen.len(), 4, "{seen:?}");
}
