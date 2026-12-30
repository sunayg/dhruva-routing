// SPDX-License-Identifier: GPL-3.0-or-later
//! What the plugin draws on the chart (design §8.2, §8.5), as pure
//! functions: the isochrones as a timed layer, the routes and the boat,
//! the chart button, and the marks and gates. Replacing a layer is the host's call and is done by the glue,
//! never faster than [`Throttle`] allows.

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
pub const ISOCHRONES: &str = "isochrones";
pub const ROUTE: &str = "route";
pub const LIMITS: &str = "limits";

const HOUR_MS: i64 = 3_600_000;
/// A label every this many hours.
const LABEL_EVERY_H: f64 = 6.0;
/// Points kept in a ring on the chart.
const MAX_RING_POINTS: usize = 200;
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
        if self.wait_s(now_s) > 0.0 {
            return false;
        }
        self.last = Some(now_s);
        true
    }

    /// How long until it may happen again (0: now).
    pub fn wait_s(&self, now_s: f64) -> f64 {
        match self.last {
            None => 0.0,
            Some(l) => (self.min_gap_s - (now_s - l)).max(0.0),
        }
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
    delta_s: f64,
    rings: Vec<Vec<LatLon>>,
}

/// The fronts of a run so far, thinned for the chart.
#[derive(Default)]
pub struct IsoLayer {
    fronts: Vec<Front>,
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

    /// A new front. The same time again replaces the last one (the engine
    /// shows a front more than once while it works).
    pub fn push(&mut self, iso: &Isochrone) {
        let f = Front {
            time_ms: iso.time_ms,
            delta_s: iso.delta_s,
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
            }
        }
    }

    /// One line for each ring of each front, with the time it is shown
    /// from and to.
    pub fn features(&self) -> Vec<TimedFeature> {
        let first_ms = match self.fronts.first() {
            Some(f) => f.time_ms,
            None => return Vec::new(),
        };
        let ramp = |i: usize| match i % 10 {
            0 => ColourRole::Ramp0,
            1 => ColourRole::Ramp1,
            2 => ColourRole::Ramp2,
            3 => ColourRole::Ramp3,
            4 => ColourRole::Ramp4,
            5 => ColourRole::Ramp5,
            6 => ColourRole::Ramp6,
            7 => ColourRole::Ramp7,
            8 => ColourRole::Ramp8,
            _ => ColourRole::Ramp9,
        };
        let hours = |ms: i64| (ms - first_ms) as f64 / HOUR_MS as f64;
        let mut out = Vec::new();
        for (i, f) in self.fronts.iter().enumerate() {
            let to_ms = match self.fronts.get(i + 1) {
                Some(n) => n.time_ms,
                None => f.time_ms + (f.delta_s * 1000.0) as i64,
            };
            let prev_h = if i == 0 {
                -1.0
            } else {
                hours(self.fronts[i - 1].time_ms)
            };
            let h = hours(f.time_ms);
            let label = ((h / LABEL_EVERY_H).floor() > (prev_h / LABEL_EVERY_H).floor()
                && h >= LABEL_EVERY_H)
                .then(|| format!("+{}h", ((h / LABEL_EVERY_H).floor() * LABEL_EVERY_H) as i64));
            for (k, ring) in f.rings.iter().enumerate() {
                out.push(TimedFeature {
                    feature: Feature {
                        id: None,
                        details: None,
                        role: ramp(i),
                        geometry: Geometry::Polyline(PolylineGeometry {
                            points: ring.iter().map(|p| wit(*p)).collect(),
                            width_mm: if label.is_some() { 0.5 } else { 0.25 },
                            style: LineStyle::Solid,
                            label: if k == 0 { label.clone() } else { None },
                        }),
                    },
                    from_ms: f.time_ms,
                    to_ms,
                });
            }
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
    let route = &f.summary.route;
    if route.len() < 2 {
        return Vec::new();
    }
    let id = f.letter.to_string();
    // the leg into point i is unchecked if point i says so
    let unchecked = |i: usize| route[i].depth_unchecked;
    let solid =
        |id: &str, pts: &[RoutePt]| lines(id, ColourRole::Primary, LineStyle::Solid, width_mm, pts);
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
    for (i, (w, nm)) in route.windows(2).zip(&legs).enumerate() {
        let (a, b) = (&w[0], &w[1]);
        let ms = b.time_ms - a.time_ms;
        let n = ((nm / step).ceil() as i64).clamp(1, ms.max(1));
        let course = ((b.lon_deg - a.lon_deg + 540.0).rem_euclid(360.0) - 180.0)
            * a.lat_deg.to_radians().cos();
        let course = course.atan2(b.lat_deg - a.lat_deg).to_degrees();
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

/// The routes on the chart, as a timed layer: the picked one bold and on
/// top, the others thin, each with its letter when there are several, and
/// a boat that moves along the picked one with the time bar.
pub fn routes_features(routes: &Routes) -> Vec<TimedFeature> {
    // The lines are there from before now (a route was found before now)
    // and from before the earliest leaving, without a step far in the past.
    let Some(since_ms) = routes
        .all()
        .iter()
        .map(|f| f.found_ms.min(f.summary.departure_ms))
        .min()
    else {
        return Vec::new();
    };
    let since_ms = (since_ms - 60_000).max(0);
    let always = |feature| TimedFeature {
        feature,
        from_ms: since_ms,
        to_ms: ALWAYS_MS,
    };
    let picked = routes.picked().map(|f| f.letter);
    let is_picked = |f: &Found| Some(f.letter) == picked;
    let mut order: Vec<&Found> = routes.all().iter().collect();
    order.sort_by_key(|f| is_picked(f));
    let mut out: Vec<TimedFeature> = order
        .iter()
        .flat_map(|f| route_lines(f, if is_picked(f) { PICKED_MM } else { OTHER_MM }))
        .map(always)
        .collect();
    if routes.all().len() > 1 {
        // apart from one another, though the routes run together
        for (i, f) in routes.all().iter().enumerate() {
            if let Some(at) = along(&f.summary.route, 0.24 + 0.105 * i as f64) {
                out.push(always(Feature {
                    id: None,
                    details: None,
                    role: ColourRole::Primary,
                    geometry: Geometry::Text(TextGeometry {
                        at,
                        text: f.letter.to_string(),
                    }),
                }));
            }
        }
    }
    if let Some(f) = routes.picked() {
        boat(&f.summary.route, &mut out);
    }
    out
}

/// The chart button that says when the boat arrives and opens the panel.
/// None with no routes.
pub fn routes_buttons(routes: &Routes) -> Vec<ChartButton> {
    let Some(f) = routes.picked() else {
        return Vec::new();
    };
    let n = routes.all().len();
    let label = match f.summary.arrival_ms {
        Some(at) => vec![
            Cell::Text(if n > 1 {
                text::routes_arrive(n, f.letter)
            } else {
                text::ARRIVE.to_string()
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
    vec![ChartButton {
        id: ROUTES_BUTTON.to_string(),
        label,
        level: if f.summary.arrival_ms.is_some() {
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
