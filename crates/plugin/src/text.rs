// SPDX-License-Identifier: GPL-3.0-or-later
//! Every word the person reads, in one place (the user's rule: as short as
//! possible; phrases, not sentences; never repeat what the layout shows).
//!
//! A text is a `const` or a small function. [`catalogue`] lists one sample
//! of each, so a test can count the words and a file of them can be made.
//! Pages give times as typed cells, which the app writes in the person's
//! zone. Words hold no time of day: the plugin does not know that zone.

use crate::way::Way;

// ---- the plan
pub const FROM: &str = "From";
pub const THE_BOAT: &str = "The boat";
pub const THEN: &str = "Then";
pub const TO: &str = "To";
pub const ADD_STOP: &str = "Add stop";
pub const REMOVE: &str = "Remove";
pub const LEAVE: &str = "Leave";
pub const BOAT: &str = "Boat";
pub const BOAT_SAIL_30: &str = "Sailing boat 30 ft";
pub const BOAT_SAIL_35: &str = "Sailing boat 35 ft";
pub const BOAT_SAIL_40: &str = "Sailing boat 40 ft";
pub const BOAT_CAT_40: &str = "Catamaran 40 ft";
pub const BOAT_MOTOR: &str = "Motor boat";
pub const SAME_SPEED: &str = "One steady speed";
pub const FROM_FILE: &str = "From your file";
pub const SPEED: &str = "Speed";
pub const TYPICAL_SPEEDS: &str =
    "These are typical speeds. For your own boat, open its polar file.";
pub fn motor_boat(kn: f64) -> String {
    format!("Motor boat {kn} kn")
}
pub const OPEN_POLAR: &str = "Open polar file";
pub const YOUR_BOAT: &str = "Your boat";
pub const WIND: &str = "Wind";
pub const FIND_ROUTE: &str = "Find route";
pub const FIND_AND_COMPARE: &str = "Find and compare";
pub const WHEN_TO_LEAVE: &str = "When to leave";
pub const NOW: &str = "Now";
pub const DONE: &str = "Done";
pub const WIND_UNTIL: &str = "Wind forecast until";
pub const LEAVE_BEFORE_WIND_ENDS: &str = "Leave sooner, or pick a longer forecast";
/// "In 3 h 20 min"; from two days on, in whole days, the nearest.
pub fn in_time(min: i64) -> String {
    match (min / 60, min % 60) {
        (0, 0) => NOW.to_string(),
        (0, m) => format!("In {m} min"),
        (48.., _) => format!("In {} days", min.saturating_add(720) / 1440),
        (h, 0) => format!("In {h} h"),
        (h, m) => format!("In {h} h {m} min"),
    }
}
/// The same mid-line, after the time itself.
pub fn in_time_mid(min: i64) -> String {
    in_time(min).replacen("In ", "in ", 1)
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
pub const CHART_DEPTH: &str = "your chart's safety depth";
pub fn off_land(nm: f64) -> String {
    format!("{nm:.1} nm off land")
}
pub fn at_least_deep(m: f64) -> String {
    format!("at least {m} m deep")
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
pub const LIMITS_UNREADABLE: &str = "Limits could not be read. Using the defaults.";
pub const MOST_WIND: &str = "Most wind";
pub const HIGHEST_WAVES: &str = "Highest waves";
pub const TACK_TIME: &str = "Time for a tack";
pub const GYBE_TIME: &str = "Time for a gybe";
/// The farthest off the wind a sailing boat is steered.
pub const DOWNWIND_LIMIT: &str = "Downwind limit";
/// A sailing boat's motor for light wind, on the boat page.
pub const USE_MOTOR: &str = "Use motor";
pub const MOTOR_BELOW: &str = "Motor when slower than";
pub const MOTOR_SPEED: &str = "Speed under motor";
/// A sailing boat's waits at anchor, on the boat page.
pub const USE_ANCHOR: &str = "Use anchor";
pub const ANCHOR_DEPTH: &str = "Deepest to anchor";

// over the boat's limits (routing method design §6)
/// On the chart button.
pub const OVER_SHORT: &str = "Over your limits";
/// Before where and when a limit is first passed.
pub const OVER_FROM: &str = "Over from";
pub const WAVES_NOT_CHECKED: &str = "Wave limit not checked";
/// The line an over-limit route opens with. The most wind and the highest
/// waves are given where they are over; rounded up, never down.
pub fn over_line(min: i64, wind_kn: Option<f64>, waves_m: Option<f64>) -> String {
    let time = duration(min);
    let up = |v: f64, per_one: f64| (v * per_one - 1e-6).ceil() / per_one;
    let kn = wind_kn.map(|v| format!("{} kn", up(v, 1.0)));
    let m = waves_m.map(|v| format!("{} m", up(v, 10.0)));
    let most = match (kn, m) {
        (Some(kn), Some(m)) => format!("up to {kn} and {m}"),
        (Some(kn), None) => format!("up to {kn}"),
        (None, Some(m)) => format!("waves up to {m}"),
        (None, None) => return format!("{OVER_SHORT} for {time}"),
    };
    format!("{OVER_SHORT} for {time}, {most}")
}
/// The job's line for several routes, some over the limits.
pub fn routes_found_over(found: usize, over: usize) -> String {
    let found = routes_found(found);
    format!("{found}, {over} over your limits")
}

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
pub const WHY_STOP_UNSET: &str = "Pick the second place";
pub const WHY_NO_START: &str = "No boat position";
pub const GPS_OLD: &str = "No GPS fix";
pub const WHY_WIND_GONE: &str = "Forecast gone";
pub const TIME_PASSED: &str = "That time has passed";
pub const ROUTES_FULL: &str = "6 routes is the most. Remove one first";
pub const ON_LAND_PICK: &str = "On land. Pick a place on the water";
pub const ON_LAND_MOVE: &str = "On land. Move it";
pub const TOO_SHALLOW_PICK: &str = "Too shallow. Pick deeper water";
pub const TOO_SHALLOW_MOVE: &str = "Too shallow. Move it";
pub fn too_close(off_nm: f64) -> String {
    format!("Closer than {off_nm:.1} nm to land or shallow water")
}
// a bad place, named on the chart
pub fn mark_on_land(name: &str) -> String {
    format!("{name}: on land")
}
pub fn mark_too_shallow(name: &str) -> String {
    format!("{name}: too shallow")
}
pub fn mark_too_close(name: &str) -> String {
    format!("{name}: too close to land")
}
// a missing forecast (marks and forecast design §3)
pub const NO_FORECAST: &str = "No wind forecast for this trip";
pub fn forecast_ends(model: &str) -> String {
    format!("{model} ends")
}
pub const BEFORE_LEAVE: &str = "before you leave";
pub const BEFORE_ARRIVE: &str = "before you arrive";
pub fn covers_part(model: &str) -> String {
    format!("{model} covers only part of this trip")
}
pub const ENDS_FIRST: &str = "Ends";
pub fn mobile_data(size: &str) -> String {
    format!("{size} mobile data")
}
pub const DOWNLOAD: &str = "Download";
pub const ADD_WEATHER: &str = "Open a GRIB file, or add a weather plugin to download one.";
pub const WEATHER_BUSY: &str = "The weather plugin is busy. Try again soon.";
pub const TRY_AGAIN: &str = "Try again";
pub const CANCEL: &str = "Cancel";
pub fn downloading(what: &str) -> String {
    format!("Downloading {what}")
}
pub const FORECAST_PAGE: &str = "Forecast";
pub fn from_plugin(name: &str) -> String {
    format!("From the {name} plugin")
}
pub const GET_FORECAST: &str = "Get forecast";
pub const WIND_BY_HAND: &str = "Set by hand";
/// A wind set by hand, told apart from another in words.
pub fn hand_wind(kn: f64, from_deg: f64) -> String {
    format!("{kn:.0} kn from {:03.0}°", from_deg.round() % 360.0)
}
pub const ENDS: &str = "ends";
pub const SAME_WIND: &str = "The same wind all the way";
pub const MOTOR_WITHOUT: &str = "Not needed for a motor boat";
pub const SAVED_FORECASTS: &str = "All forecasts on this device, shown on the chart or not.";
pub const NO_WIND_USED: &str = "No wind";
pub const NEEDS_WIND: &str = "Needs wind";
pub const UNKNOWN_BOAT: &str = "Pick your boat";
pub fn routes_found(n: usize) -> String {
    if n == 1 {
        ROUTE_FOUND.to_string()
    } else {
        format!("{n} routes found")
    }
}
pub fn finding_route(i: usize, of: usize) -> String {
    format!("Finding route {i} of {of}")
}
pub const NO_WIND_THEN: &str = "No wind at that time";
pub const BUSY: &str = "Already finding a route";
pub const CANNOT_START: &str = "Cannot start";

// polar files
pub const PICK_POLAR: &str = "Boat polar";
pub const POLAR_BAD: &str = "Not a polar file";
pub const POLAR_NOT_KEPT: &str = "Boat not saved";

// ---- opened GRIB files (GRIB files design §2)
/// After a text of why, or after [`file_ended`] and its time.
pub const NOT_OPENED: &str = "Not opened.";
pub fn file_damaged(name: &str) -> String {
    format!("{name} is damaged, or not a GRIB file. {NOT_OPENED}")
}
/// Before the time cell of the file's end; [`NOT_OPENED`] comes after it.
pub fn file_ended(name: &str) -> String {
    format!("{name} ended")
}
pub fn file_too_big(name: &str) -> String {
    let mb = crate::opened::MAX_FILE_BYTES >> 20;
    format!("{name} is too big. {mb} MB is the most.")
}
pub fn file_too_much(name: &str) -> String {
    format!("{name} holds too much. Try a smaller area or fewer days. {NOT_OPENED}")
}
pub fn file_not_read(name: &str) -> String {
    format!("{name} could not be read. {NOT_OPENED}")
}
/// Before the time cell of the file's end; [`BEFORE_YOU_ARRIVE`] comes after.
pub fn file_ends(name: &str) -> String {
    format!("{name} ends")
}
pub const BEFORE_YOU_ARRIVE: &str = ", before you arrive";
/// After the time cell of [`file_ended`].
pub const THEN_NOT_OPENED: &str = ". Not opened.";
/// Kept, but the permission to publish is not given.
pub fn file_not_allowed(name: &str) -> String {
    format!("{name} is kept. Allow Routing to draw your files to use it.")
}
/// Kept, but the field store would not take it.
pub fn file_not_usable(name: &str) -> String {
    format!("{name} is kept, but cannot be used.")
}
pub const OPEN_FILE: &str = "Open file";
pub const PICK_GRIB: &str = "Open GRIB file";
pub const NO_FILE_WINDOW: &str = "Cannot show the file window";
pub fn opening_file(name: &str) -> String {
    format!("Opening {name}")
}
pub const READING_FILE: &str = "Reading the forecast";
pub const DRAWING_FILE: &str = "Adding it to the chart";
/// Why Open file is off.
pub const OPEN_OFF_ROUTE: &str = "A route is being found";
/// Why Find route waits.
pub const ROUTE_OFF_OPEN: &str = "A file is being opened";
pub fn file_not_saved(name: &str) -> String {
    format!("{name} could not be saved. {NOT_OPENED}")
}
/// A file opened before, whose copy was found damaged.
pub fn file_copy_damaged(name: &str) -> String {
    format!("The kept copy of {name} is damaged. Open the file again.")
}
pub fn file_nothing_useful(name: &str) -> String {
    format!("{name} has no wind at 10 m, waves or currents. {NOT_OPENED}")
}
pub fn file_no_room(name: &str) -> String {
    format!("No room for {name}. Remove a file first.")
}
pub fn file_device_full(name: &str) -> String {
    format!("No room on this device for {name}. {NOT_OPENED}")
}
pub fn file_parts_unread(bad: usize, total: usize, name: &str) -> String {
    format!("{bad} of {total} parts of {name} can't be read.")
}
fn with_what(with_wind: bool) -> &'static str {
    if with_wind {
        "Used with the wind you picked."
    } else {
        "Open one with wind too."
    }
}
fn file_only(name: &str, what: &str, with_wind: bool) -> String {
    format!("{name} has only {what}. {}", with_what(with_wind))
}
pub fn file_waves_currents(name: &str, with_wind: bool) -> String {
    let then = with_what(with_wind);
    format!("{name} has waves and currents, but no wind. {then}")
}
pub fn file_only_waves(name: &str, with_wind: bool) -> String {
    file_only(name, "waves", with_wind)
}
pub fn file_only_currents(name: &str, with_wind: bool) -> String {
    file_only(name, "currents", with_wind)
}
pub fn file_not_at_start(name: &str) -> String {
    format!("{name} does not cover your start")
}
pub const YOUR_FILES: &str = "Your files";
pub const NO_FILES: &str = "No files opened";
pub fn files_opened(n: usize) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} file{s} opened here")
}
/// What is in a file.
pub fn file_holds(wind: bool, waves: bool, currents: bool) -> &'static str {
    match (wind, waves, currents) {
        (true, true, true) => "Wind, waves and currents",
        (true, true, false) => "Wind and waves",
        (true, false, true) => "Wind and currents",
        (false, true, true) => "Waves and currents",
        (false, true, false) => "Waves",
        (false, false, true) => "Currents",
        _ => WIND,
    }
}
pub const NOT_AT_YOUR_START: &str = "Does not cover your start";
pub const NOT_IN_USE_NO_ROOM: &str = "Not in use: no room. Remove another file.";
pub const NOT_IN_USE: &str = "Not in use";
pub const REMOVE_KEEPS_YOURS: &str = "Remove takes it out of Routing. Your own file stays.";
pub const ENDS_BEFORE_YOU_ARRIVE: &str = "Before you arrive";
pub const ONLY_PART: &str = "Only part of this trip";

// ---- run
pub const LOADING_WEATHER: &str = "Loading weather…";
pub const CHECKING_CHARTS: &str = "Checking charts…";

// ---- result
pub const SAVE_AS_ROUTE: &str = "Save as route";
pub const SAVE: &str = "Save";
pub const SAVE_PART: &str = "Save this part";
pub const IN_DRAFTS: &str = "Waiting for your yes";
pub const SAVED: &str = "Saved";
pub fn save_letter(l: char) -> String {
    format!("Save {l}")
}
pub const DETAILS: &str = "Details";
pub const CHANGE: &str = "Change";
pub const CLEAR: &str = "Clear";
pub const CLEAR_ALL: &str = "Clear all";
pub const UNDO: &str = "Undo";
/// On the plan, after Clear.
pub fn cleared(n: usize) -> String {
    if n > 1 {
        format!("{n} routes cleared")
    } else {
        "Route cleared".to_string()
    }
}
pub const REMOVE_THIS: &str = "Remove this route";
pub fn remove_letter(l: char) -> String {
    format!("Remove {l}")
}
pub fn route_letter(l: char) -> String {
    format!("Route {l}")
}
pub const FIND_AGAIN: &str = "Find again";
pub const FIND_ALL_AGAIN: &str = "Find them all again";
/// Over an arrival, which is rounded up to 5 minutes.
pub const ARRIVE_ABOUT: &str = "Arrive about";
/// The chart button's, with one route.
pub const ARRIVES_ABOUT: &str = "Arrives about";
pub const FORECAST_ENDS: &str = "Forecast ends";
pub const TIME: &str = "Time";
pub const DISTANCE: &str = "Distance";
/// The list's headings.
pub const HEADS: &str = "Leave|Arrive|Time|Top wind";
/// The same, before each figure where the columns do not fit.
pub const WORDS: &str = "Leave|Arrive about||top wind";
/// In a column that has nothing to say.
pub const NONE_HERE: &str = "–";
/// "7 h 5 min"; past two days the minutes say nothing.
pub fn duration(min: i64) -> String {
    match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, m) if m == 0 || h >= 48 => format!("{h} h"),
        (h, m) => hours_min(h, m),
    }
}
/// The chart button.
pub fn routes_arrive(n: usize, picked: char) -> String {
    format!("{n} routes, {picked} arrives about")
}
pub const ROUTE_PART_WAY: &str = "Route stops short";
pub fn routes_part_way(n: usize, picked: char) -> String {
    format!("{n} routes, {picked} stops short")
}
pub const NOT_PRIMARY: &str = "Not for primary navigation";
/// Over the list: what every route of it has, then the notice.
pub fn all_share(what: &[String]) -> String {
    if what.is_empty() {
        NOT_PRIMARY.to_string()
    } else {
        format!("All: {}. {NOT_PRIMARY}", what.join(", "))
    }
}
/// "4.6 nm", as the app writes it.
pub fn how_far(nm: f64) -> String {
    format!("{nm:.1} nm")
}
pub fn routes_count(n: usize) -> String {
    format!("{n} routes")
}
pub const OTHER_LIMITS: &str = "Other limits";
pub const QUICKEST: &str = "Quickest";
pub const ARRIVES_FIRST: &str = "Arrives first";
pub const LEAST_WIND: &str = "Least wind";
pub const WAY_CLEAR_SHORT: &str = "way clear";
pub const WAY_NOT_CHECKED_SHORT: &str = "Way not checked";
pub fn depth_unknown_short(nm: f64) -> String {
    format!("Depth not known for {} nm", whole_nm(nm))
}
/// A route of the list that stops short, and why: the only cause there is
/// today is that the wind forecast ends (status `forecast-ended`).
pub fn stops_short_of(nm: f64) -> String {
    format!("Stops {} nm short, wind forecast ends", whole_nm(nm))
}
pub const DARK_BOTH: &str = "Leaves and arrives in the dark";
/// Mid-line, of one stop.
pub const DARK_AT_STOP: &str = "arrives in the dark";
pub fn wind_named(name: &str) -> String {
    format!("Wind {name}")
}
pub fn stops_short(nm: f64, to: &str) -> String {
    format!("Stops {} nm short of {to}", whole_nm(nm))
}
pub const THAT_PLACE: &str = "that place";
pub const WIND_ENDS_FIRST: &str =
    "The wind forecast ends first. Get a longer one, or leave earlier.";
pub const USES_HAND_WIND: &str = "Wind set by hand";
pub const WIND_NOT_LOOKED: &str = "Wind not checked";
pub const ARRIVES_DARK: &str = "Arrives in the dark";
pub const LEAVES_DARK: &str = "Leaves in the dark";
pub const PAST_FORECAST: &str = "Forecast ends before some legs";
pub const NEWER_WIND: &str = "Newer wind forecast available";
pub const USED_OLDER: &str = "This route used the older one";
pub const ALL_USED_OLDER: &str = "These routes used the older one";
pub const WIND_GONE_ON_CHART: &str = "Forecast gone: no wind on the chart";
pub const COMPARE_TIMES: &str = "Compare leaving times";
pub const LEAVING_TIMES: &str = "Leaving times";
pub const APART: [&str; 5] = ["1 h apart", "3 h", "6 h", "12 h", "1 day"];
pub fn find_more(n: usize) -> String {
    format!("Find {n} more")
}
pub const FIND_MORE_NONE: &str = "Find more";
pub const NO_ROOM_FOR_MORE: &str = "No later times: the wind forecast ends";
pub const ANOTHER_FORECAST: &str = "Another forecast";
pub fn same_trip_with(name: &str) -> String {
    format!("Same trip with {name}")
}
pub const OTHER_CHANGES: &str = "Use Change to add a route with another boat, stop or limit.";
pub const LEFT: &str = "leave";
pub const STRONGEST_WIND: &str = "Strongest wind";
pub const WIND_USED: &str = "Wind used";
pub fn hours_old_when_found(h: i64) -> String {
    format!("{h} h old when found")
}
pub const WIND_FROM: &str = "from";
/// Mid-line, after the time of an hour: "wind 12.0 kn".
pub const HOUR_WIND: &str = "wind";
pub const HOUR_BY_HOUR: &str = "Hour by hour";
pub const CLOSE_TO_WIND: &str = "Close to the wind";
pub const ACROSS_WIND: &str = "Across the wind";
pub const WIND_BEHIND: &str = "Wind behind";
pub const UNDER_WAY: &str = "Under way";
/// A route's time under motor, and the mark of a motored leg.
pub const MOTORED: &str = "Motor";
/// A route's waits at anchor: their time, each one, and its mark.
pub const ANCHOR: &str = "Anchor";
pub const ANCHOR_TO: &str = "to";
/// A stretch motored for the boat cannot sail it, and why.
pub const MOTOR_NEEDED: &str = "Needs the motor";
/// No route: the boat would have to motor, and is not to.
pub fn only_by_motor(to: &str) -> String {
    format!("No way to {to} under sail alone")
}
pub const ONLY_BY_MOTOR_HOW: &str = "Turn on Use motor, or change the Downwind limit.";
pub const MOTOR_NEEDED_WHY: &str = "Can't be sailed in this wind and tide.";
pub const ANCHOR_CHECK: &str = "Check the depth, the bottom and no-anchoring areas on the chart.";
/// How long the route motors.
pub fn motor_for(min: i64) -> String {
    format!("{MOTORED} {}", duration(min))
}
pub fn anchor_mark(min: i64) -> String {
    format!("Anchor {}", trip::thin::format_stay(min * 60))
}
pub const DEPTH_NOT_KNOWN: &str = "Depth not known";
pub const FINDING_ROUTE: &str = "Finding route";
pub fn percent(f: f32) -> String {
    format!("{:.0}%", f * 100.0)
}
pub const PICK_ANOTHER: &str = "Pick another place";
pub fn no_way_to(to: &str, off_nm: f64) -> String {
    if off_nm < 0.05 {
        return format!("No way found to {to}. The routes tried crossed land or shallow water.");
    }
    format!(
        "No way found to {to}. The routes tried came closer than {off_nm:.1} nm to land, or \
         into shallow water."
    )
}
pub const THE_START: &str = "The start";
pub const THE_DESTINATION: &str = "The destination";
/// An end of the trip that no route could leave or reach.
pub fn end_bad(who: &str, off_nm: f64) -> String {
    if off_nm < 0.05 {
        format!("{who} is on land, or in shallow water")
    } else {
        format!("{who} is closer than {off_nm:.1} nm to land, or in shallow water")
    }
}
/// The same, where only the rough world coastline is known.
pub fn end_by_world_map(who: &str) -> String {
    format!("{who} is too close to the rough coastline")
}
/// No way through, and not for land or depth.
pub fn no_way(to: &str) -> String {
    format!("No way through to {to}")
}
/// [`not_found`] with `why` as it is: it starts with a name.
pub fn not_found_named(n: usize, why: &str) -> String {
    format!("{n} not found: {why}")
}
pub fn not_found(n: usize, why: &str) -> String {
    let mut c = why.chars();
    let why: String = match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    };
    format!("{n} not found: {why}")
}
/// Whole miles, rounded up and never 0; a hair over a mile is that mile.
fn whole_nm(nm: f64) -> u64 {
    (nm - 1e-6).ceil().max(1.0) as u64
}

// ---- problems
pub const CANCELLED: &str = "Cancelled";
pub const BACKGROUND_STOP: &str = "Stopped when you left Dhruva";
pub const NO_WAY: &str = "No way through";
pub const TOO_BIG: &str = "Trip too long. Try a shorter one.";
pub const GATE_FAILED: &str = "Could not pass one of your stops";
pub const ROUTE_FOUND: &str = "Route found";
pub const NO_ROUTE: &str = "No route";
pub const BAD_REQUEST: &str = "Bad request";
/// Said for an error inside the plugin. The technical text is kept as the
/// reason, behind Details.
pub const NO_ROUTE_TRY_AGAIN: &str = "Could not find a route. Try again.";
/// [`not_found`] for runs that failed that way.
pub fn not_found_again(n: usize) -> String {
    format!("{n} not found. Try again.")
}
pub const WORLD_MAP_COAST: &str = "Rough coastline only. Keep well off.";
pub const AREA_CUT: &str = "Forecast cut at pole or 180°";
pub const NO_CURRENT: &str = "No currents";
/// Said with the time the currents end.
pub const NO_CURRENTS_AFTER: &str = "No currents after";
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
pub const STATE_STALE: &str = "Newer forecast. Find again.";

// ---- offers
pub const PANEL_TITLE: &str = "Routing";
pub const CMD_COMPUTE: &str = "Compute a route";
pub const ROUTE_HERE: &str = "Find route";
pub const CMD_STATUS: &str = "Routing status";
pub const LAYER_ROUTE: &str = "Route";
pub const LAYER_LIMITS: &str = "Stops";

/// The switch that shows the lines of the search.
pub const ISOCHRONES: &str = "Isochrones";

// ---- with numbers
/// What a job answers: how long and how far, never a time of day (the
/// plugin does not know the person's zone).
pub fn found_in(min: i64, nm: f64) -> String {
    format!("{ROUTE_FOUND}, {}, {nm:.0} nm", duration(min))
}
pub const FORECAST_ENDS_SHORT: &str = "Forecast ends";
pub fn forecast_ends_short(short_nm: f64) -> String {
    format!("{FORECAST_ENDS_SHORT}, {} nm short", whole_nm(short_nm))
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
pub fn night_arrival(name: &str) -> String {
    format!("Arrive {name} after dark")
}
pub fn night_departure(name: &str) -> String {
    format!("Leave {name} in the dark")
}
pub fn legs_past(first: usize, last: usize) -> String {
    format!("Legs {first}–{last} past forecast")
}
/// A saved route's name: "To Cowes, Fri 06:00 UTC".
pub fn route_to(to: &str, leaving_ms: i64) -> String {
    let day = crate::progress::day_name(leaving_ms);
    let min = leaving_ms.div_euclid(60_000).rem_euclid(24 * 60);
    format!("To {to}, {day} {:02}:{:02} UTC", min / 60, min % 60)
}
/// A nameless end, to the whole minute: "50°45′N 1°18′W".
pub fn whole_minutes(lat_deg: f64, lon_deg: f64) -> String {
    let lon_deg = (lon_deg + 180.0).rem_euclid(360.0) - 180.0;
    // rounded as minutes, so that 60 of them make the next degree
    let part = |deg: f64, plus: char, minus: char| {
        let min = (deg.abs() * 60.0).round() as u32;
        let side = if deg < 0.0 && min > 0 { minus } else { plus };
        format!("{}°{:02}′{side}", min / 60, min % 60)
    };
    format!("{} {}", part(lat_deg, 'N', 'S'), part(lon_deg, 'E', 'W'))
}
/// A route the forecast cut short does not arrive: how far short.
pub fn draft_note_short(short_nm: Option<f64>) -> String {
    match short_nm {
        Some(nm) => format!("{} nm short", whole_nm(nm)),
        None => "Stops short".to_string(),
    }
}
/// Was the way checked (design §5). Sentences, not phrases: these are
/// read before trusting a route.
pub const WAY_CLEAR: &str =
    "Clear of land and shallow water on your charts. Not for primary navigation.";
pub const WAY_NOT_CHECKED: &str = "Not checked for land or depth. No detailed chart covers this \
     route. Check every leg yourself. Not for primary navigation.";
pub fn way_line(way: &Way) -> String {
    match way {
        Way::Clear => WAY_CLEAR.to_string(),
        Way::NotChecked => WAY_NOT_CHECKED.to_string(),
        Way::DepthUnknown { nm } => {
            let nm = whole_nm(*nm);
            format!(
                "Depth not known for {nm} nm. The dashed part. No detailed chart there, so \
                 check it yourself. Not for primary navigation."
            )
        }
    }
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
/// The model's own name: a source may go on, after " · ", with who made it,
/// its licence and who served it. A page that uses it says those in full.
pub fn short_model(source: &str) -> &str {
    let model = source.split(" · ").next().unwrap_or(source);
    // a file names the centre too; sailors know the model
    model.strip_prefix("NCEP ").unwrap_or(model)
}
/// "ICON 06Z": the model and the hour of the run.
pub fn forecast_name(model: &str, hour: i64) -> String {
    format!("{} {hour:02}Z", short_model(model))
}
/// "ICON Wed 06Z": when two runs would have the same name.
pub fn forecast_name_day(model: &str, day: &str, hour: i64) -> String {
    format!("{} {day} {hour:02}Z", short_model(model))
}

/// A side of a forecast's area.
#[derive(Clone, Copy, Debug)]
pub enum Edge {
    North,
    South,
    East,
    West,
}

/// "ICON 06Z, north to 42°N": two areas of one run, told apart.
pub fn area_to(name: &str, edge: Edge, deg: f64) -> String {
    let (side, plus, minus) = match edge {
        Edge::North => ("north", 'N', 'S'),
        Edge::South => ("south", 'N', 'S'),
        Edge::East => ("east", 'E', 'W'),
        Edge::West => ("west", 'E', 'W'),
    };
    let at = deg.round();
    let half = if at < 0.0 { minus } else { plus };
    format!("{name}, {side} to {}°{half}", at.abs())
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
        c("MOST_WIND", MOST_WIND),
        c("HIGHEST_WAVES", HIGHEST_WAVES),
        c("TACK_TIME", TACK_TIME),
        c("GYBE_TIME", GYBE_TIME),
        c("USE_MOTOR", USE_MOTOR),
        c("MOTOR_BELOW", MOTOR_BELOW),
        c("MOTOR_SPEED", MOTOR_SPEED),
        c("DOWNWIND_LIMIT", DOWNWIND_LIMIT),
        c("USE_ANCHOR", USE_ANCHOR),
        c("ANCHOR_DEPTH", ANCHOR_DEPTH),
        c("OVER_SHORT", OVER_SHORT),
        c("OVER_FROM", OVER_FROM),
        c("WAVES_NOT_CHECKED", WAVES_NOT_CHECKED),
        ("over_line", over_line(240, Some(38.0), Some(5.0))),
        ("over_line_wind", over_line(45, Some(38.0), None)),
        ("over_line_waves", over_line(240, None, Some(5.0))),
        ("routes_found_over", routes_found_over(3, 1)),
        c("OPEN_POLAR", OPEN_POLAR),
        c("YOUR_BOAT", YOUR_BOAT),
        c("WIND", WIND),
        c("FIND_ROUTE", FIND_ROUTE),
        c("FIND_AND_COMPARE", FIND_AND_COMPARE),
        c("WHEN_TO_LEAVE", WHEN_TO_LEAVE),
        c("NOW", NOW),
        c("DONE", DONE),
        c("WIND_UNTIL", WIND_UNTIL),
        c("LEAVE_BEFORE_WIND_ENDS", LEAVE_BEFORE_WIND_ENDS),
        ("in_time", in_time(200)),
        ("in_time_mid", in_time_mid(200)),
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
        c("WHY_STOP_UNSET", WHY_STOP_UNSET),
        c("WHY_NO_START", WHY_NO_START),
        c("GPS_OLD", GPS_OLD),
        c("WHY_WIND_GONE", WHY_WIND_GONE),
        c("TIME_PASSED", TIME_PASSED),
        c("ROUTES_FULL", ROUTES_FULL),
        c("ON_LAND_PICK", ON_LAND_PICK),
        c("ON_LAND_MOVE", ON_LAND_MOVE),
        c("TOO_SHALLOW_PICK", TOO_SHALLOW_PICK),
        c("TOO_SHALLOW_MOVE", TOO_SHALLOW_MOVE),
        ("too_close", too_close(0.1)),
        ("mark_on_land", mark_on_land(TO)),
        ("mark_too_shallow", mark_too_shallow(TO)),
        ("mark_too_close", mark_too_close(TO)),
        c("NO_FORECAST", NO_FORECAST),
        ("forecast_ends", forecast_ends("GFS")),
        c("BEFORE_LEAVE", BEFORE_LEAVE),
        c("BEFORE_ARRIVE", BEFORE_ARRIVE),
        ("covers_part", covers_part("GFS")),
        c("ENDS_FIRST", ENDS_FIRST),
        ("mobile_data", mobile_data("2.9 MB")),
        c("DOWNLOAD", DOWNLOAD),
        c("ADD_WEATHER", ADD_WEATHER),
        c("WEATHER_BUSY", WEATHER_BUSY),
        c("TRY_AGAIN", TRY_AGAIN),
        c("CANCEL", CANCEL),
        ("downloading", downloading("GFS")),
        c("FORECAST_PAGE", FORECAST_PAGE),
        ("from_plugin", from_plugin("Example")),
        c("GET_FORECAST", GET_FORECAST),
        c("WIND_BY_HAND", WIND_BY_HAND),
        ("hand_wind", hand_wind(12.0, 225.0)),
        c("ENDS", ENDS),
        c("SAME_WIND", SAME_WIND),
        c("MOTOR_WITHOUT", MOTOR_WITHOUT),
        c("SAVED_FORECASTS", SAVED_FORECASTS),
        c("NO_WIND_USED", NO_WIND_USED),
        c("NEEDS_WIND", NEEDS_WIND),
        c("OTHER_LIMITS", OTHER_LIMITS),
        c("UNKNOWN_BOAT", UNKNOWN_BOAT),
        c("NO_WIND_THEN", NO_WIND_THEN),
        c("BUSY", BUSY),
        c("CANNOT_START", CANNOT_START),
        c("PICK_POLAR", PICK_POLAR),
        c("POLAR_BAD", POLAR_BAD),
        c("POLAR_NOT_KEPT", POLAR_NOT_KEPT),
        c("LOADING_WEATHER", LOADING_WEATHER),
        c("CHECKING_CHARTS", CHECKING_CHARTS),
        c("SAVE_AS_ROUTE", SAVE_AS_ROUTE),
        c("SAVE", SAVE),
        c("SAVE_PART", SAVE_PART),
        c("IN_DRAFTS", IN_DRAFTS),
        c("SAVED", SAVED),
        c("DETAILS", DETAILS),
        c("CHANGE", CHANGE),
        c("CLEAR", CLEAR),
        c("CLEAR_ALL", CLEAR_ALL),
        c("UNDO", UNDO),
        c("REMOVE_THIS", REMOVE_THIS),
        c("FIND_AGAIN", FIND_AGAIN),
        c("FIND_ALL_AGAIN", FIND_ALL_AGAIN),
        c("ARRIVE_ABOUT", ARRIVE_ABOUT),
        c("ARRIVES_ABOUT", ARRIVES_ABOUT),
        c("FORECAST_ENDS", FORECAST_ENDS),
        c("TIME", TIME),
        c("DISTANCE", DISTANCE),
        c("HEADS", HEADS),
        c("WORDS", WORDS),
        c("NONE_HERE", NONE_HERE),
        ("routes_arrive", routes_arrive(4, 'A')),
        c("ROUTE_PART_WAY", ROUTE_PART_WAY),
        ("routes_part_way", routes_part_way(4, 'B')),
        c("NOT_PRIMARY", NOT_PRIMARY),
        c("QUICKEST", QUICKEST),
        c("ARRIVES_FIRST", ARRIVES_FIRST),
        c("LEAST_WIND", LEAST_WIND),
        c("WAY_CLEAR_SHORT", WAY_CLEAR_SHORT),
        c("WAY_NOT_CHECKED_SHORT", WAY_NOT_CHECKED_SHORT),
        c("DARK_BOTH", DARK_BOTH),
        c("DARK_AT_STOP", DARK_AT_STOP),
        c("THAT_PLACE", THAT_PLACE),
        c("WIND_ENDS_FIRST", WIND_ENDS_FIRST),
        c("USES_HAND_WIND", USES_HAND_WIND),
        c("WIND_NOT_LOOKED", WIND_NOT_LOOKED),
        c("ARRIVES_DARK", ARRIVES_DARK),
        c("LEAVES_DARK", LEAVES_DARK),
        c("PAST_FORECAST", PAST_FORECAST),
        c("NEWER_WIND", NEWER_WIND),
        c("USED_OLDER", USED_OLDER),
        c("ALL_USED_OLDER", ALL_USED_OLDER),
        c("WIND_GONE_ON_CHART", WIND_GONE_ON_CHART),
        c("COMPARE_TIMES", COMPARE_TIMES),
        c("LEAVING_TIMES", LEAVING_TIMES),
        c("FIND_MORE_NONE", FIND_MORE_NONE),
        c("NO_ROOM_FOR_MORE", NO_ROOM_FOR_MORE),
        c("ANOTHER_FORECAST", ANOTHER_FORECAST),
        c("OTHER_CHANGES", OTHER_CHANGES),
        c("LEFT", LEFT),
        c("STRONGEST_WIND", STRONGEST_WIND),
        c("WIND_USED", WIND_USED),
        c("WIND_FROM", WIND_FROM),
        c("HOUR_WIND", HOUR_WIND),
        c("HOUR_BY_HOUR", HOUR_BY_HOUR),
        c("CLOSE_TO_WIND", CLOSE_TO_WIND),
        c("ACROSS_WIND", ACROSS_WIND),
        c("WIND_BEHIND", WIND_BEHIND),
        c("UNDER_WAY", UNDER_WAY),
        c("MOTORED", MOTORED),
        c("ANCHOR", ANCHOR),
        c("ANCHOR_TO", ANCHOR_TO),
        c("ANCHOR_CHECK", ANCHOR_CHECK),
        c("MOTOR_NEEDED", MOTOR_NEEDED),
        c("MOTOR_NEEDED_WHY", MOTOR_NEEDED_WHY),
        ("only_by_motor", only_by_motor("Roscoff")),
        c("ONLY_BY_MOTOR_HOW", ONLY_BY_MOTOR_HOW),
        ("anchor_mark", anchor_mark(240)),
        c("DEPTH_NOT_KNOWN", DEPTH_NOT_KNOWN),
        c("FINDING_ROUTE", FINDING_ROUTE),
        c("PICK_ANOTHER", PICK_ANOTHER),
        ("save_letter", save_letter('B')),
        ("remove_letter", remove_letter('B')),
        ("route_letter", route_letter('B')),
        ("duration", duration(425)),
        ("depth_unknown_short", depth_unknown_short(4.2)),
        ("stops_short_of", stops_short_of(7.0)),
        ("wind_named", wind_named("ICON 06Z")),
        ("stops_short", stops_short(7.0, "Roscoff")),
        ("route_to", route_to("Yarmouth", 0)),
        ("whole_minutes", whole_minutes(50.75, -1.3)),
        ("apart", APART[0].to_string()),
        ("find_more", find_more(4)),
        ("same_trip_with", same_trip_with("ICON 06Z")),
        ("hours_old_when_found", hours_old_when_found(3)),
        ("percent", percent(0.5)),
        ("no_way_to", no_way_to("Roscoff", 0.1)),
        ("no_way", no_way("Roscoff")),
        c("THE_START", THE_START),
        c("THE_DESTINATION", THE_DESTINATION),
        ("end_bad", end_bad(THE_BOAT, 0.1)),
        ("end_by_world_map", end_by_world_map(THE_BOAT)),
        ("not_found_named", not_found_named(1, "Roscoff")),
        ("not_found", not_found(1, NO_WAY)),
        c("CANCELLED", CANCELLED),
        c("BACKGROUND_STOP", BACKGROUND_STOP),
        c("NO_WAY", NO_WAY),
        c("TOO_BIG", TOO_BIG),
        c("GATE_FAILED", GATE_FAILED),
        c("ROUTE_FOUND", ROUTE_FOUND),
        c("NO_ROUTE", NO_ROUTE),
        c("BAD_REQUEST", BAD_REQUEST),
        c("NO_ROUTE_TRY_AGAIN", NO_ROUTE_TRY_AGAIN),
        ("not_found_again", not_found_again(2)),
        c("WORLD_MAP_COAST", WORLD_MAP_COAST),
        c("AREA_CUT", AREA_CUT),
        c("NO_CURRENT", NO_CURRENT),
        c("NO_CURRENTS_AFTER", NO_CURRENTS_AFTER),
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
        c("ISOCHRONES", ISOCHRONES),
        c("LAYER_ROUTE", LAYER_ROUTE),
        c("LAYER_LIMITS", LAYER_LIMITS),
        ("found_in", found_in(485, 42.0)),
        c("FORECAST_ENDS_SHORT", FORECAST_ENDS_SHORT),
        ("forecast_ends_short", forecast_ends_short(7.0)),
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
        ("night_arrival", night_arrival("Cowes")),
        ("night_departure", night_departure("Cowes")),
        ("legs_past", legs_past(3, 4)),
        ("draft_note_short", draft_note_short(Some(42.0))),
        c("WAY_CLEAR", WAY_CLEAR),
        c("WAY_NOT_CHECKED", WAY_NOT_CHECKED),
        (
            "way_depth_unknown",
            way_line(&Way::DepthUnknown { nm: 4.2 }),
        ),
        ("left_in_s", left_in_s(40)),
        ("left_in_min", left_in_min(2)),
        ("to_go", to_go("182")),
        ("stop_name", stop_name("Cowes", "12 h")),
        ("default_stop", default_stop(1)),
        ("default_via", default_via(2)),
        ("hours_min", hours_min(7, 28)),
        ("forecast_name", forecast_name("GFS 0.25°", 6)),
        ("finding_route", finding_route(2, 4)),
        ("routes_count", routes_count(5)),
        ("how_far", how_far(4.6)),
        (
            "all_share",
            all_share(&[how_far(4.6), WAY_CLEAR_SHORT.to_string()]),
        ),
        ("routes_found", routes_found(4)),
        ("area_to", area_to("GFS 06Z", Edge::North, 42.0)),
        (
            "forecast_name_day",
            forecast_name_day("GFS 0.25°", "Wed", 6),
        ),
        c("NOT_OPENED", NOT_OPENED),
        ("file_damaged", file_damaged("damaged.grb2")),
        ("file_ended", file_ended("last-week.grb2")),
        ("file_too_big", file_too_big("world.grb2")),
        ("file_too_much", file_too_much("world.grb2")),
        ("file_not_saved", file_not_saved("gfs.grb2")),
        ("file_not_read", file_not_read("gfs.grb2")),
        ("file_ends", file_ends("gfs.grb2")),
        c("BEFORE_YOU_ARRIVE", BEFORE_YOU_ARRIVE),
        c("THEN_NOT_OPENED", THEN_NOT_OPENED),
        ("file_not_allowed", file_not_allowed("gfs.grb2")),
        ("file_not_usable", file_not_usable("gfs.grb2")),
        c("OPEN_FILE", OPEN_FILE),
        c("PICK_GRIB", PICK_GRIB),
        c("NO_FILE_WINDOW", NO_FILE_WINDOW),
        ("opening_file", opening_file("gfs.grb2")),
        c("READING_FILE", READING_FILE),
        c("DRAWING_FILE", DRAWING_FILE),
        c("OPEN_OFF_ROUTE", OPEN_OFF_ROUTE),
        c("ROUTE_OFF_OPEN", ROUTE_OFF_OPEN),
        ("file_copy_damaged", file_copy_damaged("gfs.grb2")),
        (
            "file_waves_currents",
            file_waves_currents("sea.grb2", false),
        ),
        (
            "file_waves_currents_wind",
            file_waves_currents("sea.grb2", true),
        ),
        ("file_nothing_useful", file_nothing_useful("rain.grb2")),
        ("file_no_room", file_no_room("gfs.grb2")),
        ("file_device_full", file_device_full("gfs.grb2")),
        ("file_parts_unread", file_parts_unread(3, 40, "gfs.grb2")),
        ("file_only_waves", file_only_waves("waves.grb2", false)),
        ("file_only_waves_wind", file_only_waves("waves.grb2", true)),
        ("file_only_currents", file_only_currents("tide.grb2", false)),
        (
            "file_only_currents_wind",
            file_only_currents("tide.grb2", true),
        ),
        ("file_not_at_start", file_not_at_start("biscay.grb2")),
        c("YOUR_FILES", YOUR_FILES),
        c("NO_FILES", NO_FILES),
        ("files_opened", files_opened(2)),
        ("file_holds", file_holds(true, true, true).to_string()),
        c("NOT_AT_YOUR_START", NOT_AT_YOUR_START),
        c("NOT_IN_USE_NO_ROOM", NOT_IN_USE_NO_ROOM),
        c("NOT_IN_USE", NOT_IN_USE),
        c("REMOVE_KEEPS_YOURS", REMOVE_KEEPS_YOURS),
        c("ENDS_BEFORE_YOU_ARRIVE", ENDS_BEFORE_YOU_ARRIVE),
        c("ONLY_PART", ONLY_PART),
    ]
}
