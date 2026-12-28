// SPDX-License-Identifier: GPL-3.0-or-later
//! What the job says while it runs (design §7.4): two stage lines before
//! the first isochrone ("Loading weather…", "Checking charts…"), then
//! "<time> · <n> nm to go", and once the run has passed 10 s a time-left
//! estimate, rounded.
//!
//! Times are in UTC and say so: the plugin does not know the user's time
//! zone (gap G18).

use crate::job::JobIo;
use isochrone::result::{Control, Progress};
use trip::TripControl;

pub const LOADING_WEATHER: &str = "Loading weather…";
pub const CHECKING_CHARTS: &str = "Checking charts…";

/// The run has to be this old before it estimates the time left.
const ESTIMATE_AFTER_S: f64 = 10.0;
/// A line is not said again within this time unless the step changed.
const MIN_GAP_S: f64 = 0.5;

const DAY_MS: i64 = 86_400_000;

/// "Wed 14:00 UTC".
pub fn clock_text(ms: i64) -> String {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let days = ms.div_euclid(DAY_MS);
    let rem = ms.rem_euclid(DAY_MS);
    // 1970-01-01 was a Thursday
    let day = DAYS[(days + 3).rem_euclid(7) as usize];
    format!(
        "{day} {:02}:{:02} UTC",
        rem / 3_600_000,
        rem % 3_600_000 / 60_000
    )
}

fn nm_text(nm: f64) -> String {
    if nm < 10.0 {
        format!("{nm:.1}")
    } else {
        format!("{nm:.0}")
    }
}

/// "Wed 14:00 UTC · 182 nm to go", with " · about 2 min left" if known.
pub fn progress_line(time_ms: i64, nm_to_go: f64, left_s: Option<f64>) -> String {
    let mut s = format!("{} · {} nm to go", clock_text(time_ms), nm_text(nm_to_go));
    if let Some(left) = left_s {
        s.push_str(" · ");
        s.push_str(&left_text(left));
    }
    s
}

/// Seconds left, from the time per step so far and the distance still to
/// go at the speed of the steps so far; `None` before the run has lasted
/// 10 s, or before it has gone anywhere.
pub fn time_left_s(elapsed_s: f64, step: u32, total_nm: f64, nm_to_go: f64) -> Option<f64> {
    if elapsed_s.is_nan() || elapsed_s < ESTIMATE_AFTER_S || step == 0 {
        return None;
    }
    let covered = total_nm - nm_to_go;
    if covered.is_nan() || covered <= 0.0 || !nm_to_go.is_finite() {
        return None;
    }
    let nm_per_step = covered / f64::from(step);
    let steps_left = nm_to_go.max(0.0) / nm_per_step;
    let left = elapsed_s / f64::from(step) * steps_left;
    left.is_finite().then_some(left)
}

/// "about 40 s left" (to the nearest 10 s) under a minute and a half,
/// "about 2 min left" after.
pub fn left_text(left_s: f64) -> String {
    if left_s < 90.0 {
        let n = ((left_s / 10.0).round() as i64 * 10).max(10);
        format!("about {n} s left")
    } else {
        format!("about {} min left", (left_s / 60.0).round() as i64)
    }
}

/// The engine's [`Control`]: progress out, cancel in.
pub struct Reporter<'a> {
    io: &'a dyn JobIo,
    total_nm: f64,
    last_step: Option<u32>,
    last_said_s: f64,
}

impl<'a> Reporter<'a> {
    /// `total_nm` is the distance from the start to the end.
    pub fn new(io: &'a dyn JobIo, total_nm: f64) -> Reporter<'a> {
        Reporter {
            io,
            total_nm,
            last_step: None,
            last_said_s: 0.0,
        }
    }

    /// A line before the first isochrone, with no fraction.
    pub fn stage(&mut self, text: &str) {
        self.io.report(None, text);
    }
}

impl Control for Reporter<'_> {
    fn cancelled(&mut self) -> bool {
        self.io.cancelled()
    }

    fn progress(&mut self, p: &Progress) {
        let now = self.io.elapsed_s();
        let new_step = self.last_step != Some(p.step);
        if !new_step && now - self.last_said_s < MIN_GAP_S {
            return;
        }
        self.last_step = Some(p.step);
        self.last_said_s = now;
        let left = time_left_s(now, p.step, self.total_nm, p.nm_to_go);
        let fraction = p
            .fraction
            .is_finite()
            .then(|| p.fraction.clamp(0.0, 1.0) as f32);
        self.io
            .report(fraction, &progress_line(p.time_ms, p.nm_to_go, left));
    }
}

impl TripControl for Reporter<'_> {}
