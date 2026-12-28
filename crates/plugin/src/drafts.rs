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
    // the forecast ended before the route reached its end
    let short = s.status == "forecast-ended";
    let mut points: Vec<DraftPoint> = s
        .draft
        .points
        .iter()
        .map(|p| {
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
            DraftPoint {
                lat_deg: p.lat_deg,
                lon_deg: p.lon_deg,
                name,
                eta_ms: Some(p.time_ms),
            }
        })
        .collect();
    if short && let Some(p) = points.last_mut() {
        // the route stops where the forecast ends: not the end it was asked for
        p.name.get_or_insert_with(|| text::FORECAST_END.to_string());
    }
    let leave = clock_text(s.departure_ms);
    let last = clock_text(s.draft.points[s.draft.points.len() - 1].time_ms);
    let mut note = if short {
        // never an arrival time for a route that does not arrive
        text::draft_note_short(&leave, s.short_nm.map(|n| n.round() as i64))
    } else {
        text::draft_note(&leave, &last)
    };
    if s.unchecked_legs > 0 {
        note.push_str(" · ");
        note.push_str(&text::depth_unknown_legs(s.unchecked_legs));
    }
    let note: String = note.chars().take(MAX_NOTE_CHARS).collect();
    Some(DraftRoute {
        name: s.draft.name.clone(),
        note,
        points,
    })
}
