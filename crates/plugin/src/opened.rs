// SPDX-License-Identifier: GPL-3.0-or-later
//! The GRIB files the sailor opened, kept in the plugin's own folder (GRIB
//! files design §2, §5).
//!
//! Of each file only the wind at 10 m, the waves (height and direction) and
//! the surface current are kept, one storage file a field, so that one field
//! is in memory at a time. The fields are written under new names and only
//! then listed. The list is written in two places by turns, each with a
//! checksum, so a stop half-way leaves the old one. A field file is checked
//! against the list when it is read.

use crate::keep::Files;
use grib::grids::{self, PubField, Quantity};
use grib::{OpenError, Quantity as Param};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BTreeSet;

/// The biggest file that is opened, as it is picked.
pub const MAX_FILE_BYTES: usize = 48 << 20;
/// The most a packed (`.gz`, `.bz2`) file may hold unpacked.
const UNPACK_LIMIT: usize = 64 << 20;

const INDEX: [&str; 2] = ["opened.json", "opened.2.json"];
const MAX_INDEX_BYTES: usize = 4 << 20;
const DIR: &str = "opened/";
/// Four quantities, two parts each at 180 degrees.
const MAX_PARTS: usize = 8;
const MAX_NAME: usize = 200;
const MAX_SOURCE: usize = 100;
/// What the SDK says when the quota or the disk is full.
const FULL: &str = "no room";

/// Why a file was not opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Over [`MAX_FILE_BYTES`], or it holds more than can be kept.
    TooBig,
    /// Cannot be opened, holds no GRIB message, or none can be read.
    Damaged,
    /// No wind at 10 m, no waves, no current.
    NothingUseful,
    /// All of it is past; the last valid time, UTC ms.
    Ended(i64),
    NoRoom,
    NotSaved,
}

/// One kept field, or one side of it at 180 degrees.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub quantity: Quantity,
    /// 0, or 1 for the eastern side of a field across 180 degrees.
    pub part: u8,
    pub first_ms: i64,
    pub ends_ms: i64,
    /// South, west, north, east.
    pub area: [f64; 4],
    pub steps: u32,
    pub columns: u32,
    pub rows: u32,
    file: String,
    len: u64,
    sum: u64,
}

/// One file the sailor opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    pub id: String,
    /// The file's name.
    pub name: String,
    /// The model if the file names one, else the file's name.
    pub source: String,
    pub run_ms: i64,
    pub opened_ms: i64,
    pub parts: Vec<Part>,
    model: Option<String>,
    /// Messages that could not be read, of how many.
    unread: Option<(usize, usize)>,
    hash: u64,
    size: u64,
}

impl Opened {
    fn has(&self, q: Quantity) -> bool {
        self.parts.iter().any(|p| p.quantity == q)
    }

    pub fn has_wind(&self) -> bool {
        self.has(Quantity::Wind)
    }

    pub fn has_waves(&self) -> bool {
        self.has(Quantity::WaveHeight)
    }

    pub fn has_currents(&self) -> bool {
        self.has(Quantity::Current)
    }

    /// The latest end over its parts.
    pub fn ends_ms(&self) -> i64 {
        self.parts
            .iter()
            .map(|p| p.ends_ms)
            .max()
            .unwrap_or(i64::MIN)
    }

    fn rename(&mut self, name: &str, now_ms: i64) {
        self.name = cut(name, MAX_NAME);
        self.source = cut(self.model.as_deref().unwrap_or(name), MAX_SOURCE);
        self.opened_ms = now_ms;
    }

    /// Is what the list says of this file something that could have been
    /// written here?
    fn sound(&self) -> bool {
        self.name.chars().count() <= MAX_NAME
            && self.source.chars().count() <= MAX_SOURCE
            && (1..=MAX_PARTS).contains(&self.parts.len())
            && self
                .parts
                .iter()
                .all(|p| ours(&p.file) && p.len <= grids::MAX_FIELD_BYTES + grids::MAX_HEAD as u64)
    }
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// A name this module gave: nothing else is ever read or removed.
fn ours(file: &str) -> bool {
    file.strip_prefix(DIR).is_some_and(|f| {
        !f.is_empty() && f.len() <= 32 && f.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    })
}

fn checksum(data: &[u8]) -> u64 {
    // FNV-1a, 64 bit
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn refusal(e: &str) -> Refused {
    if e.ends_with(FULL) {
        Refused::NoRoom
    } else {
        Refused::NotSaved
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    /// The higher of the two lists is the newer.
    seq: u64,
    next: u64,
    files: Vec<Opened>,
    /// Field files to remove: a stop may have come before they were.
    trash: Vec<String>,
}

/// The list, then its checksum.
fn read_index(files: &dyn Files, name: &str) -> Option<Index> {
    let data = files.read(name).ok()?;
    if data.len() > MAX_INDEX_BYTES {
        return None;
    }
    let (json, sum) = data.split_at_checked(data.len().checked_sub(8)?)?;
    if checksum(json) != u64::from_le_bytes(sum.try_into().ok()?) {
        return None;
    }
    serde_json::from_slice(json).ok()
}

/// The bytes of a field file, if they are what was written.
fn whole(files: &dyn Files, p: &Part) -> Option<Vec<u8>> {
    let data = files.read(&p.file).ok()?;
    (data.len() as u64 == p.len && checksum(&data) == p.sum).then_some(data)
}

/// Writes one field, to the file `name`.
fn write_field(files: &dyn Files, name: String, f: PubField) -> Result<Part, Refused> {
    let (Some(&first_ms), Some(&ends_ms)) = (f.valid_ms.first(), f.valid_ms.last()) else {
        return Err(Refused::Damaged);
    };
    let mut data = grids::record_head(&f).map_err(|_| Refused::Damaged)?;
    data.reserve_exact(4 * f.values.len());
    for v in &f.values {
        data.extend_from_slice(&v.to_le_bytes());
    }
    let part = Part {
        quantity: f.quantity,
        part: f.part,
        first_ms,
        ends_ms,
        area: [f.south, f.west, f.north, f.east],
        steps: f.valid_ms.len() as u32,
        columns: f.columns,
        rows: f.rows,
        len: data.len() as u64,
        sum: checksum(&data),
        file: name,
    };
    drop(f);
    if let Err(e) = files.write(&part.file, &data) {
        let _ = files.remove(&part.file);
        return Err(refusal(&e));
    }
    Ok(part)
}

/// What the reader made of the messages that matter here.
struct Read {
    fields: Vec<grib::Field>,
    model: Option<String>,
    run_ms: i64,
    unread: Option<(usize, usize)>,
}

/// Unpacks, and reads only the wind, wave and current messages: the others
/// would use up the reader's room and the plugin's memory.
fn read_messages(bytes: Vec<u8>) -> Result<Read, Refused> {
    let unpacked = match grib::open_borrowed(&bytes, UNPACK_LIMIT) {
        Ok(Cow::Owned(v)) => Some(v),
        Ok(Cow::Borrowed(_)) => None,
        Err(OpenError::TooBig) => return Err(Refused::TooBig),
        Err(_) => return Err(Refused::Damaged),
    };
    let mut data = unpacked.unwrap_or(bytes);
    let (mut total, mut bad, mut readable) = (0, 0, 0);
    let mut wanted = Vec::new();
    for m in grib::scan(&data) {
        total += 1;
        let Ok((m, meta)) = m.and_then(|m| {
            let meta = grib::decode_meta(&m)?;
            Ok((m, meta))
        }) else {
            bad += 1;
            continue;
        };
        readable += 1;
        if matches!(
            grib::quantity(&meta),
            Param::WindU
                | Param::WindV
                | Param::WaveHeight
                | Param::WaveDirFrom
                | Param::CurrentU
                | Param::CurrentV
        ) {
            wanted.push((m.offset, m.bytes.len()));
        }
    }
    if readable == 0 {
        return Err(Refused::Damaged);
    }
    // moved to the front, in place
    let mut end = 0;
    for (at, len) in wanted {
        data.copy_within(at..at + len, end);
        end += len;
    }
    data.truncate(end);
    data.shrink_to_fit();
    let result = grib::read_file(&data);
    drop(data);
    let failed: BTreeSet<usize> = result.skipped.iter().map(|e| e.index).collect();
    // Past the reader's room the later messages are left out: never opened
    // cut short. The reader has no other way to say why.
    if result
        .skipped
        .iter()
        .any(|e| e.reason.contains("too large"))
    {
        return Err(Refused::TooBig);
    }
    if result.fields.is_empty() && !failed.is_empty() {
        return Err(Refused::Damaged);
    }
    bad += failed.len();
    Ok(Read {
        fields: result.fields,
        model: result.model,
        run_ms: result.run_ms,
        unread: (bad > 0).then_some((bad, total)),
    })
}

/// The files kept.
pub struct OpenedFiles<'a> {
    files: &'a dyn Files,
    next: u64,
    /// The newest list's number and place.
    seq: u64,
    slot: usize,
    /// Newest opened first.
    kept: Vec<Opened>,
}

impl<'a> OpenedFiles<'a> {
    /// What was kept. A file with a field that is cut short, changed or
    /// unreadable is dropped, and its fields removed.
    pub fn load(files: &'a dyn Files) -> OpenedFiles<'a> {
        let found = INDEX
            .iter()
            .enumerate()
            .filter_map(|(slot, name)| Some((slot, read_index(files, name)?)))
            .max_by_key(|(_, i)| i.seq);
        let loaded = found.is_some();
        let (slot, index) = found.unwrap_or((1, Index::default()));
        let mut this = OpenedFiles {
            files,
            next: index.next,
            seq: index.seq,
            slot,
            kept: Vec::new(),
        };
        for name in index.trash.iter().filter(|n| ours(n)) {
            let _ = files.remove(name);
        }
        // fields of a file that was being opened when the plugin stopped
        if loaded {
            for i in 0..MAX_PARTS {
                let _ = files.remove(&this.field_name(i));
            }
        }
        let mut gone = Vec::new();
        for o in index.files {
            if o.sound() && o.parts.iter().all(|p| whole(files, p).is_some()) {
                this.kept.push(o);
            } else {
                gone.push(o);
            }
        }
        this.sort();
        if !gone.is_empty() {
            this.let_go(gone);
        }
        this
    }

    fn field_name(&self, i: usize) -> String {
        format!("{DIR}{}-{i}", self.next)
    }

    fn sort(&mut self) {
        self.kept.sort_by_key(|o| Reverse(o.opened_ms));
    }

    fn save_index(&mut self, trash: &[String]) -> Result<(), Refused> {
        let index = Index {
            seq: self.seq.saturating_add(1),
            next: self.next,
            files: self.kept.clone(),
            trash: trash.to_vec(),
        };
        let mut data = serde_json::to_vec(&index).map_err(|_| Refused::NotSaved)?;
        let sum = checksum(&data);
        data.extend_from_slice(&sum.to_le_bytes());
        if data.len() > MAX_INDEX_BYTES {
            return Err(Refused::NoRoom);
        }
        // never over the newest: that one stays until this is whole
        let slot = 1 - self.slot;
        self.files
            .write(INDEX[slot], &data)
            .map_err(|e| refusal(&e))?;
        (self.slot, self.seq) = (slot, index.seq);
        Ok(())
    }

    /// Removes the fields of files no longer in `kept`. A full folder must
    /// not stop this: if the list cannot be written first, it is written
    /// once there is room.
    fn let_go(&mut self, gone: Vec<Opened>) {
        let names: Vec<String> = gone
            .into_iter()
            .flat_map(|o| o.parts)
            .map(|p| p.file)
            .filter(|n| ours(n))
            .collect();
        let listed = self.save_index(&names).is_ok();
        for name in &names {
            let _ = self.files.remove(name);
        }
        if !listed {
            let _ = self.save_index(&names);
        }
    }

    /// Newest opened first.
    pub fn list(&self) -> &[Opened] {
        &self.kept
    }

    pub fn get(&self, id: &str) -> Option<&Opened> {
        self.kept.iter().find(|o| o.id == id)
    }

    /// The field of `parts[index]` of a file.
    pub fn read(&self, id: &str, index: usize) -> Option<PubField> {
        let p = self.get(id)?.parts.get(index)?;
        let f = grids::decode_record(&whole(self.files, p)?).ok()?;
        let same = f.quantity == p.quantity
            && f.part == p.part
            && (f.columns, f.rows) == (p.columns, p.rows)
            && f.steps() == p.steps as usize;
        same.then_some(f)
    }

    /// Keeps what a picked file holds. Gives its id, and how many messages
    /// of how many could not be read.
    pub fn open(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
        now_ms: i64,
    ) -> Result<(String, Option<(usize, usize)>), Refused> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(Refused::TooBig);
        }
        let (hash, size) = (checksum(&bytes), bytes.len() as u64);
        if let Some(i) = self
            .kept
            .iter()
            .position(|o| (o.hash, o.size) == (hash, size))
        {
            let files = self.files;
            if self.kept[i].parts.iter().all(|p| whole(files, p).is_some()) {
                return self.again(i, name, now_ms);
            }
            let broken = self.kept.remove(i);
            self.let_go(vec![broken]);
        }

        let read = read_messages(bytes)?;
        let mut fields = read.fields;
        // a direction with no height says nothing of the waves
        if !fields
            .iter()
            .any(|f| f.quantity == grib::FieldQuantity::WaveHeight)
        {
            fields.retain(|f| f.quantity != grib::FieldQuantity::WaveDirFrom);
        }
        let Some(ends) = fields.iter().filter_map(|f| f.valid_ms.last()).max() else {
            return Err(Refused::NothingUseful);
        };
        if *ends < now_ms {
            return Err(Refused::Ended(*ends));
        }

        let parts = self.write_fields(fields)?;
        let mut id = format!("file-{hash:016x}");
        if self.get(&id).is_some() {
            id = format!("{id}-{}", self.next);
        }
        let mut o = Opened {
            id: id.clone(),
            name: String::new(),
            source: String::new(),
            run_ms: read.run_ms,
            opened_ms: now_ms,
            parts,
            model: read.model.map(|m| cut(&m, MAX_SOURCE)),
            unread: read.unread,
            hash,
            size,
        };
        o.rename(name, now_ms);
        let before = self.kept.clone();
        self.kept.insert(0, o);
        self.sort();
        self.next = self.next.saturating_add(1);
        if let Err(e) = self.save_index(&[]) {
            self.next -= 1;
            self.kept = before;
            for i in 0..MAX_PARTS {
                let _ = self.files.remove(&self.field_name(i));
            }
            return Err(e);
        }
        Ok((id, read.unread))
    }

    /// The same content again: only its name and time are new.
    fn again(
        &mut self,
        i: usize,
        name: &str,
        now_ms: i64,
    ) -> Result<(String, Option<(usize, usize)>), Refused> {
        let ends = self.kept[i].ends_ms();
        if ends < now_ms {
            return Err(Refused::Ended(ends));
        }
        let before = self.kept.clone();
        self.kept[i].rename(name, now_ms);
        let told = (self.kept[i].id.clone(), self.kept[i].unread);
        self.sort();
        if let Err(e) = self.save_index(&[]) {
            self.kept = before;
            return Err(e);
        }
        Ok(told)
    }

    /// Writes the fields under new names. On a failure none is left.
    fn write_fields(&mut self, fields: Vec<grib::Field>) -> Result<Vec<Part>, Refused> {
        let mut parts: Vec<Part> = Vec::new();
        let mut skipped = Vec::new();
        let mut result = grids::convert(fields, &mut skipped, |f| {
            let name = self.field_name(parts.len());
            parts.push(write_field(self.files, name, f)?);
            Ok(())
        });
        // Left out for its size: never opened without it, as if the file
        // had none.
        let too_big = |r: &str| {
            ["too big", "too many", "time steps; the most"]
                .iter()
                .any(|w| r.contains(w))
        };
        if result.is_ok() && skipped.iter().any(|s| too_big(&s.reason)) {
            result = Err(Refused::TooBig);
        }
        // the height may have been left out for its shape
        if !parts.iter().any(|p| p.quantity == Quantity::WaveHeight) {
            parts.retain(|p| {
                let dir = p.quantity == Quantity::WaveDir;
                if dir {
                    let _ = self.files.remove(&p.file);
                }
                !dir
            });
        }
        if result.is_ok() && parts.is_empty() {
            result = Err(Refused::NothingUseful);
        }
        if let Err(e) = result {
            for i in 0..MAX_PARTS {
                let _ = self.files.remove(&self.field_name(i));
            }
            return Err(e);
        }
        Ok(parts)
    }

    /// Takes a file out. False if there is no such file.
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(i) = self.kept.iter().position(|o| o.id == id) else {
            return false;
        };
        let gone = self.kept.remove(i);
        self.let_go(vec![gone]);
        true
    }

    /// Lets go of files that have wholly ended.
    pub fn prune(&mut self, now_ms: i64) {
        let (on, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.kept)
            .into_iter()
            .partition(|o| o.ends_ms() >= now_ms);
        self.kept = on;
        if !gone.is_empty() {
            self.let_go(gone);
        }
    }
}
