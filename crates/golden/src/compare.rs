// SPDX-License-Identifier: GPL-3.0-or-later
//! The reference output and the comparison (design §9.3).
//!
//! Two sets of bounds are checked:
//!
//! - **the design's tolerances** ([`Report::design_failures`]): the arrival
//!   within max(1% of the passage, 10 min); the track within max(0.5 nm, 1%
//!   of its length) by Hausdorff distance; each isochrone within max(1 nm,
//!   1% of its distance from the start) with its area within 2%; an equal
//!   number of isochrones. These are what the port promises.
//! - **the tight bounds** ([`Report::tight_failures`]): what the port
//!   actually achieves (the same points to ~1e-10°, the same counts, the
//!   same arrival to the millisecond). They are there so that a regression
//!   shows long before the design's tolerances are touched. They are
//!   **never** widened to make a scenario pass.

use crate::json::{J, parse};
use crate::scenario::Scenario;
use isochrone::geo::{LatLon, gc_distance_nm};
use isochrone::result::Outcome;
use std::path::{Path, PathBuf};

/// Design §9.3.
pub const ARRIVAL_MIN_TOL_S: f64 = 600.0;
pub const ARRIVAL_REL_TOL: f64 = 0.01;
pub const TRACK_MIN_TOL_NM: f64 = 0.5;
pub const TRACK_REL_TOL: f64 = 0.01;
pub const ISO_MIN_TOL_NM: f64 = 1.0;
pub const ISO_REL_TOL: f64 = 0.01;
pub const AREA_REL_TOL: f64 = 0.02;

/// The tight bounds. The nine whole runs of Task A7 reached 1.0e-10° on
/// isochrone points (a few steps of the 2e-11° snap: `libm` and glibc differ
/// in the last bit now and then) and 4e-11° on the route; these sit about
/// one order above that.
pub const TIGHT_POINT_DEG: f64 = 1e-9;
pub const TIGHT_ARRIVAL_MS: i64 = 0;
/// A step length: the nine runs of A7 agreed to 1.1e-7 s.
pub const TIGHT_DELTA_S: f64 = 1e-5;

/// A recorded deviation of the port from the classic that is not a bug in
/// the port that was found: the isochrones are equal point for point up to
/// a place, then differ in a few points. The design's tolerances hold with a
/// wide margin; this holds the line where it is, so that it can only get
/// better. Every entry needs a reason in `crates/isochrone/PORTING.md`.
#[derive(Debug)]
pub struct Known {
    pub id: &'static str,
    /// No isochrone before this one may have a point more than
    /// [`TIGHT_POINT_DEG`] off (`None`: none at all).
    pub point_diff_from: Option<usize>,
    /// No isochrone before this one may differ in ring or point count
    /// (`None`: none at all).
    pub structure_diff_from: Option<usize>,
    /// The largest Hausdorff distance of any isochrone, nm, as recorded
    /// (rounded up a little).
    pub max_hausdorff_nm: f64,
}

#[derive(Debug)]
pub struct RefRing {
    pub inverted: bool,
    pub points: Vec<(f64, f64)>,
}

#[derive(Debug)]
pub struct RefIso {
    pub time_ms: i64,
    pub delta_s: f64,
    pub rings: Vec<RefRing>,
}

#[derive(Debug)]
pub struct RefPoint {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub time_ms: i64,
    pub depth: u32,
    /// Running counts along the route, as the classic keeps them.
    pub tacks: u32,
    pub jibes: u32,
    pub sail_plan_changes: u32,
}

/// What the classic runner printed for a scenario.
#[derive(Debug)]
pub struct Reference {
    pub reached: bool,
    pub arrival_ms: Option<i64>,
    pub departure_ms: i64,
    pub isochrones: Vec<RefIso>,
    pub route: Vec<RefPoint>,
    /// The `provenance` object, as text (upstream commit, compiler, flags).
    pub provenance: String,
}

impl Reference {
    /// `golden/ID.json`, or `golden/ID.json.gz` when it was big.
    pub fn path(golden_dir: &Path, id: &str) -> Option<PathBuf> {
        ["json", "json.gz"]
            .iter()
            .map(|e| golden_dir.join(format!("{id}.{e}")))
            .find(|p| p.exists())
    }

    pub fn load(golden_dir: &Path, id: &str) -> Result<Reference, String> {
        let path = Reference::path(golden_dir, id).ok_or_else(|| {
            format!(
                "no reference output for {id}: {} is missing (regenerate with reference/run-golden.sh)",
                golden_dir.join(format!("{id}.json[.gz]")).display()
            )
        })?;
        let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = if path.extension().is_some_and(|e| e == "gz") {
            use std::io::Read;
            let mut s = String::new();
            flate2::read::GzDecoder::new(raw.as_slice())
                .read_to_string(&mut s)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            s
        } else {
            String::from_utf8(raw).map_err(|e| format!("{}: {e}", path.display()))?
        };
        Ok(Reference::from_json(&parse(&text)))
    }

    pub fn from_json(j: &J) -> Reference {
        let isochrones = j
            .get("isochrones")
            .arr()
            .iter()
            .map(|iso| RefIso {
                time_ms: iso.f("time_ms") as i64,
                delta_s: iso.f("delta_s"),
                rings: iso
                    .get("rings")
                    .arr()
                    .iter()
                    .map(|r| RefRing {
                        inverted: r.get("inverted").bool_or(false),
                        points: r
                            .get("points")
                            .arr()
                            .iter()
                            .map(|p| {
                                let p = p.arr();
                                (
                                    p[0].num().unwrap_or(f64::NAN),
                                    p[1].num().unwrap_or(f64::NAN),
                                )
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        let route = j
            .get("route")
            .arr()
            .iter()
            .map(|p| RefPoint {
                lat_deg: p.f("lat"),
                lon_deg: p.f("lon"),
                time_ms: p.f("time_ms") as i64,
                depth: p.f("depth") as u32,
                tacks: p.f("tacks") as u32,
                jibes: p.f("jibes") as u32,
                sail_plan_changes: p.f("spc") as u32,
            })
            .collect();
        let reached = j.get("reached_destination").bool_or(false);
        let arrival = j.f("arrival_ms");
        let prov = j.get("provenance");
        Reference {
            reached,
            arrival_ms: if reached && arrival >= 0.0 {
                Some(arrival as i64)
            } else {
                None
            },
            departure_ms: j.f("departure_ms") as i64,
            isochrones,
            route,
            provenance: if matches!(prov, J::Obj(_)) {
                format!(
                    "upstream {}, {}, flags {}",
                    prov.get("upstream_commit").str(),
                    prov.get("compiler").str(),
                    prov.get("flags").str()
                )
            } else {
                String::new()
            },
        }
    }
}

// ------------------------------------------------------------ geometry ----

type Xy = (f64, f64);

/// Points on a plane in nautical miles, about a place (1° of latitude is 60
/// nm). Good to a fraction of a percent over the 100 nm of a scenario, which
/// is far finer than the tolerances it serves.
struct Plane {
    lat0: f64,
    lon0: f64,
    k: f64,
}

impl Plane {
    fn new(lat0: f64, lon0: f64) -> Plane {
        Plane {
            lat0,
            lon0,
            k: lat0.to_radians().cos(),
        }
    }
    fn xy(&self, lat: f64, lon: f64) -> Xy {
        ((lon - self.lon0) * self.k * 60.0, (lat - self.lat0) * 60.0)
    }
}

fn dist_to_segment(p: Xy, a: Xy, b: Xy) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (cx, cy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt()
}

/// A set of loops (or one open line) as segments; a loop of one point is a
/// point.
struct Lines {
    pts: Vec<Xy>,
    /// (first, last) index of each part, and whether it closes.
    parts: Vec<(usize, usize, bool)>,
}

impl Lines {
    fn open(pts: Vec<Xy>) -> Lines {
        let n = pts.len();
        Lines {
            pts,
            parts: if n == 0 {
                vec![]
            } else {
                vec![(0, n - 1, false)]
            },
        }
    }
    fn dist_from(&self, p: Xy) -> f64 {
        let mut best = f64::INFINITY;
        for &(s, e, closed) in &self.parts {
            if s == e {
                let q = self.pts[s];
                best = best.min(((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt());
                continue;
            }
            for i in s..e {
                best = best.min(dist_to_segment(p, self.pts[i], self.pts[i + 1]));
            }
            if closed {
                best = best.min(dist_to_segment(p, self.pts[e], self.pts[s]));
            }
        }
        best
    }
}

/// Largest distance from a vertex of one set to the lines of the other, both
/// ways (the Hausdorff distance of two polylines, vertex to segment).
fn hausdorff(a: &Lines, b: &Lines) -> f64 {
    let ab = a.pts.iter().map(|&p| b.dist_from(p)).fold(0.0, f64::max);
    let ba = b.pts.iter().map(|&p| a.dist_from(p)).fold(0.0, f64::max);
    ab.max(ba)
}

fn shoelace(pts: &[Xy]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        s += a.0 * b.1 - b.0 * a.1;
    }
    (s / 2.0).abs()
}

/// A ring's points, as the engine and the reference both give them.
struct IsoShape {
    rings: Vec<(bool, Vec<(f64, f64)>)>,
}

impl IsoShape {
    fn mine(i: &isochrone::result::Isochrone) -> IsoShape {
        IsoShape {
            rings: i
                .rings
                .iter()
                .map(|r| {
                    (
                        r.inverted,
                        r.points.iter().map(|p| (p.lat_deg, p.lon_deg)).collect(),
                    )
                })
                .collect(),
        }
    }
    fn theirs(i: &RefIso) -> IsoShape {
        IsoShape {
            rings: i
                .rings
                .iter()
                .map(|r| (r.inverted, r.points.clone()))
                .collect(),
        }
    }
    fn lines(&self, pl: &Plane) -> Lines {
        let mut pts = Vec::new();
        let mut parts = Vec::new();
        for (_, r) in &self.rings {
            if r.is_empty() {
                continue;
            }
            let s = pts.len();
            pts.extend(r.iter().map(|&(la, lo)| pl.xy(la, lo)));
            parts.push((s, pts.len() - 1, true));
        }
        Lines { pts, parts }
    }
    /// Area inside the rings, minus the holes, nm².
    fn area_nm2(&self, pl: &Plane) -> f64 {
        self.rings
            .iter()
            .map(|(hole, r)| {
                let pts: Vec<Xy> = r.iter().map(|&(la, lo)| pl.xy(la, lo)).collect();
                let a = shoelace(&pts);
                if *hole { -a } else { a }
            })
            .sum()
    }
    fn max_dist_from_nm(&self, start: LatLon) -> f64 {
        self.rings
            .iter()
            .flat_map(|(_, r)| r.iter())
            .map(|&(la, lo)| {
                gc_distance_nm(
                    start,
                    LatLon {
                        lat_deg: la,
                        lon_deg: lo,
                    },
                )
            })
            .fold(0.0, f64::max)
    }
}

// -------------------------------------------------------------- report ----

/// How the two outputs compare: the numbers, whatever the bounds say.
#[derive(Debug, Default)]
pub struct Report {
    pub id: String,
    /// (Rust, classic)
    pub isochrone_counts: (usize, usize),
    pub reached: (bool, bool),
    /// Rust arrival − classic arrival, ms; `None` when either did not
    /// arrive.
    pub arrival_diff_ms: Option<i64>,
    pub arrival_tol_s: f64,
    /// Hausdorff distance of the two tracks, nm, and its bound.
    pub track_hausdorff_nm: f64,
    pub track_tol_nm: f64,
    /// Largest Hausdorff distance over isochrones, and the one whose
    /// distance is the biggest part of its bound (index, distance, bound).
    pub max_iso_hausdorff_nm: f64,
    pub worst_iso: Option<(usize, f64, f64)>,
    /// Largest relative difference of an isochrone's area.
    pub max_area_rel: f64,
    /// First isochrone that is outside the design's tolerances, and why.
    pub first_design_failure: Option<(usize, String)>,
    // ---- the tight side ----
    /// First isochrone whose time, ring count or point count differs.
    pub structure_diff: Option<(usize, String)>,
    /// Largest difference of any point of any isochrone, degrees (over the
    /// isochrones with the same structure).
    pub max_point_diff_deg: f64,
    /// Largest difference of a step length (`delta_s`), seconds.
    pub max_delta_diff_s: f64,
    /// First isochrone with a point further off than [`TIGHT_POINT_DEG`].
    pub first_point_diff: Option<(usize, f64)>,
    pub route_len: (usize, usize),
    pub max_route_diff_deg: f64,
    pub route_time_diffs: usize,
    pub route_depth_diffs: usize,
    /// Route points where the Rust flag and the classic's count step
    /// disagree: tack, jibe, sail plan change.
    pub route_event_diffs: [usize; 3],
    /// How many of the Rust isochrones have a hole.
    pub holes: usize,
}

impl Report {
    /// What is outside design §9.3. Empty when the port is within it.
    pub fn design_failures(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.isochrone_counts.0 != self.isochrone_counts.1 {
            v.push(format!(
                "number of isochrones: {} (Rust) vs {} (classic)",
                self.isochrone_counts.0, self.isochrone_counts.1
            ));
        }
        if self.reached.0 != self.reached.1 {
            v.push(format!(
                "reached the end: {} (Rust) vs {} (classic)",
                self.reached.0, self.reached.1
            ));
        }
        if let Some(d) = self.arrival_diff_ms
            && (d as f64 / 1000.0).abs() > self.arrival_tol_s
        {
            v.push(format!(
                "arrival differs by {:.1} s, bound {:.1} s",
                d as f64 / 1000.0,
                self.arrival_tol_s
            ));
        }
        if self.track_hausdorff_nm > self.track_tol_nm {
            v.push(format!(
                "track Hausdorff distance {:.4} nm, bound {:.4} nm",
                self.track_hausdorff_nm, self.track_tol_nm
            ));
        }
        if let Some((k, why)) = &self.first_design_failure {
            v.push(format!("first diverging step is isochrone {k}: {why}"));
        }
        v
    }

    /// What is outside the tight bounds. Empty when the port still agrees
    /// as closely as it did. A scenario with a [`Known`] deviation is held
    /// to what was recorded for it instead of point-for-point equality; if
    /// it now agrees exactly, that is a failure too (delete the entry).
    pub fn tight_failures(&self, known: Option<&Known>) -> Vec<String> {
        let mut v = Vec::new();
        match known {
            None => {
                if let Some((k, why)) = &self.structure_diff {
                    v.push(format!("isochrone {k}: {why}"));
                }
                if let Some((k, d)) = self.first_point_diff {
                    v.push(format!(
                        "isochrone {k}: a point is {d:e}° off (bound {TIGHT_POINT_DEG:e}°; largest {:e}°)",
                        self.max_point_diff_deg
                    ));
                }
            }
            Some(kn) => {
                let early = |found: Option<usize>, from: Option<usize>| match (found, from) {
                    (Some(f), Some(from)) => f < from,
                    (Some(_), None) => true,
                    _ => false,
                };
                if early(
                    self.structure_diff.as_ref().map(|d| d.0),
                    kn.structure_diff_from,
                ) {
                    v.push(format!(
                        "structure differs earlier than recorded (isochrone {:?}, recorded from {:?}): {:?}",
                        self.structure_diff.as_ref().map(|d| d.0),
                        kn.structure_diff_from,
                        self.structure_diff
                    ));
                }
                if early(self.first_point_diff.map(|d| d.0), kn.point_diff_from) {
                    v.push(format!(
                        "a point is off earlier than recorded (isochrone {:?}, recorded from {:?})",
                        self.first_point_diff, kn.point_diff_from
                    ));
                }
                if self.max_iso_hausdorff_nm > kn.max_hausdorff_nm {
                    v.push(format!(
                        "isochrone Hausdorff distance {:e} nm, recorded bound {:e} nm",
                        self.max_iso_hausdorff_nm, kn.max_hausdorff_nm
                    ));
                }
                if self.max_iso_hausdorff_nm * 2.0 < kn.max_hausdorff_nm {
                    v.push(format!(
                        "tighten this KNOWN entry: isochrone Hausdorff distance is {:e} nm, recorded bound {:e} nm is more than twice that",
                        self.max_iso_hausdorff_nm, kn.max_hausdorff_nm
                    ));
                }
                if self.structure_diff.is_none() && self.first_point_diff.is_none() {
                    v.push(
                        "this scenario now agrees point for point: remove its KNOWN entry".into(),
                    );
                }
            }
        }
        if let Some(d) = self.arrival_diff_ms
            && d.abs() > TIGHT_ARRIVAL_MS
        {
            v.push(format!("arrival differs by {d} ms"));
        }
        if self.max_delta_diff_s > TIGHT_DELTA_S {
            v.push(format!(
                "a step length is {:e} s off (bound {TIGHT_DELTA_S:e} s)",
                self.max_delta_diff_s
            ));
        }
        if self.route_len.0 != self.route_len.1 {
            v.push(format!(
                "route length {} (Rust) vs {} (classic)",
                self.route_len.0, self.route_len.1
            ));
        }
        if self.max_route_diff_deg > TIGHT_POINT_DEG {
            v.push(format!(
                "a route point is {:e}° off (bound {TIGHT_POINT_DEG:e}°)",
                self.max_route_diff_deg
            ));
        }
        if self.route_time_diffs > 0 {
            v.push(format!("{} route times differ", self.route_time_diffs));
        }
        for (n, what) in self
            .route_event_diffs
            .iter()
            .zip(["tack", "jibe", "sail plan change"])
        {
            if *n > 0 {
                v.push(format!("{n} route points differ in the {what} flag"));
            }
        }
        if self.route_depth_diffs > 0 {
            v.push(format!("{} route depths differ", self.route_depth_diffs));
        }
        v
    }

    /// One line: how close the two are.
    pub fn summary(&self) -> String {
        format!(
            "{}: {} isochrones, {} holes; points {:.1e}° ; route {:.1e}° ({} points); arrival {} ms; \
             track {:.2e} nm (bound {:.2}); isochrones {:.2e} nm (worst bound used {}); area {:.1e}",
            self.id,
            self.isochrone_counts.0,
            self.holes,
            self.max_point_diff_deg,
            self.max_route_diff_deg,
            self.route_len.0,
            self.arrival_diff_ms
                .map_or("n/a".to_string(), |d| d.to_string()),
            self.track_hausdorff_nm,
            self.track_tol_nm,
            self.max_iso_hausdorff_nm,
            self.worst_iso
                .map_or("n/a".to_string(), |(_, d, b)| format!("{:.1e}", d / b)),
            self.max_area_rel,
        )
    }
}

/// Compares a run with the classic's output for the same scenario.
pub fn compare(sc: &Scenario, out: &Outcome, r: &Reference) -> Report {
    let start = LatLon {
        lat_deg: sc.json.get("start").f("lat"),
        lon_deg: sc.json.get("start").f("lon"),
    };
    let pl = Plane::new(start.lat_deg, start.lon_deg);
    let mut rep = Report {
        id: sc.id.clone(),
        isochrone_counts: (out.isochrones.len(), r.isochrones.len()),
        reached: (out.arrival_ms.is_some(), r.arrival_ms.is_some()),
        route_len: (out.route.len(), r.route.len()),
        ..Report::default()
    };

    // ---- arrival ----
    if let (Some(a), Some(b)) = (out.arrival_ms, r.arrival_ms) {
        rep.arrival_diff_ms = Some(a - b);
        let passage_s = (b - r.departure_ms) as f64 / 1000.0;
        rep.arrival_tol_s = (ARRIVAL_REL_TOL * passage_s).max(ARRIVAL_MIN_TOL_S);
    }

    // ---- track ----
    let mine: Vec<Xy> = out
        .route
        .iter()
        .map(|p| pl.xy(p.at.lat_deg, p.at.lon_deg))
        .collect();
    let theirs: Vec<Xy> = r
        .route
        .iter()
        .map(|p| pl.xy(p.lat_deg, p.lon_deg))
        .collect();
    let length: f64 = theirs
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    rep.track_tol_nm = (TRACK_REL_TOL * length).max(TRACK_MIN_TOL_NM);
    rep.track_hausdorff_nm = if mine.is_empty() || theirs.is_empty() {
        f64::INFINITY
    } else {
        hausdorff(&Lines::open(mine), &Lines::open(theirs))
    };
    for (m, t) in out.route.iter().zip(&r.route) {
        let dd = (m.at.lat_deg - t.lat_deg)
            .abs()
            .max((m.at.lon_deg - t.lon_deg).abs());
        rep.max_route_diff_deg = rep.max_route_diff_deg.max(dd);
        if m.time_ms != t.time_ms {
            rep.route_time_diffs += 1;
        }
        if m.depth != t.depth {
            rep.route_depth_diffs += 1;
        }
    }
    // the classic counts along the route; a step of the count into a point is
    // the Rust flag "the leg into this point ...". The first point has none.
    for (i, (m, t)) in out.route.iter().zip(&r.route).enumerate() {
        let (pt, pj, ps) = if i == 0 {
            (0, 0, 0)
        } else {
            let q = &r.route[i - 1];
            (q.tacks, q.jibes, q.sail_plan_changes)
        };
        let theirs = [t.tacks > pt, t.jibes > pj, t.sail_plan_changes > ps];
        let mine = [m.tacked, m.jibed, m.sail_plan_changed];
        for k in 0..3 {
            if mine[k] != theirs[k] {
                rep.route_event_diffs[k] += 1;
            }
        }
    }

    // ---- isochrones ----
    for (k, (mi, ti)) in out.isochrones.iter().zip(&r.isochrones).enumerate() {
        let (ms, ts) = (IsoShape::mine(mi), IsoShape::theirs(ti));
        if ms.rings.iter().any(|(h, _)| *h) {
            rep.holes += 1;
        }
        let tol = (ISO_REL_TOL * ts.max_dist_from_nm(start)).max(ISO_MIN_TOL_NM);
        let h = hausdorff(&ms.lines(&pl), &ts.lines(&pl));
        rep.max_iso_hausdorff_nm = rep.max_iso_hausdorff_nm.max(h);
        if rep.worst_iso.is_none_or(|(_, d, b)| h / tol > d / b) {
            rep.worst_iso = Some((k, h, tol));
        }
        let (am, at) = (ms.area_nm2(&pl), ts.area_nm2(&pl));
        let area_rel = if at.abs() > 1e-9 {
            (am - at).abs() / at.abs()
        } else if am.abs() > 1e-9 {
            f64::INFINITY
        } else {
            0.0
        };
        rep.max_area_rel = rep.max_area_rel.max(area_rel);
        if rep.first_design_failure.is_none() {
            let why = if h.is_nan() || h > tol {
                Some(format!("Hausdorff distance {h:.4} nm, bound {tol:.4} nm"))
            } else if area_rel > AREA_REL_TOL || area_rel.is_nan() {
                Some(format!(
                    "area {am:.3} nm² vs {at:.3} nm² ({:.2}% off, bound {:.0}%)",
                    area_rel * 100.0,
                    AREA_REL_TOL * 100.0
                ))
            } else {
                None
            };
            if let Some(w) = why {
                rep.first_design_failure = Some((k, w));
            }
        }
        // the tight side: the same structure, point for point
        rep.max_delta_diff_s = rep.max_delta_diff_s.max((mi.delta_s - ti.delta_s).abs());
        let why = if mi.time_ms != ti.time_ms {
            Some(format!("time {} vs {}", mi.time_ms, ti.time_ms))
        } else if mi.rings.len() != ti.rings.len() {
            Some(format!("{} rings vs {}", mi.rings.len(), ti.rings.len()))
        } else {
            let mut why = None;
            for (i, (mr, tr)) in mi.rings.iter().zip(&ti.rings).enumerate() {
                if mr.points.len() != tr.points.len() {
                    why = Some(format!(
                        "ring {i}: {} points vs {}",
                        mr.points.len(),
                        tr.points.len()
                    ));
                    break;
                }
                if mr.inverted != tr.inverted {
                    why = Some(format!("ring {i}: inverted differs"));
                    break;
                }
                for (p, q) in mr.points.iter().zip(&tr.points) {
                    let dd = (p.lat_deg - q.0).abs().max((p.lon_deg - q.1).abs());
                    rep.max_point_diff_deg = rep.max_point_diff_deg.max(dd);
                    if dd > TIGHT_POINT_DEG && rep.first_point_diff.is_none() {
                        rep.first_point_diff = Some((k, dd));
                    }
                }
            }
            why
        };
        if let Some(w) = why
            && rep.structure_diff.is_none()
        {
            rep.structure_diff = Some((k, w));
        }
    }
    if rep.first_design_failure.is_none() && rep.isochrone_counts.0 != rep.isochrone_counts.1 {
        let k = rep.isochrone_counts.0.min(rep.isochrone_counts.1);
        rep.first_design_failure = Some((k, "one run stops here, the other goes on".into()));
    }
    rep
}

// ------------------------------------------------------------- the diff ----

fn rings_json(rings: &[(bool, Vec<(f64, f64)>)]) -> String {
    let rs: Vec<String> = rings
        .iter()
        .map(|(inv, pts)| {
            let ps: Vec<String> = pts.iter().map(|(a, b)| format!("[{a:?},{b:?}]")).collect();
            format!("{{\"inverted\":{inv},\"points\":[{}]}}", ps.join(","))
        })
        .collect();
    format!("[{}]", rs.join(",\n "))
}

/// Writes both fronts at the first isochrone that diverged (design or
/// tight) and both routes, into `dir/ID/`, for a failed comparison. Returns
/// the folder.
pub fn write_diff(dir: &Path, rep: &Report, out: &Outcome, r: &Reference) -> Option<PathBuf> {
    let d = dir.join(&rep.id);
    std::fs::create_dir_all(&d).ok()?;
    // the earliest isochrone that is off in any way
    let k = [
        rep.first_design_failure.as_ref().map(|(k, _)| *k),
        rep.structure_diff.as_ref().map(|(k, _)| *k),
        rep.first_point_diff.map(|(k, _)| k),
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(0);
    if let Some(i) = out.isochrones.get(k) {
        std::fs::write(
            d.join(format!("isochrone-{k}-rust.json")),
            rings_json(&IsoShape::mine(i).rings),
        )
        .ok()?;
    }
    if let Some(i) = r.isochrones.get(k) {
        std::fs::write(
            d.join(format!("isochrone-{k}-classic.json")),
            rings_json(&IsoShape::theirs(i).rings),
        )
        .ok()?;
    }
    let route = |pts: Vec<(f64, f64)>| rings_json(&[(false, pts)]);
    std::fs::write(
        d.join("route-rust.json"),
        route(
            out.route
                .iter()
                .map(|p| (p.at.lat_deg, p.at.lon_deg))
                .collect(),
        ),
    )
    .ok()?;
    std::fs::write(
        d.join("route-classic.json"),
        route(r.route.iter().map(|p| (p.lat_deg, p.lon_deg)).collect()),
    )
    .ok()?;
    let mut text = rep.summary();
    for f in rep
        .design_failures()
        .into_iter()
        .chain(rep.tight_failures(None))
    {
        text.push_str("\n  ");
        text.push_str(&f);
    }
    std::fs::write(d.join("report.txt"), text).ok()?;
    Some(d)
}
