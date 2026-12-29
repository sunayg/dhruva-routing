// SPDX-License-Identifier: GPL-3.0-or-later
//! The run, the result and a problem.

use super::*;

/// Rows of the legs table.
const MAX_LEG_ROWS: usize = 24;
/// A row of the legs table about every this long.
const LEG_ROW_EVERY_MS: i64 = 2 * HOUR_MS;

impl Model {
    pub(super) fn done_tree(&self, d: &Done) -> Node {
        let s = &d.summary;
        let mut c = vec![txt("big", &s.message, TextStyle::Heading)];
        if let Some(age) = d.age_ms {
            c.push(status("age", Level::Info, &text::last_run(&age_text(age))));
        }
        if self.stale {
            c.push(status("stale", Level::Warning, text::STATE_STALE));
        }
        c.push(node("facts", UiKind::Facts(facts(s))));
        for (i, w) in s.warnings.iter().enumerate() {
            c.push(status(&format!("warn{i}"), Level::Warning, &w.text));
        }
        c.push(row(
            "btns",
            vec![
                btn(
                    "save",
                    if self.drafted {
                        text::IN_DRAFTS
                    } else {
                        text::SAVE_AS_ROUTE
                    },
                    if self.drafted {
                        ButtonStyle::Normal
                    } else {
                        ButtonStyle::Primary
                    },
                ),
                btn("edit", text::CHANGE, ButtonStyle::Normal),
            ],
        ));
        c.push(Node::new(
            "legs",
            UiKind::Section(text::LEGS.to_string()),
            vec![node(
                "legsT",
                UiKind::Table(UiTable {
                    columns: [
                        text::COL_TIME,
                        text::COL_WIND,
                        text::COL_TWA,
                        text::COL_SPEED,
                        text::COL_DEPTH,
                    ]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                    rows: leg_rows(s),
                }),
            )],
        ));
        c.push(btn("clear", text::CLEAR, ButtonStyle::Normal));
        column("root", c)
    }
}

pub(super) fn run_tree(r: &RunView) -> Node {
    column(
        "root",
        vec![
            txt("stage", &r.stage, TextStyle::Heading),
            txt("sub", &r.sub, TextStyle::Caption),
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

pub(super) fn problem_tree(t: &str, kind: ProblemKind) -> Node {
    let buttons = match kind {
        ProblemKind::Cancelled => vec![
            btn("again", text::COMPUTE_AGAIN, ButtonStyle::Primary),
            btn("clear", text::CLEAR, ButtonStyle::Normal),
        ],
        ProblemKind::Background => vec![
            btn("again", text::RUN_AGAIN, ButtonStyle::Primary),
            btn("clear", text::CLEAR, ButtonStyle::Normal),
        ],
        ProblemKind::Other => vec![
            btn("edit", text::CHANGE, ButtonStyle::Primary),
            btn("clear", text::CLEAR, ButtonStyle::Normal),
        ],
    };
    column(
        "root",
        vec![status("problem", Level::Warning, t), row("btns", buttons)],
    )
}

fn facts(s: &Summary) -> Vec<(String, String)> {
    let leave = (text::LEAVE.to_string(), clock_text(s.departure_ms));
    // the forecast the run used, by model and run (design §4.1)
    let wind = (
        text::WIND.to_string(),
        text::forecast_name(
            &s.wind.model,
            s.wind.run_time_ms.rem_euclid(DAY_MS) / HOUR_MS,
        ),
    );
    if s.status == "forecast-ended" {
        return vec![
            (
                text::REACHED.to_string(),
                text::of_nm(s.distance_nm.round() as i64, s.total_nm.round() as i64),
            ),
            leave,
            wind,
        ];
    }
    let end_ms = s
        .arrival_ms
        .or_else(|| s.route.last().map(|p| p.time_ms))
        .unwrap_or(s.departure_ms);
    let mins = ((end_ms - s.departure_ms).max(0) + 30_000) / 60_000;
    let hours = (end_ms - s.departure_ms).max(1) as f64 / HOUR_MS as f64;
    vec![
        (
            text::TIME.to_string(),
            text::hours_min(mins / 60, mins % 60),
        ),
        (
            text::DISTANCE.to_string(),
            format!("{:.1} nm", s.distance_nm),
        ),
        (
            text::AVERAGE.to_string(),
            format!("{:.1} kn", s.distance_nm / hours),
        ),
        leave,
        wind,
    ]
}

/// A row about every two hours, at most 24: time, wind, angle, speed, and
/// whether the depth was checked. A row stands for every leg up to the
/// next row (the last row, up to the end), so it says "unknown" if any of
/// them was not checked, not just the first.
fn leg_rows(s: &Summary) -> Vec<Vec<String>> {
    // the points that start a row
    let mut starts = Vec::new();
    let mut last = i64::MIN;
    for (i, p) in s.route.iter().enumerate() {
        if p.tws_kn.is_none() || p.twd_deg.is_none() || p.twa_deg.is_none() || p.sog_kn.is_none() {
            continue;
        }
        if last != i64::MIN && p.time_ms - last < LEG_ROW_EVERY_MS {
            continue;
        }
        last = p.time_ms;
        starts.push(i);
    }
    let mut out = Vec::new();
    for (k, &i) in starts.iter().enumerate() {
        let p = &s.route[i];
        let (Some(tws), Some(twd), Some(twa), Some(sog)) =
            (p.tws_kn, p.twd_deg, p.twa_deg, p.sog_kn)
        else {
            continue;
        };
        // the legs into the points after this one, up to the next row's
        // point (the leg into a point is flagged on that point)
        let to = starts.get(k + 1).copied().unwrap_or(s.route.len() - 1);
        let unchecked = s.route[i + 1..=to].iter().any(|q| q.depth_unchecked);
        out.push(vec![
            hhmm(p.time_ms),
            text::wind_row(tws, compass(twd)),
            format!("{:.0}°", twa.abs()),
            format!("{sog:.1} kn"),
            if unchecked {
                text::DEPTH_UNKNOWN
            } else {
                text::DEPTH_OK
            }
            .to_string(),
        ]);
        if out.len() >= MAX_LEG_ROWS {
            break;
        }
    }
    out
}

/// "SW" for a wind from 225°.
fn compass(deg: f64) -> &'static str {
    const P: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    P[(((deg.rem_euclid(360.0) + 22.5) / 45.0) as usize) % 8]
}

fn hhmm(ms: i64) -> String {
    let m = ms.rem_euclid(DAY_MS) / 60_000;
    format!("{:02}:{:02}", m / 60, m % 60)
}

fn age_text(ms: i64) -> String {
    let m = (ms.max(0) + 30_000) / 60_000;
    if m < 60 {
        text::age_min(m)
    } else if m < 48 * 60 {
        text::age_h(m / 60)
    } else {
        text::age_d(m / (24 * 60))
    }
}
