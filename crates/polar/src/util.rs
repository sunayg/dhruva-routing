// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from weather_routing_pi src/Utilities.cpp and src/Polar.cpp.
// Copyright (C) 2016 by Sean D'Epagnier (GPL-3.0-or-later).

use core::f64::consts::PI;

/// Same expression order as the classic `deg2rad`, so results match.
pub(crate) fn deg2rad(degrees: f64) -> f64 {
    PI * degrees / 180.0
}

pub(crate) fn rad2deg(radians: f64) -> f64 {
    180.0 * radians / PI
}

/// Brings an angle into 0..360. The classic loops subtract 360 one step at
/// a time; far-out values are first cut down with `fmod` so that no input
/// can make this spin. Non-finite input stays NaN.
pub(crate) fn positive_degrees(degrees: f64) -> f64 {
    if !degrees.is_finite() {
        return f64::NAN;
    }
    let mut d = degrees;
    if d.abs() >= 1.0e6 {
        d = libm::fmod(d, 360.0);
    }
    while d < 0.0 {
        d += 360.0;
    }
    while d >= 360.0 {
        d -= 360.0;
    }
    d
}

/// Brings an angle into -180..180 (as the loops in `DirectionApparentWind`).
pub(crate) fn heading_180(degrees: f64) -> f64 {
    if !degrees.is_finite() {
        return f64::NAN;
    }
    let mut d = degrees;
    if d.abs() >= 1.0e6 {
        d = libm::fmod(d, 360.0);
    }
    while d > 180.0 {
        d -= 360.0;
    }
    while d < -180.0 {
        d += 360.0;
    }
    d
}

/// The value of y at x on the line through (x1, y1) and (x2, y2).
/// Classic `interp_value`, including its edge cases (x equal to an end
/// point returns that end's y; equal x1 and x2 return y1).
pub(crate) fn interp_value(x: f64, x1: f64, x2: f64, y1: f64, y2: f64) -> f64 {
    if x == x1 {
        return y1;
    }
    if x == x2 {
        return y2;
    }
    if x2 - x1 != 0.0 {
        (y2 - y1) * (x - x1) / (x2 - x1) + y1
    } else {
        y1
    }
}

/// `strtod` as the classic reader uses it: skips leading white space,
/// reads the longest decimal number at the start and returns 0 if there is
/// none. (No hex, `inf` or `nan` words.)
pub(crate) fn strtod(tok: &[u8]) -> f64 {
    let mut i = 0;
    while i < tok.len() && matches!(tok[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
        i += 1;
    }
    let start = i;
    if i < tok.len() && (tok[i] == b'+' || tok[i] == b'-') {
        i += 1;
    }
    let mut digits = 0;
    while i < tok.len() && tok[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < tok.len() && tok[i] == b'.' {
        i += 1;
        while i < tok.len() && tok[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return 0.0;
    }
    if i < tok.len() && (tok[i] == b'e' || tok[i] == b'E') {
        let mut j = i + 1;
        if j < tok.len() && (tok[j] == b'+' || tok[j] == b'-') {
            j += 1;
        }
        let es = j;
        while j < tok.len() && tok[j].is_ascii_digit() {
            j += 1;
        }
        if j > es {
            i = j;
        }
    }
    core::str::from_utf8(&tok[start..i])
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0)
}
