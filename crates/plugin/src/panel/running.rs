// SPDX-License-Identifier: GPL-3.0-or-later
//! The run, and a run that made no route.

use super::*;

pub(super) fn run_tree(r: &RunView, isochrones: Node) -> Node {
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
            isochrones,
        ],
    )
}

impl Model {
    /// `reason`: the technical one of an error inside, and whether to show
    /// it.
    pub(super) fn problem_tree(
        &self,
        env: &Env,
        why: &str,
        kind: ProblemKind,
        reason: Option<(&str, bool)>,
    ) -> Node {
        let clear = btn("clear", text::CLEAR, ButtonStyle::Normal);
        // another place for the end that is at fault, the limits, the plan
        let another = |id: &str, line: &str| {
            let mut c = vec![status("problem", Level::Warning, line)];
            if !id.is_empty() {
                c.push(position(id, text::PICK_ANOTHER, None, None));
            }
            c.push(row(
                "btns",
                vec![
                    btn("limits", text::LIMITS, ButtonStyle::Normal),
                    btn("edit", text::CHANGE, ButtonStyle::Normal),
                ],
            ));
            column("root", c)
        };
        let children = match kind {
            ProblemKind::NoWay { land } => {
                let to = self.plan.to_name.as_deref().unwrap_or(text::THAT_PLACE);
                let line = if land {
                    text::no_way_to(to, env.limits.off_land_nm)
                } else {
                    text::no_way(to)
                };
                return another("to", &line);
            }
            ProblemKind::NeedsMotor(at) => {
                let to = self.plan.to_name.as_deref().unwrap_or(text::THAT_PLACE);
                let mut c = vec![status("problem", Level::Warning, &text::only_by_motor(to))];
                if let Some(Pos { lat_deg, lon_deg }) = at {
                    let value = Some(Cell::Position(LatLon { lat_deg, lon_deg }));
                    let at = UiRow {
                        value,
                        ..pick_row("m0", text::MOTOR_NEEDED, Vec::new(), false)
                    };
                    c.push(facts("motorAt", "", vec![at]));
                }
                c.push(caption("motorHow", text::ONLY_BY_MOTOR_HOW));
                c.push(row(
                    "btns",
                    vec![
                        btn("boat", text::YOUR_BOAT, ButtonStyle::Primary),
                        btn("edit", text::CHANGE, ButtonStyle::Normal),
                    ],
                ));
                return column("root", c);
            }
            ProblemKind::BadEnd(end) => {
                let id = match end {
                    BadEnd::Start => "from",
                    BadEnd::Stop(_) => "stopAt",
                    BadEnd::End => "to",
                    BadEnd::Other => "",
                };
                return another(id, why);
            }
            ProblemKind::Other => vec![btn("edit", text::CHANGE, ButtonStyle::Primary), clear],
        };
        let mut page = vec![status("problem", Level::Warning, why)];
        if let Some((reason, open)) = reason {
            page.push(quiet("details", text::DETAILS));
            if open {
                page.push(caption("reason", reason));
            }
        }
        page.push(row("btns", children));
        column("root", page)
    }
}
