// SPDX-License-Identifier: GPL-3.0-or-later
//! Every word the person reads, in one place (the user's rule: as short as
//! possible; phrases, not sentences; never repeat what the layout shows).
//!
//! A text is a `const` or a small function. [`catalogue`] lists one sample
//! of each, so a test can count the words and a file of them can be made.
//! Times are UTC and say so (gap G18).

use crate::way::Way;

// ---- the plan
pub const FROM: &str = "From";
pub const THE_BOAT: &str = "The boat";
pub const THEN: &str = "Then";
pub const TO: &str = "To";
pub const ADD_STOP: &str = "Add a stop";
pub const REMOVE: &str = "Remove";
pub const LEAVE: &str = "Leave";
pub const BOAT: &str = "Boat";
pub const BOAT_SAIL_30: &str = "Sailing boat 30 ft";
pub const BOAT_SAIL_35: &str = "Sailing boat 35 ft";
pub const BOAT_SAIL_40: &str = "Sailing boat 40 ft";
pub const BOAT_CAT_40: &str = "Catamaran 40 ft";
pub const BOAT_MOTOR: &str = "Motor boat";
pub const SAME_SPEED: &str = "Same speed all the way";
pub const FROM_FILE: &str = "From your file";
pub const SPEED: &str = "Speed";
pub const TYPICAL_SPEEDS: &str =
    "The sailing boats use typical speeds. For your own boat, open its polar file.";
pub fn motor_boat(kn: f64) -> String {
    format!("Motor boat {kn} kn")
}
pub const OPEN_POLAR: &str = "Open a polar file";
pub const YOUR_BOAT: &str = "Your boat";
pub const WIND: &str = "Wind";
pub const FIND_ROUTE: &str = "Find route";
pub const FIND_AND_COMPARE: &str = "Find and compare";
pub const WHEN_TO_LEAVE: &str = "When to leave";
pub const NOW: &str = "Now";
pub const PICK_A_TIME: &str = "Pick a time";
pub const DAY: &str = "Day";
pub const ANY_DATE: &str = "Any date";
pub const DONE: &str = "Done";
pub const WIND_UNTIL: &str = "Wind forecast until";
pub const LEAVE_BEFORE_WIND_ENDS: &str = "Leave before the wind ends, or pick other wind";
/// "In 3 h 20 min"; past two days the minutes say nothing.
pub fn in_time(min: i64) -> String {
    match (min / 60, min % 60) {
        (0, 0) => NOW.to_string(),
        (0, m) => format!("In {m} min"),
        (h, m) if m == 0 || h >= 48 => format!("In {h} h"),
        (h, m) => format!("In {h} h {m} min"),
    }
}
pub const AFTER_WIND: &str = "After the wind forecast ends";
pub const LIMITS: &str = "Limits";
pub const KEEP_OFF_LAND: &str = "Keep off land";
pub const LEAST_DEPTH: &str = "Least depth";
pub const DEPTH_ZERO: &str = "0 means your chart's safety depth";
pub const NEVER_SHALLOWER: &str = "Never less than your chart's safety depth";
pub const AVOID_UNKNOWN: &str = "Avoid unknown depth";
pub const USE_CURRENTS: &str = "Use currents";
pub const USE_WAVES: &str = "Use waves";
pub const CHART_DEPTH: &str = "Your chart's safety depth";
pub fn off_land(nm: f64) -> String {
    format!("{nm:.1} nm off land")
}
pub fn at_least_deep(m: f64) -> String {
    format!("At least {m} m deep")
}
pub fn back(title: &str) -> String {
    format!("‹ {title}")
}
pub fn back_to_routes(n: usize) -> String {
    if n > 1 {
        format!("Back to the {n} routes")
    } else {
        "Back to the route".to_string()
    }
}
pub fn new_trip(n: usize) -> String {
    if n > 1 {
        format!("New trip. This clears the {n} routes you found.")
    } else {
        "New trip. This clears the route you found.".to_string()
    }
}
pub const LIMITS_UNREADABLE: &str = "Limits could not be read, using the usual ones";

// stops and via points
pub const KIND_VIA: &str = "Pass here";
pub const KIND_STOP: &str = "Stop here";
pub const KIND_PORT: &str = "Leave it to port";
pub const KIND_STARBOARD: &str = "Leave it to starboard";
pub const KIND_GATE: &str = "Go between two places";
pub const START: &str = "Start";
pub const END: &str = "End";
pub const FORECAST_END: &str = "Forecast end";
pub fn stop_stay(h: f64) -> String {
    format!("Stop here, {h} h")
}

// why Find route is off
pub const STAY: &str = "Stay";
pub const KEEP_OFF_BY: &str = "Keep off by";
pub const SECOND_PLACE: &str = "Second place";
pub const MOVE_IT: &str = "Move it";

pub const WHY_NO_END: &str = "Pick where to go";
pub const WHY_ON_LAND: &str = "Pick a place on the water";
pub fn stop_on_land(name: &str) -> String {
    format!("{name} is on land")
}
pub const WHY_STOP_UNSET: &str = "Pick the second place";
pub const WHY_NO_START: &str = "No boat position";
pub const GPS_OLD: &str = "No GPS fix";
pub const WHY_WIND_GONE: &str = "Forecast gone";
pub const TIME_PASSED: &str = "That time has passed";
pub const ROUTES_FULL: &str = "6 routes is the most. Remove one first";
pub const ON_LAND_PICK: &str = "On land. Pick a place on the water";
pub const ON_LAND_MOVE: &str = "On land. Move it";
pub const NO_WIND_HERE: &str =
    "No wind forecast here. Get one from a weather plugin, and it shows up here by itself.";
pub const SET_BY_HAND: &str = "Set the wind by hand";
pub const WIND_BY_HAND: &str = "Set by hand";
pub const ENDS: &str = "ends";
pub const SAME_WIND: &str = "The same wind all the way";
pub const MOTOR_WITHOUT: &str = "A motor boat can go without";
pub const SAVED_FORECASTS: &str =
    "Forecasts saved on this device. They do not need to be on the chart.";
pub const NO_WIND_USED: &str = "No wind";
pub const NEEDS_WIND: &str = "Needs wind";
pub const UNKNOWN_BOAT: &str = "Pick your boat";
pub fn routes_found(n: usize) -> String {
    format!("{n} routes found")
}
pub fn finding_route(i: usize, of: usize) -> String {
    format!("Finding route {i} of {of}")
}
pub const NO_WIND_THEN: &str = "No wind at that time";
pub const BUSY: &str = "Already routing";
pub const CANNOT_START: &str = "Cannot start";

// polar files
pub const PICK_POLAR: &str = "Boat polar";
pub const POLAR_BAD: &str = "Not a polar file";
pub const POLAR_NOT_KEPT: &str = "Boat not kept";

// ---- run
pub const ROUTING: &str = "Routing…";
pub const LOADING_WEATHER: &str = "Loading weather…";
pub const CHECKING_CHARTS: &str = "Checking charts…";
pub const BUILDING: &str = "Building isochrones";

// ---- result
pub const SAVE_AS_ROUTE: &str = "Save as route";
pub const IN_DRAFTS: &str = "In drafts";
pub const CHANGE: &str = "Change";
pub const CLEAR: &str = "Clear";
pub const COMPUTE_AGAIN: &str = "Compute again";
pub const RUN_AGAIN: &str = "Run again";
pub const LEGS: &str = "Legs";
pub const TIME: &str = "Time";
pub const DISTANCE: &str = "Distance";
pub const AVERAGE: &str = "Average";
pub const REACHED: &str = "Reached";
pub const COL_TIME: &str = "Time";
pub const COL_WIND: &str = "Wind";
pub const COL_TWA: &str = "TWA";
pub const COL_SPEED: &str = "Speed";
pub const COL_DEPTH: &str = "Depth";
pub const DEPTH_OK: &str = "ok";
pub const DEPTH_UNKNOWN: &str = "unknown";

// ---- problems
pub const CANCELLED: &str = "Cancelled";
pub const BACKGROUND_STOP: &str = "Stopped: app in background";
pub const NO_WAY: &str = "No way through";
pub const TOO_BIG: &str = "Too big: larger step or area";
pub const GATE_FAILED: &str = "Missed a via mark";
pub const ROUTE_FOUND: &str = "Route found";
pub const NO_ROUTE: &str = "No route";
pub const BAD_REQUEST: &str = "Bad request";
pub const WORLD_MAP_COAST: &str = "World-map coast: keep well off";
pub const AREA_CUT: &str = "Forecast cut at pole or 180°";
pub const NO_CURRENT: &str = "No currents";
pub const NO_WAVES: &str = "No wave data";
pub const NO_WAVES_DIR: &str = "No wave data: direction missing";
pub const NO_WAVES_TIME: &str = "No wave data at departure";
pub const WARN_NO_WIND: &str = "No wind forecast here: download or open one";
pub const WARN_CHOICE_GONE: &str = "Forecast gone: choose again";
pub const WARN_180: &str = "Crossing 180° not supported";
pub const WARN_BAD_POS: &str = "Start or end invalid";
pub const NO_SAFETY_DEPTH: &str = "No safety depth";
pub const CHARTS_BUSY: &str = "Charts busy";
pub const ARRIVAL_ESTIMATED: &str = "Arrival estimated";
pub const REASON_NO_PERMISSION: &str = "no permission";
pub const REASON_RATE: &str = "rate limited";
pub const REASON_TOO_LARGE: &str = "too large";
pub const REASON_BUSY: &str = "busy";
pub const REASON_OFFLINE: &str = "no internet";
pub const REASON_TIMED_OUT: &str = "took too long";
pub const REASON_NO_ROOM: &str = "no room";
pub const REASON_NOT_FOUND: &str = "no such file";
pub const GRIDS_DIFFER: &str = "grids differ";
pub const GRIDS_NONE: &str = "no grids";
pub const GRIDS_TIMES: &str = "times and grids differ";
pub const GRID_INVALID: &str = "grid invalid";

// ---- the state line
pub const STATE_NONE: &str = "No route yet";
pub const STATE_FRESH: &str = "Route ready";
pub const STATE_STALE: &str = "Forecast updated: compute again";

// ---- offers
pub const PANEL_TITLE: &str = "Routing";
pub const CMD_COMPUTE: &str = "Compute a route";
pub const ROUTE_HERE: &str = "Route here";
pub const CMD_STATUS: &str = "Routing status";
pub const LAYER_ISOCHRONES: &str = "Isochrones";
pub const LAYER_ROUTE: &str = "Route";
pub const LAYER_LIMITS: &str = "Marks and gates";

// ---- with numbers
pub fn arrive(t: &str) -> String {
    format!("Arrive {t}")
}
pub fn forecast_ends(t: &str) -> String {
    format!("Forecast ends {t}")
}
pub fn forecast_ends_short(t: &str, short_nm: i64) -> String {
    format!("Forecast ends {t}, {short_nm} nm short")
}
pub fn forecast_starts(t: &str) -> String {
    format!("Forecast starts {t}")
}
pub fn step_limit(n: u32) -> String {
    format!("Step limit: {n} steps")
}
pub fn hazard_near(kind: &str, pos: &str) -> String {
    format!("{kind} near {pos}")
}
pub fn land_or_shallows_near(pos: &str) -> String {
    format!("Land or shallows near {pos}")
}
pub fn charts_unchecked(why: &str) -> String {
    format!("Charts unchecked: {why}")
}
pub fn charts_why(why: &str) -> String {
    format!("Charts: {why}")
}
pub fn charts_busy_for(s: u64) -> String {
    format!("busy for {s} s")
}
pub fn charts_answered(got: usize, asked: usize) -> String {
    format!("answered {got} of {asked} legs")
}
pub fn refused(t: &str) -> String {
    format!("refused: {t}")
}
pub fn unavailable(t: &str) -> String {
    format!("unavailable: {t}")
}
pub fn failed(t: &str) -> String {
    format!("failed: {t}")
}
pub fn forecast_not_read(t: &str) -> String {
    format!("Forecast not read: {t}")
}
pub fn forecast_unusable(t: &str) -> String {
    format!("Forecast unusable: {t}")
}
pub fn grid_values(have: usize, want: usize) -> String {
    format!("grid has {have} values, not {want}")
}
pub fn polar_unreadable(name: &str, e: &str) -> String {
    format!("Polar {name} unreadable: {e}")
}
pub fn polar_unusable(name: &str) -> String {
    format!("Polar {name} unusable")
}
pub fn bad_request(e: &str) -> String {
    format!("Bad request: {e}")
}
pub fn cannot_run(t: &str) -> String {
    format!("Cannot run: {t}")
}
pub fn merge_truncated(step: u32) -> String {
    format!("Front slightly off at step {step}")
}
pub fn shortest_step_raised(set_s: f64, used_s: f64) -> String {
    format!("Shortest step raised: {set_s:.0} to {used_s:.0} s")
}
pub fn thinned(step: u32, after: usize) -> String {
    format!("Step {step} thinned to {after} points")
}
pub fn depth_not_checked(legs: u32) -> String {
    format!("Depth unchecked on {legs} legs")
}
pub fn dropped(n: usize, step: u32) -> String {
    format!("{n} headings dropped at step {step}")
}
pub fn fuel_short(needed_l: f64, usable_l: f64) -> String {
    format!("Fuel short: need {needed_l:.0} L, have {usable_l:.0} L")
}
pub fn setting_invalid(what: &str) -> String {
    format!("{what} setting invalid")
}
pub fn fuel_estimated(leg: u32) -> String {
    format!("Fuel estimated on leg {leg}")
}
pub fn limit_broken(leg: u32) -> String {
    format!("Limit broken on leg {leg}")
}
pub fn chart_check_wrong(step: u32) -> String {
    format!("Chart check failed at step {step}: legs refused")
}
pub fn left_late(name: &str) -> String {
    format!("{name}: late, left on arrival")
}
pub fn night_arrival(name: &str, t: &str) -> String {
    format!("Arrive {name} after dark ({t})")
}
pub fn night_departure(name: &str, t: &str) -> String {
    format!("Leave {name} in the dark ({t})")
}
pub fn legs_past(first: usize, last: usize, t: &str) -> String {
    format!("Legs {first}–{last} past forecast ({t})")
}
pub fn draft_note(leave: &str, arrive: &str) -> String {
    format!("Leave {leave} · arrive {arrive}")
}
/// A route the forecast cut short: it does not arrive, and how far short.
pub fn draft_note_short(leave: &str, short_nm: Option<i64>) -> String {
    match short_nm {
        Some(n) => format!("Leave {leave} · {n} nm short"),
        None => format!("Leave {leave} · stops short"),
    }
}
/// Was the way checked (design §5). Sentences, not phrases: these are
/// read before trusting a route.
pub const WAY_CLEAR: &str = "Clear of land and shallow water. On the charts on this device. \
     Not for primary navigation.";
pub const WAY_NOT_CHECKED: &str = "Not checked for land or depth. No detailed chart covers this \
     route. Check every leg yourself. Not for primary navigation.";
pub fn way_line(way: &Way) -> String {
    match way {
        Way::Clear => WAY_CLEAR.to_string(),
        Way::NotChecked => WAY_NOT_CHECKED.to_string(),
        Way::DepthUnknown { nm } => {
            // rounded up, and never 0; a hair over a whole mile is that mile
            let nm = (nm - 1e-6).ceil().max(1.0);
            format!(
                "Depth not known for {nm:.0} nm. The dashed part. No detailed chart there, so \
                 check it yourself. Not for primary navigation."
            )
        }
    }
}
pub fn last_run(age: &str) -> String {
    format!("Last run, {age} ago")
}
pub fn left_in_s(n: i64) -> String {
    format!("{n} s left")
}
pub fn left_in_min(n: i64) -> String {
    format!("{n} min left")
}
pub fn to_go(nm: &str) -> String {
    format!("{nm} nm to go")
}
pub fn of_nm(done: i64, total: i64) -> String {
    format!("{done} of {total} nm")
}
pub fn stop_name(name: &str, stay: &str) -> String {
    format!("{name}, stop {stay}")
}
pub fn default_stop(n: usize) -> String {
    format!("Stop {n}")
}
pub fn default_via(n: usize) -> String {
    format!("Point {n}")
}
pub fn hours_min(h: i64, m: i64) -> String {
    format!("{h} h {m} min")
}
pub fn age_min(m: i64) -> String {
    format!("{m} min")
}
pub fn age_h(h: i64) -> String {
    format!("{h} h")
}
pub fn age_d(d: i64) -> String {
    format!("{d} d")
}
/// "ICON 06Z": the model and the hour of the run.
pub fn forecast_name(model: &str, hour: i64) -> String {
    format!("{model} {hour:02}Z")
}
/// "ICON Wed 06Z": when two runs would have the same name.
pub fn forecast_name_day(model: &str, day: &str, hour: i64) -> String {
    format!("{model} {day} {hour:02}Z")
}
pub fn wind_row(kn: f64, from: &str) -> String {
    format!("{kn:.0} kn {from}")
}

/// Words, not counting the "·" separators and "›".
pub fn word_count(s: &str) -> usize {
    s.split_whitespace()
        .filter(|w| !matches!(*w, "·" | "›"))
        .count()
}

/// One sample of every text: `(name, text)`. A test counts the words and
/// writes the list to a file.
pub fn catalogue() -> Vec<(&'static str, String)> {
    let c = |name, s: &str| (name, s.to_string());
    vec![
        c("FROM", FROM),
        c("THE_BOAT", THE_BOAT),
        c("THEN", THEN),
        c("TO", TO),
        c("ADD_STOP", ADD_STOP),
        c("REMOVE", REMOVE),
        c("LEAVE", LEAVE),
        c("BOAT", BOAT),
        c("BOAT_SAIL_30", BOAT_SAIL_30),
        c("BOAT_SAIL_35", BOAT_SAIL_35),
        c("BOAT_SAIL_40", BOAT_SAIL_40),
        c("BOAT_CAT_40", BOAT_CAT_40),
        c("BOAT_MOTOR", BOAT_MOTOR),
        c("SAME_SPEED", SAME_SPEED),
        c("FROM_FILE", FROM_FILE),
        c("SPEED", SPEED),
        c("TYPICAL_SPEEDS", TYPICAL_SPEEDS),
        ("motor_boat", motor_boat(6.5)),
        c("LIMITS_UNREADABLE", LIMITS_UNREADABLE),
        c("COL_TIME", COL_TIME),
        c("OPEN_POLAR", OPEN_POLAR),
        c("YOUR_BOAT", YOUR_BOAT),
        c("WIND", WIND),
        c("FIND_ROUTE", FIND_ROUTE),
        c("FIND_AND_COMPARE", FIND_AND_COMPARE),
        c("WHEN_TO_LEAVE", WHEN_TO_LEAVE),
        c("NOW", NOW),
        c("PICK_A_TIME", PICK_A_TIME),
        c("DAY", DAY),
        c("ANY_DATE", ANY_DATE),
        c("DONE", DONE),
        c("WIND_UNTIL", WIND_UNTIL),
        c("LEAVE_BEFORE_WIND_ENDS", LEAVE_BEFORE_WIND_ENDS),
        ("in_time", in_time(200)),
        c("AFTER_WIND", AFTER_WIND),
        c("LIMITS", LIMITS),
        c("CHART_DEPTH", CHART_DEPTH),
        c("KEEP_OFF_LAND", KEEP_OFF_LAND),
        c("LEAST_DEPTH", LEAST_DEPTH),
        c("DEPTH_ZERO", DEPTH_ZERO),
        c("NEVER_SHALLOWER", NEVER_SHALLOWER),
        c("AVOID_UNKNOWN", AVOID_UNKNOWN),
        c("USE_CURRENTS", USE_CURRENTS),
        c("USE_WAVES", USE_WAVES),
        ("off_land", off_land(0.1)),
        ("at_least_deep", at_least_deep(8.0)),
        ("back", back(YOUR_BOAT)),
        ("back_to_routes", back_to_routes(3)),
        ("new_trip", new_trip(3)),
        c("KIND_VIA", KIND_VIA),
        c("KIND_STOP", KIND_STOP),
        c("KIND_PORT", KIND_PORT),
        c("KIND_STARBOARD", KIND_STARBOARD),
        c("KIND_GATE", KIND_GATE),
        c("START", START),
        c("END", END),
        c("FORECAST_END", FORECAST_END),
        ("stop_stay", stop_stay(12.0)),
        c("STAY", STAY),
        c("KEEP_OFF_BY", KEEP_OFF_BY),
        c("SECOND_PLACE", SECOND_PLACE),
        c("MOVE_IT", MOVE_IT),
        c("WHY_NO_END", WHY_NO_END),
        c("WHY_ON_LAND", WHY_ON_LAND),
        ("stop_on_land", stop_on_land("Stop 1")),
        c("WHY_STOP_UNSET", WHY_STOP_UNSET),
        c("WHY_NO_START", WHY_NO_START),
        c("GPS_OLD", GPS_OLD),
        c("WHY_WIND_GONE", WHY_WIND_GONE),
        c("TIME_PASSED", TIME_PASSED),
        c("ROUTES_FULL", ROUTES_FULL),
        c("ON_LAND_PICK", ON_LAND_PICK),
        c("ON_LAND_MOVE", ON_LAND_MOVE),
        c("NO_WIND_HERE", NO_WIND_HERE),
        c("SET_BY_HAND", SET_BY_HAND),
        c("WIND_BY_HAND", WIND_BY_HAND),
        c("ENDS", ENDS),
        c("SAME_WIND", SAME_WIND),
        c("MOTOR_WITHOUT", MOTOR_WITHOUT),
        c("SAVED_FORECASTS", SAVED_FORECASTS),
        c("NO_WIND_USED", NO_WIND_USED),
        c("NEEDS_WIND", NEEDS_WIND),
        c("UNKNOWN_BOAT", UNKNOWN_BOAT),
        c("NO_WIND_THEN", NO_WIND_THEN),
        c("BUSY", BUSY),
        c("CANNOT_START", CANNOT_START),
        c("PICK_POLAR", PICK_POLAR),
        c("POLAR_BAD", POLAR_BAD),
        c("POLAR_NOT_KEPT", POLAR_NOT_KEPT),
        c("ROUTING", ROUTING),
        c("LOADING_WEATHER", LOADING_WEATHER),
        c("CHECKING_CHARTS", CHECKING_CHARTS),
        c("BUILDING", BUILDING),
        c("SAVE_AS_ROUTE", SAVE_AS_ROUTE),
        c("IN_DRAFTS", IN_DRAFTS),
        c("CHANGE", CHANGE),
        c("CLEAR", CLEAR),
        c("COMPUTE_AGAIN", COMPUTE_AGAIN),
        c("RUN_AGAIN", RUN_AGAIN),
        c("LEGS", LEGS),
        c("TIME", TIME),
        c("DISTANCE", DISTANCE),
        c("AVERAGE", AVERAGE),
        c("REACHED", REACHED),
        c("COL_WIND", COL_WIND),
        c("COL_TWA", COL_TWA),
        c("COL_SPEED", COL_SPEED),
        c("COL_DEPTH", COL_DEPTH),
        c("DEPTH_OK", DEPTH_OK),
        c("DEPTH_UNKNOWN", DEPTH_UNKNOWN),
        c("CANCELLED", CANCELLED),
        c("BACKGROUND_STOP", BACKGROUND_STOP),
        c("NO_WAY", NO_WAY),
        c("TOO_BIG", TOO_BIG),
        c("GATE_FAILED", GATE_FAILED),
        c("ROUTE_FOUND", ROUTE_FOUND),
        c("NO_ROUTE", NO_ROUTE),
        c("BAD_REQUEST", BAD_REQUEST),
        c("WORLD_MAP_COAST", WORLD_MAP_COAST),
        c("AREA_CUT", AREA_CUT),
        c("NO_CURRENT", NO_CURRENT),
        c("NO_WAVES", NO_WAVES),
        c("NO_WAVES_DIR", NO_WAVES_DIR),
        c("NO_WAVES_TIME", NO_WAVES_TIME),
        c("WARN_NO_WIND", WARN_NO_WIND),
        c("WARN_CHOICE_GONE", WARN_CHOICE_GONE),
        c("WARN_180", WARN_180),
        c("WARN_BAD_POS", WARN_BAD_POS),
        c("NO_SAFETY_DEPTH", NO_SAFETY_DEPTH),
        c("CHARTS_BUSY", CHARTS_BUSY),
        c("ARRIVAL_ESTIMATED", ARRIVAL_ESTIMATED),
        c("REASON_NO_PERMISSION", REASON_NO_PERMISSION),
        c("REASON_RATE", REASON_RATE),
        c("REASON_TOO_LARGE", REASON_TOO_LARGE),
        c("REASON_BUSY", REASON_BUSY),
        c("REASON_OFFLINE", REASON_OFFLINE),
        c("REASON_TIMED_OUT", REASON_TIMED_OUT),
        c("REASON_NO_ROOM", REASON_NO_ROOM),
        c("REASON_NOT_FOUND", REASON_NOT_FOUND),
        c("GRIDS_DIFFER", GRIDS_DIFFER),
        c("GRIDS_NONE", GRIDS_NONE),
        c("GRIDS_TIMES", GRIDS_TIMES),
        c("GRID_INVALID", GRID_INVALID),
        c("STATE_NONE", STATE_NONE),
        c("STATE_FRESH", STATE_FRESH),
        c("STATE_STALE", STATE_STALE),
        c("PANEL_TITLE", PANEL_TITLE),
        c("CMD_COMPUTE", CMD_COMPUTE),
        c("CMD_STATUS", CMD_STATUS),
        c("ROUTE_HERE", ROUTE_HERE),
        c("LAYER_ISOCHRONES", LAYER_ISOCHRONES),
        c("LAYER_ROUTE", LAYER_ROUTE),
        c("LAYER_LIMITS", LAYER_LIMITS),
        ("arrive", arrive("Wed 13:28 UTC")),
        ("forecast_ends", forecast_ends("Wed 12:00 UTC")),
        (
            "forecast_ends_short",
            forecast_ends_short("Wed 12:00 UTC", 7),
        ),
        ("forecast_starts", forecast_starts("Wed 06:00 UTC")),
        ("step_limit", step_limit(2000)),
        ("hazard_near", hazard_near("Land", "50.12°N 4.30°W")),
        (
            "land_or_shallows_near",
            land_or_shallows_near("50.12°N 4.30°W"),
        ),
        ("charts_unchecked", charts_unchecked("busy for 300 s")),
        ("charts_why", charts_why("refused: bad area")),
        ("charts_busy_for", charts_busy_for(300)),
        ("charts_answered", charts_answered(3, 5)),
        ("refused", refused("bad input")),
        ("unavailable", unavailable("offline")),
        ("failed", failed("oops")),
        ("forecast_not_read", forecast_not_read("busy")),
        ("forecast_unusable", forecast_unusable(GRIDS_DIFFER)),
        ("grid_values", grid_values(10, 12)),
        (
            "polar_unreadable",
            polar_unreadable("cruiser.pol", "not found"),
        ),
        ("polar_unusable", polar_unusable("cruiser.pol")),
        ("bad_request", bad_request("missing field")),
        ("cannot_run", cannot_run("too many waypoints")),
        ("merge_truncated", merge_truncated(12)),
        ("shortest_step_raised", shortest_step_raised(60.0, 120.0)),
        ("thinned", thinned(12, 500)),
        ("depth_not_checked", depth_not_checked(3)),
        ("dropped", dropped(4, 12)),
        ("fuel_short", fuel_short(410.0, 380.0)),
        ("setting_invalid", setting_invalid("Fuel burn")),
        ("fuel_estimated", fuel_estimated(2)),
        ("limit_broken", limit_broken(2)),
        ("chart_check_wrong", chart_check_wrong(12)),
        ("left_late", left_late("Cowes")),
        ("night_arrival", night_arrival("Cowes", "Wed 23:40 UTC")),
        ("night_departure", night_departure("Cowes", "Wed 04:00 UTC")),
        ("legs_past", legs_past(3, 4, "Fri 06:00 UTC")),
        ("last_run", last_run("3 h")),
        ("draft_note", draft_note("Wed 06:00 UTC", "Wed 13:28 UTC")),
        (
            "draft_note_short",
            draft_note_short("Wed 06:00 UTC", Some(42)),
        ),
        c("WAY_CLEAR", WAY_CLEAR),
        c("WAY_NOT_CHECKED", WAY_NOT_CHECKED),
        (
            "way_depth_unknown",
            way_line(&Way::DepthUnknown { nm: 4.2 }),
        ),
        ("age_min", age_min(5)),
        ("age_h", age_h(3)),
        ("age_d", age_d(2)),
        ("left_in_s", left_in_s(40)),
        ("left_in_min", left_in_min(2)),
        ("to_go", to_go("182")),
        ("of_nm", of_nm(31, 38)),
        ("stop_name", stop_name("Cowes", "12 h")),
        ("default_stop", default_stop(1)),
        ("default_via", default_via(2)),
        ("hours_min", hours_min(7, 28)),
        ("forecast_name", forecast_name("GFS 0.25°", 6)),
        ("finding_route", finding_route(2, 4)),
        ("routes_found", routes_found(4)),
        (
            "forecast_name_day",
            forecast_name_day("GFS 0.25°", "Wed", 6),
        ),
        ("wind_row", wind_row(14.0, "SW")),
    ]
}
