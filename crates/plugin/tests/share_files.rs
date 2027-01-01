// SPDX-License-Identifier: GPL-3.0-or-later
//! The opened files in the field store, as Routing's own fields (GRIB files
//! design §3, §5), against a fake store with the engine's room rules.

#[path = "common/grib.rs"]
mod grib_build;

use dhruva_plugin_sdk::dhruva::plugin::fields::{
    FieldInfo, FieldLevel, FieldMeta, FieldQuantity, Grid,
};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use grib_build::{HOUR_MS, Msg, REF_MS, file};
use routing_plugin::job::ForecastInfo;
use routing_plugin::keep::{Files, MemFiles};
use routing_plugin::open_file::{self, Done, Outcome};
use routing_plugin::opened::{OpenedFiles, Refused};
use routing_plugin::panel::{Env, Model, WindPick};
use routing_plugin::share_files::{ME, NotShared, Publish, Report, Sharing};
use std::cell::{Cell, RefCell};

const NOW: i64 = REF_MS;
/// One step of wind on the small grid: 2 x 3 x 2 values of 4 bytes.
const STEP: usize = 48;

/// The field store: a byte budget where the plugin's least recently used
/// dataset makes room, and at most so many fields.
struct Store {
    fields: RefCell<Vec<(FieldInfo, Vec<Grid>)>>,
    budget: Cell<usize>,
    most: Cell<usize>,
    next: Cell<u32>,
    publishes: Cell<u32>,
    replaces: Cell<u32>,
    fail: RefCell<Option<HostError>>,
    /// Datasets on the chart: the engine drops none of them for room.
    shown: RefCell<Vec<String>>,
}

impl Store {
    fn new() -> Store {
        Store {
            fields: RefCell::default(),
            budget: Cell::new(usize::MAX),
            most: Cell::new(64),
            next: Cell::new(0),
            publishes: Cell::new(0),
            replaces: Cell::new(0),
            fail: RefCell::default(),
            shown: RefCell::default(),
        }
    }

    fn put(&self, publisher: &str, dataset: &str) -> String {
        let meta = FieldMeta {
            dataset: dataset.into(),
            quantity: FieldQuantity::WindMps,
            level: FieldLevel::HeightM(10.0),
            part: 0,
            run_time_ms: REF_MS,
            valid_times_ms: vec![REF_MS],
            source: "other".into(),
        };
        let id = self.add(meta, &[grid()]);
        let mut all = self.fields.borrow_mut();
        all.last_mut().unwrap().0.publisher = publisher.into();
        id
    }

    fn add(&self, meta: FieldMeta, grids: &[Grid]) -> String {
        self.next.set(self.next.get() + 1);
        let id = format!("fld-{}", self.next.get());
        let info = FieldInfo {
            id: id.clone(),
            publisher: ME.into(),
            meta,
            area: grids[0].area,
            columns: grids[0].columns,
            rows: grids[0].rows,
            shown: false,
        };
        self.fields.borrow_mut().push((info, grids.to_vec()));
        id
    }

    fn datasets(&self) -> Vec<String> {
        let mut d: Vec<String> = self
            .fields
            .borrow()
            .iter()
            .map(|f| f.0.meta.dataset.clone())
            .collect();
        d.sort();
        d.dedup();
        d
    }

    fn ids(&self) -> Vec<String> {
        self.fields
            .borrow()
            .iter()
            .map(|f| f.0.id.clone())
            .collect()
    }

    fn calls(&self) -> u32 {
        self.publishes.get() + self.replaces.get()
    }
}

fn grid() -> Grid {
    Grid {
        area: dhruva_plugin_sdk::dhruva::plugin::fields::Bbox {
            south_deg: 0.0,
            west_deg: 0.0,
            north_deg: 1.0,
            east_deg: 1.0,
        },
        columns: 2,
        rows: 2,
        values: vec![0.0; 8],
    }
}

fn bytes(grids: &[Grid]) -> usize {
    grids.iter().map(|g| 4 * g.values.len()).sum()
}

impl Publish for Store {
    fn list(&self) -> Result<Vec<FieldInfo>, HostError> {
        Ok(self.fields.borrow().iter().map(|f| f.0.clone()).collect())
    }
    fn publish(&self, meta: &FieldMeta, grids: &[Grid]) -> Result<String, HostError> {
        self.publishes.set(self.publishes.get() + 1);
        if let Some(e) = self.fail.borrow().clone() {
            return Err(e);
        }
        if self.fields.borrow().len() >= self.most.get() {
            return Err(HostError::TooLarge);
        }
        loop {
            let mut all = self.fields.borrow_mut();
            let held: usize = all.iter().map(|f| bytes(&f.1)).sum();
            if held + bytes(grids) <= self.budget.get() {
                break;
            }
            let victim = all
                .iter()
                .find(|f| {
                    f.0.meta.dataset != meta.dataset
                        && !self.shown.borrow().contains(&f.0.meta.dataset)
                })
                .map(|f| f.0.meta.dataset.clone());
            let Some(victim) = victim else {
                return Err(HostError::TooLarge);
            };
            all.retain(|f| f.0.meta.dataset != victim);
        }
        Ok(self.add(meta.clone(), grids))
    }
    fn replace(&self, id: &str, meta: &FieldMeta, grids: &[Grid]) -> Result<(), HostError> {
        self.replaces.set(self.replaces.get() + 1);
        let mut all = self.fields.borrow_mut();
        let f = all.iter_mut().find(|f| f.0.id == id).unwrap();
        f.0.meta = meta.clone();
        f.1 = grids.to_vec();
        Ok(())
    }
    fn remove(&self, id: &str) -> Result<(), HostError> {
        self.fields.borrow_mut().retain(|f| f.0.id != id);
        Ok(())
    }
}

fn values(k: f32) -> Vec<f32> {
    (0..6).map(|i| k + i as f32).collect()
}

/// Wind of `steps` hours; `k` tells files apart.
fn wind_file(k: f32, steps: u32) -> Vec<u8> {
    let m: Vec<Msg> = (1..=steps)
        .flat_map(|h| [Msg::u(h, values(k)), Msg::v(h, values(2.0))])
        .collect();
    file(&m)
}

fn open(files: &mut OpenedFiles, k: f32, steps: u32, at: i64) -> String {
    let name = format!("{k}.grb2");
    files.open(&name, wind_file(k, steps), at).unwrap().0
}

fn sync(s: &mut Sharing, f: &mut OpenedFiles, store: &Store, first: &[&String]) -> Report {
    let first: Vec<String> = first.iter().map(|f| (*f).clone()).collect();
    s.sync(f, store, &first, NOW, &mut || true)
}

fn sorted(ids: &[&String]) -> Vec<String> {
    let mut v: Vec<String> = ids.iter().map(|i| (*i).clone()).collect();
    v.sort();
    v
}

#[test]
fn every_part_is_published_as_the_file_has_it() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let wave = Msg::new(10, 0, 3, 3, values(1.0)).at_level(1, 0);
    let m = [Msg::u(1, values(1.0)), Msg::v(1, values(2.0)), wave];
    let (id, _) = f.open("a.grb2", file(&m), NOW).unwrap();
    let store = Store::new();
    let mut s = Sharing::new();
    let r = sync(&mut s, &mut f, &store, &[]);
    assert!(r.changed && !r.pending && r.not_shared.is_empty());
    let all = store.fields.borrow();
    assert_eq!(all.len(), 2);
    let (wind, grids) = &all[0];
    assert_eq!(wind.meta.dataset, id);
    assert_eq!(wind.meta.source, f.get(&id).unwrap().source);
    assert_eq!(wind.meta.run_time_ms, REF_MS);
    assert_eq!(wind.meta.valid_times_ms, [REF_MS + HOUR_MS]);
    assert!(matches!(wind.meta.level, FieldLevel::HeightM(h) if h == 10.0));
    assert_eq!(wind.meta.part, 0);
    assert_eq!((grids.len(), grids[0].values.len()), (1, 12));
    let (waves, grids) = &all[1];
    assert!(matches!(waves.meta.quantity, FieldQuantity::WaveHeightM));
    assert!(matches!(waves.meta.level, FieldLevel::Surface));
    assert_eq!(waves.meta.valid_times_ms, [REF_MS + 3 * HOUR_MS]);
    assert_eq!(grids[0].values.len(), 6);
    assert_eq!(s.file_of(&wind.id), Some(id.as_str()));
}

#[test]
fn the_halves_at_180_share_a_dataset() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let m = [Msg::u(1, values(1.0)), Msg::v(1, values(2.0))]
        .map(|m| m.grid(3, 2, 49.0, 179.0, 50.0, 181.0));
    let (id, _) = f.open("p.grb2", file(&m), NOW).unwrap();
    let store = Store::new();
    sync(&mut Sharing::new(), &mut f, &store, &[]);
    let all = store.fields.borrow();
    let parts: Vec<_> = all
        .iter()
        .map(|f| (f.0.meta.part, f.0.area.west_deg))
        .collect();
    assert_eq!(parts, [(0, 179.0), (1, -180.0)]);
    assert!(all.iter().all(|f| f.0.meta.dataset == id));
}

#[test]
fn a_restart_finds_its_fields_still_there() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let id = open(&mut f, 1.0, 2, NOW);
    let store = Store::new();
    sync(&mut Sharing::new(), &mut f, &store, &[]);
    let before = store.ids();
    let mut again = Sharing::new();
    let r = sync(&mut again, &mut OpenedFiles::load(&mem), &store, &[]);
    assert!(!r.changed);
    assert_eq!((store.ids(), store.calls()), (before.clone(), 1));
    assert_eq!(again.file_of(&before[0]), Some(id.as_str()));
}

#[test]
fn an_emptied_store_is_filled_again() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let a = open(&mut f, 1.0, 1, NOW);
    let b = open(&mut f, 2.0, 1, NOW + 1);
    let store = Store::new();
    let mut s = Sharing::new();
    sync(&mut s, &mut f, &store, &[&a]);
    let old = store.ids();
    store.fields.borrow_mut().clear();
    // the plan's file goes back by itself
    sync(&mut s, &mut f, &store, &[&a]);
    assert_eq!(store.datasets(), sorted(&[&a]));
    // the rest before a run
    s.retry();
    sync(&mut s, &mut f, &store, &[&a]);
    assert_eq!(store.datasets(), sorted(&[&a, &b]));
    // an id from before still names its file
    assert!(old.iter().all(|id| s.file_of(id).is_some()));
}

#[test]
fn files_that_do_not_fit_together_do_not_push_each_other_out_for_ever() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let old = open(&mut f, 1.0, 2, NOW);
    let new = open(&mut f, 2.0, 2, NOW + 1);
    let store = Store::new();
    store.budget.set(3 * STEP);
    let mut s = Sharing::new();
    // the newest goes first and stays
    let r = sync(&mut s, &mut f, &store, &[]);
    assert_eq!(store.datasets(), sorted(&[&new]));
    assert_eq!(r.not_shared, [(old.clone(), NotShared::NoRoom)]);
    let calls = store.calls();
    for _ in 0..5 {
        let r = sync(&mut s, &mut f, &store, &[]);
        assert!(!r.pending && !r.changed);
    }
    assert_eq!(store.calls(), calls);
    assert_eq!(s.not_shared(&old), Some(NotShared::NoRoom));
    // the one the plan uses goes before the newest
    s.retry();
    let r = sync(&mut s, &mut f, &store, &[&old]);
    assert_eq!(store.datasets(), sorted(&[&old]));
    assert_eq!(r.not_shared, [(new.clone(), NotShared::NoRoom)]);
    let calls = store.calls();
    sync(&mut s, &mut f, &store, &[&old]);
    assert_eq!(store.calls(), calls);
    // still kept
    assert_eq!(f.list().len(), 2);
}

#[test]
fn a_field_dropped_for_room_by_another_is_not_put_back_by_itself() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let a = open(&mut f, 1.0, 1, NOW);
    let store = Store::new();
    let mut s = Sharing::new();
    sync(&mut s, &mut f, &store, &[]);
    store.fields.borrow_mut().clear();
    sync(&mut s, &mut f, &store, &[]);
    assert!(store.ids().is_empty());
    assert_eq!(s.not_shared(&a), Some(NotShared::NoRoom));
    assert_eq!(store.calls(), 1);
}

#[test]
fn a_file_over_the_limits_is_not_left_half_there() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let small = open(&mut f, 1.0, 1, NOW);
    let wave = Msg::new(10, 0, 3, 1, values(1.0)).at_level(1, 0);
    let m = [Msg::u(1, values(3.0)), Msg::v(1, values(2.0)), wave];
    let (two, _) = f.open("two.grb2", file(&m), NOW + 1).unwrap();
    let store = Store::new();
    store.most.set(1);
    let r = sync(&mut Sharing::new(), &mut f, &store, &[]);
    assert_eq!(store.datasets(), sorted(&[&small]));
    assert_eq!(r.not_shared, [(two, NotShared::NoRoom)]);
}

#[test]
fn a_refusal_of_the_permission_is_said_once() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let a = open(&mut f, 1.0, 1, NOW);
    let b = open(&mut f, 2.0, 1, NOW + 1);
    let store = Store::new();
    *store.fail.borrow_mut() = Some(HostError::NotAllowed);
    let mut s = Sharing::new();
    let r = sync(&mut s, &mut f, &store, &[]);
    let mut out = r.not_shared.clone();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    let want: Vec<_> = sorted(&[&a, &b])
        .into_iter()
        .map(|i| (i, NotShared::NotAllowed))
        .collect();
    assert_eq!(out, want);
    sync(&mut s, &mut f, &store, &[]);
    assert_eq!(store.publishes.get(), 1);
}

#[test]
fn a_busy_store_is_tried_on_a_later_call() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    open(&mut f, 1.0, 1, NOW);
    let store = Store::new();
    let mut s = Sharing::new();
    for e in [HostError::Busy, HostError::RateLimited] {
        *store.fail.borrow_mut() = Some(e);
        let r = sync(&mut s, &mut f, &store, &[]);
        assert!(r.pending && r.not_shared.is_empty());
    }
    *store.fail.borrow_mut() = None;
    assert!(!sync(&mut s, &mut f, &store, &[]).pending);
    assert_eq!(store.ids().len(), 1);
}

#[test]
fn each_call_does_at_least_one_part_and_no_more_than_there_is_time_for() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    for k in 1..4 {
        open(&mut f, k as f32, 1, NOW + k);
    }
    let store = Store::new();
    let mut s = Sharing::new();
    for n in 1..=3 {
        let r = s.sync(&mut f, &store, &[], NOW, &mut || false);
        assert_eq!(store.ids().len(), n);
        assert_eq!(r.pending, n < 3);
    }
}

#[test]
fn remove_takes_the_fields_and_nothing_of_anyone_else() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let a = open(&mut f, 1.0, 1, NOW);
    let b = open(&mut f, 2.0, 1, NOW + 1);
    let store = Store::new();
    // another plugin's with our kind of name, and the test probe's own
    let foreign = store.put("org.example.other", "file-0123456789abcdef");
    let seeded = store.put(ME, "kit-wind");
    // ours of a file no longer kept
    store.put(ME, "file-0123456789abcdef-4");
    let mut s = Sharing::new();
    sync(&mut s, &mut f, &store, &[]);
    assert_eq!(
        store.datasets(),
        sorted(&[&a, &b, &"file-0123456789abcdef".into(), &"kit-wind".into()])
    );
    let of_a: Vec<String> = store
        .ids()
        .into_iter()
        .filter(|id| s.file_of(id) == Some(a.as_str()))
        .collect();
    let r = s.remove(&mut f, &store, &a, NOW);
    assert_eq!(r.gone, of_a);
    assert!(f.get(&a).is_none());
    assert!(s.file_of(&of_a[0]).is_none());
    assert!(store.ids().contains(&foreign) && store.ids().contains(&seeded));
    assert_eq!(
        store.datasets(),
        sorted(&[&b, &"file-0123456789abcdef".into(), &"kit-wind".into()])
    );
}

#[test]
fn an_ended_file_goes_with_its_fields() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    open(&mut f, 1.0, 2, NOW);
    let store = Store::new();
    let mut s = Sharing::new();
    sync(&mut s, &mut f, &store, &[]);
    let ids = store.ids();
    let r = s.tidy(&mut f, &store, REF_MS + 2 * HOUR_MS + 1);
    assert!(r.changed);
    assert_eq!(r.gone, ids);
    assert!(f.list().is_empty() && store.ids().is_empty());
}

/// A folder whose lists cannot be read.
struct Busy<'a>(&'a MemFiles);

impl Files for Busy<'_> {
    fn read(&self, _: &str) -> Result<Vec<u8>, String> {
        Err("busy".into())
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<(), String> {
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
fn nothing_is_removed_while_the_list_of_files_cannot_be_read() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    open(&mut f, 1.0, 1, NOW);
    let store = Store::new();
    sync(&mut Sharing::new(), &mut f, &store, &[]);
    let busy = Busy(&mem);
    let r = sync(
        &mut Sharing::new(),
        &mut OpenedFiles::load(&busy),
        &store,
        &[],
    );
    assert!(r.gone.is_empty());
    assert_eq!(store.ids().len(), 1);
}

#[test]
fn a_new_name_replaces_the_field_and_keeps_its_id() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    // a file that names no model goes by its name
    let m = [Msg::u(1, values(1.0)), Msg::v(1, values(2.0))].map(|m| m.centre(250));
    let (id, _) = f.open("a.grb2", file(&m), NOW).unwrap();
    let store = Store::new();
    let mut s = Sharing::new();
    sync(&mut s, &mut f, &store, &[]);
    let before = store.ids();
    f.open("b.grb2", file(&m), NOW + 1).unwrap();
    sync(&mut s, &mut f, &store, &[]);
    assert_eq!((store.replaces.get(), store.ids()), (1, before.clone()));
    assert_eq!(store.fields.borrow()[0].0.meta.source, "b.grb2");
    assert_eq!(s.file_of(&before[0]), Some(id.as_str()));
}

#[test]
fn a_damaged_copy_is_named_and_its_fields_go() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    open(&mut f, 1.0, 1, NOW);
    for name in mem.names().iter().filter(|n| n.starts_with("opened/")) {
        let mut d = mem.read(name).unwrap();
        *d.last_mut().unwrap() ^= 1;
        mem.write(name, &d).unwrap();
    }
    let store = Store::new();
    let r = sync(&mut Sharing::new(), &mut f, &store, &[]);
    assert_eq!(r.damaged, ["1.grb2"]);
    assert!(f.list().is_empty() && store.ids().is_empty());
}

// ---- the plan's pick

fn forecast(field_id: &str, publisher: &str, dataset: &str) -> ForecastInfo {
    ForecastInfo {
        field_id: field_id.into(),
        publisher: publisher.into(),
        dataset: dataset.into(),
        model: "NCEP GFS".into(),
        run_time_ms: REF_MS,
        last_valid_ms: REF_MS + HOUR_MS,
    }
}

#[test]
fn the_picked_file_is_found_again_under_another_field_id() {
    let (a, b) = ("file-aaaaaaaaaaaaaaaa", "file-bbbbbbbbbbbbbbbb");
    let mut m = Model::new();
    assert_eq!(m.wanted_file(), None);
    m.use_wind(&forecast("fld-2", ME, a));
    assert_eq!(m.wanted_file(), Some(a.to_string()));
    let saved = m.kept_plan(&Env::bare(NOW));
    // after an app restart: the same model and run twice, new ids
    let mut after = Model::new();
    after.restore_plan(saved, &[]);
    assert_eq!(after.wanted_file(), Some(a.to_string()));
    after.find_wind(&[forecast("fld-1", ME, b), forecast("fld-7", ME, a)]);
    assert_eq!(after.plan().wind, WindPick::Field("fld-7".into()));
    // another plugin's forecast is no opened file
    m.use_wind(&forecast("fld-3", "org.example.other", "d"));
    assert_eq!(m.wanted_file(), None);
}

#[test]
fn a_new_pick_of_the_plan_tries_again() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let old = open(&mut f, 1.0, 2, NOW);
    let new = open(&mut f, 2.0, 2, NOW + 1);
    let store = Store::new();
    store.budget.set(3 * STEP);
    let mut s = Sharing::new();
    sync(&mut s, &mut f, &store, &[]);
    sync(&mut s, &mut f, &store, &[&old]);
    assert_eq!(store.datasets(), sorted(&[&old]));
    sync(&mut s, &mut f, &store, &[&new]);
    assert_eq!(store.datasets(), sorted(&[&new]));
}

/// The engine drops no field that is on the chart, and counts fields without
/// dropping any: the file that goes first still gets in, and the others stay
/// kept.
#[test]
fn the_file_that_goes_first_gets_the_room_of_our_others() {
    for shown in [true, false] {
        let mem = MemFiles::new();
        let mut f = OpenedFiles::load(&mem);
        let old = open(&mut f, 1.0, 2, NOW);
        let store = Store::new();
        let mut s = Sharing::new();
        sync(&mut s, &mut f, &store, &[]);
        let new = open(&mut f, 2.0, 2, NOW + 1);
        if shown {
            store.budget.set(3 * STEP);
            store.shown.borrow_mut().push(old.clone());
        } else {
            store.most.set(1);
        }
        s.retry();
        let r = sync(&mut s, &mut f, &store, &[&new]);
        assert_eq!(store.datasets(), sorted(&[&new]), "shown {shown}");
        assert_eq!(r.not_shared, [(old.clone(), NotShared::NoRoom)]);
        assert_eq!(f.list().len(), 2);
        let calls = store.calls();
        sync(&mut s, &mut f, &store, &[&new]);
        assert_eq!(store.calls(), calls);
    }
}

fn opened_done(f: &OpenedFiles, id: &str) -> Done {
    Done {
        id: id.into(),
        name: f.get(id).unwrap().name.clone(),
        unread: None,
        wind: true,
        waves: false,
        currents: false,
        ends_ms: f.get(id).unwrap().ends_ms(),
        away: false,
        not_shared: None,
    }
}

/// With all the room it is still too much: it is not opened, and what was
/// there before is there again.
#[test]
fn a_file_too_much_for_the_store_by_itself_is_not_opened() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let old = open(&mut f, 1.0, 1, NOW);
    let store = Store::new();
    store.budget.set(3 * STEP);
    let mut s = Sharing::new();
    sync(&mut s, &mut f, &store, &[]);
    let big = open(&mut f, 2.0, 4, NOW + 1);
    let done = opened_done(&f, &big);
    let (outcome, _) = open_file::publish(&mut f, &mut s, &store, done, None, NOW);
    assert_eq!(
        outcome,
        Outcome::Refused {
            name: "2.grb2".into(),
            why: Refused::TooMuch
        }
    );
    assert!(f.get(&big).is_none(), "not kept");
    assert_eq!(f.list().len(), 1);
    assert_eq!(store.datasets(), sorted(&[&old]));
    assert_eq!(s.not_shared(&old), None);
}

#[test]
fn a_kept_file_without_room_is_said_to_be_so() {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let old = open(&mut f, 1.0, 2, NOW);
    let new = open(&mut f, 2.0, 2, NOW + 1);
    let store = Store::new();
    store.budget.set(3 * STEP);
    let mut s = Sharing::new();
    sync(&mut s, &mut f, &store, &[]);
    let kept = open_file::kept(&f, &s);
    let said: Vec<_> = kept.iter().map(|k| (k.id.clone(), k.out)).collect();
    assert_eq!(said, [(new, None), (old, Some(NotShared::NoRoom))]);
    assert!(kept[1].wind && !kept[1].waves && !kept[1].currents);
}

/// Opens file 2 into a store whose disk is full, with or without file 1 kept.
fn onto_a_full_disk(other: bool) -> (Outcome, usize) {
    let mem = MemFiles::new();
    let mut f = OpenedFiles::load(&mem);
    let store = Store::new();
    let mut s = Sharing::new();
    if other {
        open(&mut f, 1.0, 1, NOW);
        sync(&mut s, &mut f, &store, &[]);
    }
    *store.fail.borrow_mut() = Some(HostError::NoRoom);
    let new = open(&mut f, 2.0, 1, NOW + 1);
    let done = opened_done(&f, &new);
    let (outcome, _) = open_file::publish(&mut f, &mut s, &store, done, None, NOW);
    assert!(f.get(&new).is_none(), "not kept");
    (outcome, f.list().len())
}

/// A full disk is not the file's size: it never holds "too much".
#[test]
fn a_full_disk_asks_for_a_file_to_go_only_when_there_is_one() {
    for (other, why) in [(true, Refused::NoRoom), (false, Refused::DeviceFull)] {
        let name = "2.grb2".into();
        let want = Outcome::Refused { name, why };
        assert_eq!(onto_a_full_disk(other), (want, usize::from(other)));
    }
}

#[test]
fn why_a_kept_file_is_not_in_the_store_is_told() {
    for (error, why) in [
        (HostError::NoRoom, NotShared::DiskFull),
        (HostError::TooLarge, NotShared::NoRoom),
        (HostError::Failed(String::new()), NotShared::Refused),
    ] {
        let mem = MemFiles::new();
        let mut f = OpenedFiles::load(&mem);
        open(&mut f, 1.0, 1, NOW);
        let store = Store::new();
        *store.fail.borrow_mut() = Some(error);
        let mut s = Sharing::new();
        sync(&mut s, &mut f, &store, &[]);
        assert_eq!(open_file::kept(&f, &s)[0].out, Some(why));
    }
}
