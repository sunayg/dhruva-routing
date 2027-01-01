// SPDX-License-Identifier: GPL-3.0-or-later
//! Opening a picked GRIB file: the work of the `open-file` job, and what is
//! said of each way it can go (GRIB files design §2).
//!
//! The job's glue is in `plugin.rs`. Everything here is plain Rust.

use crate::opened::{MAX_FILE_BYTES, Opened, OpenedFiles, Refused};
use crate::share_files::NotShared;
use crate::text;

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
                    Some(NotShared::NoRoom) => out.push(says_no_room(&d.name)),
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
