// SPDX-License-Identifier: GPL-3.0-or-later
//! A fingerprint of a run's result, for the host-and-wasm check (design
//! §7.3, review focus 5): the same scenario must give the same bits on the
//! host and as a `wasm32-wasip2` component.
//!
//! It is FNV-1a over the bit patterns of every number a run makes (every
//! isochrone point, every route point, the arrival, the counts). A NaN is
//! hashed as one fixed tag, because its payload bits are not defined across
//! targets. The strings of `Debug` for small things (a route point, a
//! warning) are used as they are: Rust prints a float as its shortest
//! round-trip digits, so they are the same on every target.

use isochrone::result::{Isochrone, Outcome};
use std::fmt::Write;
use trip::TripOutcome;

const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0000_0100_0000_01b3;
const NAN_TAG: u64 = 0x7ff8_dead_0000_0001;

#[derive(Clone, Debug)]
pub struct Digest(u64);

impl Default for Digest {
    fn default() -> Digest {
        Digest::new()
    }
}

impl Digest {
    pub fn new() -> Digest {
        Digest(BASIS)
    }

    pub fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 = (self.0 ^ u64::from(x)).wrapping_mul(PRIME);
        }
    }

    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }

    pub fn i64(&mut self, v: i64) {
        self.u64(v as u64);
    }

    pub fn f64(&mut self, v: f64) {
        self.u64(if v.is_nan() { NAN_TAG } else { v.to_bits() });
    }

    pub fn hex(&self) -> String {
        format!("{:016x}", self.0)
    }
}

impl Write for Digest {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.bytes(s.as_bytes());
        Ok(())
    }
}

fn isochrones(d: &mut Digest, isos: &[Isochrone]) {
    d.u64(isos.len() as u64);
    for iso in isos {
        d.i64(iso.time_ms);
        d.f64(iso.delta_s);
        d.u64(iso.rings.len() as u64);
        for r in &iso.rings {
            d.u64(u64::from(r.inverted));
            d.u64(r.parent.map_or(u64::MAX, |p| p as u64));
            d.u64(r.points.len() as u64);
            for p in &r.points {
                d.f64(p.lat_deg);
                d.f64(p.lon_deg);
            }
            for &n in &r.nodes {
                d.u64(u64::from(n));
            }
        }
    }
}

/// Adds everything a run made to the digest.
pub fn outcome(d: &mut Digest, o: &Outcome) {
    let _ = write!(d, "{:?}|{:?}|{:?}", o.finish, o.counts, o.work);
    isochrones(d, &o.isochrones);
    d.u64(o.route.len() as u64);
    for p in &o.route {
        let _ = write!(d, "{p:?}");
    }
    d.i64(o.arrival_ms.unwrap_or(i64::MIN));
    let _ = write!(d, "{:?}|{:?}", o.warnings, o.route_check);
}

/// Adds everything a trip made to the digest.
pub fn trip_outcome(d: &mut Digest, t: &TripOutcome) {
    let _ = write!(
        d,
        "{:?}|{:?}|{:?}|{:?}",
        t.status, t.not_routed, t.warnings, t.points
    );
    d.f64(t.fuel_total_l.unwrap_or(f64::NAN));
    let _ = write!(d, "{:?}", t.draft);
    isochrones(d, &t.partial_isochrones);
    d.u64(t.legs.len() as u64);
    for leg in &t.legs {
        let _ = write!(
            d,
            "{}|{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}",
            leg.index,
            leg.to_waypoint,
            leg.from,
            leg.departure_ms,
            leg.arrival_ms,
            leg.finish,
            leg.counts,
            leg.work
        );
        for p in &leg.route {
            let _ = write!(d, "{p:?}");
        }
        isochrones(d, &leg.isochrones);
        let _ = write!(d, "{:?}", leg.warnings);
        d.f64(leg.distance_nm);
        d.f64(leg.max_tws_kn);
        d.f64(leg.max_hs_m.unwrap_or(f64::NAN));
        d.f64(leg.fuel_l.unwrap_or(f64::NAN));
        let _ = write!(d, "{:?}|{}", leg.over, leg.waves_unchecked);
    }
}
