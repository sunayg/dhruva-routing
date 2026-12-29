// SPDX-License-Identifier: GPL-3.0-or-later
//! The run, and a run that made no route.

use super::*;

pub(super) fn run_tree(r: &RunView) -> Node {
    let title = r.of.as_deref().unwrap_or(text::FINDING_ROUTE);
    // how far, once there is something to measure
    let sub = match r.fraction {
        Some(f) if r.stage.is_empty() => text::percent(f),
        _ => r.stage.clone(),
    };
    column(
        "root",
        vec![
            txt("stage", title, TextStyle::Heading),
            caption("sub", &sub),
            node(
                "progress",
                UiKind::Progress(UiProgress {
                    job: Some(r.job),
                    fraction: r.fraction,
                    text: String::new(),
                }),
            ),
        ],
    )
}

impl Model {
    pub(super) fn problem_tree(&self, env: &Env, why: &str, kind: ProblemKind) -> Node {
        let again = |label| btn("again", label, ButtonStyle::Primary);
        let clear = btn("clear", text::CLEAR, ButtonStyle::Normal);
        let children = match kind {
            ProblemKind::NoWay { land } => {
                let to = self.plan.to_name.as_deref().unwrap_or(text::THAT_PLACE);
                let line = if land {
                    text::no_way_to(to, env.limits.off_land_nm)
                } else {
                    text::no_way(to)
                };
                return column(
                    "root",
                    vec![
                        status("problem", Level::Warning, &line),
                        position("to", text::PICK_ANOTHER, None, None),
                        btn("limits", text::LIMITS, ButtonStyle::Normal),
                        quiet("edit", text::CHANGE),
                    ],
                );
            }
            ProblemKind::Cancelled => vec![again(text::COMPUTE_AGAIN), clear],
            ProblemKind::Background => vec![again(text::RUN_AGAIN), clear],
            ProblemKind::Other => vec![btn("edit", text::CHANGE, ButtonStyle::Primary), clear],
        };
        column(
            "root",
            vec![
                status("problem", Level::Warning, why),
                row("btns", children),
            ],
        )
    }
}
