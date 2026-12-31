// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §6, §9.4, gap G17); no upstream
// code.

//! A fake chart engine for tests (the testkit's fake `chart-query`, G13).
//!
//! [`FakeHazards`] answers `check-segments` and the safety mask from a small
//! GeoJSON file, with exact geometry (no sampling along a leg), in a flat
//! frame round each leg (1° of latitude is 60 nm). It is for tests and is
//! behind the `test-hazards` feature. The rules are the ones of design §6:
//!
//! * classes, worst first: **land**, **shallow**, **unknown**, **clear**;
//! * `first_failure` is the first point along the leg (from `from`) where
//!   the class reported begins: the entry into the land, the shoal or the
//!   clearance of a danger, or where the chart stops;
//! * clearance (`CheckOptions::clearance_m`) is kept from land and from
//!   point dangers;
//! * **base-map land** (`"source":"basemap"`) is kept at least 2 nm off
//!   whatever the setting;
//! * water outside every `coverage` polygon is **unknown** (raster or base
//!   map only). A file with no coverage polygon at all is charted
//!   everywhere.
//!
//! The mask marks a cell `Open` only if nothing in the file can touch the
//! cell (clearance included) and the cell is wholly inside one coverage
//! polygon; `Land` only if the cell lies wholly inside a land polygon. A
//! cell not wholly inside a coverage polygon is `OpenUncharted` if no land
//! is within max(2 nm, the clearance) of it, else `Check`.
//!
//! # The file
//!
//! A `FeatureCollection`; coordinates are `[lon, lat]`; the `properties`
//! say what a feature is:
//!
//! | `kind` | geometry | other properties |
//! |---|---|---|
//! | `"land"` | Polygon, MultiPolygon | `"source"`: `"vector"` (default) or `"basemap"` |
//! | `"depth"` | Polygon, MultiPolygon | `"drval1_m"`: the shallow bound; shallow when under the depth asked |
//! | `"danger"` | Point, MultiPoint | `"depth_m"` (none: always a danger), `"radius_m"` (default 50) |
//! | `"coverage"` | Polygon, MultiPolygon | a vector chart with depths |
//!
//! Rings after the first of a polygon are holes. The reader is a few
//! lines of its own (no dependency): it refuses text over 8 MiB or nested
//! deeper than 64.

use crate::geo::LatLon;
use crate::hazards::{
    Cell, CheckOptions, Hazards, MaskRequest, Segment, SegmentCheck, SegmentClass,
};
use crate::mask::{MAX_MASK_CELLS, Mask};
use libm::{cos, hypot, sqrt};

const NM_PER_DEG: f64 = 60.0;
const M_PER_NM: f64 = 1852.0;
/// Base-map land is kept at least this far off (design §6.3).
const BASEMAP_CLEARANCE_NM: f64 = 2.0;
const MAX_TEXT: usize = 8 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

// -------------------------------------------------------------- JSON ----

#[derive(Clone, Debug)]
enum Json {
    /// `true`, `false` and `null`: nothing here reads them.
    Other,
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(o) => o.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn num(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
    fn str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn err<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("GeoJSON: {what} at byte {}", self.i))
    }
    fn eat(&mut self, c: u8) -> Result<(), String> {
        if self.b.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            self.err(&format!("expected '{}'", c as char))
        }
    }
    fn word(&mut self, w: &str, v: Json) -> Result<Json, String> {
        if self.b[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Ok(v)
        } else {
            self.err("unexpected text")
        }
    }
    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return self.err("nested too deep");
        }
        self.ws();
        match self.b.get(self.i) {
            None => self.err("the text ends early"),
            Some(b'{') => {
                self.i += 1;
                let mut o = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Json::Obj(o));
                }
                loop {
                    self.ws();
                    let k = self.string()?;
                    self.ws();
                    self.eat(b':')?;
                    let v = self.value(depth + 1)?;
                    o.push((k, v));
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(Json::Obj(o));
                        }
                        _ => return self.err("expected ',' or '}'"),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Json::Arr(a));
                }
                loop {
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Json::Arr(a));
                        }
                        _ => return self.err("expected ',' or ']'"),
                    }
                }
            }
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.word("true", Json::Other),
            Some(b'f') => self.word("false", Json::Other),
            Some(b'n') => self.word("null", Json::Other),
            Some(_) => {
                let start = self.i;
                while self.i < self.b.len()
                    && matches!(
                        self.b[self.i],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.i += 1;
                }
                let text = std::str::from_utf8(&self.b[start..self.i]).unwrap_or("");
                match text.parse::<f64>() {
                    Ok(n) if n.is_finite() => Ok(Json::Num(n)),
                    _ => {
                        self.i = start;
                        self.err("not a number")
                    }
                }
            }
        }
    }
    fn string(&mut self) -> Result<String, String> {
        self.eat(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.i) else {
                return self.err("a string does not end");
            };
            self.i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let Some(&e) = self.b.get(self.i) else {
                        return self.err("a string does not end");
                    };
                    self.i += 1;
                    match e {
                        b'"' | b'\\' | b'/' => out.push(e),
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'b' | b'f' => out.push(b' '),
                        b'u' => {
                            let hex = self.b.get(self.i..self.i + 4).unwrap_or(&[]);
                            let code = std::str::from_utf8(hex)
                                .ok()
                                .and_then(|h| u32::from_str_radix(h, 16).ok())
                                .and_then(char::from_u32);
                            let Some(ch) = code else {
                                return self.err("a bad \\u escape");
                            };
                            self.i += 4;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return self.err("a bad escape"),
                    }
                }
                _ => out.push(c),
            }
        }
        String::from_utf8(out).or_else(|_| self.err("a string is not UTF-8"))
    }
}

fn parse_json(text: &str) -> Result<Json, String> {
    if text.len() > MAX_TEXT {
        return Err("GeoJSON: the text is over 8 MiB".to_string());
    }
    let mut r = Reader {
        b: text.as_bytes(),
        i: 0,
    };
    let v = r.value(0)?;
    r.ws();
    if r.i != r.b.len() {
        return r.err("text after the end");
    }
    Ok(v)
}

// ---------------------------------------------------------- features ----

type Pt = (f64, f64); // (lat, lon)

#[derive(Clone, Debug)]
struct Poly {
    rings: Vec<Vec<Pt>>,
    /// south, west, north, east
    bbox: [f64; 4],
}

#[derive(Clone, Debug)]
enum Kind {
    Land { basemap: bool },
    Depth { drval1_m: f64 },
    Danger { depth_m: Option<f64>, radius_m: f64 },
    Coverage,
}

#[derive(Clone, Debug)]
struct Feature {
    kind: Kind,
    polys: Vec<Poly>,
    points: Vec<Pt>,
}

/// A fake chart engine, from a GeoJSON file (see the module docs).
#[derive(Clone, Debug, Default)]
pub struct FakeHazards {
    features: Vec<Feature>,
    has_coverage: bool,
    safety_depth_m: Option<f64>,
}

fn position(j: &Json) -> Result<Pt, String> {
    let a = j.arr().ok_or("GeoJSON: a position is not a list")?;
    match (a.first().and_then(Json::num), a.get(1).and_then(Json::num)) {
        (Some(lon), Some(lat)) if lat.abs() <= 90.0 && lon.abs() <= 360.0 => Ok((lat, lon)),
        _ => Err("GeoJSON: a position is not [lon, lat]".to_string()),
    }
}

fn polygon(j: &Json) -> Result<Poly, String> {
    let rings_j = j.arr().ok_or("GeoJSON: a polygon is not a list of rings")?;
    if rings_j.is_empty() {
        return Err("GeoJSON: a polygon has no ring".to_string());
    }
    let mut rings = Vec::new();
    let mut bbox = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for r in rings_j {
        let pts_j = r.arr().ok_or("GeoJSON: a ring is not a list")?;
        let mut pts: Vec<Pt> = pts_j.iter().map(position).collect::<Result<_, _>>()?;
        if pts.len() >= 2 && pts.first() == pts.last() {
            pts.pop();
        }
        if pts.len() < 3 {
            return Err("GeoJSON: a ring has fewer than 3 points".to_string());
        }
        for &(la, lo) in &pts {
            bbox[0] = bbox[0].min(la);
            bbox[1] = bbox[1].min(lo);
            bbox[2] = bbox[2].max(la);
            bbox[3] = bbox[3].max(lo);
        }
        rings.push(pts);
    }
    Ok(Poly { rings, bbox })
}

impl FakeHazards {
    /// Reads the file. A feature that is not understood is an error naming
    /// what is wrong: a fake that skipped it would answer "clear".
    pub fn from_geojson(text: &str) -> Result<FakeHazards, String> {
        let root = parse_json(text)?;
        let feats = root
            .get("features")
            .and_then(Json::arr)
            .ok_or("GeoJSON: no \"features\" list")?;
        let mut out = FakeHazards::default();
        for (n, f) in feats.iter().enumerate() {
            let props = f.get("properties");
            let prop = |k: &str| props.and_then(|p| p.get(k));
            let kind_name = prop("kind")
                .and_then(Json::str)
                .ok_or(format!("GeoJSON: feature {n} has no \"kind\""))?;
            let geom = f
                .get("geometry")
                .ok_or(format!("GeoJSON: feature {n} has no geometry"))?;
            let gtype = geom.get("type").and_then(Json::str).unwrap_or("");
            let coords = geom
                .get("coordinates")
                .ok_or(format!("GeoJSON: feature {n} has no coordinates"))?;
            let kind = match kind_name {
                "land" => Kind::Land {
                    basemap: prop("source").and_then(Json::str) == Some("basemap"),
                },
                "depth" => Kind::Depth {
                    drval1_m: prop("drval1_m")
                        .and_then(Json::num)
                        .ok_or(format!("GeoJSON: depth feature {n} has no \"drval1_m\""))?,
                },
                "danger" => Kind::Danger {
                    depth_m: prop("depth_m").and_then(Json::num),
                    radius_m: prop("radius_m")
                        .and_then(Json::num)
                        .unwrap_or(50.0)
                        .max(0.0),
                },
                "coverage" => Kind::Coverage,
                other => return Err(format!("GeoJSON: feature {n} has kind \"{other}\"")),
            };
            let mut feat = Feature {
                kind,
                polys: Vec::new(),
                points: Vec::new(),
            };
            match (&feat.kind, gtype) {
                (Kind::Danger { .. }, "Point") => feat.points.push(position(coords)?),
                (Kind::Danger { .. }, "MultiPoint") => {
                    for p in coords.arr().ok_or("GeoJSON: MultiPoint is not a list")? {
                        feat.points.push(position(p)?);
                    }
                }
                (Kind::Danger { .. }, _) => {
                    return Err(format!("GeoJSON: danger feature {n} is not a point"));
                }
                (_, "Polygon") => feat.polys.push(polygon(coords)?),
                (_, "MultiPolygon") => {
                    for p in coords.arr().ok_or("GeoJSON: MultiPolygon is not a list")? {
                        feat.polys.push(polygon(p)?);
                    }
                }
                _ => return Err(format!("GeoJSON: feature {n} is not a polygon")),
            }
            out.has_coverage |= matches!(feat.kind, Kind::Coverage);
            out.features.push(feat);
        }
        Ok(out)
    }

    /// What the chart says its safety depth is ([`Hazards::safety_depth_m`]).
    pub fn with_safety_depth_m(mut self, m: f64) -> FakeHazards {
        self.safety_depth_m = Some(m);
        self
    }

    /// The nearest the leg comes to any land, nm (0 if it touches it).
    pub fn land_distance_nm(&self, s: Segment) -> f64 {
        let fr = Frame::new(s);
        let (p, q) = (fr.xy(s.from), fr.xy(s.to));
        let mut best = f64::INFINITY;
        for f in &self.features {
            if !matches!(f.kind, Kind::Land { .. }) {
                continue;
            }
            for poly in &f.polys {
                let ring_pts = fr.poly(poly);
                if inside(&ring_pts, p) {
                    return 0.0;
                }
                for ring in &ring_pts {
                    for i in 0..ring.len() {
                        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                        best = best.min(seg_seg_distance(p, q, a, b));
                    }
                }
            }
        }
        best
    }
}

// ---------------------------------------------------------- geometry ----

type V = (f64, f64);

/// A flat frame round a leg: x east and y north in nm.
struct Frame {
    lat0: f64,
    lon0: f64,
    kx: f64,
}

impl Frame {
    fn new(s: Segment) -> Frame {
        let lat0 = (s.from.lat_deg + s.to.lat_deg) / 2.0;
        Frame {
            lat0,
            lon0: s.from.lon_deg,
            kx: NM_PER_DEG * cos(lat0.to_radians()).max(0.01),
        }
    }
    fn xy(&self, p: LatLon) -> V {
        self.xy_pt((p.lat_deg, p.lon_deg))
    }
    fn xy_pt(&self, p: Pt) -> V {
        let mut dlon = p.1 - self.lon0;
        if dlon > 180.0 {
            dlon -= 360.0;
        } else if dlon < -180.0 {
            dlon += 360.0;
        }
        (dlon * self.kx, (p.0 - self.lat0) * NM_PER_DEG)
    }
    fn back(&self, v: V) -> LatLon {
        LatLon {
            lat_deg: self.lat0 + v.1 / NM_PER_DEG,
            lon_deg: self.lon0 + v.0 / self.kx,
        }
    }
    fn poly(&self, p: &Poly) -> Vec<Vec<V>> {
        p.rings
            .iter()
            .map(|r| r.iter().map(|&q| self.xy_pt(q)).collect())
            .collect()
    }
}

fn sub(a: V, b: V) -> V {
    (a.0 - b.0, a.1 - b.1)
}
fn cross(a: V, b: V) -> f64 {
    a.0 * b.1 - a.1 * b.0
}
fn dot(a: V, b: V) -> f64 {
    a.0 * b.0 + a.1 * b.1
}

/// Even-odd over every ring.
fn inside(rings: &[Vec<V>], p: V) -> bool {
    let mut inn = false;
    for ring in rings {
        let n = ring.len();
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            if (a.1 > p.1) != (b.1 > p.1) {
                let x = a.0 + (p.1 - a.1) * (b.0 - a.0) / (b.1 - a.1);
                if p.0 < x {
                    inn = !inn;
                }
            }
        }
    }
    inn
}

fn point_seg_distance(p: V, a: V, b: V) -> f64 {
    let ab = sub(b, a);
    let l2 = dot(ab, ab);
    let t = if l2 > 0.0 {
        (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let c = (a.0 + t * ab.0, a.1 + t * ab.1);
    hypot(p.0 - c.0, p.1 - c.1)
}

/// `t` in 0…1 where the leg `p + t·d` meets the segment `a b`.
fn seg_seg_t(p: V, d: V, a: V, b: V) -> Option<f64> {
    let e = sub(b, a);
    let den = cross(d, e);
    if den.abs() < 1e-18 {
        return None;
    }
    let ap = sub(a, p);
    let t = cross(ap, e) / den;
    let u = cross(ap, d) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
}

fn seg_seg_distance(p: V, q: V, a: V, b: V) -> f64 {
    if seg_seg_t(p, sub(q, p), a, b).is_some() {
        return 0.0;
    }
    point_seg_distance(p, a, b)
        .min(point_seg_distance(q, a, b))
        .min(point_seg_distance(a, p, q))
        .min(point_seg_distance(b, p, q))
}

/// The first `t` in 0…1 where the leg is within `r` of `c`.
fn circle_entry(p: V, d: V, c: V, r: f64) -> Option<f64> {
    let f = sub(p, c);
    let cc = dot(f, f) - r * r;
    if cc <= 0.0 {
        return Some(0.0);
    }
    let a = dot(d, d);
    if a <= 0.0 {
        return None;
    }
    let b = dot(f, d);
    let disc = b * b - a * cc;
    if disc < 0.0 {
        return None;
    }
    let t = (-b - sqrt(disc)) / a;
    (0.0..=1.0).contains(&t).then_some(t)
}

/// The first `t` where the leg is within `r` of the segment `a b`.
fn stadium_entry(p: V, d: V, a: V, b: V, r: f64) -> Option<f64> {
    if point_seg_distance(p, a, b) <= r {
        return Some(0.0);
    }
    let mut best: Option<f64> = None;
    let mut take = |t: Option<f64>| {
        if let Some(t) = t {
            best = Some(best.map_or(t, |x| x.min(t)));
        }
    };
    take(circle_entry(p, d, a, r));
    take(circle_entry(p, d, b, r));
    let e = sub(b, a);
    let len = hypot(e.0, e.1);
    if len > 0.0 {
        let n = (-e.1 / len * r, e.0 / len * r);
        for s in [1.0, -1.0] {
            let (a2, b2) = (
                (a.0 + s * n.0, a.1 + s * n.1),
                (b.0 + s * n.0, b.1 + s * n.1),
            );
            take(seg_seg_t(p, d, a2, b2));
        }
    }
    best
}

/// The first `t` where the leg is in the polygon or within `r` of it.
fn poly_entry(rings: &[Vec<V>], p: V, d: V, r: f64) -> Option<f64> {
    if inside(rings, p) {
        return Some(0.0);
    }
    let r = r.max(1e-7);
    let mut best: Option<f64> = None;
    for ring in rings {
        let n = ring.len();
        for i in 0..n {
            if let Some(t) = stadium_entry(p, d, ring[i], ring[(i + 1) % n], r) {
                best = Some(best.map_or(t, |x| x.min(t)));
            }
        }
    }
    best
}

fn bbox_near(b: &[f64; 4], lo: Pt, hi: Pt, margin_nm: f64) -> bool {
    // south, west, north, east; the margin in degrees of latitude, and
    // generously in longitude
    let m = margin_nm / NM_PER_DEG;
    let ml = m / cos(lo.0.abs().max(hi.0.abs()).min(89.0).to_radians());
    !(hi.0 + m < b[0] || lo.0 - m > b[2] || hi.1 + ml < b[1] || lo.1 - ml > b[3])
}

// ----------------------------------------------------------- answers ----

impl FakeHazards {
    fn check_one(&self, s: Segment, o: &CheckOptions) -> SegmentCheck {
        let fr = Frame::new(s);
        let (p, q) = (fr.xy(s.from), fr.xy(s.to));
        let d = sub(q, p);
        let clearance_nm = if o.clearance_m.is_finite() {
            (o.clearance_m / M_PER_NM).max(0.0)
        } else {
            0.0
        };
        let lo = (
            s.from.lat_deg.min(s.to.lat_deg),
            s.from.lon_deg.min(s.to.lon_deg),
        );
        let hi = (
            s.from.lat_deg.max(s.to.lat_deg),
            s.from.lon_deg.max(s.to.lon_deg),
        );
        let (mut land_t, mut shallow_t): (Option<f64>, Option<f64>) = (None, None);
        let min_t = |cur: Option<f64>, t: Option<f64>| match (cur, t) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, None) => a,
            (None, b) => b,
        };
        for f in &self.features {
            match &f.kind {
                Kind::Land { basemap } => {
                    let r = if *basemap {
                        clearance_nm.max(BASEMAP_CLEARANCE_NM)
                    } else {
                        clearance_nm
                    };
                    for poly in &f.polys {
                        if bbox_near(&poly.bbox, lo, hi, r) {
                            land_t = min_t(land_t, poly_entry(&fr.poly(poly), p, d, r));
                        }
                    }
                }
                Kind::Depth { drval1_m } if *drval1_m < o.min_depth_m => {
                    for poly in &f.polys {
                        if bbox_near(&poly.bbox, lo, hi, 0.0) {
                            shallow_t = min_t(shallow_t, poly_entry(&fr.poly(poly), p, d, 0.0));
                        }
                    }
                }
                Kind::Danger { depth_m, radius_m } if depth_m.is_none_or(|x| x < o.min_depth_m) => {
                    let r = clearance_nm.max(radius_m / M_PER_NM);
                    for &pt in &f.points {
                        shallow_t = min_t(shallow_t, circle_entry(p, d, fr.xy_pt(pt), r));
                    }
                }
                _ => {}
            }
        }
        let at = |t: f64| fr.back((p.0 + t * d.0, p.1 + t * d.1));
        if let Some(t) = land_t {
            return SegmentCheck {
                class: SegmentClass::Land,
                first_failure: Some(at(t)),
            };
        }
        if let Some(t) = shallow_t {
            return SegmentCheck {
                class: SegmentClass::Shallow,
                first_failure: Some(at(t)),
            };
        }
        if let Some(t) = self.uncovered_from(&fr, p, d) {
            return SegmentCheck {
                class: SegmentClass::Unknown,
                first_failure: Some(at(t)),
            };
        }
        SegmentCheck::CLEAR
    }

    /// Where the leg first leaves the charted water, if it does.
    fn uncovered_from(&self, fr: &Frame, p: V, d: V) -> Option<f64> {
        if !self.has_coverage {
            return None;
        }
        let covers: Vec<Vec<Vec<V>>> = self
            .features
            .iter()
            .filter(|f| matches!(f.kind, Kind::Coverage))
            .flat_map(|f| f.polys.iter().map(|poly| fr.poly(poly)))
            .collect();
        let charted = |v: V| covers.iter().any(|c| inside(c, v));
        let mut ts = vec![0.0, 1.0];
        for c in &covers {
            for ring in c {
                let n = ring.len();
                for i in 0..n {
                    if let Some(t) = seg_seg_t(p, d, ring[i], ring[(i + 1) % n]) {
                        ts.push(t);
                    }
                }
            }
        }
        ts.sort_by(f64::total_cmp);
        if !charted(p) {
            return Some(0.0);
        }
        for w in ts.windows(2) {
            if w[1] > w[0] {
                let m = (w[0] + w[1]) / 2.0;
                if !charted((p.0 + m * d.0, p.1 + m * d.1)) {
                    return Some(w[0]);
                }
            }
        }
        None
    }
}

impl Hazards for FakeHazards {
    fn check_segments(&self, segments: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
        segments.iter().map(|&s| self.check_one(s, o)).collect()
    }

    fn safety_depth_m(&self) -> Option<f64> {
        self.safety_depth_m
    }

    fn mask(&self, r: &MaskRequest) -> Option<Mask> {
        // a hair over a whole number of cells is that number
        let span = |a: f64, b: f64| ((b - a) / r.cell_deg - 1e-9).ceil();
        let (cols, rows) = (span(r.west_deg, r.east_deg), span(r.south_deg, r.north_deg));
        if !(cols >= 1.0 && rows >= 1.0) || cols * rows > MAX_MASK_CELLS as f64 {
            return None;
        }
        let mut m = Mask::new(
            r.south_deg,
            r.west_deg,
            r.cell_deg,
            cols as u32,
            rows as u32,
        )
        .ok()?;
        let clearance_nm = if r.options.clearance_m.is_finite() {
            (r.options.clearance_m / M_PER_NM).max(0.0)
        } else {
            0.0
        };
        for row in 0..m.rows() {
            for col in 0..m.columns() {
                let b = [
                    r.south_deg + f64::from(row) * r.cell_deg,
                    r.west_deg + f64::from(col) * r.cell_deg,
                    r.south_deg + f64::from(row + 1) * r.cell_deg,
                    r.west_deg + f64::from(col + 1) * r.cell_deg,
                ];
                m.set(
                    col,
                    row,
                    self.wrapped_cell_class(b, &r.options, clearance_nm),
                );
            }
        }
        Some(m)
    }
}

/// A box (south, west, north, east) grown by `r_nm`.
fn grown(b: [f64; 4], r_nm: f64) -> [f64; 4] {
    let dlat = r_nm / NM_PER_DEG;
    let dlon = dlat / cos(b[0].abs().max(b[2].abs()).min(89.0).to_radians());
    [b[0] - dlat, b[1] - dlon, b[2] + dlat, b[3] + dlon]
}

fn corners(b: &[f64; 4]) -> [Pt; 4] {
    [(b[0], b[1]), (b[0], b[3]), (b[2], b[3]), (b[2], b[1])]
}

fn pt_in_box(p: Pt, b: &[f64; 4]) -> bool {
    p.0 >= b[0] && p.0 <= b[2] && p.1 >= b[1] && p.1 <= b[3]
}

fn inside_deg(poly: &Poly, p: Pt) -> bool {
    let rings: Vec<Vec<V>> = poly
        .rings
        .iter()
        .map(|r| r.iter().map(|&(la, lo)| (lo, la)).collect())
        .collect();
    inside(&rings, (p.1, p.0))
}

/// Does a polygon touch a box (boundary or inside)?
fn poly_touches_box(poly: &Poly, b: &[f64; 4]) -> bool {
    if poly.bbox[2] < b[0] || poly.bbox[0] > b[2] || poly.bbox[3] < b[1] || poly.bbox[1] > b[3] {
        return false;
    }
    if poly.rings.iter().flatten().any(|&p| pt_in_box(p, b)) {
        return true;
    }
    if corners(b).iter().any(|&c| inside_deg(poly, c)) {
        return true;
    }
    let bc = corners(b);
    for ring in &poly.rings {
        let n = ring.len();
        for i in 0..n {
            let (a, c) = (ring[i], ring[(i + 1) % n]);
            for k in 0..4 {
                let (e0, e1) = (bc[k], bc[(k + 1) % 4]);
                let (p, d) = ((a.1, a.0), (c.1 - a.1, c.0 - a.0));
                if seg_seg_t(p, d, (e0.1, e0.0), (e1.1, e1.0)).is_some() {
                    return true;
                }
            }
        }
    }
    false
}

/// Is the box wholly inside the polygon (no edge enters it)?
fn box_wholly_inside(poly: &Poly, b: &[f64; 4]) -> bool {
    corners(b).iter().all(|&c| inside_deg(poly, c)) && !poly_edge_enters_box(poly, b)
}

fn poly_edge_enters_box(poly: &Poly, b: &[f64; 4]) -> bool {
    if poly.rings.iter().flatten().any(|&p| pt_in_box(p, b)) {
        return true;
    }
    let bc = corners(b);
    for ring in &poly.rings {
        let n = ring.len();
        for i in 0..n {
            let (a, c) = (ring[i], ring[(i + 1) % n]);
            for k in 0..4 {
                let (e0, e1) = (bc[k], bc[(k + 1) % 4]);
                if seg_seg_t(
                    (a.1, a.0),
                    (c.1 - a.1, c.0 - a.0),
                    (e0.1, e0.0),
                    (e1.1, e1.0),
                )
                .is_some()
                {
                    return true;
                }
            }
        }
    }
    false
}

impl FakeHazards {
    /// A mask may run past 180 east. The cell's box is taken into −180…180
    /// (in two pieces if it straddles the line); the cell is land only if
    /// every piece is, open only if every piece is.
    fn wrapped_cell_class(&self, b: [f64; 4], o: &CheckOptions, clearance_nm: f64) -> Cell {
        let shift = ((b[1] + 180.0).div_euclid(360.0)) * 360.0;
        let (w, e) = (b[1] - shift, b[3] - shift);
        if e <= 180.0 {
            return self.cell_class([b[0], w, b[2], e], o, clearance_nm);
        }
        let a = self.cell_class([b[0], w, b[2], 180.0], o, clearance_nm);
        let c = self.cell_class([b[0], -180.0, b[2], e - 360.0], o, clearance_nm);
        match (a, c) {
            (Cell::Land, Cell::Land) => Cell::Land,
            (Cell::Open, Cell::Open) => Cell::Open,
            (Cell::OpenUncharted, Cell::OpenUncharted) => Cell::OpenUncharted,
            _ => Cell::Check,
        }
    }

    fn cell_class(&self, b: [f64; 4], o: &CheckOptions, clearance_nm: f64) -> Cell {
        let mut check = false;
        let mut wholly_land = false;
        for f in &self.features {
            match &f.kind {
                Kind::Land { basemap } => {
                    let r = if *basemap {
                        clearance_nm.max(BASEMAP_CLEARANCE_NM)
                    } else {
                        clearance_nm
                    };
                    let big = grown(b, r);
                    for poly in &f.polys {
                        if box_wholly_inside(poly, &b) {
                            wholly_land = true;
                        } else if poly_touches_box(poly, &big) {
                            check = true;
                        }
                    }
                }
                Kind::Depth { drval1_m } if *drval1_m < o.min_depth_m => {
                    check |= f.polys.iter().any(|p| poly_touches_box(p, &b));
                }
                Kind::Danger { depth_m, radius_m } if depth_m.is_none_or(|x| x < o.min_depth_m) => {
                    let big = grown(b, clearance_nm.max(radius_m / M_PER_NM));
                    check |= f.points.iter().any(|&p| pt_in_box(p, &big));
                }
                _ => {}
            }
        }
        if wholly_land {
            return Cell::Land;
        }
        if !check && self.has_coverage {
            let covered = self
                .features
                .iter()
                .filter(|f| matches!(f.kind, Kind::Coverage))
                .flat_map(|f| f.polys.iter())
                .any(|p| box_wholly_inside(p, &b));
            if !covered {
                // water with no chart depths: open-uncharted, unless land
                // (the base map's, or any) is within max(2 nm, clearance)
                let r = clearance_nm.max(BASEMAP_CLEARANCE_NM);
                let big = grown(b, r);
                let near_land = self
                    .features
                    .iter()
                    .filter(|f| matches!(f.kind, Kind::Land { .. }))
                    .flat_map(|f| f.polys.iter())
                    .any(|p| poly_touches_box(p, &big));
                return if near_land {
                    Cell::Check
                } else {
                    Cell::OpenUncharted
                };
            }
        }
        if check { Cell::Check } else { Cell::Open }
    }
}
