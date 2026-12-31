// SPDX-License-Identifier: GPL-3.0-or-later
//! Named trips, each with weather by formula.
use crate::sail::{Wind, grid_weather};
use crate::world::World;
use isochrone::geo::{LatLon, gc_distance_nm, gc_inverse};

pub const NAMES: &str = "storm storm-changed hormuz seabreeze islands tide light long beat run beat-harbour run-harbour beat-strait run-strait beat-narrows run-narrows";

pub struct Scenario { pub name: String, pub from: LatLon, pub to: LatLon, pub wind: Wind, pub changed: Option<Wind> }

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon { LatLon { lat_deg, lon_deg } }
fn smooth(x: f64) -> f64 { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) }
/// Air moving (u east, v north) for a wind of `kn` from `from`.
fn blow(kn: f64, from: f64) -> (f64, f64) { let (s, c) = from.to_radians().sin_cos(); (-kn * s, -kn * c) }
fn mix(a: (f64, f64), b: (f64, f64), f: f64) -> (f64, f64) { (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f) }

/// Trades to the south, light westerlies north, and a low that deepens to
/// 45 kn while it crosses the track on days 3 to 8. `off_nm` south and
/// `early_h` hours early for the changed forecast.
fn storm_wind(off_nm: f64, early_h: f64) -> Wind {
    let f = move |la: f64, lo: f64, h: f64| {
        let base = mix(blow(16.0, 65.0), blow(10.0, 265.0), smooth((la - 24.0) / 8.0));
        let h = h + early_h;
        // centre: 24N 54W at day 3 to 37N 34W at day 8
        let u = (h - 72.0) / 120.0;
        let (cla, clo) = (24.0 + 13.0 * u - off_nm / 60.0, -54.0 + 20.0 * u);
        let peak = 45.0 * smooth((h - 36.0) / 90.0) * (1.0 - smooth((h - 192.0) / 72.0));
        if peak <= 0.0 { return base; }
        let dy = la - cla;
        let dx = (lo - clo) * la.to_radians().cos();
        let d = dx.hypot(dy).max(1e-6);
        let q = d / 4.0;
        // solid core, slowly falling away outside
        let vt = peak * q * (0.5 * (1.0 - q * q)).exp().max(if q > 1.0 { q.powf(-1.6) / q } else { 0.0 });
        // inside the low the trades give way
        let w = smooth(1.5 - d / 6.0) * (peak / 45.0);
        let b = mix(base, (0.0, 0.0), w);
        (b.0 - vt * dy / d, b.1 + vt * dx / d)
    };
    grid_weather([5.0, -75.0, 55.0, -15.0], 0.5, 3.0, 16.0, &f, None)
}

/// Unit vector toward land near each grid point, and how near (0..1 at 25 nm).
struct Coast { s: f64, w: f64, res: f64, cols: usize, v: Vec<(f32, f32, f32)> }
impl Coast {
    fn new(world: &World, [s, w, n, e]: [f64; 4], res: f64) -> Coast {
        let cols = ((e - w) / res).round() as usize + 1;
        let rows = ((n - s) / res).round() as usize + 1;
        let mut v = Vec::with_capacity(cols * rows);
        for r in 0..rows {
            for c in 0..cols {
                let (la, lo) = (s + r as f64 * res, w + c as f64 * res);
                let k = la.to_radians().cos();
                let (mut x, mut y, mut near) = (0.0, 0.0, 99.0f64);
                for i in -12..=12i32 {
                    for j in -12..=12i32 {
                        let (dy, dx) = (f64::from(i) * 2.5, f64::from(j) * 2.5);
                        let d = dx.hypot(dy);
                        if d > 30.0 || !world.land_fine(la + dy / 60.0, lo + dx / 60.0 / k) { continue; }
                        near = near.min(d);
                        if d > 0.0 { x += dx / d / d; y += dy / d / d; }
                    }
                }
                let l = f64::hypot(x, y).max(1e-9);
                v.push(((x / l) as f32, (y / l) as f32, smooth((30.0 - near) / 10.0) as f32));
            }
        }
        Coast { s, w, res, cols, v }
    }
    fn at(&self, la: f64, lo: f64) -> (f64, f64, f64) {
        let i = ((la - self.s) / self.res).round() as usize * self.cols + ((lo - self.w) / self.res).round() as usize;
        let c = self.v[i.min(self.v.len() - 1)];
        (f64::from(c.0), f64::from(c.1), f64::from(c.2))
    }
}

/// Made-up shoals of a scenario: walls [west, south, east, north] and round
/// ones (lat, lon, radius nm).
#[allow(clippy::type_complexity)]
pub fn shoals(name: &str) -> (Vec<[f64; 4]>, Vec<(f64, f64, f64)>) {
    if name != "beat" && name != "run" { return (vec![], vec![]); }
    let nm_lon = 1.0 / 60.0 / 10.2f64.to_radians().cos();
    let wall = |a: f64, b: f64| [65.0 + a * nm_lon, 10.0 - 3.0 / 60.0, 65.0 + b * nm_lon, 10.0 + 28.0 / 60.0];
    let reefs = (1..8).map(|k| (10.0 + f64::from(k) * 3.1 / 60.0, 65.0 + if k % 2 == 0 { 1.6 } else { -1.6 } * nm_lon, 0.35)).collect();
    (vec![wall(-12.0, -1.6), wall(1.6, 12.0)], reefs)
}

pub fn get(world: &World, name: &str, stream: f64) -> Option<Scenario> {
    let mk = |from, to, wind, changed| Some(Scenario { name: name.to_string(), from, to, wind, changed });
    match name {
        "storm" | "storm-changed" => {
            let changed = (name == "storm-changed").then(|| storm_wind(150.0, 12.0));
            mk(ll(38.4, -28.3), ll(17.3, -61.4), storm_wind(0.0, 0.0), changed)
        }
        // north-east monsoon on the Arabian Sea, a north-westerly in the Gulf
        "hormuz" => {
            let f = |la: f64, lo: f64, h: f64| {
                let gust = 1.0 + 0.25 * (h / 19.0 + lo / 3.0).sin();
                let sea = blow(12.0 * gust, 40.0 + 25.0 * (h / 37.0 + la / 5.0).sin());
                let gulf = blow(15.0 * gust, 315.0 + 20.0 * (h / 29.0).sin());
                mix(sea, gulf, smooth((59.0 - lo) / 3.0))
            };
            mk(ll(18.85, 72.75), ll(25.35, 55.15), grid_weather([10.0, 48.0, 32.0, 80.0], 0.5, 3.0, 16.0, &f, None), None)
        }
        // sea breeze within 25 nm: onshore 12 kn at 15:00 local, a land breeze at night
        "seabreeze" => {
            let area = [14.0, 70.0, 21.0, 75.0];
            let coast = Coast::new(world, area, 0.1);
            let f = move |la: f64, lo: f64, h: f64| {
                let base = blow(7.0, 340.0 + 15.0 * (h / 31.0).sin());
                let local = (h + lo / 15.0).rem_euclid(24.0);
                let day = (std::f64::consts::TAU * (local - 15.0) / 24.0).cos();
                let (x, y, near) = coast.at(la, lo);
                let k = if day > 0.0 { 12.0 * day } else { 4.0 * day };
                mix(base, (k * x, k * y), near)
            };
            mk(ll(18.9075, 72.80), ll(16.568, 73.25), grid_weather(area, 0.1, 1.0, 5.0, &f, None), None)
        }
        // the meltemi over the Aegean
        "islands" => {
            let f = |la: f64, lo: f64, h: f64| {
                let day = (std::f64::consts::TAU * (h + lo / 15.0 - 15.0) / 24.0).cos();
                let kn = 14.0 + 4.0 * day + 4.0 * (lo * 2.0 + la).sin();
                blow(kn, 345.0 + 25.0 * (lo - 25.0) / 3.0 + 10.0 * (h / 23.0).sin())
            };
            mk(ll(37.9, 23.9), ll(36.45, 28.15), grid_weather([32.0, 19.0, 43.0, 33.0], 0.25, 3.0, 8.0, &f, None), None)
        }
        // the Alderney race: up to 5 kn, turning every 6.2 h; 8 kn of wind from ahead
        "tide" => {
            let f = |_: f64, _: f64, h: f64| blow(8.0, 20.0 + 15.0 * (h / 17.0).sin());
            let c = move |la: f64, lo: f64, h: f64| {
                let d = gc_distance_nm(ll(la, lo), ll(49.72, -2.07));
                // across the whole strait, so that going round is not an option
                let top = 0.5 + 4.5 * (-(d / 40.0).powi(4)).exp();
                let v = stream * top * (std::f64::consts::TAU * h / 12.4).sin();
                let (s, co) = 35.0f64.to_radians().sin_cos();
                (v * s, v * co)
            };
            mk(ll(49.25, -2.45), ll(50.15, -1.85), grid_weather([47.0, -5.0, 53.0, 1.0], 0.1, 1.0, 6.0, &f, Some(&c)), None)
        }
        // 400 nm with a calm in the middle that fills in after 60 h
        "light" => {
            let (a, b) = (ll(18.85, 72.6), ll(17.5, 65.7));
            let mid = ll((a.lat_deg + b.lat_deg) / 2.0, (a.lon_deg + b.lon_deg) / 2.0);
            let f = move |la: f64, lo: f64, h: f64| {
                // the calm is a band across the whole passage
                let along = (gc_inverse(mid, ll(a.lat_deg, a.lon_deg)).0).to_radians();
                let x = ((lo - mid.lon_deg) * mid.lat_deg.to_radians().cos() * along.sin() + (la - mid.lat_deg) * along.cos()) * 60.0;
                let calm = smooth((110.0 - x.abs()) / 40.0) * (1.0 - smooth((h - 60.0) / 12.0));
                blow(11.0 - 9.8 * calm, 350.0)
            };
            mk(a, b, grid_weather([8.0, 55.0, 30.0, 80.0], 0.5, 3.0, 16.0, &f, None), None)
        }
        // 25 nm due north up a channel about 3 nm wide, 15 kn from dead ahead or astern
        "beat" | "run" => {
            let from = if name == "beat" { 0.0 } else { 180.0 };
            let f = move |_: f64, _: f64, _: f64| blow(15.0, from);
            mk(ll(10.0, 65.0), ll(10.0 + 25.0 / 60.0, 65.0), grid_weather([7.0, 62.0, 14.0, 68.0], 0.5, 3.0, 8.0, &f, None), None)
        }
        // 15 kn from dead ahead or astern, close to shores with real dangers
        "beat-harbour" | "run-harbour" | "beat-strait" | "run-strait" | "beat-narrows" | "run-narrows" => {
            let (a, b) = if name.ends_with("harbour") { (ll(18.85, 72.80), ll(18.65, 72.82)) } else if name.ends_with("narrows") { (ll(40.03, 26.20), ll(40.11, 26.36)) } else { (ll(38.11, 24.15), ll(38.34, 23.98)) };
            let ahead = gc_inverse(a, b).0;
            let from = if name.starts_with("beat") { ahead } else { (ahead + 180.0) % 360.0 };
            let f = move |_: f64, _: f64, _: f64| blow(15.0, from);
            let (s, w) = (a.lat_deg.min(b.lat_deg).floor() - 2.0, a.lon_deg.min(b.lon_deg).floor() - 2.0);
            mk(a, b, grid_weather([s, w, s + 6.0, w + 6.0], 0.5, 3.0, 8.0, &f, None), None)
        }
        "long" => {
            let (a, b) = (ll(-33.85, 18.35), ll(-8.05, -34.80));
            mk(a, b, crate::sail::wind(a, b, 1), None)
        }
        _ => None,
    }
}
