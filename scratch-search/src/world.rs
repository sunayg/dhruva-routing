// SPDX-License-Identifier: GPL-3.0-or-later
//! Base map rasters and the chart sources.
use dhruva_charts::{BuiltinBasemap, ChartSource, Cm93Set, PREPARED_CACHE_BYTES, PreparedCache};
use dhruva_core::{Bounds, LatLon, TileId, tile_bounds};
use dhruva_engine::plugins::chart_query::{CellRef, ChartData, cm93_rank};
use dhruva_s57::{CellSource, Feature, Geometry, PreparedCell, Prim, S57Cell};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const FINE: f64 = 0.02;
pub const FC: usize = 18000;
pub const FR: usize = 9000;

struct Poly { rings: Vec<Vec<LatLon>>, b: [f64; 4] }

pub struct World {
    polys: Vec<Poly>,
    /// 0.02 degree, row 0 = south: true = land (centre inside).
    fine: Vec<bool>,
    /// 0.1 degree: main ocean component (water, partly water counts).
    pub ocean: Vec<bool>,
    base: BuiltinBasemap,
}

impl World {
    pub fn new() -> World {
        let dir = std::env::temp_dir().join("proto-basemap");
        let base = dhruva_charts::builtin_basemap::open(&dir).expect("base map");
        let raw = base.land_in(&Bounds { south: -90.0, west: -180.0, north: 90.0, east: 180.0 });
        let mut polys = Vec::new();
        let mut fine = vec![false; FC * FR];
        let mut xs: Vec<Vec<f64>> = vec![Vec::new(); FR];
        for rings in raw {
            let mut b = [180.0f64, 90.0, -180.0, -90.0];
            for p in rings.iter().flatten() {
                b = [b[0].min(p.lon), b[1].min(p.lat), b[2].max(p.lon), b[3].max(p.lat)];
            }
            let (mut r0, mut r1) = (FR, 0);
            for ring in &rings {
                for i in 0..ring.len() {
                    let (a, c) = (ring[i], ring[(i + 1) % ring.len()]);
                    let (lo, hi) = (a.lat.min(c.lat), a.lat.max(c.lat));
                    let first = ((lo + 90.0) / FINE - 0.5).ceil().max(0.0) as usize;
                    let mut r = first;
                    while r < FR {
                        let y = -90.0 + (r as f64 + 0.5) * FINE;
                        if y >= hi { break; }
                        if y >= lo {
                            xs[r].push(a.lon + (c.lon - a.lon) * (y - a.lat) / (c.lat - a.lat));
                            r0 = r0.min(r);
                            r1 = r1.max(r);
                        }
                        r += 1;
                    }
                }
            }
            if r0 <= r1 {
                for r in r0..=r1 {
                    xs[r].sort_by(f64::total_cmp);
                    for pair in xs[r].chunks(2) {
                        if pair.len() < 2 { break; }
                        let c0 = ((pair[0] + 180.0) / FINE - 0.5).ceil().max(0.0) as usize;
                        let c1 = (((pair[1] + 180.0) / FINE - 0.5).floor() as i64).min(FC as i64 - 1);
                        let mut c = c0;
                        while (c as i64) <= c1 { fine[r * FC + c] = true; c += 1; }
                    }
                    xs[r].clear();
                }
            }
            polys.push(Poly { rings, b });
        }
        let mut w = World { polys, fine, ocean: Vec::new(), base };
        // main ocean at 0.1 degree
        let (cols, rows) = (3600usize, 1800usize);
        let water: Vec<bool> = (0..rows * cols).map(|i| !w.land01(i / cols, i % cols)).collect();
        let mut seen = vec![false; rows * cols];
        let start = ((0.0f64 + 90.0) * 10.0) as usize * cols + ((-140.0f64 + 180.0) * 10.0) as usize;
        let mut st = vec![start];
        seen[start] = true;
        while let Some(i) = st.pop() {
            let (r, c) = (i / cols, i % cols);
            let mut push = |j: usize| if water[j] && !seen[j] { seen[j] = true; st.push(j) };
            if r > 0 { push(i - cols) }
            if r + 1 < rows { push(i + cols) }
            push(r * cols + (c + 1) % cols);
            push(r * cols + (c + cols - 1) % cols);
        }
        w.ocean = seen;
        w
    }

    /// A 0.1 degree cell is land only if all of it is.
    pub fn land01(&self, r: usize, c: usize) -> bool {
        (0..25).all(|k| self.fine[(r * 5 + k / 5) * FC + c * 5 + k % 5])
    }

    pub fn land_fine(&self, lat: f64, lon: f64) -> bool {
        let r = (((lat + 90.0) / FINE) as i64).clamp(0, FR as i64 - 1) as usize;
        let c = (((lon + 180.0) / FINE).floor() as i64).rem_euclid(FC as i64) as usize;
        self.fine[r * FC + c]
    }

    pub fn in_ocean(&self, lat: f64, lon: f64) -> bool {
        let r = (((lat + 90.0) * 10.0) as usize).min(1799);
        let c = (((lon + 180.0) * 10.0) as i64).rem_euclid(3600) as usize;
        self.ocean[r * 3600 + c]
    }

    /// Is there land within `nm`?
    pub fn land_within(&self, lat: f64, lon: f64, nm: f64) -> bool {
        let dr = (nm / 60.0 / FINE).ceil() as i64;
        let k = lat.to_radians().cos().max(0.2);
        let dc = (dr as f64 / k).ceil() as i64;
        for i in -dr..=dr {
            for j in -dc..=dc {
                if (i * i) as f64 + (j as f64 * k).powi(2) > (dr * dr) as f64 { continue; }
                if self.land_fine(lat + i as f64 * FINE, lon + j as f64 * FINE) { return true; }
            }
        }
        false
    }
}

fn hash(i: i64, j: i64, k: u64) -> u64 {
    let mut x = (i as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ (j as u64).wrapping_mul(0xC2B2AE3D27D4EB4F) ^ k.wrapping_mul(0x165667B19E3779F9);
    x ^= x >> 30; x = x.wrapping_mul(0xBF58476D1CE4E5B9);
    x ^= x >> 27; x = x.wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}
fn unit(i: i64, j: i64, k: u64) -> f64 { (hash(i, j, k) >> 11) as f64 / (1u64 << 53) as f64 }

fn clip(ring: &[LatLon], b: [f64; 4]) -> Vec<LatLon> {
    let mut pts = ring.to_vec();
    for side in 0..4 {
        let inside = |p: &LatLon| match side { 0 => p.lon >= b[0], 1 => p.lat >= b[1], 2 => p.lon <= b[2], _ => p.lat <= b[3] };
        let cut = |p: &LatLon, q: &LatLon| {
            let t = match side { 0 => (b[0] - p.lon) / (q.lon - p.lon), 1 => (b[1] - p.lat) / (q.lat - p.lat), 2 => (b[2] - p.lon) / (q.lon - p.lon), _ => (b[3] - p.lat) / (q.lat - p.lat) };
            LatLon { lat: p.lat + t * (q.lat - p.lat), lon: p.lon + t * (q.lon - p.lon) }
        };
        let mut out = Vec::new();
        for i in 0..pts.len() {
            let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
            match (inside(&p), inside(&q)) {
                (true, true) => out.push(q),
                (true, false) => out.push(cut(&p, &q)),
                (false, true) => { out.push(cut(&p, &q)); out.push(q) }
                _ => {}
            }
        }
        pts = out;
        if pts.is_empty() { break; }
    }
    pts
}

fn feature(class: &str, geometry: Geometry, attrs: &[(&str, &str)]) -> Feature {
    let (prim, points): (Prim, Vec<LatLon>) = match &geometry {
        Geometry::Point(p) => (Prim::Point, vec![*p]),
        Geometry::Area(a) => (Prim::Area, a.concat()),
        _ => unreachable!(),
    };
    Feature {
        class: class.to_string(), prim,
        attrs: attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>(),
        bounds: bounds_of(&points), geometry, scamin: None, strokes: None, area: None,
    }
}
fn bounds_of(points: &[LatLon]) -> Bounds {
    let mut b = Bounds { south: f64::MAX, west: f64::MAX, north: f64::MIN, east: f64::MIN };
    for p in points {
        b.south = b.south.min(p.lat); b.north = b.north.max(p.lat);
        b.west = b.west.min(p.lon); b.east = b.east.max(p.lon);
    }
    b
}
fn rect(b: [f64; 4]) -> Vec<LatLon> {
    let ll = |lat, lon| LatLon { lat, lon };
    vec![ll(b[1], b[0]), ll(b[3], b[0]), ll(b[3], b[2]), ll(b[1], b[2]), ll(b[1], b[0])]
}

/// `palk`: a 2 m shoal across the Palk Strait (1 wide, 2 thin, 3 wide with a
/// 1 nm gap). `reefs`: round 1 m shoals, (lat, lon, radius nm).
pub struct Synth { pub world: Arc<World>, pub tile_ms: f64, pub palk: u8, pub reefs: Vec<(f64, f64, f64)>, pub walls: Vec<[f64; 4]> }

impl ChartData for Synth {
    fn generation(&self) -> u64 { 1 }
    fn cells_in(&self, _: &Bounds) -> Vec<CellRef> { vec![] }
    fn cells_for_tile(&self, id: TileId) -> Vec<CellRef> {
        let t0 = Instant::now();
        let t = tile_bounds(id);
        let cover = [t.west, t.south, t.east, t.north];
        let wide = [t.west - 0.002, t.south - 0.002, t.east + 0.002, t.north + 0.002];
        let mut features = vec![feature("DEPARE", Geometry::Area(vec![rect(cover)]), &[("DRVAL1", "50"), ("DRVAL2", "100")])];
        for p in &self.world.polys {
            if p.b[0] > wide[2] || p.b[2] < wide[0] || p.b[1] > wide[3] || p.b[3] < wide[1] { continue; }
            let rings: Vec<Vec<LatLon>> = p.rings.iter().map(|r| clip(r, wide)).filter(|r| r.len() >= 3)
                .map(|mut r| { let f = r[0]; r.push(f); r }).collect();
            if !rings.is_empty() { features.push(feature("LNDARE", Geometry::Area(rings), &[])); }
        }
        // dangers: one trial per 0.02 degree square, near the coast only
        let g = 0.02;
        let m = 0.03;
        let (i0, i1) = (((t.south - m) / g).floor() as i64, ((t.north + m) / g).floor() as i64);
        let (j0, j1) = (((t.west - m) / g).floor() as i64, ((t.east + m) / g).floor() as i64);
        for i in i0..=i1 {
            for j in j0..=j1 {
                let rock = unit(i, j, 1) < 0.025;
                let shoal = unit(i, j, 2) < 0.010;
                if !(rock || shoal) { continue; }
                let lat = (i as f64 + unit(i, j, 3)) * g;
                let lon = (j as f64 + unit(i, j, 4)) * g;
                if !self.world.land_within(lat, lon, 10.0) { continue; }
                if rock {
                    features.push(feature("UWTROC", Geometry::Point(LatLon { lat, lon }), &[("VALSOU", "0.5")]));
                }
                if shoal {
                    let rad_nm = (0.1 + 1.4 * unit(i, j, 5).powi(2)) / 2.0;
                    let k = lat.to_radians().cos().max(0.1);
                    let mut ring: Vec<LatLon> = (0..8).map(|v| {
                        let a = v as f64 * std::f64::consts::TAU / 8.0;
                        let r = rad_nm / 60.0 * (0.7 + 0.3 * unit(i, j, 10 + v));
                        LatLon { lat: lat + r * a.cos(), lon: lon + r * a.sin() / k }
                    }).collect();
                    ring.push(ring[0]);
                    features.push(feature("DEPARE", Geometry::Area(vec![ring]), &[("DRVAL1", "2"), ("DRVAL2", "5")]));
                }
            }
        }
        let mut shoal = |ring: &[LatLon], depth: &str| {
            let mut c = clip(ring, wide);
            if c.len() >= 3 {
                c.push(c[0]);
                features.push(feature("DEPARE", Geometry::Area(vec![c]), &[("DRVAL1", depth), ("DRVAL2", "2")]));
            }
        };
        match self.palk {
            1 => shoal(&rect([78.5, 8.95, 80.2, 9.35]), "2"),
            2 => shoal(&rect([78.5, 9.15, 80.2, 9.16]), "2"),
            3 => { shoal(&rect([78.5, 8.95, 79.49, 9.35]), "2"); shoal(&rect([79.51, 8.95, 80.2, 9.35]), "2") }
            _ => {}
        }
        for &b in &self.walls { shoal(&rect(b), "1"); }
        for &(lat, lon, rad) in &self.reefs {
            let k = lat.to_radians().cos().max(0.1);
            let ring: Vec<LatLon> = (0..16).map(|v| {
                let a = v as f64 * std::f64::consts::TAU / 16.0;
                LatLon { lat: lat + rad / 60.0 * a.cos(), lon: lon + rad / 60.0 * a.sin() / k }
            }).collect();
            shoal(&ring, "1");
        }
        let r = rect(cover);
        let c = PreparedCell::new(S57Cell {
            name: "SYNTH".into(), edition: 1, update: 0, issue_date: String::new(), compilation_scale: 50000,
            bounds: bounds_of(&r), coverage: vec![r], features, covers_nothing: false,
            update_issues: Vec::new(), source: CellSource::S57, areas: Vec::new(),
        });
        let out = vec![CellRef { name: "SYNTH".into(), rank: cm93_rank(5), cell: Arc::new(c) }];
        let want = Duration::from_secs_f64(self.tile_ms / 1000.0);
        if let Some(left) = want.checked_sub(t0.elapsed()) { std::thread::sleep(left); }
        out
    }
    fn base_land(&self, _: &Bounds) -> Vec<Vec<Vec<LatLon>>> { vec![] }
    fn safety_depth_m(&self) -> f64 { 5.0 }
}

/// The real CM93 set of DHRUVA_TEST_CM93 over the built-in base map.
pub struct Real { set: Cm93Set, world: Arc<World> }
impl Real {
    pub fn open(world: Arc<World>) -> Real {
        let r = std::path::PathBuf::from(std::env::var("DHRUVA_TEST_CM93").expect("set DHRUVA_TEST_CM93 to the CM93 root"));
        let d = dhruva_cm93::Dictionary::find(&r, r.parent().unwrap()).expect("dictionaries");
        let cache = std::env::temp_dir().join("proto-cm93-cells");
        let set = Cm93Set::open(&r, &d, &PreparedCache::new(cache, PREPARED_CACHE_BYTES)).expect("cm93");
        Real { set, world }
    }
}
impl ChartData for Real {
    fn generation(&self) -> u64 { 1 }
    fn cells_in(&self, _: &Bounds) -> Vec<CellRef> { vec![] }
    fn cells_for_tile(&self, id: TileId) -> Vec<CellRef> {
        self.set.finest_cells_for(id).cells.into_iter()
            .map(|(l, path, cell)| CellRef { name: path.display().to_string(), rank: cm93_rank(l), cell }).collect()
    }
    fn base_land(&self, b: &Bounds) -> Vec<Vec<Vec<LatLon>>> { self.world.base.land_in(b) }
    fn safety_depth_m(&self) -> f64 { 5.0 }
}
