// SPDX-License-Identifier: GPL-3.0-or-later
//! What the plugin draws on the chart (design §8.2, §8.5), as pure
//! functions: the isochrones of a search, the routes and boat with the
//! picked route's isochrones (a timed layer), the chart button, and the
//! marks and gates. Replacing a layer is the host's call and is done by the glue,
//! never faster than [`Throttle`] allows.

use crate::fronts::{self, Front as Line, Fronts};
use crate::job::RoutePt;
use crate::offers;
use crate::panel::round_5_min;
use crate::routes::{Found, Routes};
use crate::text;
use dhruva_plugin_sdk::prelude::{
    Cell, ChartButton, ColourRole, Feature, Geometry, LatLon as WitLatLon, Level, LineStyle,
    PluginSymbol, PointGeometry, PolygonGeometry, PolylineGeometry, Symbol, TextGeometry,
    timed_layers::TimedFeature,
};
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm};
use isochrone::result::Isochrone;

/// The layer ids (they are named in the offers).
pub const ROUTE: &str = "route";
pub const LIMITS: &str = "limits";

/// Older fronts drawn at most, behind the newest.
const MAX_OLDER_FRONTS: usize = fronts::MAX_FRONTS - 1;
const NEWEST_MM: f32 = 0.55;
const OLDER_MM: f32 = 0.25;
const WAY_MM: f32 = 0.7;
/// Points kept in a ring on the chart.
const MAX_RING_POINTS: usize = fronts::MAX_RING_POINTS - 1;
/// Fronts kept; past this every other one is dropped.
const MAX_FRONTS: usize = 2_000;

/// Lets something happen at most once in `min_gap_s`.
#[derive(Clone, Copy, Debug)]
pub struct Throttle {
    min_gap_s: f64,
    last: Option<f64>,
}

impl Throttle {
    pub fn new(min_gap_s: f64) -> Throttle {
        Throttle {
            min_gap_s,
            last: None,
        }
    }

    /// May it happen now? If so, this counts as the last time.
    pub fn ready(&mut self, now_s: f64) -> bool {
        if self.last.is_some_and(|l| now_s - l < self.min_gap_s) {
            return false;
        }
        self.last = Some(now_s);
        true
    }
}

fn wit(p: LatLon) -> WitLatLon {
    WitLatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

struct Front {
    time_ms: i64,
    rings: Vec<Vec<LatLon>>,
}

/// The search of a run so far, thinned for the chart: its fronts and the
/// best way so far.
#[derive(Default)]
pub struct IsoLayer {
    fronts: Vec<Front>,
    /// The ways of the legs finished, joined.
    done: Vec<LatLon>,
    /// This leg's best way, and whether it is the newest front's.
    way: Vec<LatLon>,
    way_fresh: bool,
}

fn thin_ring(points: &[LatLon]) -> Vec<LatLon> {
    let n = points.len();
    let mut out: Vec<LatLon> = if n <= MAX_RING_POINTS {
        points.to_vec()
    } else {
        (0..MAX_RING_POINTS)
            .map(|j| points[j * n / MAX_RING_POINTS])
            .collect()
    };
    if let Some(first) = out.first().copied() {
        out.push(first);
    }
    out
}

impl IsoLayer {
    pub fn new() -> IsoLayer {
        IsoLayer::default()
    }

    pub fn len(&self) -> usize {
        self.fronts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fronts.is_empty()
    }

    /// Drops the fronts after the first `len`.
    pub fn truncate(&mut self, len: usize) {
        self.fronts.truncate(len);
    }

    /// Is there anything to draw?
    pub fn has_lines(&self) -> bool {
        let way = if self.way_fresh { self.way.len() } else { 0 };
        self.done.len() + way >= 2 || self.fronts.iter().any(|f| !f.rings.is_empty())
    }

    /// The best way to the newest front, start first.
    pub fn set_track(&mut self, track: &[LatLon]) {
        self.way = track.to_vec();
        self.way_fresh = true;
    }

    /// This leg is over: its last way stays, and the next leg's follows it.
    pub fn end_leg(&mut self) {
        self.done.append(&mut self.way);
    }

    /// Drops this leg's way.
    pub fn drop_track(&mut self) {
        self.way.clear();
    }

    /// A new front. The same time again replaces the last one (the engine
    /// shows a front more than once while it works).
    pub fn push(&mut self, iso: &Isochrone) {
        let f = Front {
            time_ms: iso.time_ms,
            rings: iso
                .rings
                .iter()
                .filter(|r| !r.inverted && r.points.len() >= 2)
                .map(|r| thin_ring(&r.points))
                .collect(),
        };
        match self.fronts.last_mut() {
            Some(last) if last.time_ms == f.time_ms => *last = f,
            _ => {
                if self.fronts.len() >= MAX_FRONTS {
                    let kept: Vec<Front> = std::mem::take(&mut self.fronts)
                        .into_iter()
                        .step_by(2)
                        .collect();
                    self.fronts = kept;
                }
                self.fronts.push(f);
                // the way there was is to an older front
                self.way_fresh = false;
            }
        }
    }

    /// The fronts to draw, the older ones apart from the newest: at most
    /// [`MAX_OLDER_FRONTS`] older, every k-th from the start, k a power of
    /// two: a line once drawn stays until k doubles.
    fn drawn(&self) -> (Vec<&Front>, Option<&Front>) {
        let drawn: Vec<&Front> = self.fronts.iter().filter(|f| !f.rings.is_empty()).collect();
        let Some((newest, older)) = drawn.split_last() else {
            return (Vec::new(), None);
        };
        let mut k = 1;
        while older.len().div_ceil(k) > MAX_OLDER_FRONTS {
            k *= 2;
        }
        (older.iter().step_by(k).copied().collect(), Some(newest))
    }

    /// The fronts of [`IsoLayer::features`] as plain points, the newest
    /// last: what is kept with a route once it is found.
    pub fn kept(&self) -> Vec<Line> {
        let (older, newest) = self.drawn();
        older
            .into_iter()
            .chain(newest)
            .map(|f| {
                let ring = |r: &Vec<LatLon>| r.iter().map(|p| [p.lat_deg, p.lon_deg]).collect();
                f.rings.iter().map(ring).collect()
            })
            .collect()
    }

    /// What is drawn while a route is searched for: the newest front, at
    /// most [`MAX_OLDER_FRONTS`] older ones, faint, and the best way so far
    /// on top, dotted (as only legs over the limits are, in another colour): it has not had its last check
    /// against the charts. No ids (a tap picks nothing) and no time ranges
    /// (the chart shows now, and the fronts are times to come).
    pub fn features(&self) -> Vec<Feature> {
        let line = |points: Vec<WitLatLon>, role, width_mm, style| Feature {
            id: None,
            details: None,
            role,
            geometry: Geometry::Polyline(PolylineGeometry {
                points,
                width_mm,
                style,
                label: None,
            }),
        };
        let mut out = Vec::new();
        let (older, newest) = self.drawn();
        let older = older.into_iter().map(|f| (f, ColourRole::Muted, OLDER_MM));
        let newest = newest
            .into_iter()
            .map(|f| (f, ColourRole::Secondary, NEWEST_MM));
        for (f, role, width_mm) in older.chain(newest) {
            for ring in &f.rings {
                let points = ring.iter().map(|p| wit(*p)).collect();
                out.push(line(points, role, width_mm, LineStyle::Solid));
            }
        }
        let now: &[LatLon] = if self.way_fresh { &self.way } else { &[] };
        let n = self.done.len() + now.len();
        if n >= 2 {
            // thinned by index if over the limit of a line, the end kept
            let step = n.div_ceil(MAX_LINE_POINTS - 1);
            let points = self
                .done
                .iter()
                .chain(now)
                .enumerate()
                .filter(|(i, _)| i % step == 0 || *i + 1 == n)
                .map(|(_, p)| wit(*p))
                .collect();
            out.push(line(points, ColourRole::Primary, WAY_MM, LineStyle::Dot));
        }
        out
    }
}

/// The one chart button.
pub const ROUTES_BUTTON: &str = "routes";

const PICKED_MM: f32 = 1.2;
const OTHER_MM: f32 = 0.5;
/// The dashed line under a solid one is this much narrower, so that no
/// edge of it shows round the solid one.
const UNDER_MM: f32 = 0.1;
/// The line under a route over the boat's limits, which holds its letter.
const HAIR_MM: f32 = 0.1;
/// The dashes of unchecked depth show this much round the dots of a leg
/// that is over the limits too.
const BOTH_MM: f32 = 0.5;
/// The most points of one line (the engine's limit).
const MAX_LINE_POINTS: usize = 10_000;
/// The boat is drawn again each time it has gone this far: it is never
/// more than half of it from where the route is.
const BOAT_STEP_NM: f64 = 0.15;
/// Places of the boat at most; a longer route has them further apart.
const MAX_BOAT_PLACES: f64 = 40_000.0;
/// The lines' end of time: 2100.
const ALWAYS_MS: i64 = 4_102_444_800_000;

fn geo(p: &RoutePt) -> LatLon {
    LatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    }
}

fn leg_nm(route: &[RoutePt]) -> Vec<f64> {
    route
        .windows(2)
        .map(|w| gc_distance_nm(geo(&w[0]), geo(&w[1])))
        .collect()
}

/// A part of the way from `a` to `b`, the short way round.
fn between(a: &RoutePt, b: &RoutePt, k: f64) -> WitLatLon {
    let dlon = (b.lon_deg - a.lon_deg + 540.0).rem_euclid(360.0) - 180.0;
    WitLatLon {
        lat_deg: a.lat_deg + (b.lat_deg - a.lat_deg) * k,
        lon_deg: (a.lon_deg + dlon * k + 540.0).rem_euclid(360.0) - 180.0,
    }
}

/// One line, or several when it has too many points: only the first has
/// `id`.
fn lines(
    id: &str,
    role: ColourRole,
    style: LineStyle,
    width_mm: f32,
    pts: &[RoutePt],
) -> Vec<Feature> {
    let mut out = Vec::new();
    let mut start = 0;
    while start + 1 < pts.len() {
        let end = (start + MAX_LINE_POINTS).min(pts.len());
        let id = if start == 0 {
            id.to_string()
        } else {
            format!("{id}+{}", out.len())
        };
        out.push(Feature {
            id: Some(id),
            details: None,
            role,
            geometry: Geometry::Polyline(PolylineGeometry {
                points: pts[start..end]
                    .iter()
                    .map(|p| WitLatLon {
                        lat_deg: p.lat_deg,
                        lon_deg: p.lon_deg,
                    })
                    .collect(),
                width_mm,
                style,
                label: None,
            }),
        });
        // the lines share their joint: no gap
        start = end - 1;
    }
    out
}

/// One route's lines. A tap picks the row of a feature's id, so the whole
/// route is one line with the route's letter. If the depth of some legs
/// could not be checked, that line is dashed in `caution` and the checked
/// stretches lie solid on it.
fn route_lines(f: &Found, width_mm: f32) -> Vec<Feature> {
    // a wait is no leg: the line goes through its place once
    let points = f.summary.route.iter().filter(|p| !p.anchored);
    let route: Vec<RoutePt> = points.cloned().collect();
    let route = &route;
    if route.len() < 2 {
        return Vec::new();
    }
    let id = f.letter.to_string();
    // the leg into point i is unchecked if point i says so
    let unchecked = |i: usize| route[i].depth_unchecked;
    let solid =
        |id: &str, pts: &[RoutePt]| lines(id, ColourRole::Primary, LineStyle::Solid, width_mm, pts);
    if route.iter().skip(1).any(|p| p.over) {
        return over_lines(&id, route, width_mm);
    }
    let count = (1..route.len()).filter(|i| unchecked(*i)).count();
    if count == 0 {
        return solid(&id, route);
    }
    let dash_mm = if count + 1 == route.len() {
        width_mm
    } else {
        width_mm - UNDER_MM
    };
    let mut out = lines(&id, ColourRole::Caution, LineStyle::Dash, dash_mm, route);
    let mut start = 0;
    let mut n = 0;
    for i in 1..route.len() {
        let ends = i + 1 == route.len() || unchecked(i + 1) != unchecked(i);
        if ends {
            if !unchecked(i) {
                out.extend(solid(&format!("{id}.{n}"), &route[start..=i]));
                n += 1;
            }
            start = i;
        }
    }
    out
}

/// A route over the boat's limits somewhere: those legs are dotted in the
/// warning colour, and where their depth is unchecked too the dashes of that
/// show round the dots. Each stretch is drawn by itself, over a thin line of
/// the whole route that holds its letter, so that no solid line lies under
/// the dots and no dots under the dashes.
fn over_lines(id: &str, route: &[RoutePt], width_mm: f32) -> Vec<Feature> {
    // what the leg into point i is: unchecked, over
    let kind = |i: usize| (route[i].depth_unchecked, route[i].over);
    let mut out = lines(id, ColourRole::Muted, LineStyle::Solid, HAIR_MM, route);
    let mut start = 0;
    let mut n = 0;
    for i in 1..route.len() {
        if i + 1 < route.len() && kind(i + 1) == kind(i) {
            continue;
        }
        let pts = &route[start..=i];
        let mut draw = |role, style, mm| {
            out.extend(lines(&format!("{id}.{n}"), role, style, mm, pts));
            n += 1;
        };
        let (unchecked, over) = kind(i);
        if unchecked {
            let mm = if over { width_mm + BOTH_MM } else { width_mm };
            draw(ColourRole::Caution, LineStyle::Dash, mm);
        }
        if over {
            draw(ColourRole::Danger, LineStyle::Dot, width_mm);
        }
        if !unchecked && !over {
            draw(ColourRole::Primary, LineStyle::Solid, width_mm);
        }
        start = i;
    }
    out
}

/// Where along the route a part `k` of its length is.
fn along(route: &[RoutePt], k: f64) -> Option<WitLatLon> {
    let legs = leg_nm(route);
    let mut left = legs.iter().sum::<f64>() * k;
    for (w, nm) in route.windows(2).zip(legs) {
        if left <= nm && nm > 0.0 {
            return Some(between(&w[0], &w[1], left / nm));
        }
        left -= nm;
    }
    route.last().map(|p| between(p, p, 0.0))
}

/// The boat at each time of the route: nowhere before it leaves or after
/// it arrives.
fn boat(route: &[RoutePt], out: &mut Vec<TimedFeature>) {
    let legs = leg_nm(route);
    let step = BOAT_STEP_NM.max(legs.iter().sum::<f64>() / MAX_BOAT_PLACES);
    let course_of = |a: &RoutePt, b: &RoutePt| {
        let east = ((b.lon_deg - a.lon_deg + 540.0).rem_euclid(360.0) - 180.0)
            * a.lat_deg.to_radians().cos();
        east.atan2(b.lat_deg - a.lat_deg).to_degrees()
    };
    // at anchor the boat keeps the heading it came in on (before any leg,
    // the one it will leave on)
    let first = route.windows(2).find(|w| !w[1].anchored);
    let mut heading = first.map_or(0.0, |w| course_of(&w[0], &w[1]));
    for (i, (w, nm)) in route.windows(2).zip(&legs).enumerate() {
        let (a, b) = (&w[0], &w[1]);
        let ms = b.time_ms - a.time_ms;
        let n = ((nm / step).ceil() as i64).clamp(1, ms.max(1));
        if !b.anchored {
            heading = course_of(a, b);
        }
        let course = heading;
        for k in 0..n {
            let from_ms = a.time_ms + ms * k / n;
            // the last place of all is also the moment of arriving
            let arrives = i + 1 == legs.len() && k + 1 == n;
            let to_ms = a.time_ms + ms * (k + 1) / n - i64::from(!arrives);
            if to_ms < from_ms {
                continue;
            }
            // the ends of the route where it starts and ends, else the
            // middle of the stretch
            let part = match () {
                _ if i == 0 && k == 0 => 0.0,
                _ if arrives => 1.0,
                _ => (k as f64 + 0.5) / n as f64,
            };
            out.push(TimedFeature {
                feature: Feature {
                    id: None,
                    details: None,
                    role: ColourRole::Primary,
                    geometry: Geometry::Point(PointGeometry {
                        at: between(a, b, part),
                        symbol: Symbol::Plugin(PluginSymbol::Boat),
                        rotation_deg: course.rem_euclid(360.0) as f32,
                        label: None,
                    }),
                },
                from_ms,
                to_ms,
            });
        }
    }
}

/// A route's letter, `i` places along the list, apart from the others
/// though the routes run together.
fn letter_at(f: &Found, i: usize) -> Option<Feature> {
    let at = along(&f.summary.route, 0.24 + 0.105 * i as f64)?;
    Some(Feature {
        id: None,
        details: None,
        role: ColourRole::Primary,
        geometry: Geometry::Text(TextGeometry {
            at,
            text: f.letter.to_string(),
        }),
    })
}

/// A feature of these routes, on the chart whatever the chart time is: from
/// before now (a route was found before now) and from before the earliest
/// leaving, without a step far in the past. None with no routes.
fn always<'a>(routes: impl Iterator<Item = &'a Found>) -> Option<impl Fn(Feature) -> TimedFeature> {
    let since_ms = routes
        .map(|f| f.found_ms.min(f.summary.departure_ms))
        .min()?;
    let from_ms = (since_ms - 60_000).max(0);
    Some(move |feature| TimedFeature {
        feature,
        from_ms,
        to_ms: ALWAYS_MS,
    })
}

/// The routes a job has so far, while it searches for the next: all thin,
/// each with its letter, and no boat.
pub fn so_far_features(found: &[&Found]) -> Vec<TimedFeature> {
    let Some(always) = always(found.iter().copied()) else {
        return Vec::new();
    };
    let lines = found.iter().flat_map(|f| route_lines(f, OTHER_MM));
    let letters = found
        .iter()
        .enumerate()
        .filter_map(|(i, f)| letter_at(f, i));
    lines.chain(letters).map(always).collect()
}

/// The routes on the chart, as a timed layer: the picked one bold and on
/// top, the others thin, each with its letter when there are several, and
/// a boat that moves along the picked one with the time bar.
pub fn routes_features(routes: &Routes) -> Vec<TimedFeature> {
    let Some(always) = always(routes.all().iter()) else {
        return Vec::new();
    };
    let picked = routes.picked().map(|f| f.letter);
    let is_picked = |f: &Found| Some(f.letter) == picked;
    let mut order: Vec<&Found> = routes.all().iter().collect();
    order.sort_by_key(|f| is_picked(f));
    let mut out: Vec<TimedFeature> = order
        .iter()
        .flat_map(|f| route_lines(f, if is_picked(f) { PICKED_MM } else { OTHER_MM }))
        .map(&always)
        .collect();
    if routes.all().len() > 1 {
        let letters = routes.all().iter().enumerate();
        out.extend(letters.filter_map(|(i, f)| letter_at(f, i)).map(&always));
    }
    if let Some(f) = routes.picked() {
        boat(&f.summary.route, &mut out);
    }
    out
}

/// The picture of the routes: [`routes_features`], and under it the picked
/// route's isochrones when `isochrones` is on, all faint.
pub fn picture(routes: &Routes, kept: &Fronts, isochrones: bool) -> Vec<TimedFeature> {
    let Some(always) = always(routes.all().iter()) else {
        return Vec::new();
    };
    let lines = routes
        .picked()
        .filter(|_| isochrones)
        .map_or(&[][..], |f| kept.of(f));
    let mut out: Vec<TimedFeature> = lines
        .iter()
        .flatten()
        .map(|ring| {
            let points = ring
                .iter()
                .map(|p| WitLatLon {
                    lat_deg: p[0],
                    lon_deg: p[1],
                })
                .collect();
            always(Feature {
                id: None,
                details: None,
                role: ColourRole::Muted,
                geometry: Geometry::Polyline(PolylineGeometry {
                    points,
                    width_mm: OLDER_MM,
                    style: LineStyle::Solid,
                    label: None,
                }),
            })
        })
        .collect();
    out.extend(routes_features(routes));
    out
}

/// The chart button that says when the boat arrives and opens the panel.
/// None with no routes.
pub fn routes_buttons(routes: &Routes) -> Vec<ChartButton> {
    let Some(f) = routes.picked() else {
        return Vec::new();
    };
    let n = routes.all().len();
    let mut label = match f.summary.arrival_ms {
        Some(at) => vec![
            Cell::Text(if n > 1 {
                text::routes_arrive(n, f.letter)
            } else {
                text::ARRIVES_ABOUT.to_string()
            }),
            Cell::Time(round_5_min(at)),
        ],
        // a route that stops short arrives nowhere
        None => vec![Cell::Text(if n > 1 {
            text::routes_part_way(n, f.letter)
        } else {
            text::ROUTE_PART_WAY.to_string()
        })],
    };
    let over = f.summary.over.is_some();
    if over {
        label.insert(0, Cell::Text(text::OVER_SHORT.to_string()));
    }
    vec![ChartButton {
        id: ROUTES_BUTTON.to_string(),
        label,
        level: if f.summary.arrival_ms.is_some() && !over {
            Level::Info
        } else {
            Level::Warning
        },
        opens: Some(offers::PANEL.to_string()),
        outside_only: false,
    }]
}

/// A mark's no-go circle or a gate line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Circle { at: LatLon, radius_nm: f64 },
    Gate { a: LatLon, b: LatLon },
}

/// A place picked on the chart: From, To or a stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub id: String,
    pub at: LatLon,
    pub symbol: PluginSymbol,
    pub label: String,
    /// The run would refuse it.
    pub bad: bool,
}

/// Each place as its symbol, with its name.
pub fn place_features(places: &[Place]) -> Vec<Feature> {
    places
        .iter()
        .map(|p| Feature {
            id: Some(p.id.clone()),
            details: None,
            role: if p.bad {
                ColourRole::Danger
            } else {
                ColourRole::Primary
            },
            geometry: Geometry::Point(PointGeometry {
                at: wit(p.at),
                symbol: Symbol::Plugin(p.symbol),
                rotation_deg: 0.0,
                label: Some(p.label.clone()),
            }),
        })
        .collect()
}

const CIRCLE_POINTS: usize = 48;

/// The circles and gates, as soon as they are set.
pub fn limit_features(marks: &[Mark]) -> Vec<Feature> {
    marks
        .iter()
        .enumerate()
        .map(|(i, m)| match *m {
            Mark::Circle { at, radius_nm } => Feature {
                id: Some(format!("limit-{i}")),
                details: None,
                role: ColourRole::Caution,
                geometry: Geometry::Polygon(PolygonGeometry {
                    points: (0..CIRCLE_POINTS)
                        .map(|k| {
                            wit(gc_destination(
                                at,
                                k as f64 * 360.0 / CIRCLE_POINTS as f64,
                                radius_nm.max(0.0),
                            ))
                        })
                        .collect(),
                    width_mm: 0.5,
                    style: LineStyle::Solid,
                    fill_alpha: 40,
                }),
            },
            Mark::Gate { a, b } => Feature {
                id: Some(format!("limit-{i}")),
                details: None,
                role: ColourRole::Secondary,
                geometry: Geometry::Polyline(PolylineGeometry {
                    points: vec![wit(a), wit(b)],
                    width_mm: 0.8,
                    style: LineStyle::Dash,
                    label: None,
                }),
            },
        })
        .collect()
}
