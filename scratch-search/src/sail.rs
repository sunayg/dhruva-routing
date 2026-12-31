// SPDX-License-Identifier: GPL-3.0-or-later
//! Wind, boat and the referee.
use isochrone::geo::{LatLon, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::weather::{GridWeather, Weather};
use isochrone::wgrid::{Grid, Quantity};
use polar::Polar;

pub const T0: i64 = 1_798_761_600_000;
pub const HOUR_MS: f64 = 3_600_000.0;
/// Time lost when the wind changes side (a tack or a gybe).
pub const TURN_H: f64 = 1.0 / 60.0;

/// Which side the wind is on for this heading: 1 or -1 (0 is "none yet").
pub fn side_of(hdg: f64, from: f64) -> i8 { if (hdg - from).rem_euclid(360.0) < 180.0 { 1 } else { -1 } }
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

pub struct Wind {
    pub weather: GridWeather,
    pub max_kn: f64,
    pub max_current_kn: f64,
    pub has_current: bool,
    /// forecast end, hours after T0
    pub fc_end_h: f64,
    /// after it, a fixed average wind by latitude
    pub beyond: bool,
}

/// Grid a formula: `wind` gives where the air goes (u east, v north, knots),
/// `current` the same for the water. Waves: 0.0025*kn^2 m, mean of the last 12 h.
#[allow(clippy::too_many_arguments)]
pub fn grid_weather(area: [f64; 4], res: f64, step_h: f64, days: f64,
    wind: &dyn Fn(f64, f64, f64) -> (f64, f64),
    current: Option<&dyn Fn(f64, f64, f64) -> (f64, f64)>) -> Wind {
    let [s, w, n, e] = area;
    let cols = ((e - w) / res).round() as u32 + 1;
    let rows = ((n - s) / res).round() as u32 + 1;
    let steps = (days * 24.0 / step_h).round() as usize + 1;
    let np = (cols * rows) as usize;
    let back = (12.0 / step_h).round() as usize;
    let (mut values, mut hs, mut dirs, mut cur) = (Vec::with_capacity(2 * steps * np), Vec::with_capacity(steps * np), Vec::with_capacity(steps * np), Vec::new());
    let mut past: Vec<Vec<f64>> = Vec::new();
    let (mut max_kn, mut max_cur) = (0.0f64, 0.0f64);
    for k in 0..steps {
        let h = k as f64 * step_h;
        let mut uv = vec![(0.0f64, 0.0f64); np];
        let mut cv = vec![(0.0f64, 0.0f64); np];
        for row in 0..rows {
            for col in 0..cols {
                let (la, lo) = (s + f64::from(row) * res, w + f64::from(col) * res);
                let i = (row * cols + col) as usize;
                uv[i] = wind(la, lo, h);
                if let Some(c) = current { cv[i] = c(la, lo, h); }
            }
        }
        past.push(uv.iter().map(|p| 0.0025 * (p.0 * p.0 + p.1 * p.1)).collect());
        if past.len() > back + 1 { past.remove(0); }
        for i in 0..np {
            max_kn = max_kn.max(uv[i].0.hypot(uv[i].1));
            max_cur = max_cur.max(cv[i].0.hypot(cv[i].1));
            hs.push((past.iter().map(|v| v[i]).sum::<f64>() / past.len() as f64) as f32);
            dirs.push(((-uv[i].0).atan2(-uv[i].1).to_degrees().rem_euclid(360.0)) as f32);
        }
        values.extend(uv.iter().map(|p| (p.0 * 0.514444) as f32));
        values.extend(uv.iter().map(|p| (p.1 * 0.514444) as f32));
        if current.is_some() {
            cur.extend(cv.iter().map(|p| (p.0 * 0.514444) as f32));
            cur.extend(cv.iter().map(|p| (p.1 * 0.514444) as f32));
        }
    }
    let times: Vec<i64> = (0..steps).map(|k| T0 + (k as f64 * step_h * HOUR_MS) as i64).collect();
    let mk = |q, v| Grid::new(q, [s, w, n, e], cols, rows, times.clone(), v).expect("grid");
    let mut weather = GridWeather::new(mk(Quantity::Wind, values)).expect("weather")
        .with_waves(mk(Quantity::WaveHeight, hs), mk(Quantity::WaveDirection, dirs)).expect("waves");
    if current.is_some() { weather = weather.with_current(mk(Quantity::Current, cur)).expect("current"); }
    Wind { weather, max_kn: max_kn.max(if current.is_some() { 1.0 } else { 0.0 }), max_current_kn: max_cur, has_current: current.is_some(), fc_end_h: days * 24.0, beyond: false }
}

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
    grid_weather([s, w, n, e], 0.5, 3.0, days() as f64, &f, None)
}

/// Where the air goes (knots) in the "monthly average": trades and westerlies.
fn average(lat: f64) -> (f64, f64) {
    // latitude south positive, knots, from
    const T: [(f64, f64, f64); 7] = [(-90.0, 8.0, 90.0), (-5.0, 8.0, 90.0), (10.0, 15.0, 120.0), (25.0, 14.0, 125.0), (32.0, 8.0, 180.0), (40.0, 18.0, 270.0), (90.0, 18.0, 270.0)];
    let x = -lat;
    let i = T.iter().rposition(|t| t.0 <= x).unwrap_or(0).min(T.len() - 2);
    let (a, b) = (T[i], T[i + 1]);
    let f = ((x - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    let v = |t: (f64, f64, f64)| (-t.1 * t.2.to_radians().sin(), -t.1 * t.2.to_radians().cos());
    let (p, q) = (v(a), v(b));
    (p.0 + (q.0 - p.0) * f, p.1 + (q.1 - p.1) * f)
}

impl Wind {
    /// (knots, degrees from) over ground at hours after T0.
    pub fn at(&self, p: LatLon, t_h: f64) -> Option<(f64, f64)> {
        if t_h > self.fc_end_h && self.beyond {
            let (u, v) = average(p.lat_deg);
            return Some((u.hypot(v), (-u).atan2(-v).to_degrees().rem_euclid(360.0)));
        }
        self.weather.wind_polar(p, T0 + (t_h * HOUR_MS) as i64).map(|(ms, from)| (ms * 3600.0 / 1852.0, from))
    }
    /// Current (u east, v north), knots.
    pub fn current(&self, p: LatLon, t_h: f64) -> (f64, f64) {
        if !self.has_current { return (0.0, 0.0); }
        self.weather.current(p, T0 + (t_h.min(self.fc_end_h) * HOUR_MS) as i64).map_or((0.0, 0.0), |(u, v)| (u / 0.514444, v / 0.514444))
    }
    pub fn wave(&self, p: LatLon, t_h: f64) -> f64 {
        if t_h > self.fc_end_h && self.beyond { let (u, v) = average(p.lat_deg); return 0.0025 * (u * u + v * v); }
        self.weather.waves(p, T0 + (t_h * HOUR_MS) as i64).map_or(0.0, |w| w.hs_m)
    }
    pub fn horizon_h(&self) -> f64 { if self.beyond { 2000.0 } else { self.fc_end_h } }
}

/// As the engine: outside the table's winds the edge columns are stretched.
pub fn speed(polar: &Polar, twa: f64, tws: f64) -> f64 {
    let bound = (4.0..=25.0).contains(&tws);
    match polar.speed(twa, tws, bound, false) { Ok(v) if v.is_finite() => v.max(0.0), _ => 0.0 }
}

pub fn angle(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    if d > 180.0 { 360.0 - d } else { d }
}

/// Boat, weather and what the skipper allows.
#[derive(Clone, Copy)]
pub struct Env<'a> {
    pub wind: &'a Wind,
    pub polar: &'a Polar,
    pub max_wind: f64,
    pub max_wave: f64,
    /// motor speed, 0 = no motor
    pub motor: f64,
    pub motor_below: f64,
}

/// What the boat feels at a place and time (wind relative to the water).
#[derive(Clone, Copy)]
pub struct Cond { pub tws: f64, pub from: f64, pub cur: (f64, f64) }

#[derive(Clone, Copy, Default)]
pub struct LegOut { pub t1: f64, pub over_h: f64, pub motor_h: f64, pub clamped: u32, pub max_wind: f64, pub max_wave: f64, pub excess: f64, pub over_at: Option<(f64, f64, f64)>,
    /// (nm along, time) of the first slice counted in `clamped`
    pub stuck: Option<(f64, f64)>,
    /// side at the end, and changes of side (each costs TURN_H, in `t1`)
    pub side: i8, pub turns: u32 }

impl Env<'_> {
    pub fn limited(&self) -> bool { self.max_wind.is_finite() || self.max_wave.is_finite() }
    pub fn cond(&self, p: LatLon, t: f64) -> Option<Cond> {
        let (tws, from) = self.wind.at(p, t)?;
        if !self.wind.has_current { return Some(Cond { tws, from, cur: (0.0, 0.0) }); }
        let cur = self.wind.current(p, t);
        // as boat_speed::read_weather: the "from" vector plus the current
        let (s, c) = from.to_radians().sin_cos();
        let (x, y) = (tws * s + cur.0, tws * c + cur.1);
        Some(Cond { tws: x.hypot(y), from: x.atan2(y).to_degrees().rem_euclid(360.0), cur })
    }
    /// Is this heading (or, `course`, this course over ground) one the boat can
    /// sail, within the referee's 2 degrees?
    pub fn held(&self, c: &Cond, aim: f64, course: bool) -> bool {
        if self.motor > 0.0 { return true; }
        let h = if course && c.cur != (0.0, 0.0) { self.crab(c, aim, true).map_or(aim, |x| x.2) } else { aim };
        (38.0..=162.0).contains(&angle(h, c.from))
    }
    /// Speed made good on a heading the boat cannot point at, by tacking (or
    /// gybing downwind) between angles it can.
    fn beat(&self, twa: f64, tws: f64) -> f64 {
        let (lo, hi) = if twa < 90.0 { (40, 90) } else { (90, 160) };
        let best = (lo..=hi).step_by(5).map(|b| speed(self.polar, f64::from(b), tws) * f64::from(b).to_radians().cos().abs()).fold(0.0, f64::max);
        best / twa.to_radians().cos().abs()
    }
    /// Speed through the water on a heading, and whether on the motor.
    /// `free`: a heading outside 40..160 is made good by tacking, not refused.
    pub fn drive(&self, c: &Cond, hdg: f64, free: bool) -> Option<(f64, bool)> {
        let clamp = free;
        let twa = angle(hdg, c.from);
        let inside = (39.9..=160.1).contains(&twa);
        let v = if inside { speed(self.polar, twa, c.tws) } else if clamp { self.beat(twa, c.tws) } else { 0.0 };
        if self.motor > 0.0 && (v < self.motor_below || (!inside && clamp)) { return Some((self.motor, true)); }
        if (!inside && !clamp) || v < 0.3 { return None; }
        Some((v, false))
    }
    /// (course, speed) over ground on a heading.
    pub fn head(&self, c: &Cond, hdg: f64, clamp: bool) -> Option<(f64, f64, bool)> {
        let (v, m) = self.drive(c, hdg, clamp)?;
        if c.cur == (0.0, 0.0) { return Some((hdg, v, m)); }
        let (s, co) = hdg.to_radians().sin_cos();
        let (x, y) = (v * s + c.cur.0, v * co + c.cur.1);
        Some((x.atan2(y).to_degrees().rem_euclid(360.0), x.hypot(y), m))
    }
    /// Speed over ground holding a course over ground (the boat crabs).
    pub fn course(&self, c: &Cond, cog: f64, clamp: bool) -> Option<(f64, bool)> {
        if c.cur == (0.0, 0.0) { return self.drive(c, cog, clamp); }
        self.crab(c, cog, clamp).map(|x| (x.0, x.1))
    }
    /// The same, with the heading steered.
    pub fn crab(&self, c: &Cond, cog: f64, clamp: bool) -> Option<(f64, bool, f64)> {
        if c.cur == (0.0, 0.0) { return self.drive(c, cog, clamp).map(|x| (x.0, x.1, cog)); }
        let (s, co) = cog.to_radians().sin_cos();
        let along = c.cur.0 * s + c.cur.1 * co;
        let right = c.cur.0 * co - c.cur.1 * s;
        // off = heading to the left of the course; zero the sideways speed
        let side = |off: f64| self.drive(c, cog - off, true).map(|g| (g.0 * off.to_radians().sin() - right, g));
        let mut off = 0.0f64;
        let mut res = f64::INFINITY;
        for _ in 0..6 {
            let Some((r, g)) = side(off) else { break };
            res = r.abs();
            if res < 0.02 || right.abs() > g.0 { break; }
            off = (right / g.0).asin().to_degrees();
        }
        let finish = |off: f64| {
            let got = self.drive(c, cog - off, clamp)?;
            let v = got.0 * off.to_radians().cos() + along;
            (v > 0.1).then_some((v, got.1, cog - off))
        };
        if res < 0.05 && let Some(x) = finish(off) { return Some(x); }
        // the plain iteration did not settle: look all round and take the fastest
        let mut best: Option<(f64, bool, f64)> = None;
        let mut last = side(-90.0).map(|x| (-90.0, x.0));
        for k in -17..=18 {
            let o = f64::from(k) * 5.0;
            let now = side(o).map(|x| (o, x.0));
            if let (Some((mut lo, rlo)), Some((mut hi, rhi))) = (last, now)
                && (rlo <= 0.0) != (rhi <= 0.0)
            {
                for _ in 0..6 {
                    let m = (lo + hi) / 2.0;
                    let Some((r, _)) = side(m) else { break };
                    if (r <= 0.0) == (rlo <= 0.0) { lo = m } else { hi = m }
                }
                if let Some(x) = finish((lo + hi) / 2.0) && best.is_none_or(|b| x.0 > b.0) { best = Some(x); }
            }
            last = now;
        }
        best
    }
    /// The side of a course or heading here; none with a motor.
    pub fn side(&self, c: &Cond, aim: f64, course: bool) -> i8 {
        if self.motor > 0.0 { return 0; }
        let h = if course && c.cur != (0.0, 0.0) { self.crab(c, aim, true).map_or(aim, |x| x.2) } else { aim };
        side_of(h, c.from)
    }
    /// Sail one great-circle leg from time t0 in slices, coming in on `side`. `strict`: fail where
    /// the wind angle leaves 40..160 (or the course cannot be held), and, with
    /// `hard`, where a limit is broken. Gives up after time `stop`.
    #[allow(clippy::too_many_arguments)]
    pub fn leg(&self, a: LatLon, b: LatLon, t0: f64, slice_h: f64, strict: bool, hard: bool, waves: bool, stop: f64, side: i8) -> Option<LegOut> {
        let (brg, d) = gc_inverse(a, b);
        let mut o = LegOut { t1: t0, side, ..LegOut::default() };
        let mut t = t0;
        let mut done = 0.0;
        while done < d - 1e-6 {
            if t - t0 > 2000.0 { break; }
            let p = gc_destination(a, brg, done);
            let tq = t.min(self.wind.horizon_h());
            let c = match self.cond(p, tq) { Some(c) => c, None if strict => return None, None => Cond { tws: 5.0, from: 0.0, cur: (0.0, 0.0) } };
            let (v, motor) = match self.course(&c, brg, false) {
                Some(x) => x,
                None if strict => return None,
                None => {
                    let h = self.crab(&c, brg, true).map_or(brg, |x| x.2);
                    let twa = angle(h, c.from);
                    if (twa.clamp(40.0, 160.0) - twa).abs() > 2.0 && !motor_on(self) {
                        o.clamped += 1;
                        o.stuck.get_or_insert((done, t));
                    }
                    match self.course(&c, brg, true) {
                        Some(x) => x,
                        None => ((self.drive(&c, brg, true).map_or(0.1, |x| x.0) + c.cur.0 * brg.to_radians().sin() + c.cur.1 * brg.to_radians().cos()).max(0.1), false),
                    }
                }
            };
            let v = v.max(0.1);
            // a slice the boat cannot hold has no side of its own
            if self.held(&c, brg, true) {
                let now = self.side(&c, brg, true);
                if now != 0 {
                    if o.side != 0 && now != o.side { o.turns += 1; t += TURN_H; }
                    o.side = now;
                }
            }
            let mut dt = slice_h;
            let last = done + v * dt >= d;
            if last { dt = (d - done) / v; }
            let hs = if waves || self.max_wave.is_finite() { self.wind.wave(p, tq) } else { 0.0 };
            o.max_wind = o.max_wind.max(c.tws);
            o.max_wave = o.max_wave.max(hs);
            let ex = (c.tws / self.max_wind).max(hs / self.max_wave);
            if ex > 1.0 {
                if hard { return None; }
                o.over_h += dt;
                if ex > o.excess { o.excess = ex; o.over_at = Some((p.lat_deg, p.lon_deg, t)); }
            }
            if motor { o.motor_h += dt; }
            t += dt;
            if t > stop { return None; }
            if last { break; }
            done += v * dt;
        }
        o.t1 = t;
        Some(o)
    }
}

fn motor_on(e: &Env) -> bool { e.motor > 0.0 }

#[derive(Default)]
pub struct Refereed { pub turns: u32, pub arrival_h: f64, pub dist_nm: f64, pub clamped: u32, pub past: bool, pub past_h: f64, pub past_nm: f64,
    pub over_h: f64, pub motor_h: f64, pub wait_h: f64, pub max_wind: f64, pub max_wave: f64, pub excess: f64, pub over_at: Option<(f64, f64, f64)> }

/// Sail the legs again in 5 minute slices; `dep_h` in hours after T0.
/// `waits[i]` hours are spent at point i before leaving it.
pub fn referee(route: &[LatLon], waits: &[f64], dep_h: f64, env: &Env) -> Refereed {
    let mut t = dep_h;
    let mut r = Refereed::default();
    let end = env.wind.fc_end_h;
    let mut side = 0;
    for (i, l) in route.windows(2).enumerate() {
        let w = waits.get(i).copied().unwrap_or(0.0);
        if w > 0.0 {
            r.wait_h += w;
            // waiting out in the weather counts too
            for k in 0..(w * 4.0).round() as usize {
                let tt = t + k as f64 / 4.0;
                if let Some(c) = env.cond(l[0], tt.min(env.wind.horizon_h())) {
                    let hs = env.wind.wave(l[0], tt.min(env.wind.horizon_h()));
                    r.max_wind = r.max_wind.max(c.tws);
                    r.max_wave = r.max_wave.max(hs);
                    if c.tws > env.max_wind || hs > env.max_wave { r.over_h += 0.25; }
                }
            }
            t += w;
        }
        let d = gc_distance_nm(l[0], l[1]);
        let Some(o) = env.leg(l[0], l[1], t, 1.0 / 12.0, false, false, true, f64::INFINITY, side) else { continue };
        side = o.side;
        r.turns += o.turns;
        r.dist_nm += d;
        if o.t1 > end {
            r.past = true;
            let f = if t >= end { 1.0 } else { (o.t1 - end) / (o.t1 - t).max(1e-9) };
            r.past_h += o.t1 - t.max(end);
            r.past_nm += f * d;
        }
        r.clamped += o.clamped;
        r.over_h += o.over_h;
        r.motor_h += o.motor_h;
        r.max_wind = r.max_wind.max(o.max_wind);
        r.max_wave = r.max_wave.max(o.max_wave);
        if o.excess > r.excess { r.excess = o.excess; r.over_at = o.over_at; }
        t = o.t1;
    }
    r.arrival_h = t - dep_h;
    r
}
