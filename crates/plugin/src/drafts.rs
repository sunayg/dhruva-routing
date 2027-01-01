// SPDX-License-Identifier: GPL-3.0-or-later
//! Save as route (design §8.4): the result becomes named points with
//! times, for `route-drafts.propose-route`. A draft only: the person
//! approves it, and nothing is activated.
//!
//! The route is already thinned and named by the trip (one point for each
//! course change over 10°, one every 6 h, and every stop and via mark).

use crate::job::{RunSpec, Summary};
use crate::panel::trip_min;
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

/// What the route is called: where it goes and when it leaves, so that two
/// routes to one place differ. The plugin is not told the person's time
/// zone, so the time is UTC and says so.
fn route_name(spec: &RunSpec) -> String {
    let to = spec.end_name.clone().filter(|n| !n.trim().is_empty());
    let to = to.unwrap_or_else(|| text::whole_minutes(spec.end.lat_deg, spec.end.lon_deg));
    text::route_to(&to, spec.departure_ms)
}

/// The draft for a result of the request `spec`; `None` if there is no
/// route to save.
pub fn route_draft(s: &Summary, spec: &RunSpec) -> Option<DraftRoute> {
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
                // a wait at anchor is a stay too, wherever it is
                _ if p.anchor => {
                    let stay = trip::thin::format_stay(p.stay_s.unwrap_or(0));
                    let at = p.name.as_deref().unwrap_or(trip::thin::ANCHOR_NAME);
                    Some(text::stop_name(at, &stay))
                }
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
    let note = if short {
        // never how long it takes for a route that does not arrive
        text::draft_note_short(s.short_nm)
    } else {
        let end_ms = s.draft.points[s.draft.points.len() - 1].time_ms;
        text::duration(trip_min(s.departure_ms, end_ms))
    };
    // the check line is never the part that is cut
    let way = text::way_line(&s.way);
    let room = MAX_NOTE_CHARS.saturating_sub(way.chars().count() + 3);
    // nor is that the route is over the boat's limits, which comes first
    let note = match &s.over {
        Some(over) => format!("{} · {note}", over.line(spec)),
        None => note,
    };
    let note = if crate::job::motor_needed(&s.route).is_empty() {
        note
    } else {
        format!("{} · {note}", text::MOTOR_NEEDED)
    };
    let mut note: String = note.chars().take(room).collect();
    note.push_str(" · ");
    note.push_str(&way);
    Some(DraftRoute {
        name: route_name(spec),
        note,
        points,
    })
}
