// SPDX-License-Identifier: GPL-3.0-or-later
//! The named trips, each with a made-up forecast by formula.
use dhruva_plugin_sdk::dhruva::plugin::fields::{
    FieldInfo, FieldLevel, FieldMeta, FieldQuantity, GridSet,
};
use isochrone::geo::{LatLon, gc_distance_nm, gc_inverse};
use isochrone::wgrid::{Grid, Quantity};
use routing_plugin::fields::grid_set_from_wgrid;

/// 2027-01-01 00:00 UTC.
pub const T0: i64 = 1_798_761_600_000;
const HOUR_MS: f64 = 3_600_000.0;
const MS_PER_KN: f64 = 0.514444;
const DAYS: f64 = 16.0;

pub const NAMES: [&str; 20] = [
    // the design's six (§3)
    "harbour",
    "mumbai-coast",
    "islands",
    "muscat",
    "hormuz",
    "chennai",
    // dead ahead and dead astern, close to shores
    "beat-harbour",
    "run-harbour",
    "beat-strait",
    "run-strait",
    "beat-narrows",
    "run-narrows",
    "newport",
    "newport-stop",
    "tide",
    "over-limit",
    // a real forecast: NOAA's GFS of 2027-01-01 00 UTC, light in places
    "gfs-goa",
    "gfs-mangalore",
    "gfs-kochi",
    "gfs-chennai",
];

pub struct Trip {
    pub from: LatLon,
    pub to: LatLon,
    /// A place to stop at for an hour.
    pub stop: Option<LatLon>,
    pub forecast: Vec<(FieldInfo, GridSet)>,
    pub currents: bool,
}

type Flow<'a> = &'a dyn Fn(f64, f64, f64) -> (f64, f64);

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Air moving (u east, v north) for a wind of `kn` from `from`.
fn blow(kn: f64, from: f64) -> (f64, f64) {
    let (s, c) = from.to_radians().sin_cos();
    (-kn * s, -kn * c)
}

fn field(quantity: FieldQuantity, grid: &Grid) -> (FieldInfo, GridSet) {
    let run_time_ms = T0 - 6 * 3_600_000;
    let set = grid_set_from_wgrid(grid, run_time_ms);
    let level = if quantity == FieldQuantity::WindMps {
        FieldLevel::HeightM(10.0)
    } else {
        FieldLevel::Surface
    };
    let info = FieldInfo {
        id: format!("{quantity:?}"),
        publisher: "trip-timer".into(),
        meta: FieldMeta {
            dataset: "made-up".into(),
            quantity,
            level,
            part: 0,
            run_time_ms,
            valid_times_ms: grid.step_times_ms.clone(),
            source: "made-up".into(),
        },
        area: set.grids[0].area,
        columns: grid.columns,
        rows: grid.rows,
        shown: false,
    };
    (info, set)
}

/// The formulas on a grid: `wind` gives where the air goes (u east, v north,
/// knots), `current` the same for the water. Waves: 0.0025·kn² m, the mean of
/// the last 12 h.
fn forecast(
    area: [f64; 4],
    res: f64,
    step_h: f64,
    wind: Flow<'_>,
    current: Option<Flow<'_>>,
) -> Vec<(FieldInfo, GridSet)> {
    let [s, w, n, e] = area;
    let cols = ((e - w) / res).round() as u32 + 1;
    let rows = ((n - s) / res).round() as u32 + 1;
    let steps = (DAYS * 24.0 / step_h).round() as usize + 1;
    let np = (cols * rows) as usize;
    let back = (12.0 / step_h).round() as usize;
    let (mut uv_all, mut hs, mut dirs, mut cur) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut past: Vec<Vec<f64>> = Vec::new();
    for k in 0..steps {
        let h = k as f64 * step_h;
        let at = |f: Flow<'_>| -> Vec<(f64, f64)> {
            (0..np)
                .map(|i| {
                    let (row, col) = (i / cols as usize, i % cols as usize);
                    f(s + row as f64 * res, w + col as f64 * res, h)
                })
                .collect()
        };
        let uv = at(wind);
        past.push(
            uv.iter()
                .map(|p| 0.0025 * (p.0 * p.0 + p.1 * p.1))
                .collect(),
        );
        if past.len() > back + 1 {
            past.remove(0);
        }
        for i in 0..np {
            hs.push((past.iter().map(|v| v[i]).sum::<f64>() / past.len() as f64) as f32);
            dirs.push(((-uv[i].0).atan2(-uv[i].1).to_degrees().rem_euclid(360.0)) as f32);
        }
        uv_all.extend(uv.iter().map(|p| (p.0 * MS_PER_KN) as f32));
        uv_all.extend(uv.iter().map(|p| (p.1 * MS_PER_KN) as f32));
        if let Some(c) = current {
            let c = at(c);
            cur.extend(c.iter().map(|p| (p.0 * MS_PER_KN) as f32));
            cur.extend(c.iter().map(|p| (p.1 * MS_PER_KN) as f32));
        }
    }
    let times: Vec<i64> = (0..steps)
        .map(|k| T0 + (k as f64 * step_h * HOUR_MS) as i64)
        .collect();
    let grid = |q, v| Grid::new(q, area, cols, rows, times.clone(), v).expect("a well formed grid");
    let mut out = vec![
        field(FieldQuantity::WindMps, &grid(Quantity::Wind, uv_all)),
        field(FieldQuantity::WaveHeightM, &grid(Quantity::WaveHeight, hs)),
        field(
            FieldQuantity::WaveDirMeanFromDeg,
            &grid(Quantity::WaveDirection, dirs),
        ),
    ];
    if current.is_some() {
        out.push(field(
            FieldQuantity::CurrentMps,
            &grid(Quantity::Current, cur),
        ));
    }
    out
}

/// The wind of a real forecast, 0.5 degree, 3-hourly, ten days.
fn real() -> Vec<(FieldInfo, GridSet)> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/wgrid/gfs-india-2027-01-01.wgrid"
    );
    let bytes = std::fs::read(path).expect("the forecast in testdata");
    let grid = Grid::parse(&bytes).expect("a well formed grid");
    vec![field(FieldQuantity::WindMps, &grid)]
}

struct Rng(u64);

impl Rng {
    fn f(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
        ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.f()
    }
}

/// A base flow and 3 to 5 moving highs and lows, 0.5 degree, 3-hourly.
fn systems(a: LatLon, b: LatLon, seed: u64) -> Vec<(FieldInfo, GridSet)> {
    let mut r = Rng(seed.wrapping_mul(7919).wrapping_add(1));
    let ext = (a.lat_deg - b.lat_deg)
        .abs()
        .max((a.lon_deg - b.lon_deg).abs());
    let m = (0.8 * ext).max(12.0);
    let snap = |x: f64| (x * 2.0).round() / 2.0;
    let area = [
        snap((a.lat_deg.min(b.lat_deg) - m).max(-80.0)),
        snap((a.lon_deg.min(b.lon_deg) - m).max(-180.0)),
        snap((a.lat_deg.max(b.lat_deg) + m).min(80.0)),
        snap((a.lon_deg.max(b.lon_deg) + m).min(180.0)),
    ];
    let base_from = r.range(0.0, std::f64::consts::TAU);
    let base_kn = r.range(8.0, 14.0);
    let turn = r.range(-0.004, 0.004);
    // centre lat, lon, speed deg/h, radius deg, peak kn (sign = rotation)
    let n = 3 + (r.f() * 3.0) as usize;
    let sys: Vec<[f64; 6]> = (0..n)
        .map(|_| {
            let t = r.f();
            let rad = r.range(3.0, 8.0);
            [
                a.lat_deg + t * (b.lat_deg - a.lat_deg) + r.range(-6.0, 6.0),
                a.lon_deg + t * (b.lon_deg - a.lon_deg) + r.range(-6.0, 6.0),
                r.range(-0.08, 0.08),
                r.range(-0.12, 0.12),
                rad,
                r.range(9.0, 20.0) * if r.f() < 0.5 { -1.0 } else { 1.0 },
            ]
        })
        .collect();
    let f = |la: f64, lo: f64, h: f64| {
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
        let k = sp.clamp(4.0, 32.0) / sp;
        (u * k, v * k)
    };
    forecast(area, 0.5, 3.0, &f, None)
}

/// Past Plymouth breakwater with at least 10 m (dhruva-nav #293), 12 kn from
/// `from_deg`. Not in the list: run it by name.
pub const BREAKWATER: &str = "breakwater";
/// A way a motor boat was given there.
pub const BREAKWATER_WAY: [(f64, f64); 5] = [
    (50.3054, -4.1750),
    (50.3236, -4.1739),
    (50.3295, -4.1777),
    (50.3312, -4.1732),
    (50.3350, -4.1660),
];

pub fn breakwater(from_deg: f64) -> Trip {
    let f = move |_: f64, _: f64, _: f64| blow(12.0, from_deg);
    let [a, .., b] = BREAKWATER_WAY;
    Trip {
        from: ll(a.0, a.1),
        to: ll(b.0, b.1),
        stop: None,
        forecast: forecast([48.0, -7.0, 53.0, -1.0], 0.5, 3.0, &f, None),
        currents: false,
    }
}

pub fn get(name: &str) -> Option<Trip> {
    let plain = |from, to, forecast| Trip {
        from,
        to,
        stop: None,
        forecast,
        currents: false,
    };
    Some(match name {
        "harbour" | "mumbai-coast" | "muscat" | "chennai" => {
            let (a, b) = match name {
                "harbour" => (ll(18.85, 72.80), ll(18.65, 72.82)),
                "mumbai-coast" => (ll(18.9075, 72.80), ll(16.568, 73.25)),
                "muscat" => (ll(18.85, 72.75), ll(23.70, 58.65)),
                _ => (ll(18.85, 72.75), ll(13.10, 80.35)),
            };
            plain(a, b, systems(a, b, 1))
        }
        // the meltemi over the Aegean
        "islands" => {
            let f = |la: f64, lo: f64, h: f64| {
                let day = (std::f64::consts::TAU * (h + lo / 15.0 - 15.0) / 24.0).cos();
                let kn = 14.0 + 4.0 * day + 4.0 * (lo * 2.0 + la).sin();
                blow(
                    kn,
                    345.0 + 25.0 * (lo - 25.0) / 3.0 + 10.0 * (h / 23.0).sin(),
                )
            };
            plain(
                ll(37.9, 23.9),
                ll(36.45, 28.15),
                forecast([32.0, 19.0, 43.0, 33.0], 0.25, 3.0, &f, None),
            )
        }
        // north-east monsoon on the Arabian Sea, a north-westerly in the Gulf
        "hormuz" => {
            let f = |la: f64, lo: f64, h: f64| {
                let gust = 1.0 + 0.25 * (h / 19.0 + lo / 3.0).sin();
                let sea = blow(12.0 * gust, 40.0 + 25.0 * (h / 37.0 + la / 5.0).sin());
                let gulf = blow(15.0 * gust, 315.0 + 20.0 * (h / 29.0).sin());
                let k = smooth((59.0 - lo) / 3.0);
                (sea.0 + (gulf.0 - sea.0) * k, sea.1 + (gulf.1 - sea.1) * k)
            };
            plain(
                ll(18.85, 72.75),
                ll(25.35, 55.15),
                forecast([10.0, 48.0, 32.0, 80.0], 0.5, 3.0, &f, None),
            )
        }
        // 15 kn from dead ahead or astern, close to shores with real dangers
        "beat-harbour" | "run-harbour" | "beat-strait" | "run-strait" | "beat-narrows"
        | "run-narrows" => {
            let (a, b) = if name.ends_with("harbour") {
                (ll(18.85, 72.80), ll(18.65, 72.82))
            } else if name.ends_with("narrows") {
                (ll(40.03, 26.20), ll(40.11, 26.36))
            } else {
                (ll(38.11, 24.15), ll(38.34, 23.98))
            };
            let ahead = gc_inverse(a, b).0;
            let from = if name.starts_with("beat") {
                ahead
            } else {
                (ahead + 180.0) % 360.0
            };
            let f = move |_: f64, _: f64, _: f64| blow(15.0, from);
            let (s, w) = (
                a.lat_deg.min(b.lat_deg).floor() - 2.0,
                a.lon_deg.min(b.lon_deg).floor() - 2.0,
            );
            plain(a, b, forecast([s, w, s + 6.0, w + 6.0], 0.5, 3.0, &f, None))
        }
        // out of Newport to the south-east, and by way of a stop further off
        "newport" | "newport-stop" => {
            let f = |_: f64, _: f64, h: f64| {
                blow(
                    12.0 + 3.0 * (h / 13.0).sin(),
                    230.0 + 20.0 * (h / 29.0).sin(),
                )
            };
            let mut t = plain(
                ll(41.43, -71.36),
                ll(41.0 + 15.14 / 60.0, -(71.0 + 18.46 / 60.0)),
                forecast([39.0, -74.0, 44.0, -69.0], 0.25, 3.0, &f, None),
            );
            t.stop =
                (name == "newport-stop").then(|| ll(41.0 + 10.0 / 60.0, -(71.0 + 16.10 / 60.0)));
            t
        }
        // the Alderney race: up to 5 kn, turning every 6.2 h; 8 kn of wind from ahead
        "tide" => {
            let f = |_: f64, _: f64, h: f64| blow(8.0, 20.0 + 15.0 * (h / 17.0).sin());
            let c = |la: f64, lo: f64, h: f64| {
                let d = gc_distance_nm(ll(la, lo), ll(49.72, -2.07));
                let top = 0.5 + 4.5 * (-(d / 40.0).powi(4)).exp();
                let v = top * (std::f64::consts::TAU * h / 12.4).sin();
                let (s, co) = 35.0f64.to_radians().sin_cos();
                (v * s, v * co)
            };
            let mut t = plain(
                ll(49.25, -2.45),
                ll(50.15, -1.85),
                forecast([47.0, -5.0, 53.0, 1.0], 0.1, 1.0, &f, Some(&c)),
            );
            t.currents = true;
            t
        }
        "gfs-goa" | "gfs-mangalore" | "gfs-kochi" | "gfs-chennai" => {
            let to = match name {
                "gfs-goa" => ll(15.45, 73.70),
                "gfs-mangalore" => ll(12.85, 74.70),
                "gfs-kochi" => ll(9.95, 76.10),
                _ => ll(13.10, 80.35),
            };
            plain(ll(18.85, 72.75), to, real())
        }
        // 35 kn on the beam, over the boat's 30: there is no way within it
        "over-limit" => {
            let f = |_: f64, _: f64, _: f64| blow(35.0, 270.0);
            plain(
                ll(18.6, 72.4),
                ll(17.9, 72.4),
                forecast([15.0, 69.0, 22.0, 76.0], 0.5, 3.0, &f, None),
            )
        }
        _ => return None,
    })
}
