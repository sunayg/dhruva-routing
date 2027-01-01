// SPDX-License-Identifier: GPL-3.0-or-later
//! Getting a missing forecast from another plugin, through the app (design
//! marks-and-forecast §3). Nothing here calls the host: the glue asks, gets
//! and cancels, and tells this what came back. Nothing is kept in a file: a
//! restarted plugin asks again.

use crate::job::{BoatSpec, Pos};
use isochrone::geo::{LatLon, gc_distance_nm};

/// Least time between two asks (the engine's limit).
pub const ASK_GAP_MS: i64 = 1_000;
/// Offers older than this are asked for again.
const KEEP_MS: i64 = 3_600_000;
/// At least this long after leaving is asked for.
const LEAST_SPAN_MS: i64 = 24 * 3_600_000;
const MAX_OFFERS: usize = 32;
const MAX_TITLE: usize = 60;
const MAX_ABOUT: usize = 120;
const MAX_LINE: usize = 80;

/// What a person could change that makes another ask. Not the time of day
/// when leaving now, nor small moves of the boat.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// None: from the boat.
    pub from: Option<Pos>,
    pub to: Pos,
    /// Each stop's place, its second one for a gate, and its stay.
    pub rows: Vec<(Pos, Option<Pos>, f64)>,
    /// Where the boat is, to a quarter of a degree, when from the boat.
    pub boat_at: Option<(i32, i32)>,
    pub leave_ms: Option<i64>,
    /// The boat's cautious speed.
    pub kn: f64,
    pub waves: bool,
    pub currents: bool,
}

/// One offer as the supplier made it, its texts cut to one short line.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub id: String,
    pub title: String,
    pub about: String,
    pub ends_ms: i64,
    pub size_bytes: u64,
    pub supplier: String,
}

/// What there is to pick from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offers {
    pub list: Vec<Offer>,
    /// On mobile data.
    pub metered: bool,
    /// Suppliers that did not answer in time.
    pub unanswered: u32,
    /// A get was refused: the supplier runs a job.
    pub busy: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    /// Nothing asked.
    #[default]
    None,
    /// Asked, or about to be.
    Asking,
    Offers(Offers),
    Downloading {
        offers: Offers,
        fraction: Option<f32>,
        text: String,
    },
    Failed {
        offers: Offers,
        why: String,
    },
}

/// Why an ask was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Too soon: again later.
    Later,
    /// This app or plugin cannot ask: as if nobody supplies.
    Never,
}

/// Why a get was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GetError {
    /// The supplier runs a job.
    Busy,
    /// The supplier or the ask is gone.
    Gone,
}

#[derive(Clone, Debug, Default)]
pub struct Forecast {
    phase: Phase,
    /// What is, or is to be, asked for.
    key: Option<Key>,
    /// The number of the ask that is out.
    ask: Option<u64>,
    /// An ask waits to be sent.
    pending: bool,
    /// When the ask was last tried, and when the offers' ask was sent.
    tried_ms: Option<i64>,
    asked_ms: i64,
    /// The offer the person picked: its supplier and title.
    chosen: Option<(String, String)>,
}

/// One line of plain text, at most `max` characters.
fn line(s: &str, max: usize) -> String {
    let words: Vec<&str> = s
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect();
    words.join(" ").chars().take(max).collect()
}

impl Forecast {
    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn key(&self) -> Option<&Key> {
        self.key.as_ref()
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    /// Drops what is known: the next need asks anew. A job goes on.
    pub fn forget(&mut self) {
        self.phase = Phase::None;
        self.key = None;
        self.ask = None;
        self.pending = false;
    }

    /// What is needed now, as the panel shows it; None: nothing.
    pub fn need(&mut self, key: Option<Key>, now_ms: i64) {
        // a new ask would end the news of the download
        if matches!(self.phase, Phase::Downloading { .. }) {
            return;
        }
        let Some(key) = key else {
            // not sent yet: it is not wanted any more
            if self.pending {
                self.forget();
            }
            return;
        };
        let old = !self.pending && now_ms.saturating_sub(self.asked_ms) > KEEP_MS;
        if self.key.as_ref() == Some(&key) && self.phase != Phase::None && !old {
            return;
        }
        self.key = Some(key);
        self.pending = true;
        self.phase = Phase::Asking;
    }

    /// How long to wait before the ask that is due; None: none is.
    pub fn wait_ms(&self, now_ms: i64) -> Option<u64> {
        if !self.pending {
            return None;
        }
        let since = self.tried_ms.map_or(ASK_GAP_MS, |t| now_ms - t);
        Some((ASK_GAP_MS - since).clamp(0, ASK_GAP_MS) as u64)
    }

    /// The host's answer to the ask.
    pub fn asked(&mut self, result: Result<u64, Refused>, now_ms: i64) {
        self.tried_ms = Some(now_ms);
        match result {
            Ok(ask) => {
                self.ask = Some(ask);
                self.asked_ms = now_ms;
                self.pending = false;
            }
            Err(Refused::Later) => {}
            Err(Refused::Never) => {
                self.ask = None;
                self.asked_ms = now_ms;
                self.pending = false;
                self.phase = Phase::Offers(Offers::default());
            }
        }
    }

    pub fn offers(&mut self, ask: u64, metered: bool, unanswered: u32, list: Vec<Offer>) {
        // an answer to what was needed before is nothing now
        let stale = self.pending || self.ask != Some(ask);
        if stale || matches!(self.phase, Phase::Downloading { .. }) {
            return;
        }
        let list = list
            .into_iter()
            .take(MAX_OFFERS)
            .map(|o| Offer {
                id: line(&o.id, MAX_TITLE),
                title: line(&o.title, MAX_TITLE),
                about: line(&o.about, MAX_ABOUT),
                supplier: line(&o.supplier, MAX_TITLE),
                ..o
            })
            .collect();
        self.phase = Phase::Offers(Offers {
            list,
            metered,
            unanswered,
            busy: false,
        });
    }

    fn the_offers(&self) -> Option<&Offers> {
        match &self.phase {
            Phase::Offers(offers)
            | Phase::Downloading { offers, .. }
            | Phase::Failed { offers, .. } => Some(offers),
            Phase::None | Phase::Asking => None,
        }
    }

    /// The offer to show: the one picked, else the first that reaches
    /// `arrive_ms`, else the first.
    pub fn best(&self, arrive_ms: i64) -> Option<&Offer> {
        let list = &self.the_offers()?.list;
        let picked = self.chosen.as_ref().and_then(|(supplier, title)| {
            list.iter()
                .find(|o| &o.supplier == supplier && &o.title == title)
        });
        picked
            .or_else(|| list.iter().find(|o| o.ends_ms >= arrive_ms))
            .or_else(|| list.first())
    }

    /// The person picked an offer from the list.
    pub fn choose(&mut self, id: &str) {
        let found = self
            .the_offers()
            .and_then(|o| o.list.iter().find(|o| o.id == id));
        if let Some(o) = found {
            self.chosen = Some((o.supplier.clone(), o.title.clone()));
        }
    }

    /// The ask whose download runs.
    pub fn running(&self) -> Option<u64> {
        self.ask
            .filter(|_| matches!(self.phase, Phase::Downloading { .. }))
    }

    /// Download was pressed: what to get.
    pub fn press_get(&self, arrive_ms: i64) -> Option<(u64, String)> {
        if matches!(self.phase, Phase::Downloading { .. }) {
            return None;
        }
        Some((self.ask?, self.best(arrive_ms)?.id.clone()))
    }

    /// The host's answer to the get.
    pub fn got(&mut self, result: Result<(), GetError>) {
        let Some(mut offers) = self.the_offers().cloned() else {
            return;
        };
        match result {
            Ok(()) => {
                offers.busy = false;
                self.phase = Phase::Downloading {
                    offers,
                    fraction: None,
                    text: String::new(),
                };
            }
            Err(GetError::Busy) => {
                offers.busy = true;
                self.phase = Phase::Offers(offers);
            }
            Err(GetError::Gone) => self.forget(),
        }
    }

    pub fn progress(&mut self, f: Option<f32>, words: &str) {
        if let Phase::Downloading { fraction, text, .. } = &mut self.phase {
            *fraction = f.filter(|f| f.is_finite()).map(|f| f.clamp(0.0, 1.0));
            *text = line(words, MAX_LINE);
        }
    }

    /// The job is done. True if it was one started here.
    pub fn done(&mut self) -> bool {
        let ours = matches!(self.phase, Phase::Downloading { .. });
        if ours {
            self.forget();
        }
        ours
    }

    pub fn stopped(&mut self) {
        if let Phase::Downloading { offers, .. } = &self.phase {
            self.phase = Phase::Offers(offers.clone());
        }
    }

    pub fn failed(&mut self, why: &str) {
        if let Phase::Downloading { offers, .. } = &self.phase {
            self.phase = Phase::Failed {
                offers: offers.clone(),
                why: line(why, MAX_LINE),
            };
        }
    }

    /// Another plugin's fields changed: its answer may too.
    pub fn fields_changed(&mut self) {
        if matches!(self.phase, Phase::Offers(_)) {
            self.forget();
        }
    }
}

// ------------------------------------------------------------ what to ask

/// A speed the boat will very likely make, for when it may arrive.
pub fn cautious_kn(boat: &BoatSpec) -> f64 {
    match boat {
        BoatSpec::Motor { cruise_kn } => cruise_kn.clamp(1.0, 100.0),
        BoatSpec::Typical(id) => match id.as_str() {
            "sail-35" => 4.5,
            "sail-40" | "cat-40" => 5.0,
            _ => 4.0,
        },
        BoatSpec::File(_) => 4.0,
    }
}

/// When a boat at `kn` would be at the last of `places`, by straight lines,
/// with `stay_h` of stops.
pub fn arrival_ms(places: &[Pos], kn: f64, stay_h: f64, leave_ms: i64) -> i64 {
    let at = |p: &Pos| LatLon {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    };
    let nm: f64 = places
        .windows(2)
        .map(|w| gc_distance_nm(at(&w[0]), at(&w[1])))
        .sum();
    let hours = nm / kn.max(1.0) + stay_h.max(0.0);
    leave_ms.saturating_add((hours * 3_600_000.0) as i64)
}

/// Until when to ask: half as much again as the trip takes, a day at least.
pub fn asked_to_ms(leave_ms: i64, arrive_ms: i64) -> i64 {
    let span = arrive_ms.saturating_sub(leave_ms).max(0);
    leave_ms.saturating_add((span.saturating_add(span / 2)).max(LEAST_SPAN_MS))
}

/// A box in degrees. `west` above `east`: it crosses 180°.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

/// `lon` in -180 to 180.
fn wrap(lon: f64) -> f64 {
    (lon + 180.0).rem_euclid(360.0) - 180.0
}

/// The box of `places`, grown on each side by a quarter of the trip's
/// length, 1° to 10°.
pub fn area_of(places: &[Pos]) -> Area {
    let lats = places.iter().map(|p| p.lat_deg);
    let south = lats.clone().fold(90.0, f64::min);
    let north = lats.fold(-90.0, f64::max);
    // the shortest arc that has every longitude: all but the widest gap
    let mut lons: Vec<f64> = places.iter().map(|p| wrap(p.lon_deg)).collect();
    lons.sort_by(f64::total_cmp);
    let n = lons.len();
    let (mut west, mut east) = (lons.first().copied(), lons.last().copied());
    let mut widest = match (west, east) {
        (Some(w), Some(e)) => w + 360.0 - e,
        _ => 360.0,
    };
    for i in 1..n {
        let gap = lons[i] - lons[i - 1];
        if gap > widest {
            widest = gap;
            (west, east) = (Some(lons[i]), Some(lons[i - 1]));
        }
    }
    let (west, east) = (west.unwrap_or(0.0), east.unwrap_or(0.0));
    let nm = (arrival_ms(places, 1.0, 0.0, 0) as f64) / 3_600_000.0;
    let grow = (nm / 60.0 / 4.0).clamp(1.0, 10.0);
    // degrees of longitude are shorter away from the equator
    let mid = ((south + north) / 2.0).to_radians();
    let grow_lon = (grow / libm::cos(mid).max(0.1)).clamp(1.0, 10.0);
    let round_the_world = 360.0 - widest + 2.0 * grow_lon >= 360.0;
    Area {
        south: (south - grow).max(-90.0),
        north: (north + grow).min(90.0),
        west: if round_the_world {
            -180.0
        } else {
            wrap(west - grow_lon)
        },
        east: if round_the_world {
            180.0
        } else {
            wrap(east + grow_lon)
        },
    }
}

/// "2.9 MB".
pub fn size_text(bytes: u64) -> String {
    let mb = (bytes as f64 / 1e6).max(0.1);
    if mb < 10.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{mb:.0} MB")
    }
}
