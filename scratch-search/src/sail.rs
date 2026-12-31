// SPDX-License-Identifier: GPL-3.0-or-later
//! Wind, boat and the referee.
use isochrone::geo::{LatLon, gc_destination, gc_inverse};
use isochrone::weather::{GridWeather, Weather};
use isochrone::wgrid::{Grid, Quantity};
use polar::Polar;

pub const T0: i64 = 1_798_761_600_000;
pub const HOUR_MS: f64 = 3_600_000.0;
pub static DAYS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(16);
fn days() -> i64 { DAYS.load(std::sync::atomic::Ordering::Relaxed) }

pub struct Rng(pub u64);
impl Rng {
    pub fn f(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
        ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn range(&mut self, a: f64, b: f64) -> f64 { a + (b - a) * self.f() }
}

pub struct Wind { pub weather: GridWeather, pub max_kn: f64 }

/// A base flow plus 3-5 moving highs and lows, 0.5 degree, 3-hourly, 16 days.
pub fn wind(a: LatLon, b: LatLon, seed: u64) -> Wind {
    let mut r = Rng(seed.wrapping_mul(7919).wrapping_add(1));
    let ext = (a.lat_deg - b.lat_deg).abs().max((a.lon_deg - b.lon_deg).abs());
    let m = (0.8 * ext).max(12.0);
    let snap = |x: f64| (x * 2.0).round() / 2.0;
    let s = snap((a.lat_deg.min(b.lat_deg) - m).max(-80.0));
    let n = snap((a.lat_deg.max(b.lat_deg) + m).min(80.0));
    let w = snap((a.lon_deg.min(b.lon_deg) - m).max(-180.0));
    let e = snap((a.lon_deg.max(b.lon_deg) + m).min(180.0));
    let cols = ((e - w) * 2.0) as u32 + 1;
    let rows = ((n - s) * 2.0) as u32 + 1;
    let steps = (days() * 8 + 1) as usize;
    let base_from = r.range(0.0, std::f64::consts::TAU);
    let base_kn = r.range(8.0, 14.0);
    let turn = r.range(-0.004, 0.004);
    // centre lat, lon, speed deg/h, radius deg, peak kn (sign = rotation)
    let nsys = 3 + (r.f() * 3.0) as usize;
    let sys: Vec<[f64; 6]> = (0..nsys).map(|_| {
        let t = r.f();
        let rad = r.range(3.0, 8.0);
        [a.lat_deg + t * (b.lat_deg - a.lat_deg) + r.range(-6.0, 6.0),
         a.lon_deg + t * (b.lon_deg - a.lon_deg) + r.range(-6.0, 6.0),
         r.range(-0.08, 0.08), r.range(-0.12, 0.12), rad,
         r.range(9.0, 20.0) * if r.f() < 0.5 { -1.0 } else { 1.0 }]
    }).collect();
    let mut values = Vec::with_capacity(2 * steps * (cols * rows) as usize);
    let mut max_kn = 0.0f64;
    let mut uv = vec![(0.0f32, 0.0f32); (cols * rows) as usize];
    for k in 0..steps {
        let h = k as f64 * 3.0;
        for row in 0..rows {
            for col in 0..cols {
                let (la, lo) = (s + f64::from(row) * 0.5, w + f64::from(col) * 0.5);
                let from = base_from + turn * h;
                let (mut u, mut v) = (-base_kn * from.sin(), -base_kn * from.cos());
                for c in &sys {
                    let dy = la - (c[0] + c[2] * h);
                    let dx = (lo - (c[1] + c[3] * h)) * la.to_radians().cos();
                    let d = dx.hypot(dy).max(1e-6);
                    let q = d / c[4];
                    let vt = c[5] * q * (0.5 * (1.0 - q * q)).exp();
                    u += -vt * dy / d;
                    v += vt * dx / d;
                }
                let sp = u.hypot(v).max(1e-6);
                let cl = sp.clamp(4.0, 32.0);
                max_kn = max_kn.max(cl);
                let f = cl / sp * 0.514444;
                uv[(row * cols + col) as usize] = ((u * f) as f32, (v * f) as f32);
            }
        }
        values.extend(uv.iter().map(|p| p.0));
        values.extend(uv.iter().map(|p| p.1));
    }
    let times = (0..steps as i64).map(|k| T0 + k * 3 * 3_600_000).collect();
    let g = Grid::new(Quantity::Wind, [s, w, n, e], cols, rows, times, values).expect("grid");
    Wind { weather: GridWeather::new(g).expect("weather"), max_kn }
}

impl Wind {
    /// (knots, degrees from) at hours after T0.
    pub fn at(&self, p: LatLon, t_h: f64) -> Option<(f64, f64)> {
        self.weather.wind_polar(p, T0 + (t_h * HOUR_MS) as i64).map(|(ms, from)| (ms * 3600.0 / 1852.0, from))
    }
}

pub fn end_h() -> f64 { (days() * 24) as f64 }

/// As the engine: outside the table's winds the edge columns are stretched.
pub fn speed(polar: &Polar, twa: f64, tws: f64) -> f64 {
    let bound = (4.0..=25.0).contains(&tws);
    match polar.speed(twa, tws, bound, false) { Ok(v) if v.is_finite() => v.max(0.0), _ => 0.0 }
}

pub fn angle(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    if d > 180.0 { 360.0 - d } else { d }
}

pub struct Refereed { pub arrival_h: f64, pub dist_nm: f64, pub clamped: u32, pub past: bool }

/// Sail the legs again in 5 minute slices; `dep_h` in hours after T0.
pub fn referee(route: &[LatLon], dep_h: f64, wind: &Wind, polar: &Polar) -> Refereed {
    let mut t = dep_h;
    let (mut dist, mut clamped, mut past) = (0.0, 0, false);
    for l in route.windows(2) {
        let (brg, d) = gc_inverse(l[0], l[1]);
        dist += d;
        let mut done = 0.0;
        while done < d - 1e-6 && t - dep_h < 2000.0 {
            let p = gc_destination(l[0], brg, done);
            let tq = if t > end_h() { past = true; end_h() } else { t };
            let (tws, from) = wind.at(p, tq).unwrap_or_else(|| { past = true; (5.0, 0.0) });
            let twa = angle(brg, from);
            let c = twa.clamp(40.0, 160.0);
            if (c - twa).abs() > 0.5 { clamped += 1; }
            let v = speed(polar, c, tws).max(0.1);
            let dt = 1.0 / 12.0;
            if done + v * dt >= d { t += (d - done) / v; break; }
            done += v * dt;
            t += dt;
        }
    }
    Refereed { arrival_h: t - dep_h, dist_nm: dist, clamped, past }
}
