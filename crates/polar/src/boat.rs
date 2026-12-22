// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from weather_routing_pi src/Boat.cpp (`Boat::OpenXML`,
// `FindBestPolarForCondition`, `FastestPolar`).
// Copyright (C) 2016 by Sean D'Epagnier (GPL-3.0-or-later).

//! A boat: several polars, one for each sail plan, and where to use each.

use crate::polar::{Polar, SpeedStatus};
use crate::region::Region;
use crate::table::{MAX_INPUT_BYTES, ParseError};
use crate::util::strtod;

const MAX_POLARS: usize = 64;

/// A boat file (`<OpenCPNWeatherRoutingBoat>`) with its polars.
#[derive(Debug, Clone)]
pub struct Boat {
    pub polars: Vec<Polar>,
}

impl Boat {
    /// Reads a boat XML file:
    ///
    /// ```xml
    /// <OpenCPNWeatherRoutingBoat>
    ///   <Polar FileName="cruiser.pol" CrossOverPercentage="0"
    ///          CrossOverContours="cruiser.contours"/>
    ///   <Polar FileName="spinnaker.pol" CrossOverPercentage="5"/>
    /// </OpenCPNWeatherRoutingBoat>
    /// ```
    ///
    /// The reader does not touch the disk: `load` is asked for each polar
    /// file and contour file by the name the XML gives, and returns its
    /// bytes (polars may be packed), or `None` if it cannot. A polar that
    /// cannot be loaded is an error; a missing contour file leaves that
    /// polar with an empty contour (as the classic does).
    ///
    /// As the classic, if ANY polar lacks `CrossOverContours` or
    /// `StandaloneContours`, the whole boat is in "generate" mode: the
    /// contours that were read are dropped for ALL polars, and the boat
    /// picks the fastest polar directly (see [`Boat::fastest_polar`]), our
    /// stand-in for `GenerateCrossOverChart`.
    pub fn parse(
        name: &str,
        xml: &str,
        load: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Boat, ParseError> {
        let err = |msg: &str| ParseError::new(name, 0, msg);
        if xml.len() > MAX_INPUT_BYTES {
            return Err(err("file too big"));
        }
        let opt = roxmltree::ParsingOptions {
            nodes_limit: 200_000,
            ..Default::default()
        };
        let doc = roxmltree::Document::parse_with_options(xml, opt)
            .map_err(|e| ParseError::new(name, 0, format!("not a valid XML file: {e}")))?;
        let root = doc.root_element();
        if root.tag_name().name() != "OpenCPNWeatherRoutingBoat" {
            return Err(err("not a boat file (no OpenCPNWeatherRoutingBoat node)"));
        }
        let mut polars = Vec::new();
        let mut generate = false;
        for e in root.children().filter(|n| n.is_element()) {
            if e.tag_name().name() != "Polar" {
                continue;
            }
            if polars.len() >= MAX_POLARS {
                return Err(err("too many polars"));
            }
            let Some(file) = e.attribute("FileName") else {
                return Err(err("Polar has no FileName"));
            };
            let region = |attr: &str, load: &mut dyn FnMut(&str) -> Option<Vec<u8>>| {
                e.attribute(attr).map(|f| match load(f) {
                    Some(b) => Region::parse(&String::from_utf8_lossy(&b)),
                    None => Region::default(),
                })
            };
            let cross_over = region("CrossOverContours", load);
            let standalone = region("StandaloneContours", load);
            generate |= cross_over.is_none() || standalone.is_none();
            let Some(bytes) = load(file) else {
                return Err(err(&format!("cannot read polar file {file}")));
            };
            let mut polar = Polar::open_bytes(file, &bytes)?;
            polar.cross_over = cross_over;
            polar.standalone = standalone;
            polar.cross_over_percentage = e
                .attribute("CrossOverPercentage")
                .map(|s| strtod(s.as_bytes()))
                .unwrap_or(0.0)
                / 100.0;
            polars.push(polar);
        }
        if polars.is_empty() {
            return Err(err("boat has no polars"));
        }
        if generate {
            for p in &mut polars {
                p.cross_over = None;
                p.standalone = None;
            }
        }
        Ok(Boat { polars })
    }

    /// Is polar `p` the one to use here? Like `Polar::inside_cross_over`,
    /// but a polar with no contour counts as inside where it is the
    /// fastest ([`Boat::fastest_polar`]) — the classic plugin builds those
    /// contours itself the first time it reads the boat.
    pub fn inside_cross_over(
        &self,
        p: usize,
        twa_deg: f64,
        tws_kn: f64,
        optimize_tacking: bool,
    ) -> Result<(), SpeedStatus> {
        let polar = self.polars.get(p).ok_or(SpeedStatus::NoPolarData)?;
        if polar.cross_over.is_some() {
            return polar.inside_cross_over(twa_deg, tws_kn, optimize_tacking);
        }
        let (twa, tws) = polar.cross_over_precheck(twa_deg, tws_kn, optimize_tacking)?;
        if self.fastest_polar(p, twa as f64, tws as f64) {
            Ok(())
        } else {
            Err(SpeedStatus::InvalidSailConfiguration)
        }
    }

    /// `FastestPolar`: polar `p`, with its cross-over percentage added, is
    /// at least as fast as every other polar at this angle and wind speed
    /// (the others count at their own speed). The classic only builds its
    /// contours for wind speeds above 0 and under 40 kn; the same limit
    /// holds here.
    pub fn fastest_polar(&self, p: usize, twa_deg: f64, tws_kn: f64) -> bool {
        const MAX_VW: f64 = 40.0;
        if tws_kn <= 0.0 || tws_kn >= MAX_VW {
            return false;
        }
        let Some(me) = self.polars.get(p) else {
            return false;
        };
        let speed = me.speed(twa_deg, tws_kn, true, false).unwrap_or(f64::NAN)
            * (1.0 + me.cross_over_percentage);
        for (i, other) in self.polars.iter().enumerate() {
            if i == p {
                continue;
            }
            if other
                .speed(twa_deg, tws_kn, true, false)
                .unwrap_or(f64::NAN)
                > speed
            {
                return false;
            }
        }
        speed > 0.0
    }

    /// The polar to use for this angle and wind speed, or 0 if none fits.
    /// See [`Boat::find_best_polar`].
    pub fn best_polar(&self, twa_deg: f64, tws_kn: f64) -> usize {
        self.find_best_polar(None, twa_deg, tws_kn, false)
            .unwrap_or(0)
    }

    /// [`Boat::find_best_polar_status`] without the status.
    pub fn find_best_polar(
        &self,
        current: Option<usize>,
        twa_deg: f64,
        tws_kn: f64,
        optimize_tacking: bool,
    ) -> Option<usize> {
        self.find_best_polar_status(current, twa_deg, tws_kn, optimize_tacking)
            .0
    }

    /// `FindBestPolarForCondition`. In order:
    ///
    /// 1. the current polar, if it is still inside its contour;
    /// 2. the first other polar inside its contour;
    /// 3. the best compromise: if the reason the last polar failed was
    ///    light wind, a polar covering the angle (the lightest wind first);
    ///    angle too low or too high, the polar that gets closest to the
    ///    wind or furthest downwind; otherwise one that fails for the same
    ///    reason. The current polar gets a 10 % bonus.
    ///
    /// Returns the polar (`None` if none fits) and the status of the last
    /// polar tried in steps 1 and 2 (`Success` when one was found), the
    /// value the classic leaves in its `status` argument. `twa_deg` should
    /// be 0–180 (to the wind).
    pub fn find_best_polar_status(
        &self,
        current: Option<usize>,
        twa_deg: f64,
        tws_kn: f64,
        optimize_tacking: bool,
    ) -> (Option<usize>, SpeedStatus) {
        let mut status = if self.polars.is_empty() {
            SpeedStatus::NoPolarData
        } else {
            SpeedStatus::Success
        };
        let check = |p: usize, status: &mut SpeedStatus| -> bool {
            match self.inside_cross_over(p, twa_deg, tws_kn, optimize_tacking) {
                Ok(()) => {
                    *status = SpeedStatus::Success;
                    true
                }
                Err(e) => {
                    *status = e;
                    false
                }
            }
        };
        let cur = current.filter(|&c| c < self.polars.len());
        if let Some(c) = cur
            && check(c, &mut status)
        {
            return (Some(c), status);
        }
        for i in 0..self.polars.len() {
            if Some(i) != cur && check(i, &mut status) {
                return (Some(i), status);
            }
        }

        // No polar fits by the contours. Look for the best compromise.
        let initial = status;
        let mut best: Option<usize> = None;
        let mut best_score = -1.0f64;
        for (i, polar) in self.polars.iter().enumerate() {
            let (Some((min_angle, max_angle)), Some((min_wind, max_wind))) =
                (polar.min_max_angle(), polar.min_max_tws())
            else {
                continue;
            };
            let twa = twa_deg;
            let tws = tws_kn;
            let heading_in_range = twa >= min_angle && twa <= max_angle;
            let wind_in_range = tws >= min_wind && tws <= max_wind;

            let mut score;
            match initial {
                SpeedStatus::WindTooLight => {
                    if !heading_in_range {
                        continue;
                    }
                    score = tws / min_wind;
                }
                SpeedStatus::AngleTooLow => {
                    if !wind_in_range {
                        continue;
                    }
                    score = 1.0 - min_angle / 45.0;
                    let diff = (twa - min_angle).abs();
                    if twa < min_angle {
                        score += 0.5 * (1.0 - diff / 45.0);
                    } else {
                        score += 0.5;
                    }
                }
                SpeedStatus::AngleTooHigh => {
                    if !wind_in_range {
                        continue;
                    }
                    score = max_angle / 180.0;
                    let diff = (twa - max_angle).abs();
                    if twa > max_angle {
                        score += 0.5 * (1.0 - diff / 45.0);
                    } else {
                        score += 0.5;
                    }
                }
                _ => {
                    let mut why = SpeedStatus::Success;
                    if check(i, &mut why) {
                        score = 1.0;
                    } else if why == initial {
                        score = 0.5;
                    } else {
                        continue;
                    }
                }
            }
            if Some(i) == cur {
                score *= 1.1;
            }
            if score > best_score {
                best_score = score;
                best = Some(i);
            }
        }
        (best, initial)
    }
}
