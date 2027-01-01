// SPDX-License-Identifier: GPL-3.0-or-later
//! The opened files in the field store, as Routing's own fields, so that the
//! chart draws them and a run reads them like any forecast (GRIB files
//! design §3, §5).
//!
//! The store is empty after an app start and may drop a field to make room,
//! so [`Sharing::sync`] puts in what is missing, as often as it is called and
//! a bit at a time. It never loops: a file there was no room for is not tried
//! again until [`Sharing::retry`].
//!
//! Only fields with our own id and one of our dataset names are ever replaced
//! or removed. Behind [`Publish`], so it runs natively in tests.

use crate::opened::{NoRead, Opened, OpenedFiles, Part};
use dhruva_plugin_sdk::dhruva::plugin::fields::{
    Bbox, FieldInfo, FieldLevel, FieldMeta, FieldQuantity, Grid,
};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use grib::grids::{PubField, Quantity};
use std::collections::{BTreeMap, BTreeSet};

/// The plugin's id (`plugin.toml`): the publisher of its own fields. The host
/// does not tell a plugin its id, so a build under another one (a test build
/// beside the real one) names it: `ROUTING_ID`, read by `scripts/`.
pub const ME: &str = match option_env!("ROUTING_ID") {
    Some(id) => id,
    None => "org.dhruva.routing",
};

/// The calls of `fields` publishing needs.
pub trait Publish {
    fn list(&self) -> Result<Vec<FieldInfo>, HostError>;
    fn publish(&self, meta: &FieldMeta, grids: &[Grid]) -> Result<String, HostError>;
    fn replace(&self, id: &str, meta: &FieldMeta, grids: &[Grid]) -> Result<(), HostError>;
    fn remove(&self, id: &str) -> Result<(), HostError>;
}

/// Why a kept file is not in the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotShared {
    /// Over the store's limits.
    NoRoom,
    /// The disk is full.
    DiskFull,
    /// The person has not allowed Routing to publish fields.
    NotAllowed,
    /// The store would not take it.
    Refused,
}

/// What one [`Sharing::sync`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Kept files that are not in the store, by id.
    pub not_shared: Vec<(String, NotShared)>,
    /// Names of files whose copy was found damaged: they are gone.
    pub damaged: Vec<String>,
    /// Every field id that has held a file no longer kept.
    pub gone: Vec<String>,
    /// Something is left for a later call.
    pub pending: bool,
    /// The store's list changed by our doing: no event says so.
    pub changed: bool,
}

/// What is remembered between calls, while the plugin runs.
#[derive(Default)]
pub struct Sharing {
    /// Files that are not tried again by themselves, and why.
    left_out: BTreeMap<String, NotShared>,
    /// Files that were wholly in the store.
    shared: BTreeSet<String>,
    /// The files the plan used at the last call: a new pick tries again.
    first: Vec<String>,
    /// No file is kept and the store was found to hold nothing of one:
    /// nothing to ask it about.
    swept: bool,
    /// Field id to file id, for every field that has held a kept file: a
    /// route may name one the store has since dropped.
    ids: BTreeMap<String, String>,
}

/// Is this a dataset name an opened file has: `file-` and 16 hex digits,
/// maybe `-` and a number? Nothing else of ours is removed.
fn ours(dataset: &str) -> bool {
    let Some(rest) = dataset.strip_prefix("file-") else {
        return false;
    };
    let (hash, n) = rest.split_once('-').unwrap_or((rest, "0"));
    hash.len() == 16
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
}

fn quantity(q: Quantity) -> FieldQuantity {
    match q {
        Quantity::Wind => FieldQuantity::WindMps,
        Quantity::Gust => FieldQuantity::GustMps,
        Quantity::PressureMsl => FieldQuantity::PressureMslPa,
        Quantity::WaveHeight => FieldQuantity::WaveHeightM,
        Quantity::WaveDir => FieldQuantity::WaveDirMeanFromDeg,
        Quantity::WavePeriod => FieldQuantity::WavePeriodMeanS,
        Quantity::Rain => FieldQuantity::RainRateKgM2S,
        Quantity::Current => FieldQuantity::CurrentMps,
    }
}

/// A file that does not say when its run was uses its first time.
fn run_of(o: &Opened, first_ms: i64) -> i64 {
    if o.run_ms > 0 { o.run_ms } else { first_ms }
}

/// What `publish` takes for one part of a file.
pub fn request(o: &Opened, f: &PubField) -> (FieldMeta, Vec<Grid>) {
    let meta = FieldMeta {
        dataset: o.id.clone(),
        quantity: quantity(f.quantity),
        level: match f.height_m {
            Some(h) => FieldLevel::HeightM(f64::from(h)),
            None => FieldLevel::Surface,
        },
        part: f.part,
        run_time_ms: run_of(o, f.valid_ms.first().copied().unwrap_or(0)),
        valid_times_ms: f.valid_ms.clone(),
        source: o.source.clone(),
    };
    let area = Bbox {
        south_deg: f.south,
        west_deg: f.west,
        north_deg: f.north,
        east_deg: f.east,
    };
    let grids = f
        .values
        .chunks(f.per_grid().max(1))
        .map(|c| Grid {
            area,
            columns: f.columns,
            rows: f.rows,
            values: c.to_vec(),
        })
        .collect();
    (meta, grids)
}

/// The field of the store that has this part's identity.
fn field_of<'a>(mine: &'a [FieldInfo], o: &Opened, p: &Part) -> Option<&'a FieldInfo> {
    mine.iter().find(|f| {
        f.meta.dataset == o.id && f.meta.quantity == quantity(p.quantity) && f.meta.part == p.part
    })
}

/// Does that field hold what the part holds? The dataset name is made from
/// the file's content, so the same shape is the same values.
fn same(f: &FieldInfo, o: &Opened, p: &Part) -> bool {
    let m = &f.meta;
    let a = f.area;
    m.source == o.source
        && m.run_time_ms == run_of(o, p.first_ms)
        && m.valid_times_ms.len() == p.steps as usize
        && m.valid_times_ms.first() == Some(&p.first_ms)
        && m.valid_times_ms.last() == Some(&p.ends_ms)
        && [a.south_deg, a.west_deg, a.north_deg, a.east_deg] == p.area
        && (f.columns, f.rows) == (p.columns, p.rows)
}

fn in_store(mine: &[FieldInfo], o: &Opened) -> bool {
    o.parts
        .iter()
        .all(|p| field_of(mine, o, p).is_some_and(|f| same(f, o, p)))
}

fn list_mine(store: &dyn Publish) -> Result<Vec<FieldInfo>, HostError> {
    let mut all = store.list()?;
    all.retain(|f| f.publisher == ME && ours(&f.meta.dataset));
    Ok(all)
}

/// The field of an opened file's wind: what the plan and a run name.
pub fn wind_of<'a>(listed: &'a [FieldInfo], file_id: &str) -> Option<&'a FieldInfo> {
    listed.iter().find(|f| {
        f.publisher == ME
            && f.meta.dataset == file_id
            && f.meta.quantity == FieldQuantity::WindMps
            && f.meta.part == 0
    })
}

/// How one file went.
enum Went {
    /// All of it is there.
    In,
    /// Out of time: the rest on a later call.
    Later,
    /// Not this one, for this reason.
    Not(NotShared),
    /// Nothing more can be done now.
    Stop,
    /// Its copy is damaged or cannot be read now.
    Unread,
}

/// One call's clock: one part is always done, so every call gets on.
struct Turn<'a> {
    more: &'a mut dyn FnMut() -> bool,
    published: bool,
}

impl Sharing {
    pub fn new() -> Sharing {
        Sharing::default()
    }

    /// Tries again what there was no room for: after a file was opened or
    /// removed, the plan's wind changed, or before a run.
    pub fn retry(&mut self) {
        self.left_out.clear();
        self.shared.clear();
    }

    /// Why a file is not in the store.
    pub fn not_shared(&self, file_id: &str) -> Option<NotShared> {
        self.left_out.get(file_id).copied()
    }

    /// The file a field id belongs to, if it is still kept: a drop or a
    /// replace of such a field loses nothing.
    pub fn file_of(&self, field_id: &str) -> Option<&str> {
        self.ids.get(field_id).map(String::as_str)
    }

    /// Takes out a file and its fields.
    pub fn remove(
        &mut self,
        files: &mut OpenedFiles,
        store: &dyn Publish,
        id: &str,
        now_ms: i64,
    ) -> Report {
        if files.remove(id) {
            self.retry();
        }
        // no publishing here: only what is no longer kept goes
        self.tidy(files, store, now_ms)
    }

    /// Lets go of ended files and removes the fields of files not kept.
    /// Cheap: nothing is read or published.
    pub fn tidy(&mut self, files: &mut OpenedFiles, store: &dyn Publish, now_ms: i64) -> Report {
        self.sweep(files, store, now_ms).0
    }

    /// [`tidy`](Self::tidy), and the fields it saw of kept files.
    fn sweep(
        &mut self,
        files: &mut OpenedFiles,
        store: &dyn Publish,
        now_ms: i64,
    ) -> (Report, Option<Vec<FieldInfo>>) {
        let mut r = Report::default();
        files.prune(now_ms);
        let none = files.is_sure() && files.list().is_empty();
        // the usual case, with no file ever opened, costs no call a second time
        if none && self.swept && self.ids.is_empty() {
            return (r, None);
        }
        let mine = match list_mine(store) {
            Ok(mut mine) => {
                self.drop_unkept(files, store, &mine, &mut r);
                mine.retain(|f| files.get(&f.meta.dataset).is_some());
                Some(mine)
            }
            Err(_) => {
                r.pending = true;
                None
            }
        };
        self.swept = none && mine.is_some() && !r.pending;
        self.finish(files, &mut r);
        (r, mine)
    }

    fn drop_unkept(
        &mut self,
        files: &OpenedFiles,
        store: &dyn Publish,
        mine: &[FieldInfo],
        r: &mut Report,
    ) {
        if !files.is_sure() {
            return;
        }
        for f in mine.iter().filter(|f| files.get(&f.meta.dataset).is_none()) {
            if store.remove(&f.id).is_ok() {
                r.changed = true;
            } else {
                r.pending = true;
            }
        }
    }

    /// The ids of files no longer kept, and why the others are out.
    fn finish(&mut self, files: &OpenedFiles, r: &mut Report) {
        if files.is_sure() {
            let kept = |file: &str| files.get(file).is_some();
            let gone = self.ids.iter().filter(|(_, file)| !kept(file));
            r.gone = gone.map(|(field, _)| field.clone()).collect();
            self.ids.retain(|_, file| kept(file));
            self.shared.retain(|file| kept(file));
            self.left_out.retain(|file, _| kept(file));
        }
        r.not_shared = self
            .left_out
            .iter()
            .map(|(id, why)| (id.clone(), *why))
            .collect();
    }

    /// Puts into the store what is missing of the kept files: those in
    /// `first` (the ones the plan uses) before the rest, then the newest
    /// opened. `more` says whether there is time for another part.
    pub fn sync(
        &mut self,
        files: &mut OpenedFiles,
        store: &dyn Publish,
        first: &[String],
        now_ms: i64,
        more: &mut dyn FnMut() -> bool,
    ) -> Report {
        if self.first != first {
            self.first = first.to_vec();
            self.retry();
        }
        let (mut r, mut listed) = self.sweep(files, store, now_ms);
        let mut order: Vec<String> = Vec::new();
        for id in first.iter().chain(files.list().iter().map(|o| &o.id)) {
            if files.get(id).is_some() && !order.contains(id) {
                order.push(id.clone());
            }
        }
        let mut turn = Turn {
            more,
            published: false,
        };
        // Starts over only after leaving one more file out, so it ends.
        'over: loop {
            if order.is_empty() {
                break;
            }
            let Some(mut mine) = listed.take().or_else(|| list_mine(store).ok()) else {
                r.pending = true;
                break;
            };
            for (at, id) in order.iter().enumerate() {
                let Some(o) = files.get(id).cloned() else {
                    continue;
                };
                if self.left_out.contains_key(id) {
                    continue;
                }
                if in_store(&mine, &o) {
                    self.note(&mine, &o);
                    continue;
                }
                // It was there and the store dropped it for room. Put back
                // by itself, two files could push each other out for ever.
                let missing = o.parts.iter().any(|p| field_of(&mine, &o, p).is_none());
                if missing && self.shared.remove(id) && !first.contains(id) {
                    self.take_out(store, &mine, &o, &mut r);
                    self.left_out.insert(id.clone(), NotShared::NoRoom);
                    continue;
                }
                let before: Vec<String> = order[..at]
                    .iter()
                    .filter(|id| self.shared.contains(*id))
                    .cloned()
                    .collect();
                let went = loop {
                    let went = self.put(files, store, &mine, &o, &mut turn, &mut r);
                    // The store keeps a field that is on the chart, and counts
                    // fields without dropping any: for a file that goes first
                    // we make the room ourselves.
                    let full = matches!(went, Went::Not(NotShared::NoRoom | NotShared::DiskFull));
                    if !full || !first.contains(id) {
                        break went;
                    }
                    match self.make_way(store, first, &order[at + 1..], &mut r) {
                        Some(now) => mine = now,
                        None => break went,
                    }
                };
                match went {
                    Went::In => {}
                    Went::Later => {
                        r.pending = true;
                        break 'over;
                    }
                    Went::Stop => break 'over,
                    Went::Unread => {}
                    Went::Not(why) => {
                        // whole or not at all
                        if let Ok(now) = list_mine(store) {
                            self.take_out(store, &now, &o, &mut r);
                        }
                        self.left_out.insert(id.clone(), why);
                    }
                }
                let Ok(now) = list_mine(store) else {
                    r.pending = true;
                    break 'over;
                };
                mine = now;
                if files.get(id).is_some() && in_store(&mine, &o) {
                    self.note(&mine, &o);
                    // Did the store push a file that goes first out for it?
                    let pushed: Vec<&String> = before
                        .iter()
                        .filter(|b| files.get(b).is_some_and(|b| !in_store(&mine, b)))
                        .collect();
                    if !pushed.is_empty() {
                        for b in pushed {
                            self.shared.remove(b);
                        }
                        self.take_out(store, &mine, &o, &mut r);
                        self.shared.remove(id);
                        self.left_out.insert(id.clone(), NotShared::NoRoom);
                        continue 'over;
                    }
                }
            }
            break;
        }
        let gone = std::mem::take(&mut r.gone);
        self.finish(files, &mut r);
        r.gone.extend(gone);
        r
    }

    /// Takes the fields of one of `others` out of the store, the last of
    /// them that has any; it stays kept. The store's list after that, or
    /// `None` if there was nothing to take out.
    fn make_way(
        &mut self,
        store: &dyn Publish,
        first: &[String],
        others: &[String],
        r: &mut Report,
    ) -> Option<Vec<FieldInfo>> {
        let mine = list_mine(store).ok()?;
        let has = |id: &String| mine.iter().any(|f| &f.meta.dataset == id);
        let victim = others
            .iter()
            .rev()
            .find(|id| !first.contains(id) && has(id))?;
        for f in mine.iter().filter(|f| &f.meta.dataset == victim) {
            // one that cannot be removed would be tried for ever
            store.remove(&f.id).ok()?;
            r.changed = true;
        }
        self.shared.remove(victim);
        list_mine(store).ok()
    }

    /// Remembers a file that is wholly in the store, and under which ids.
    fn note(&mut self, mine: &[FieldInfo], o: &Opened) {
        for f in mine.iter().filter(|f| f.meta.dataset == o.id) {
            self.ids.insert(f.id.clone(), o.id.clone());
        }
        self.shared.insert(o.id.clone());
    }

    fn take_out(&mut self, store: &dyn Publish, mine: &[FieldInfo], o: &Opened, r: &mut Report) {
        for f in mine.iter().filter(|f| f.meta.dataset == o.id) {
            if store.remove(&f.id).is_ok() {
                r.changed = true;
            }
        }
    }

    /// Publishes the parts of one file that the store has not got.
    fn put(
        &mut self,
        files: &mut OpenedFiles,
        store: &dyn Publish,
        mine: &[FieldInfo],
        o: &Opened,
        turn: &mut Turn,
        r: &mut Report,
    ) -> Went {
        for (i, p) in o.parts.iter().enumerate() {
            let there = field_of(mine, o, p);
            if there.is_some_and(|f| same(f, o, p)) {
                continue;
            }
            if turn.published && !(turn.more)() {
                return Went::Later;
            }
            let field = match files.read(&o.id, i) {
                Ok(f) => f,
                Err(NoRead::Damaged(name)) => {
                    r.damaged.push(name);
                    self.take_out(store, mine, o, r);
                    return Went::Unread;
                }
                Err(_) => {
                    r.pending = true;
                    return Went::Unread;
                }
            };
            let (meta, grids) = request(o, &field);
            drop(field);
            let done = match there {
                Some(f) => store.replace(&f.id, &meta, &grids).map(|()| f.id.clone()),
                None => store.publish(&meta, &grids),
            };
            turn.published = true;
            match done {
                Ok(id) => {
                    self.ids.insert(id, o.id.clone());
                    r.changed = true;
                }
                Err(HostError::TooLarge) => return Went::Not(NotShared::NoRoom),
                Err(HostError::NoRoom) => return Went::Not(NotShared::DiskFull),
                Err(HostError::Busy | HostError::RateLimited | HostError::TimedOut) => {
                    r.pending = true;
                    return Went::Stop;
                }
                Err(HostError::NotAllowed) => {
                    for o in files.list() {
                        self.left_out.insert(o.id.clone(), NotShared::NotAllowed);
                    }
                    return Went::Stop;
                }
                Err(_) => return Went::Not(NotShared::Refused),
            }
        }
        Went::In
    }
}
