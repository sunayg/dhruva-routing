// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from weather_routing_pi src/PolygonRegion.cpp (parse and Contains).
// Copyright (C) 2016 by Sean D'Epagnier (GPL-3.0-or-later).

use crate::util::strtod;

/// A set of polygons in the (TWA degrees, TWS knots) plane: the cross-over
/// contour of a polar, the area where that polar is the one to use.
///
/// Text form (as the classic contour files): contours end with `;`,
/// numbers are separated by `,`, as `x1,y1,x2,y2,;`. A point is inside when
/// an odd number of contours enclose it, so a clockwise contour inside an
/// outer one makes a hole. Coordinates are `f32`, as in the classic code.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Region {
    contours: Vec<Vec<(f32, f32)>>,
}

/// Bounds on what a contour file may hold.
const MAX_CONTOURS: usize = 10_000;
const MAX_POINTS: usize = 1_000_000;

impl Region {
    /// Reads the text form. Never fails: empty contours are dropped, an odd
    /// last number is dropped, and anything past the size caps is ignored.
    pub fn parse(text: &str) -> Region {
        let mut contours = Vec::new();
        let mut total = 0usize;
        for part in text.split(';') {
            if contours.len() >= MAX_CONTOURS || total >= MAX_POINTS {
                break;
            }
            // like the classic Split: a final "," does not make an empty piece
            let part = part.trim();
            let part = part.strip_suffix(',').unwrap_or(part);
            if part.is_empty() {
                continue;
            }
            let nums: Vec<f64> = part
                .split(',')
                .take(2 * MAX_POINTS)
                .map(|s| strtod(s.as_bytes()))
                .collect();
            let n = nums.len() / 2;
            if n == 0 {
                continue;
            }
            let pts: Vec<(f32, f32)> = (0..n)
                .map(|i| (nums[2 * i] as f32, nums[2 * i + 1] as f32))
                .collect();
            total += pts.len();
            contours.push(pts);
        }
        Region { contours }
    }

    pub fn is_empty(&self) -> bool {
        self.contours.is_empty()
    }

    /// Classic `PolygonRegion::Contains`: crossing-number test with the same
    /// edge rules (points on the left and bottom edges count as inside).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let mut total = 0u32;
        for c in &self.contours {
            let n = c.len();
            if n == 0 {
                continue;
            }
            let (mut xl, mut yl) = c[n - 1];
            for &(xc, yc) in c {
                let (x0, x1, y0, y1) = if xl < xc {
                    (xl, xc, yl, yc)
                } else {
                    (xc, xl, yc, yl)
                };
                if x >= x0 {
                    if x == x0 {
                        if x == x1 {
                            if y <= y0 && y > y1 {
                                total += 1;
                            }
                        } else if y <= y0 {
                            total += 1;
                        }
                    } else if x < x1 {
                        if y <= y0 {
                            if y <= y1 {
                                total += 1;
                            } else {
                                let (dx, dy, sx, sy) = (x - x0, y - y0, x1 - x0, y1 - y0);
                                if dy * sx >= sy * dx {
                                    total += 1;
                                }
                            }
                        } else if y <= y1 {
                            let (dx, dy, sx, sy) = (x - x0, y - y0, x1 - x0, y1 - y0);
                            if dy * sx <= sy * dx {
                                total += 1;
                            }
                        }
                    }
                }
                xl = xc;
                yl = yc;
            }
        }
        total & 1 == 1
    }
}
