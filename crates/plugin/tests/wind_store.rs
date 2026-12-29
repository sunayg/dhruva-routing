// SPDX-License-Identifier: GPL-3.0-or-later
//! The plugin's own copy of the wind: it plans with what it has kept when
//! the publisher is switched off, updated or gone.

mod common;

use common::*;
use dhruva_plugin_sdk::dhruva::plugin::fields::{Bbox, FieldInfo, FieldQuantity, GridSet};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use isochrone::geo::LatLon;
use isochrone::wgrid::Grid;
use routing_plugin::fields::{FieldSource, FieldWeather, Want, pick_wind, wind_choices};
use routing_plugin::keep::{Files, MemFiles};
use routing_plugin::wind_store::{MAX_COPIES, MAX_COPY_BYTES, WindStore, Winds};
use std::cell::RefCell;

const H: i64 = 3_600_000;

/// A publisher that can be emptied.
#[derive(Clone, Default)]
struct Store {
    fields: Vec<FieldInfo>,
    sets: Vec<(String, GridSet)>,
}

impl Store {
    fn add(&mut self, id: &str, model: &str, run: i64) -> &mut Self {
        let g = Grid::parse(&read("testdata/wgrid/uniform-w.wgrid")).unwrap();
        let (mut info, set) = wind_field(id, &g, run);
        info.meta.source = model.to_string();
        self.fields.push(info);
        self.sets.push((id.to_string(), set));
        self
    }
}

impl FieldSource for Store {
    fn list_fields(&self) -> Result<Vec<FieldInfo>, HostError> {
        Ok(self.fields.clone())
    }
    fn read_grid(
        &self,
        id: &str,
        area: Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<GridSet, HostError> {
        let (_, set) = self
            .sets
            .iter()
            .find(|(i, _)| i == id)
            .ok_or_else(|| HostError::InvalidInput("no such field".into()))?;
        Ok(cut(set, area, from_ms, to_ms))
    }
}

fn start() -> LatLon {
    LatLon {
        lat_deg: 50.0,
        lon_deg: -5.0,
    }
}

fn end() -> LatLon {
    LatLon {
        lat_deg: 49.989615385,
        lon_deg: -3.445548393,
    }
}

fn keep_all(w: &mut WindStore, src: &Store, now: i64) {
    for _ in 0..20 {
        if !w.keep_next(src, now).unwrap() {
            return;
        }
    }
    panic!("it never finishes");
}

fn ids(w: &WindStore) -> Vec<String> {
    let mut v: Vec<String> = w.list().into_iter().map(|f| f.id).collect();
    v.sort();
    v
}

/// The wind at a few places and times, as a run would sample it.
fn sampled(src: &dyn FieldSource) -> Vec<Option<(f64, f64)>> {
    use isochrone::weather::Weather;
    let want = Want {
        currents: false,
        waves: false,
    };
    let w = FieldWeather::load(src, start(), end(), T0, want, None).unwrap();
    (0..12)
        .map(|i| {
            let at = LatLon {
                lat_deg: 49.9 + 0.02 * i as f64,
                lon_deg: -5.0 + 0.13 * i as f64,
            };
            w.wind(at, T0 + i * H + 123)
        })
        .collect()
}

#[test]
fn the_publisher_goes_and_the_wind_is_the_same() {
    let mut live = Store::default();
    live.add("w1", "GFS", T0 - 6 * H);
    let files = MemFiles::new();
    let mut w = WindStore::load(&files);
    keep_all(&mut w, &live, T0);
    let before = sampled(&live);
    let gone = Store::default();
    let kept = RefCell::new(WindStore::load(&files));
    let winds = Winds::new(&gone, &kept, T0);
    assert_eq!(sampled(&winds), before);
}

#[test]
fn what_a_run_reads_is_kept() {
    let mut live = Store::default();
    live.add("w1", "GFS", T0 - 6 * H);
    let files = MemFiles::new();
    let first = RefCell::new(WindStore::load(&files));
    let before = sampled(&Winds::new(&live, &first, T0));
    let gone = Store::default();
    let kept = RefCell::new(WindStore::load(&files));
    let winds = Winds::new(&gone, &kept, T0);
    assert_eq!(sampled(&winds), before);
}

#[test]
fn the_same_forecast_is_listed_once() {
    let mut live = Store::default();
    live.add("w1", "GFS", T0 - 6 * H);
    let files = MemFiles::new();
    keep_all(&mut WindStore::load(&files), &live, T0);
    let kept = RefCell::new(WindStore::load(&files));
    let winds = Winds::new(&live, &kept, T0);
    assert_eq!(winds.list_fields().unwrap().len(), 1);
}

#[test]
fn a_newer_run_replaces_the_older() {
    let mut old = Store::default();
    old.add("w1", "GFS", T0 - 6 * H);
    let files = MemFiles::new();
    let mut w = WindStore::load(&files);
    keep_all(&mut w, &old, T0);
    let mut new = Store::default();
    new.add("w2", "GFS", T0);
    keep_all(&mut w, &new, T0);
    assert_eq!(ids(&w), ["w2"]);
    // and the older one, listed again, does not push the newer out
    keep_all(&mut w, &old, T0);
    assert_eq!(ids(&w), ["w2"]);
}

#[test]
fn a_fifth_pushes_out_the_oldest() {
    let mut live = Store::default();
    for i in 0..=MAX_COPIES as i64 {
        live.add(&format!("w{i}"), &format!("model {i}"), T0 - (10 - i) * H);
    }
    let files = MemFiles::new();
    let mut w = WindStore::load(&files);
    keep_all(&mut w, &live, T0);
    assert_eq!(ids(&w), ["w1", "w2", "w3", "w4"]);
}

#[test]
fn over_8_mb_is_not_copied_whole_and_an_ended_one_goes() {
    let mut live = Store::default();
    live.add("big", "GFS", T0 - 6 * H);
    // as the list says it: 2,000 × 2,000 points
    live.fields[0].columns = 2_000;
    live.fields[0].rows = 2_000;
    let steps = live.fields[0].meta.valid_times_ms.len() as u64;
    assert!(2_000 * 2_000 * steps * 8 > MAX_COPY_BYTES);
    let files = MemFiles::new();
    let mut w = WindStore::load(&files);
    keep_all(&mut w, &live, T0);
    assert!(ids(&w).is_empty());

    let mut small = Store::default();
    small.add("w1", "GFS", T0 - 6 * H);
    keep_all(&mut w, &small, T0);
    let last = *small.fields[0].meta.valid_times_ms.last().unwrap();
    w.prune(last);
    assert_eq!(ids(&w), ["w1"], "it has not ended yet");
    w.prune(last + 1);
    assert!(ids(&w).is_empty());
    assert!(ids(&WindStore::load(&files)).is_empty());
}

#[test]
fn a_cut_or_changed_file_is_dropped_and_the_rest_listed() {
    let mut live = Store::default();
    for i in 0..3 {
        live.add(&format!("w{i}"), &format!("model {i}"), T0 - (6 - i) * H);
    }
    let files = MemFiles::new();
    keep_all(&mut WindStore::load(&files), &live, T0);
    let kept: Vec<String> = files
        .names()
        .into_iter()
        .filter(|n| n.starts_with("wind/"))
        .collect();
    assert_eq!(kept.len(), 3);
    let cut_one = files.read(&kept[0]).unwrap();
    files
        .write(&kept[0], &cut_one[..cut_one.len() / 2])
        .unwrap();
    let mut changed = files.read(&kept[1]).unwrap();
    let at = changed.len() - 20;
    changed[at] ^= 1;
    files.write(&kept[1], &changed).unwrap();
    assert_eq!(ids(&WindStore::load(&files)).len(), 1);
}

/// A folder with no room left.
struct Full;
impl Files for Full {
    fn read(&self, _: &str) -> Result<Vec<u8>, String> {
        Err("no file".into())
    }
    fn write(&self, _: &str, _: &[u8]) -> Result<(), String> {
        Err("no room".into())
    }
    fn remove(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn a_full_disk_does_not_stop_the_run() {
    let mut live = Store::default();
    live.add("w1", "GFS", T0 - 6 * H);
    let mut w = WindStore::load(&Full);
    assert!(w.keep_next(&live, T0).is_err());
    assert!(ids(&w).is_empty());
    let w = RefCell::new(w);
    assert_eq!(sampled(&Winds::new(&live, &w, T0)), sampled(&live));
}

fn best(src: &Store, leave: i64) -> Option<String> {
    let c = wind_choices(&src.list_fields().unwrap(), start(), leave);
    pick_wind(&c, None).ok().map(|c| c.field_id.clone())
}

#[test]
fn the_newest_that_covers_the_trip_wins_whatever_is_shown() {
    let mut live = Store::default();
    live.add("old", "GFS", T0 - 6 * H).add("new", "ICON", T0);
    live.fields[0].shown = true;
    assert_eq!(best(&live, T0 + H).as_deref(), Some("new"));
    assert!(
        live.fields
            .iter()
            .all(|f| f.meta.quantity == FieldQuantity::WindMps)
    );
}

#[test]
fn not_yet_valid_at_leaving_is_not_chosen() {
    let mut live = Store::default();
    live.add("now", "GFS", T0 - 6 * H).add("later", "ICON", T0);
    for t in &mut live.fields[1].meta.valid_times_ms {
        *t += 48 * H;
    }
    assert_eq!(best(&live, T0 + H).as_deref(), Some("now"));
}
