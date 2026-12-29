// SPDX-License-Identifier: GPL-3.0-or-later
//! The plugin's own copy of the wind (simpler-routing design §4).
//!
//! What a publisher put in the field store is gone when that plugin is
//! switched off, updated or removed, so routing keeps wind forecasts in its
//! own folder: at most [`MAX_COPIES`], [`MAX_COPY_BYTES`] each and
//! [`MAX_TOTAL_BYTES`] together. One file a forecast, with a version and a
//! checksum, written under a new name and then listed. The list is written
//! in two places by turns, so a stop half-way leaves the old one. A copy has
//! an id of its own: the store's ids start again with the app, and one must
//! never stand for another field. Currents and waves are never copied.

use crate::fields::{FieldSource, WIND_HEIGHT_M};
use crate::keep::Files;
use dhruva_plugin_sdk::dhruva::plugin::fields::{
    Bbox, FieldInfo, FieldLevel, FieldMeta, FieldQuantity, Grid as WitGrid, GridSet,
};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

pub const MAX_COPIES: usize = 4;
pub const MAX_COPY_BYTES: u64 = 8 << 20;
pub const MAX_TOTAL_BYTES: u64 = 32 << 20;

const INDEX: [&str; 2] = ["wind.json", "wind.2.json"];
const MAGIC: &[u8; 4] = b"RWND";
const VERSION: u8 = 1;

/// What is known of a copy without its values.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Head {
    field_id: String,
    publisher: String,
    dataset: String,
    source: String,
    run_time_ms: i64,
    valid_times_ms: Vec<i64>,
    /// South, west, north, east, of the values.
    area: [f64; 4],
    /// The same, of the whole field: a copy may hold only a part.
    of_area: [f64; 4],
    columns: u32,
    rows: u32,
}

impl Head {
    fn of(f: &FieldInfo) -> Head {
        let a = f.area;
        Head {
            field_id: f.id.clone(),
            publisher: f.publisher.clone(),
            dataset: f.meta.dataset.clone(),
            source: f.meta.source.clone(),
            run_time_ms: f.meta.run_time_ms,
            valid_times_ms: f.meta.valid_times_ms.clone(),
            area: [a.south_deg, a.west_deg, a.north_deg, a.east_deg],
            of_area: [a.south_deg, a.west_deg, a.north_deg, a.east_deg],
            columns: f.columns,
            rows: f.rows,
        }
    }

    fn bbox(&self) -> Bbox {
        let [south_deg, west_deg, north_deg, east_deg] = self.area;
        Bbox {
            south_deg,
            west_deg,
            north_deg,
            east_deg,
        }
    }

    fn info(&self) -> FieldInfo {
        FieldInfo {
            id: self.field_id.clone(),
            publisher: self.publisher.clone(),
            meta: FieldMeta {
                dataset: self.dataset.clone(),
                quantity: FieldQuantity::WindMps,
                level: FieldLevel::HeightM(WIND_HEIGHT_M),
                part: 0,
                run_time_ms: self.run_time_ms,
                valid_times_ms: self.valid_times_ms.clone(),
                source: self.source.clone(),
            },
            area: self.bbox(),
            columns: self.columns,
            rows: self.rows,
            shown: false,
        }
    }

    fn bytes(&self) -> u64 {
        u64::from(self.columns)
            .saturating_mul(u64::from(self.rows))
            .saturating_mul(self.valid_times_ms.len() as u64)
            .saturating_mul(8)
    }

    fn ends_ms(&self) -> i64 {
        self.valid_times_ms.last().copied().unwrap_or(i64::MIN)
    }

    /// The same model over the same area: a newer run of it replaces this.
    fn same_model_and_area(&self, o: &Head) -> bool {
        self.publisher == o.publisher && self.source == o.source && self.of_area == o.of_area
    }

    /// Does this copy make one of `o` needless? A newer run does; the same
    /// run does if it holds all of its area and times.
    fn covers(&self, o: &Head) -> bool {
        if !self.same_model_and_area(o) || self.run_time_ms != o.run_time_ms {
            return self.same_model_and_area(o) && self.run_time_ms > o.run_time_ms;
        }
        let ([s, w, n, e], [os, ow, on, oe]) = (self.area, o.area);
        let area = s <= os && w <= ow && n >= on && e >= oe;
        let times = self.valid_times_ms.first() <= o.valid_times_ms.first()
            && self.ends_ms() >= o.ends_ms();
        area && times
    }
}

/// Is this a wind the plugin plans with?
fn is_wind(f: &FieldInfo) -> bool {
    f.meta.quantity == FieldQuantity::WindMps
        && f.meta.part == 0
        && matches!(f.meta.level, FieldLevel::HeightM(h) if h == WIND_HEIGHT_M)
}

fn checksum(data: &[u8]) -> u64 {
    // FNV-1a, 64 bit
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// magic, version, head length, head, values, checksum of all before.
fn encode(head: &Head, set: &GridSet) -> Option<Vec<u8>> {
    let json = serde_json::to_vec(head).ok()?;
    let mut out = Vec::with_capacity(json.len() + head.bytes() as usize + 17);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&u32::try_from(json.len()).ok()?.to_le_bytes());
    out.extend_from_slice(&json);
    for g in &set.grids {
        for v in &g.values {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    let sum = checksum(&out);
    out.extend_from_slice(&sum.to_le_bytes());
    Some(out)
}

/// The head and where the values are, if the file is whole and unchanged.
fn decode(data: &[u8]) -> Option<(Head, &[u8])> {
    let body_len = data.len().checked_sub(8)?;
    let (body, sum) = data.split_at(body_len);
    if checksum(body) != u64::from_le_bytes(sum.try_into().ok()?) {
        return None;
    }
    let rest = body.strip_prefix(MAGIC)?;
    let (&version, rest) = rest.split_first()?;
    if version != VERSION {
        return None;
    }
    let len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let head: Head = serde_json::from_slice(rest.get(4..4 + len)?).ok()?;
    let values = rest.get(4 + len..)?;
    (values.len() as u64 == head.bytes() && head.columns >= 2 && head.rows >= 2)
        .then_some((head, values))
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    /// The higher of the two lists is the newer.
    seq: u64,
    next: u64,
    files: Vec<String>,
}

pub struct WindStore<'a> {
    files: &'a dyn Files,
    next: u64,
    /// The newest list's number and place.
    seq: u64,
    slot: usize,
    copies: Vec<(String, Head)>,
    /// The store's winds as last listed, to know one that goes before it
    /// is read.
    seen: Vec<Head>,
}

impl<'a> WindStore<'a> {
    /// What was kept. A file that is cut short or changed is dropped.
    pub fn load(files: &'a dyn Files) -> WindStore<'a> {
        let (slot, index) = INDEX
            .iter()
            .enumerate()
            .filter_map(|(slot, name)| {
                let index: Index = serde_json::from_slice(&files.read(name).ok()?).ok()?;
                Some((slot, index))
            })
            .max_by_key(|(_, i)| i.seq)
            .unwrap_or((1, Index::default()));
        let listed = index.files.len();
        let copies: Vec<(String, Head)> = index
            .files
            .into_iter()
            .filter_map(|name| {
                let head = files.read(&name).ok().and_then(|d| Some(decode(&d)?.0));
                if head.is_none() {
                    let _ = files.remove(&name);
                }
                Some((name, head?))
            })
            .collect();
        let mut store = WindStore {
            files,
            next: index.next,
            seq: index.seq,
            slot,
            copies,
            seen: Vec::new(),
        };
        if store.copies.len() != listed {
            let _ = store.save_index();
        }
        store
    }

    fn save_index(&mut self) -> Result<(), String> {
        let index = Index {
            seq: self.seq + 1,
            next: self.next,
            files: self.copies.iter().map(|(n, _)| n.clone()).collect(),
        };
        let bytes = serde_json::to_vec(&index).map_err(|e| e.to_string())?;
        // never over the newest: that one stays until this is whole
        let slot = 1 - self.slot;
        self.files.write(INDEX[slot], &bytes)?;
        (self.slot, self.seq) = (slot, index.seq);
        Ok(())
    }

    /// The forecasts kept, as `list-fields` would say them.
    pub fn list(&self) -> Vec<FieldInfo> {
        self.copies.iter().map(|(_, h)| h.info()).collect()
    }

    /// Is all of this, or a newer run of it, already kept?
    fn has(&self, head: &Head) -> bool {
        self.copies.iter().any(|(_, c)| c.covers(head))
    }

    /// Would a copy of this be kept, or pushed out at once?
    fn wanted(&self, head: &Head) -> bool {
        if head.bytes() > MAX_COPY_BYTES || self.has(head) {
            return false;
        }
        // newest first, within the count and the bytes
        let mut runs: Vec<(i64, u64)> = self
            .copies
            .iter()
            .filter(|(_, c)| !c.same_model_and_area(head))
            .map(|(_, c)| (c.run_time_ms, c.bytes()))
            .filter(|(run, _)| *run >= head.run_time_ms)
            .collect();
        runs.push((head.run_time_ms, head.bytes()));
        runs.len() <= MAX_COPIES && runs.iter().map(|r| r.1).sum::<u64>() <= MAX_TOTAL_BYTES
    }

    /// Writes the copy under a new name, then lists it in place of what it
    /// replaces and what it pushes out.
    fn put(&mut self, mut head: Head, set: &GridSet) -> Result<(), String> {
        head.field_id = format!("kept-{}", self.next);
        let data = encode(&head, set).ok_or_else(|| "cannot write".to_string())?;
        let name = format!("wind/{}.bin", self.next);
        self.next += 1;
        self.files.write(&name, &data)?;
        let before = self.copies.clone();
        self.copies.retain(|(_, c)| !c.same_model_and_area(&head));
        self.copies.push((name.clone(), head));
        self.copies
            .sort_by_key(|(_, c)| std::cmp::Reverse(c.run_time_ms));
        let mut total = 0;
        let mut n = 0;
        self.copies.retain(|(_, c)| {
            total += c.bytes();
            n += 1;
            n <= MAX_COPIES && total <= MAX_TOTAL_BYTES
        });
        if let Err(e) = self.save_index() {
            self.copies = before;
            let _ = self.files.remove(&name);
            return Err(e);
        }
        for (old, _) in before {
            if !self.copies.iter().any(|(n, _)| *n == old) {
                let _ = self.files.remove(&old);
            }
        }
        Ok(())
    }

    /// Copies one forecast, the newest not yet kept. True if more wait.
    pub fn keep_next(&mut self, src: &dyn FieldSource, now_ms: i64) -> Result<bool, String> {
        let listed = src.list_fields().map_err(|e| format!("{e:?}"))?;
        let mut waiting: Vec<(&FieldInfo, Head)> = listed
            .iter()
            .filter(|f| is_wind(f))
            .map(|f| (f, Head::of(f)))
            .filter(|(_, h)| h.ends_ms() >= now_ms && self.wanted(h))
            .collect();
        waiting.sort_by(|(_, a), (_, b)| {
            b.run_time_ms
                .cmp(&a.run_time_ms)
                .then(a.field_id.cmp(&b.field_id))
        });
        let Some((f, head)) = waiting.first() else {
            return Ok(false);
        };
        let more = waiting
            .iter()
            .skip(1)
            .any(|(_, h)| !h.same_model_and_area(head));
        let times = &head.valid_times_ms;
        let (Some(&first), Some(&last)) = (times.first(), times.last()) else {
            return Ok(false);
        };
        let set = src
            .read_grid(&f.id, f.area, first, last)
            .map_err(|e| format!("{e:?}"))?;
        self.keep(head.clone(), &set)?;
        Ok(more)
    }

    /// Keeps a set as it was read, described by what it holds.
    fn keep(&mut self, mut head: Head, set: &GridSet) -> Result<(), String> {
        let Some(g) = set.grids.first() else {
            return Err("no grids".into());
        };
        let a = g.area;
        head.area = [a.south_deg, a.west_deg, a.north_deg, a.east_deg];
        head.columns = g.columns;
        head.rows = g.rows;
        head.valid_times_ms = set.valid_times_ms.clone();
        let points = 2 * g.columns as usize * g.rows as usize;
        let whole = set.grids.len() == set.valid_times_ms.len()
            && set.grids.iter().all(|g| g.values.len() == points);
        if !whole || head.bytes() > MAX_COPY_BYTES {
            return Err("cannot keep".into());
        }
        self.put(head, set)
    }

    /// Lets go of forecasts that have ended.
    pub fn prune(&mut self, now_ms: i64) {
        let files = self.files;
        let before = self.copies.len();
        self.copies.retain(|(name, h)| {
            let on = h.ends_ms() >= now_ms;
            if !on {
                let _ = files.remove(name);
            }
            on
        });
        if self.copies.len() != before {
            let _ = self.save_index();
        }
    }

    /// The part of a copy `read-grid` would give.
    fn read(&self, id: &str, area: Bbox, from_ms: i64, to_ms: i64) -> Option<GridSet> {
        // a copy's own id, or the store's id of a wind that has just gone
        let seen = self.seen.iter().find(|h| h.field_id == id);
        let (name, _) = self.copies.iter().find(|(_, h)| {
            h.field_id == id
                || seen.is_some_and(|s| h.same_model_and_area(s) && h.run_time_ms == s.run_time_ms)
        })?;
        let data = self.files.read(name).ok()?;
        let (head, values) = decode(&data)?;
        Some(cut(&head, values, area, from_ms, to_ms))
    }
}

/// The source points inside `area` and one more beyond each edge, the steps
/// from the one at or before `from_ms` to the one at or after `to_ms`, as
/// `read-grid` does.
fn cut(head: &Head, values: &[u8], area: Bbox, from_ms: i64, to_ms: i64) -> GridSet {
    let (cols, rows) = (head.columns as usize, head.rows as usize);
    let a = head.bbox();
    let dlon = (a.east_deg - a.west_deg) / (cols - 1) as f64;
    let dlat = (a.north_deg - a.south_deg) / (rows - 1) as f64;
    let lon = |c: usize| a.west_deg + c as f64 * dlon;
    // row 0 is the north row
    let lat = |r: usize| a.north_deg - r as f64 * dlat;
    let span = |n: usize, inside: &dyn Fn(usize) -> bool| {
        let first = (0..n).find(|&i| inside(i)).unwrap_or(0);
        let last = (0..n).rev().find(|&i| inside(i)).unwrap_or(n - 1);
        (first.saturating_sub(1), (last + 1).min(n - 1))
    };
    let (c0, c1) = span(cols, &|c| (area.west_deg..=area.east_deg).contains(&lon(c)));
    let (r0, r1) = span(rows, &|r| {
        (area.south_deg..=area.north_deg).contains(&lat(r))
    });
    let t = &head.valid_times_ms;
    let i0 = t.iter().rposition(|&x| x <= from_ms).unwrap_or(0);
    let i1 = t.iter().position(|&x| x >= to_ms).unwrap_or(t.len() - 1);
    let grids = (i0..=i1.max(i0))
        .map(|step| {
            let mut out = Vec::with_capacity(2 * (c1 - c0 + 1) * (r1 - r0 + 1));
            for comp in 0..2 {
                for r in r0..=r1 {
                    let row = ((step * 2 + comp) * rows + r) * cols;
                    let bytes = &values[(row + c0) * 4..(row + c1 + 1) * 4];
                    let (values, _) = bytes.as_chunks::<4>();
                    out.extend(values.iter().map(|b| f32::from_le_bytes(*b)));
                }
            }
            WitGrid {
                area: Bbox {
                    south_deg: lat(r1),
                    west_deg: lon(c0),
                    north_deg: lat(r0),
                    east_deg: lon(c1),
                },
                columns: (c1 - c0 + 1) as u32,
                rows: (r1 - r0 + 1) as u32,
                values: out,
            }
        })
        .collect();
    GridSet {
        run_time_ms: head.run_time_ms,
        valid_times_ms: t[i0..=i1.max(i0)].to_vec(),
        grids,
    }
}

/// The field store and the copies as one source, each forecast once. What a
/// run reads from the store is kept on the way.
pub struct Winds<'a, 'f> {
    src: &'a dyn FieldSource,
    store: &'a RefCell<WindStore<'f>>,
    now_ms: i64,
}

impl<'a, 'f> Winds<'a, 'f> {
    pub fn new(
        src: &'a dyn FieldSource,
        store: &'a RefCell<WindStore<'f>>,
        now_ms: i64,
    ) -> Winds<'a, 'f> {
        Winds { src, store, now_ms }
    }

    /// Keeps a wind just read: the whole field if it fits, else the part.
    fn keep_read(&self, field_id: &str, part: &GridSet) {
        let Ok(listed) = self.src.list_fields() else {
            return;
        };
        let Some(f) = listed.iter().find(|f| f.id == field_id && is_wind(f)) else {
            return;
        };
        let head = Head::of(f);
        let mut store = self.store.borrow_mut();
        if head.ends_ms() < self.now_ms || store.has(&head) {
            return;
        }
        // a full disk or a refusal only means it is not kept
        let times = &head.valid_times_ms;
        let whole = (head.bytes() <= MAX_COPY_BYTES)
            .then(|| {
                self.src
                    .read_grid(field_id, f.area, *times.first()?, *times.last()?)
                    .ok()
            })
            .flatten();
        let _ = match &whole {
            Some(set) => store.keep(head, set),
            None => store.keep(head, part),
        };
    }
}

impl FieldSource for Winds<'_, '_> {
    fn list_fields(&self) -> Result<Vec<FieldInfo>, HostError> {
        let kept: Vec<Head> = self
            .store
            .borrow()
            .copies
            .iter()
            .map(|(_, h)| h.clone())
            .collect();
        let mut listed = match self.src.list_fields() {
            Ok(l) => l,
            Err(_) if !kept.is_empty() => Vec::new(),
            Err(e) => return Err(e),
        };
        let live: Vec<Head> = listed.iter().filter(|f| is_wind(f)).map(Head::of).collect();
        self.store.borrow_mut().seen = live.clone();
        listed.extend(
            kept.iter()
                .filter(|h| {
                    !live
                        .iter()
                        .any(|l| l.same_model_and_area(h) && l.run_time_ms >= h.run_time_ms)
                })
                .map(Head::info),
        );
        Ok(listed)
    }

    fn read_grid(
        &self,
        field_id: &str,
        area: Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<GridSet, HostError> {
        match self.src.read_grid(field_id, area, from_ms, to_ms) {
            Ok(set) => {
                self.keep_read(field_id, &set);
                Ok(set)
            }
            Err(e) => self
                .store
                .borrow()
                .read(field_id, area, from_ms, to_ms)
                .ok_or(e),
        }
    }
}
