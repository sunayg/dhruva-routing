// SPDX-License-Identifier: GPL-3.0-or-later
//! What the plugin draws on the chart (design §8.2, §8.5), as pure
//! functions: the isochrones as a timed layer, the route, and the marks
//! and gates. Replacing a layer is the host's call and is done by the glue,
//! never faster than [`Throttle`] allows.

use crate::job::RoutePt;
use dhruva_plugin_sdk::prelude::{
    ColourRole, Feature, Geometry, LatLon as WitLatLon, LineStyle, PolygonGeometry,
    PolylineGeometry, timed_layers::TimedFeature,
};
use isochrone::geo::{LatLon, gc_destination};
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

fn line(id: String, role: ColourRole, style: LineStyle, pts: &[&RoutePt]) -> Feature {
    Feature {
        id: Some(id),
        details: None,
        role,
        geometry: Geometry::Polyline(PolylineGeometry {
            points: pts
                .iter()
                .map(|p| WitLatLon {
                    lat_deg: p.lat_deg,
                    lon_deg: p.lon_deg,
                })
                .collect(),
            width_mm: 1.2,
            style,
            label: None,
        }),
    }
}

/// The route as lines in `primary`; legs whose depth could not be checked
/// are dashed in `caution`. The lines share their joints: no gap.
pub fn route_features(route: &[RoutePt]) -> Vec<Feature> {
    if route.len() < 2 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    // the leg into point i is dashed if point i says so
    let dashed = |i: usize| route[i].depth_unchecked;
    for i in 1..route.len() {
        let last = i + 1 == route.len();
        if last || dashed(i + 1) != dashed(i) {
            let pts: Vec<&RoutePt> = route[start..=i].iter().collect();
            let (role, style) = if dashed(i) {
                (ColourRole::Caution, LineStyle::Dash)
            } else {
                (ColourRole::Primary, LineStyle::Solid)
            };
            out.push(line(format!("route-{}", out.len()), role, style, &pts));
            start = i;
        }
    }
    out
}

/// A mark's no-go circle or a gate line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Circle { at: LatLon, radius_nm: f64 },
    Gate { a: LatLon, b: LatLon },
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
