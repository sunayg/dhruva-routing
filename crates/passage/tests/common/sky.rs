// SPDX-License-Identifier: GPL-3.0-or-later
//! Made-up wind, a boat, and a [`Control`] that counts.

#![allow(dead_code)]

use isochrone::config::{BoatModel, Config};
use isochrone::geo::LatLon;
use isochrone::result::{Control, Progress};
use isochrone::weather::{Coverage, Waves, Weather};
use polar::{Boat, Polar};

pub const T0: i64 = 1_798_761_600_000;
pub const HOUR_MS: i64 = 3_600_000;

/// Wind from `from_deg`, swinging `swing_deg` from place to place and hour
/// to hour, for `hours` hours.
pub struct Sky {
    pub from_deg: f64,
    pub kn: f64,
    pub swing_deg: f64,
    pub hours: f64,
}

impl Sky {
    pub fn steady(from_deg: f64, kn: f64) -> Sky {
        Sky {
            from_deg,
            kn,
            swing_deg: 0.0,
            hours: 2000.0,
        }
    }
}

impl Weather for Sky {
    fn wind(&self, at: LatLon, t_ms: i64) -> Option<(f64, f64)> {
        let h = (t_ms - T0) as f64 / HOUR_MS as f64;
        (h <= self.hours).then(|| {
            let swing = self.swing_deg
                * ((at.lat_deg * 2.0 + at.lon_deg).sin() + 0.5 * (h / 5.0).sin())
                / 1.5;
            let from = (self.from_deg + swing).to_radians();
            let ms = self.kn * 1.852 / 3.6;
            (-ms * from.sin(), -ms * from.cos())
        })
    }
    fn current(&self, _: LatLon, _: i64) -> Option<(f64, f64)> {
        None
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

pub fn boat() -> Config {
    let bytes = include_bytes!("../../../../testdata/polars/cruiser-35ft.pol");
    Config::new_route_defaults(BoatModel::Sail(Boat {
        polars: vec![Polar::open_bytes("cruiser-35ft.pol", bytes).expect("polar")],
    }))
}

#[derive(Default)]
pub struct Ctl {
    /// Say stop once this many `cancelled` calls were made.
    pub stop_after: Option<u32>,
    pub asked: u32,
    pub fractions: Vec<f64>,
}

impl Control for Ctl {
    fn cancelled(&mut self) -> bool {
        self.asked += 1;
        self.stop_after.is_some_and(|n| self.asked > n)
    }
    fn progress(&mut self, p: &Progress) {
        self.fractions.push(p.fraction);
    }
}
