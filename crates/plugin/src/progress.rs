// SPDX-License-Identifier: GPL-3.0-or-later
//! What the job says while it runs (design §7.4): two stage lines before
//! the first isochrone ("Loading weather…", "Checking charts…"), then
//! "<n> nm to go", and once the run has passed 10 s a time-left estimate,
//! rounded. No time of day: the plugin does not know the user's zone.

use crate::fronts::Front;
use crate::job::JobIo;
use crate::layers::{IsoLayer, Throttle};
use crate::text;
use isochrone::geo::LatLon;
use isochrone::result::{Control, Isochrone, Progress};
use trip::TripControl;

pub use crate::text::{CHECKING_CHARTS, LOADING_WEATHER};

/// The run has to be this old before it estimates the time left.
const ESTIMATE_AFTER_S: f64 = 10.0;
/// A line is not said again within this time unless the leg changed.
const MIN_GAP_S: f64 = 0.5;

const DAY_MS: i64 = 86_400_000;

/// "Wed" (UTC).
pub fn day_name(ms: i64) -> &'static str {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    // 1970-01-01 was a Thursday
    DAYS[(ms.div_euclid(DAY_MS) + 3).rem_euclid(7) as usize]
}

fn nm_text(nm: f64) -> String {
    if nm < 10.0 {
        format!("{nm:.1}")
    } else {
        format!("{nm:.0}")
    }
}

/// "182 nm to go", with " · 2 min left" if known.
pub fn progress_line(nm_to_go: f64, left_s: Option<f64>) -> String {
    let mut s = text::to_go(&nm_text(nm_to_go));
    if let Some(left) = left_s {
        s.push_str(" · ");
        s.push_str(&left_text(left));
    }
    s
}

/// Seconds left, from the time so far and the share of the search done;
/// `None` before the run has lasted 10 s, or before it has gone anywhere.
pub fn time_left_s(elapsed_s: f64, fraction: f64) -> Option<f64> {
    if elapsed_s.is_nan() || elapsed_s < ESTIMATE_AFTER_S || !(fraction > 0.0 && fraction <= 1.0) {
        return None;
    }
    let left = elapsed_s * (1.0 - fraction) / fraction;
    left.is_finite().then_some(left)
}

/// "40 s left" (to the nearest 10 s) under a minute and a half,
/// "2 min left" after.
pub fn left_text(left_s: f64) -> String {
    if left_s < 90.0 {
        text::left_in_s(((left_s / 10.0).round() as i64 * 10).max(10))
    } else {
        text::left_in_min((left_s / 60.0).round() as i64)
    }
}

/// Sleeps `total_ms` in slices of `slice_ms`, asking `cancelled` before
/// each; stops early when it says yes.
pub fn sleep_in_slices(
    total_ms: u64,
    slice_ms: u64,
    mut cancelled: impl FnMut() -> bool,
    mut sleep: impl FnMut(u64),
) {
    let mut left = total_ms;
    while left > 0 {
        if cancelled() {
            return;
        }
        let ms = left.min(slice_ms.max(1));
        sleep(ms);
        left -= ms;
    }
}

/// The engine's [`Control`]: progress out, cancel in. A trip with via
/// points is several legs; the search counts its share and the distance per
/// leg, so the legs before and after are added here.
pub struct Reporter<'a> {
    io: &'a dyn JobIo,
    leg_nm: Vec<f64>,
    total_nm: f64,
    leg: usize,
    /// The leg last said.
    said_leg: Option<usize>,
    last_said_s: f64,
    /// The fronts of the run so far, and when the layer may next change.
    iso: IsoLayer,
    layer_gate: Throttle,
    /// A front came that the layer does not show yet.
    layer_stale: bool,
    /// The layer has been sent once.
    layer_shown: bool,
}

impl<'a> Reporter<'a> {
    /// `total_nm` is the distance from the start to the end (one leg).
    pub fn new(io: &'a dyn JobIo, total_nm: f64) -> Reporter<'a> {
        Reporter::with_legs(io, &[total_nm])
    }

    /// `leg_nm`: the distance of each leg, in order.
    pub fn with_legs(io: &'a dyn JobIo, leg_nm: &[f64]) -> Reporter<'a> {
        Reporter {
            io,
            leg_nm: leg_nm.to_vec(),
            total_nm: leg_nm.iter().sum(),
            leg: 0,
            said_leg: None,
            last_said_s: 0.0,
            iso: IsoLayer::new(),
            layer_gate: Throttle::new(LAYER_GAP_S),
            layer_stale: false,
            layer_shown: false,
        }
    }

    /// The fronts to keep with the route once the search is over.
    pub fn kept_lines(&self) -> Vec<Front> {
        self.iso.kept()
    }

    /// A line before the first isochrone, with no fraction.
    pub fn stage(&mut self, text: &str) {
        self.io.report(None, text);
    }

    /// Replaces the layer if something is new on it and its second is up.
    fn show_layer(&mut self) {
        // Nothing to draw and nothing drawn: the first front is the start
        // alone, and must not use up the second.
        if !self.layer_stale || !(self.layer_shown || self.iso.has_lines()) {
            return;
        }
        if self.layer_gate.ready(self.io.elapsed_s()) {
            self.io.show_isochrones(self.iso.features());
            self.layer_shown = true;
            self.layer_stale = false;
        }
    }
}

/// The search lines are replaced at most this often (design §7.4).
const LAYER_GAP_S: f64 = 1.0;

impl Control for Reporter<'_> {
    fn cancelled(&mut self) -> bool {
        self.io.cancelled()
    }

    fn isochrone(&mut self, iso: &Isochrone) {
        self.iso.push(iso);
        self.layer_stale = true;
    }

    fn best_so_far(&mut self, track: &[LatLon]) {
        self.iso.set_track(track);
        self.layer_stale = true;
    }

    fn progress(&mut self, p: &Progress) {
        // Here, not as a front comes: its way comes after it, and both are
        // in by now.
        self.show_layer();
        let now = self.io.elapsed_s();
        let new_leg = self.said_leg != Some(self.leg);
        // the end of a leg is always said, so the bar gets there
        if !new_leg && p.fraction < 1.0 && now - self.last_said_s < MIN_GAP_S {
            return;
        }
        self.said_leg = Some(self.leg);
        self.last_said_s = now;
        let after_nm: f64 = self.leg_nm.iter().skip(self.leg + 1).sum();
        let to_go = p.nm_to_go + after_nm;
        let share = p.fraction.is_finite().then(|| p.fraction.clamp(0.0, 1.0));
        // over several legs, each counts by its length
        let share = if self.leg_nm.len() > 1 {
            let done_nm: f64 = self.leg_nm.iter().take(self.leg).sum();
            let leg_nm = self.leg_nm.get(self.leg).copied().unwrap_or(0.0);
            share
                .filter(|_| self.total_nm > 0.0)
                .map(|f| ((done_nm + f * leg_nm) / self.total_nm).clamp(0.0, 1.0))
        } else {
            share
        };
        let left = share.and_then(|f| time_left_s(now, f));
        let fraction = share.map(|f| f as f32);
        self.io.report(fraction, &progress_line(to_go, left));
    }
}

impl TripControl for Reporter<'_> {
    fn leg_started(&mut self, leg: usize, _legs: usize, _departure_ms: i64) {
        if leg > self.leg {
            self.iso.end_leg();
        }
        self.leg = leg;
    }
}
