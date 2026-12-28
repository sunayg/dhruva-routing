// SPDX-License-Identifier: GPL-3.0-or-later
//! Save as route (design §8.4): the result becomes named points with
//! times, for `route-drafts.propose-route`. A draft only: the person
//! approves it, and nothing is activated.
//!
//! The route is already thinned and named by the trip (one point for each
//! course change over 10°, one every 6 h, and every stop and via mark).

use crate::job::Summary;
use crate::progress::clock_text;
use crate::text;

/// The longest note the host takes, characters.
pub const MAX_NOTE_CHARS: usize = 300;

/// One point to propose.
#[derive(Clone, Debug, PartialEq)]
pub struct DraftPoint {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub name: Option<String>,
    pub eta_ms: Option<i64>,
}

/// What to propose.
#[derive(Clone, Debug, PartialEq)]
pub struct DraftRoute {
    pub name: String,
    pub note: String,
    pub points: Vec<DraftPoint>,
}

/// The draft for a result; `None` if there is no route to save.
pub fn route_draft(s: &Summary) -> Option<DraftRoute> {
    if s.route.is_empty() || s.draft.points.len() < 2 {
        return None;
    }
    let last = s.draft.points.len() - 1;
    let points = s
        .draft
        .points
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let name = match p.kind.as_str() {
                "stop" => {
                    let stay = trip::thin::format_stay(p.stay_s.unwrap_or(0));
                    Some(text::stop_name(
                        p.name.as_deref().unwrap_or(text::KIND_STOP),
                        &stay,
                    ))
                }
                "start" => Some(p.name.clone().unwrap_or_else(|| text::START.to_string())),
                "end" => Some(p.name.clone().unwrap_or_else(|| text::END.to_string())),
                "via" => p.name.clone(),
                _ => None,
            };
            let _ = (i, last);
            DraftPoint {
                lat_deg: p.lat_deg,
                lon_deg: p.lon_deg,
                name,
                eta_ms: Some(p.time_ms),
            }
        })
        .collect();
    let leave = clock_text(s.departure_ms);
    let arrive = clock_text(s.draft.points[last].time_ms);
    let note: String = text::draft_note(&leave, &arrive)
        .chars()
        .take(MAX_NOTE_CHARS)
        .collect();
    Some(DraftRoute {
        name: s.draft.name.clone(),
        note,
        points,
    })
}
