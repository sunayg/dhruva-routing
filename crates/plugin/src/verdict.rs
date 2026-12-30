// SPDX-License-Identifier: GPL-3.0-or-later
//! Would a run refuse a picked place? Asked as soon as it is picked, with
//! the run's own limits, so that it is said before Find route.
//!
//! The charts are asked about a leg of no length: first at the point, then
//! with the clearance. Only an answer from a detailed chart is believed:
//! the world map alone is too coarse near a shore, and a run there says for
//! itself what is wrong. Unknown depth, no answer and an error are not a
//! no.

use crate::job::Pos;
use dhruva_plugin_sdk::dhruva::plugin::chart_query::{
    CheckOptions, Segment, SegmentClass, SegmentResult,
};
use dhruva_plugin_sdk::dhruva::plugin::types::{HostError, LatLon};

/// What the charts say of a place, the worst last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    #[default]
    Fine,
    /// Nothing wrong at the point, but land or too little water is within
    /// the clearance.
    TooClose,
    TooShallow,
    OnLand,
}

/// Clear places remembered; past it the oldest is asked again.
const KEPT: usize = 64;

/// Asks the charts, and remembers the places they said are clear, under
/// which limits. A bad place is asked again each time, so that a better
/// chart clears it at once.
#[derive(Default)]
pub struct Checker {
    clear: Vec<(Pos, f64, f64)>,
}

/// One class a place, or none when there is no full answer. The flag: the
/// answer is from a detailed chart.
fn ask(
    check: &mut impl FnMut(&[Segment], CheckOptions) -> Result<Vec<SegmentResult>, HostError>,
    places: &[Pos],
    options: CheckOptions,
) -> Option<Vec<(SegmentClass, bool)>> {
    if places.is_empty() {
        return Some(Vec::new());
    }
    let legs: Vec<Segment> = places
        .iter()
        .map(|p| {
            let at = LatLon {
                lat_deg: p.lat_deg,
                lon_deg: p.lon_deg,
            };
            Segment { from: at, to: at }
        })
        .collect();
    let answers = check(&legs, options).ok()?;
    (answers.len() == places.len()).then(|| {
        answers
            .iter()
            .map(|a| (a.class, !a.base_map_only))
            .collect()
    })
}

impl Checker {
    /// The places a run with these limits would refuse, and why.
    pub fn bad(
        &mut self,
        places: &[Pos],
        min_depth_m: f64,
        clearance_m: f64,
        mut check: impl FnMut(&[Segment], CheckOptions) -> Result<Vec<SegmentResult>, HostError>,
    ) -> Vec<(Pos, Verdict)> {
        let mut new: Vec<Pos> = Vec::new();
        for p in places {
            let known = self.clear.contains(&(*p, min_depth_m, clearance_m));
            if !known && !new.contains(p) {
                new.push(*p);
            }
        }
        let options = |clearance_m| CheckOptions {
            min_depth_m,
            clearance_m,
        };
        let mut bad = Vec::new();
        let Some(at_point) = ask(&mut check, &new, options(0.0)) else {
            return bad;
        };
        // the rest, with whether the point itself was said to be clear
        let mut rest = Vec::new();
        let mut clear = Vec::new();
        for (p, (class, detailed)) in new.into_iter().zip(at_point) {
            match class {
                SegmentClass::Land if detailed => bad.push((p, Verdict::OnLand)),
                SegmentClass::Shallow if detailed => bad.push((p, Verdict::TooShallow)),
                _ => {
                    rest.push(p);
                    clear.push(class == SegmentClass::Clear && detailed);
                }
            }
        }
        let near = if clearance_m > 0.0 {
            ask(&mut check, &rest, options(clearance_m))
        } else {
            Some(vec![(SegmentClass::Clear, true); rest.len()])
        };
        let Some(near) = near else {
            return bad;
        };
        for ((p, clear), (class, detailed)) in rest.into_iter().zip(clear).zip(near) {
            match class {
                SegmentClass::Land | SegmentClass::Shallow if detailed => {
                    bad.push((p, Verdict::TooClose));
                }
                SegmentClass::Clear if detailed && clear => {
                    if self.clear.len() >= KEPT {
                        self.clear.remove(0);
                    }
                    self.clear.push((p, min_depth_m, clearance_m));
                }
                _ => {}
            }
        }
        bad
    }
}
