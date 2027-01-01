// SPDX-License-Identifier: GPL-3.0-or-later
//! Made-up wind with a current that turns, and gales in boxes.

#![allow(dead_code)]

use super::charts::Box4;
use super::sky::{HOUR_MS, T0, boat};
use isochrone::config::Config;
use isochrone::geo::LatLon;
use isochrone::weather::{Coverage, Waves, Weather};

pub const MS_PER_KN: f64 = 1.852 / 3.6;

pub struct Tide {
    pub wind_from_deg: f64,
    pub wind_kn: f64,
    /// The wind swings this far each way, place to place and hour to hour.
    pub swing_deg: f64,
    /// The current flows toward `set_deg`, then back, turning every 6.2 h.
    pub set_deg: f64,
    pub current_kn: f64,
    /// Where it runs at full strength, and what it is elsewhere, kn.
    pub race: Option<(Box4, f64)>,
    pub gale: Option<(Box4, f64)>,
    pub hours: f64,
}

impl Tide {
    pub fn still(wind_from_deg: f64, wind_kn: f64) -> Tide {
        Tide {
            wind_from_deg,
            wind_kn,
            swing_deg: 0.0,
            set_deg: 90.0,
            current_kn: 0.0,
            race: None,
            gale: None,
            hours: 2000.0,
        }
    }
}

fn inside(b: &Box4, p: LatLon) -> bool {
    p.lat_deg >= b.0 && p.lat_deg <= b.2 && p.lon_deg >= b.1 && p.lon_deg <= b.3
}

fn toward(deg: f64, kn: f64) -> (f64, f64) {
    let r = deg.to_radians();
    (kn * MS_PER_KN * r.sin(), kn * MS_PER_KN * r.cos())
}

impl Weather for Tide {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        if (t_ms - T0) as f64 / HOUR_MS as f64 > self.hours {
            return None;
        }
        let kn = match &self.gale {
            Some((b, kn)) if inside(b, at) => *kn,
            _ => self.wind_kn,
        };
        let h = (t_ms - T0) as f64 / HOUR_MS as f64;
        let swing =
            self.swing_deg * ((at.lat_deg * 9.0 + at.lon_deg * 7.0).sin() + (h * 1.7).sin()) / 2.0;
        Some(toward(self.wind_from_deg + swing + 180.0, kn))
    }
    fn current(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        let h = (t_ms - T0) as f64 / HOUR_MS as f64;
        let full = match &self.race {
            Some((b, elsewhere)) if !inside(b, at) => *elsewhere,
            _ => self.current_kn,
        };
        Some(toward(
            self.set_deg,
            full * (std::f64::consts::PI * h / 6.2).sin(),
        ))
    }
    fn waves(&self, _: LatLon, _: i64) -> Option<Waves> {
        None
    }
    fn covers(&self, t_ms: i64, _: bool) -> Coverage {
        if t_ms < T0 {
            Coverage::Before
        } else if (t_ms - T0) as f64 / HOUR_MS as f64 <= self.hours {
            Coverage::Covered
        } else {
            Coverage::After
        }
    }
}

/// [`boat`] that reads currents.
pub fn tidal_boat() -> Config {
    let mut cfg = boat();
    cfg.currents = true;
    cfg
}
