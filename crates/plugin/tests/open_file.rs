// SPDX-License-Identifier: GPL-3.0-or-later
//! The `open-file` job's work and its words: each row of the table in the
//! GRIB files design (§2).

#[path = "common/grib.rs"]
mod grib_build;

use grib_build::{HOUR_MS, Msg, REF_MS, file};
use routing_plugin::keep::Files;
use routing_plugin::keep::MemFiles;
use routing_plugin::open_file::{self, Done, Outcome, Picked, Say, Watch};
use routing_plugin::opened::{MAX_FILE_BYTES, OpenedFiles, Refused};
use routing_plugin::panel::{Env, Model};
use routing_plugin::share_files::NotShared;
use std::cell::Cell;

const NOW: i64 = REF_MS;

struct Mine {
    bytes: Vec<u8>,
    size: Option<u64>,
    fails_at: Option<u64>,
    reads: Cell<u32>,
}

impl Mine {
    fn new(bytes: Vec<u8>) -> Mine {
        Mine {
            bytes,
            size: None,
            fails_at: None,
            reads: Cell::new(0),
        }
    }
}

impl Picked for Mine {
    fn name(&self) -> String {
        "gfs.grb2".into()
    }
    fn size_bytes(&self) -> u64 {
        self.size.unwrap_or(self.bytes.len() as u64)
    }
    fn read(&self, offset: u64, len: u64) -> Option<Vec<u8>> {
        self.reads.set(self.reads.get() + 1);
        if self.fails_at.is_some_and(|at| offset >= at) {
            return None;
        }
        let from = (offset as usize).min(self.bytes.len());
        let to = (from + len as usize).min(self.bytes.len());
        Some(self.bytes[from..to].to_vec())
    }
}

/// Cancelled after so many looks.
struct Job {
    looks: u32,
    said: Vec<(Option<f32>, String)>,
}

impl Job {
    fn after(looks: u32) -> Job {
        Job {
            looks,
            said: Vec::new(),
        }
    }
    fn never() -> Job {
        Job::after(u32::MAX)
    }
}

impl Watch for Job {
    fn progress(&mut self, fraction: Option<f32>, line: &str) {
        self.said.push((fraction, line.to_string()));
    }
    fn cancelled(&mut self) -> bool {
        let now = self.looks == 0;
        self.looks = self.looks.saturating_sub(1);
        now
    }
}

fn values(k: f32) -> Vec<f32> {
    (0..6).map(|i| k + i as f32).collect()
}

fn wind_file() -> Vec<u8> {
    file(&[Msg::u(1, values(1.0)), Msg::v(1, values(2.0))])
}

/// 2.5 MB of wind, so it is read in three pieces.
fn big_file() -> Vec<u8> {
    let m: Vec<Msg> = [Msg::u, Msg::v]
        .iter()
        .map(|make| {
            let n = 800 * 800;
            let v: Vec<f32> = (0..n).map(|i| (i % 50) as f32).collect();
            let mut m = make(1, v).grid(800, 800, 40.0, -10.0, 47.99, -2.01);
            m.step = 0.01;
            m
        })
        .collect();
    file(&m)
}

fn run(picked: &Mine, job: &mut Job) -> (Outcome, Vec<String>, usize) {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let out = open_file::open(&mut f, picked, NOW, job);
    let kept = f.list().len();
    (out, mem.names(), kept)
}

fn refused(picked: &Mine) -> Refused {
    let (out, names, kept) = run(picked, &mut Job::never());
    assert!(names.is_empty() && kept == 0);
    let Outcome::Refused { name, why } = out else {
        panic!("{out:?}");
    };
    assert_eq!(name, "gfs.grb2");
    why
}

#[test]
fn a_file_is_read_in_pieces_and_kept() {
    let picked = Mine::new(big_file());
    let pieces = picked.bytes.len().div_ceil(1 << 20) as u32;
    assert!(pieces > 1);
    let mut job = Job::never();
    let (out, _, kept) = run(&picked, &mut job);
    let Outcome::Opened(d) = out else {
        panic!("{out:?}");
    };
    assert!(d.wind && !d.waves && !d.currents && !d.away);
    assert_eq!((d.unread, d.ends_ms, kept), (None, REF_MS + HOUR_MS, 1));
    assert_eq!(picked.reads.get(), pieces);
    let fractions: Vec<f32> = job.said.iter().filter_map(|s| s.0).collect();
    assert!(
        fractions.is_sorted() && fractions.len() > 2,
        "{fractions:?}"
    );
}

#[test]
fn cancel_is_looked_for_between_the_pieces() {
    let bytes = big_file();
    let picked = Mine::new(bytes.clone());
    let (out, names, _) = run(&picked, &mut Job::after(1));
    assert_eq!((out, picked.reads.get()), (Outcome::Cancelled, 1));
    assert!(names.is_empty());
    // cancelled while the reader worked: the new file does not stay
    let pieces = bytes.len().div_ceil(1 << 20) as u32;
    let picked = Mine::new(bytes);
    let (out, names, kept) = run(&picked, &mut Job::after(pieces + 1));
    assert_eq!((out, kept), (Outcome::Cancelled, 0));
    assert!(names.iter().all(|n| !n.starts_with("opened/")), "{names:?}");
}

#[test]
fn a_cancelled_second_pick_keeps_what_was_there() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let picked = Mine::new(wind_file());
    open_file::open(&mut f, &picked, NOW, &mut Job::never());
    let out = open_file::open(&mut f, &picked, NOW, &mut Job::after(2));
    assert_eq!((out, f.list().len()), (Outcome::Cancelled, 1));
}

#[test]
fn a_read_that_fails_is_said() {
    let mut picked = Mine::new(big_file());
    picked.fails_at = Some(1 << 20);
    assert_eq!(refused(&picked), Refused::Unread);
    // shorter than it said
    let mut picked = Mine::new(wind_file());
    picked.size = Some(picked.bytes.len() as u64 + 1);
    assert_eq!(refused(&picked), Refused::Unread);
}

// ---- the table, row by row

fn line(s: Say) -> String {
    let Say::Line(l) = s else {
        panic!("{s:?}");
    };
    l
}

#[test]
fn row_ends_before_arrival() {
    assert_eq!(
        open_file::says_ends_early("gfs-tonight.grb2", 5),
        Say::Timed {
            before: "gfs-tonight.grb2 ends".into(),
            ms: 5,
            after: ", before you arrive"
        }
    );
}

#[test]
fn row_does_not_cover_the_start() {
    assert_eq!(
        line(open_file::says_not_at_start("biscay.grb2")),
        "biscay.grb2 does not cover your start"
    );
}

#[test]
fn row_only_waves_or_currents() {
    let say =
        |waves, currents, wind| line(open_file::says_no_wind("w.grb2", waves, currents, wind));
    assert_eq!(
        say(true, false, false),
        "w.grb2 has only waves. Open one with wind too."
    );
    assert_eq!(
        say(false, true, true),
        "w.grb2 has only currents. Used with the wind you picked."
    );
    assert_eq!(
        say(true, true, false),
        "w.grb2 has waves and currents, but no wind. Open one with wind too."
    );
}

#[test]
fn row_none_of_the_three() {
    let picked = Mine::new(file(&[
        Msg::new(0, 3, 1, 1, values(1000.0)).at_level(101, 0)
    ]));
    assert_eq!(refused(&picked), Refused::NothingUseful);
    assert_eq!(
        line(open_file::says_refused("rain.grb2", Refused::NothingUseful)),
        "rain.grb2 has no wind at 10 m, waves or currents. Not opened."
    );
}

#[test]
fn row_already_ended() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let picked = Mine::new(wind_file());
    let out = open_file::open(&mut f, &picked, NOW + 2 * HOUR_MS, &mut Job::never());
    assert_eq!(
        out.says(true),
        [Say::Timed {
            before: "gfs.grb2 ended".into(),
            ms: REF_MS + HOUR_MS,
            after: ". Not opened."
        }]
    );
}

#[test]
fn row_damaged() {
    let picked = Mine::new(b"not GRIB".to_vec());
    assert_eq!(refused(&picked), Refused::Damaged);
    assert_eq!(
        line(open_file::says_refused("damaged.grb2", Refused::Damaged)),
        "damaged.grb2 is damaged, or not a GRIB file. Not opened."
    );
}

fn done(unread: Option<(usize, usize)>) -> Done {
    Done {
        id: "file-0".into(),
        name: "gfs.grb2".into(),
        unread,
        wind: true,
        waves: false,
        currents: false,
        ends_ms: 0,
        away: false,
        not_shared: None,
    }
}

#[test]
fn row_some_of_it_cannot_be_read() {
    let mut bad = Msg::u(2, values(1.0));
    bad.packing = 41;
    let m = [Msg::u(1, values(1.0)), Msg::v(1, values(2.0)), bad];
    let (out, _, _) = run(&Mine::new(file(&m)), &mut Job::never());
    assert_eq!(
        out.says(true),
        [Say::Line("1 of 3 parts of gfs.grb2 can't be read.".into())]
    );
    assert!(Outcome::Opened(done(None)).says(true).is_empty());
}

#[test]
fn row_too_big_is_refused_from_the_size_alone() {
    let mut picked = Mine::new(Vec::new());
    picked.size = Some(MAX_FILE_BYTES as u64 + 1);
    assert_eq!(refused(&picked), Refused::TooBig);
    assert_eq!(picked.reads.get(), 0);
    assert_eq!(
        line(open_file::says_refused("world.grb2", Refused::TooBig)),
        "world.grb2 is too big. 48 MB is the most."
    );
}

#[test]
fn row_no_room() {
    let said = "No room for gfs.grb2. Remove a file first.";
    assert_eq!(
        line(open_file::says_refused("gfs.grb2", Refused::NoRoom)),
        said
    );
    // one the field store has no room for is too much by itself
    let mut d = done(None);
    d.not_shared = Some(NotShared::NoRoom);
    let words = "gfs.grb2 holds too much. Try a smaller area or fewer days. Not opened.";
    assert_eq!(Outcome::Opened(d).says(true), [Say::Line(words.into())]);
}

/// A plugin folder that can be filled up.
struct Folder<'a>(&'a MemFiles, &'a Cell<bool>);

impl Files for Folder<'_> {
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.0.read(name)
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<(), String> {
        if self.1.get() {
            return Err("storage: no room".into());
        }
        self.0.write(name, data)
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.0.remove(name)
    }
    fn list(&self) -> Result<Vec<(String, u64)>, String> {
        self.0.list()
    }
}

#[test]
fn a_full_folder_asks_for_a_file_to_go_only_when_there_is_one() {
    for other in [true, false] {
        let (mem, full) = (MemFiles::new(), Cell::new(false));
        let folder = Folder(&mem, &full);
        let mut f = OpenedFiles::load(&folder);
        if other {
            let first = file(&[Msg::u(1, values(3.0)), Msg::v(1, values(4.0))]);
            f.open("first.grb2", first, NOW).unwrap();
        }
        full.set(true);
        let picked = Mine::new(wind_file());
        let out = open_file::open(&mut f, &picked, NOW, &mut Job::never());
        let said = if other {
            "No room for gfs.grb2. Remove a file first."
        } else {
            "No room on this device for gfs.grb2. Not opened."
        };
        assert_eq!(out.says(true), [Say::Line(said.into())]);
    }
}

#[test]
fn the_other_ways_have_words_too() {
    for why in [Refused::TooMuch, Refused::Unread, Refused::NotSaved] {
        assert!(line(open_file::says_refused("a", why)).ends_with("Not opened."));
    }
    let mut d = done(None);
    for why in [NotShared::NotAllowed, NotShared::Refused] {
        d.not_shared = Some(why);
        assert_eq!(Outcome::Opened(d.clone()).says(true).len(), 1);
    }
    d.not_shared = None;
    d.away = true;
    assert_eq!(
        Outcome::Opened(d).says(true),
        [Say::Line("gfs.grb2 does not cover your start".into())]
    );
    assert!(Outcome::Cancelled.says(true).is_empty());
    assert_eq!(Outcome::NoPicker.says(true).len(), 1);
}

#[test]
fn the_panel_is_told_how_it_goes_and_which_button_waits() {
    let mut m = Model::new();
    assert_eq!((m.opening(), m.open_off()), (None, None));
    m.open_started(1);
    m.open_report(Some(0.25), "Opening a.grb2");
    assert_eq!(m.opening(), Some((Some(0.25), "Opening a.grb2")));
    // a second job is busy: this one is in the way
    m.start_refused(true);
    assert!(format!("{:?}", m.tree(&Env::bare(NOW)).flatten()).contains("A file is being opened"));
    m.open_ended(Outcome::Cancelled);
    assert_eq!((m.opening(), m.opened()), (None, Some(&Outcome::Cancelled)));
    m.start_run(1);
    assert_eq!(m.open_off(), Some("A route is being found"));
}
