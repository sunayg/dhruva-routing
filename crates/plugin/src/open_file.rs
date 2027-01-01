// SPDX-License-Identifier: GPL-3.0-or-later
//! Opening a picked GRIB file: the work of the `open-file` job, and what is
//! said of each way it can go (GRIB files design §2).
//!
//! The job's glue is in `plugin.rs`. Everything here is plain Rust.

use crate::fields::covers;
use crate::opened::{MAX_FILE_BYTES, Opened, OpenedFiles, Refused};
use crate::share_files::{NotShared, Publish, Report, Sharing};
use crate::text;
use dhruva_plugin_sdk::dhruva::plugin::fields::Bbox;
use grib::grids::Quantity;
use isochrone::geo::LatLon;

/// What the file window offers.
pub const EXTENSIONS: [&str; 6] = ["grb", "grb2", "grib", "grib2", "gz", "bz2"];
/// The most the host gives in one read.
const PIECE: u64 = 1 << 20;

/// The file the person picked.
pub trait Picked {
    fn name(&self) -> String;
    fn size_bytes(&self) -> u64;
    /// Up to `len` bytes from `offset`.
    fn read(&self, offset: u64, len: u64) -> Option<Vec<u8>>;
}

/// The job as opening sees it.
pub trait Watch {
    fn progress(&mut self, fraction: Option<f32>, line: &str);
    fn cancelled(&mut self) -> bool;
}

/// A file that is now kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub id: String,
    pub name: String,
    /// Messages that could not be read, of how many.
    pub unread: Option<(usize, usize)>,
    pub wind: bool,
    pub waves: bool,
    pub currents: bool,
    /// When its last part ends.
    pub ends_ms: i64,
    /// Its wind does not reach the start, so the plan's wind is as before.
    pub away: bool,
    /// Kept, but not in the field store: it cannot be used yet.
    pub not_shared: Option<NotShared>,
}

/// What the `open-file` job came to: what the panel shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Opened(Done),
    /// Not opened, and why.
    Refused {
        name: String,
        why: Refused,
    },
    /// The person closed the file window, or cancelled the job.
    Cancelled,
    /// The file window could not be shown.
    NoPicker,
}

/// A text for the panel. The app writes times in the person's zone, so a
/// time is a cell between two pieces of words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Say {
    Line(String),
    Timed {
        before: String,
        ms: i64,
        after: &'static str,
    },
}

impl Say {
    /// The words alone, for a log or a job's answer.
    pub fn words(&self) -> String {
        match self {
            Say::Line(l) => l.clone(),
            Say::Timed { before, after, .. } => format!("{before}{after}"),
        }
    }
}

// ---- a function for each row of the design's table

pub fn says_ends_early(name: &str, ends_ms: i64) -> Say {
    Say::Timed {
        before: text::file_ends(name),
        ms: ends_ms,
        after: text::BEFORE_YOU_ARRIVE,
    }
}

pub fn says_not_at_start(name: &str) -> Say {
    Say::Line(text::file_not_at_start(name))
}

/// For a file with no wind. `with_wind`: the plan has a wind to use it with.
pub fn says_no_wind(name: &str, waves: bool, currents: bool, with_wind: bool) -> Say {
    Say::Line(match (waves, currents) {
        (true, true) => text::file_waves_currents(name, with_wind),
        (false, true) => text::file_only_currents(name, with_wind),
        _ => text::file_only_waves(name, with_wind),
    })
}

pub fn says_nothing_useful(name: &str) -> Say {
    Say::Line(text::file_nothing_useful(name))
}

pub fn says_ended(name: &str, ends_ms: i64) -> Say {
    Say::Timed {
        before: text::file_ended(name),
        ms: ends_ms,
        after: text::THEN_NOT_OPENED,
    }
}

pub fn says_damaged(name: &str) -> Say {
    Say::Line(text::file_damaged(name))
}

pub fn says_unread(name: &str, bad: usize, total: usize) -> Say {
    Say::Line(text::file_parts_unread(bad, total, name))
}

pub fn says_too_big(name: &str) -> Say {
    Say::Line(text::file_too_big(name))
}

pub fn says_no_room(name: &str) -> Say {
    Say::Line(text::file_no_room(name))
}

pub fn says_refused(name: &str, why: Refused) -> Say {
    match why {
        Refused::TooBig => says_too_big(name),
        Refused::TooMuch => Say::Line(text::file_too_much(name)),
        Refused::Damaged => says_damaged(name),
        Refused::Unread => Say::Line(text::file_not_read(name)),
        Refused::NothingUseful => says_nothing_useful(name),
        Refused::Ended(ms) => says_ended(name, ms),
        Refused::NoRoom => says_no_room(name),
        Refused::DeviceFull => Say::Line(text::file_device_full(name)),
        Refused::NotSaved => Say::Line(text::file_not_saved(name)),
    }
}

impl Outcome {
    /// The lines to show. `with_wind`: the plan has a wind.
    pub fn says(&self, with_wind: bool) -> Vec<Say> {
        match self {
            Outcome::Cancelled => Vec::new(),
            Outcome::NoPicker => vec![Say::Line(text::NO_FILE_WINDOW.to_string())],
            Outcome::Refused { name, why } => vec![says_refused(name, *why)],
            Outcome::Opened(d) => {
                let mut out = Vec::new();
                match d.not_shared {
                    // not kept by [`publish`]
                    Some(NotShared::NoRoom) => out.push(says_refused(&d.name, Refused::TooMuch)),
                    Some(NotShared::DiskFull) => {
                        out.push(says_refused(&d.name, Refused::DeviceFull))
                    }
                    Some(NotShared::NotAllowed) => {
                        out.push(Say::Line(text::file_not_allowed(&d.name)))
                    }
                    Some(NotShared::Refused) => out.push(Say::Line(text::file_not_usable(&d.name))),
                    None if !d.wind => {
                        out.push(says_no_wind(&d.name, d.waves, d.currents, with_wind))
                    }
                    None if d.away => out.push(says_not_at_start(&d.name)),
                    None => {}
                }
                if let Some((bad, total)) = d.unread {
                    out.push(says_unread(&d.name, bad, total));
                }
                out
            }
        }
    }
}

// ---- the work

/// "Remove a file first" only where there is a file to remove.
fn full(files: &OpenedFiles) -> Refused {
    if files.list().is_empty() {
        Refused::DeviceFull
    } else {
        Refused::NoRoom
    }
}

/// The file's bytes, in pieces. The size is looked at first.
fn read_all(picked: &dyn Picked, watch: &mut dyn Watch, name: &str) -> Result<Vec<u8>, Outcome> {
    let refused = |why| Outcome::Refused {
        name: name.to_string(),
        why,
    };
    let size = picked.size_bytes();
    if size > MAX_FILE_BYTES as u64 {
        return Err(refused(Refused::TooBig));
    }
    // all at once: growing by halves would hold the file twice
    let mut bytes = Vec::with_capacity(size as usize);
    let line = text::opening_file(name);
    while (bytes.len() as u64) < size {
        if watch.cancelled() {
            return Err(Outcome::Cancelled);
        }
        let at = bytes.len() as u64;
        watch.progress(Some(0.5 * at as f32 / size as f32), &line);
        let left = (size - at).min(PIECE);
        match picked.read(at, left) {
            Some(p) if !p.is_empty() && p.len() as u64 <= left => bytes.extend_from_slice(&p),
            _ => return Err(refused(Refused::Unread)),
        }
    }
    Ok(bytes)
}

fn done(o: &Opened, unread: Option<(usize, usize)>) -> Done {
    Done {
        id: o.id.clone(),
        name: o.name.clone(),
        unread,
        wind: o.has_wind(),
        waves: o.has_waves(),
        currents: o.has_currents(),
        ends_ms: o.ends_ms(),
        away: false,
        not_shared: None,
    }
}

/// Reads the picked file and keeps it. Publishing it is the caller's.
pub fn open(
    files: &mut OpenedFiles,
    picked: &dyn Picked,
    now_ms: i64,
    watch: &mut dyn Watch,
) -> Outcome {
    let name = picked.name();
    let bytes = match read_all(picked, watch, &name) {
        Ok(b) => b,
        Err(o) => return o,
    };
    if watch.cancelled() {
        return Outcome::Cancelled;
    }
    watch.progress(Some(0.5), text::READING_FILE);
    let before: Vec<String> = files.list().iter().map(|o| o.id.clone()).collect();
    let (id, unread) = match files.open(&name, bytes, now_ms) {
        Ok(v) => v,
        Err(Refused::NoRoom) => {
            let why = full(files);
            return Outcome::Refused { name, why };
        }
        Err(why) => return Outcome::Refused { name, why },
    };
    // cancelled while it was read: a new file does not stay
    if watch.cancelled() {
        if !before.contains(&id) {
            files.remove(&id);
        }
        return Outcome::Cancelled;
    }
    match files.get(&id) {
        Some(o) => Outcome::Opened(done(o, unread)),
        None => Outcome::Refused {
            name,
            why: Refused::NotSaved,
        },
    }
}

/// Puts a file just kept into the field store, before every other. One there
/// is no room for is then too much by itself: it is not kept. `wanted`: the
/// file that goes first when this one does not stay. The reports are for the
/// caller to act on.
pub fn publish(
    files: &mut OpenedFiles,
    sharing: &mut Sharing,
    store: &dyn Publish,
    mut done: Done,
    wanted: Option<String>,
    now_ms: i64,
) -> (Outcome, Vec<Report>) {
    sharing.retry();
    let first = [done.id.clone()];
    let mut reports = vec![sharing.sync(files, store, &first, now_ms, &mut || true)];
    done.not_shared = sharing.not_shared(&done.id);
    let why = match done.not_shared {
        Some(NotShared::NoRoom) => Some(Refused::TooMuch),
        // what is said of it depends on the files left once it is gone
        Some(NotShared::DiskFull) => None,
        // found damaged as it was read back
        _ if files.get(&done.id).is_none() => Some(Refused::NotSaved),
        _ => return (Outcome::Opened(done), reports),
    };
    reports.push(sharing.remove(files, store, &done.id, now_ms));
    let why = why.unwrap_or_else(|| full(files));
    // what made way for it goes back
    let wanted: Vec<String> = wanted.into_iter().collect();
    reports.push(sharing.sync(files, store, &wanted, now_ms, &mut || true));
    let name = done.name;
    (Outcome::Refused { name, why }, reports)
}

/// A kept file, as the panel lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub id: String,
    pub name: String,
    /// The model the file names, if it does.
    pub model: Option<String>,
    pub wind: bool,
    pub waves: bool,
    pub currents: bool,
    /// When its last part ends.
    pub ends_ms: i64,
    /// Where its wind is, or where it has none, what it has: south, west,
    /// north, east.
    pub areas: Vec<[f64; 4]>,
    /// Why it is not in the field store, if it is not: it is not used.
    pub out: Option<NotShared>,
}

impl Kept {
    /// Has it anything over this place?
    pub fn reaches(&self, at: LatLon) -> bool {
        self.areas.iter().any(|a| {
            let area = Bbox {
                south_deg: a[0],
                west_deg: a[1],
                north_deg: a[2],
                east_deg: a[3],
            };
            covers(&area, at)
        })
    }
}

/// The kept files, newest opened first. Only the list is read, no field.
pub fn kept(files: &OpenedFiles, sharing: &Sharing) -> Vec<Kept> {
    let one = |o: &Opened| {
        let wind = o.has_wind();
        let areas = o.parts.iter();
        let areas = areas.filter(|p| !wind || p.quantity == Quantity::Wind);
        Kept {
            id: o.id.clone(),
            name: o.name.clone(),
            model: o.model().map(str::to_string),
            wind,
            waves: o.has_waves(),
            currents: o.has_currents(),
            ends_ms: o.ends_ms(),
            areas: areas.map(|p| p.area).collect(),
            out: sharing.not_shared(&o.id),
        }
    };
    files.list().iter().map(one).collect()
}
