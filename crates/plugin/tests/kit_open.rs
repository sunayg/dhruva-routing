// SPDX-License-Identifier: GPL-3.0-or-later
//! The `open-file` job in the wasm component under the Dhruva test kit, with
//! no weather plugin: a picked GRIB file is kept, published, routed with and
//! there again after a restart. Needs the wasm: `scripts/build-plugin.sh`
//! first.

mod common;

use common::*;
use dhruva_plugin_testkit::protocol::{Cell, PickedPlace, UiKind, UiNode, Value};
use dhruva_plugin_testkit::{FixData, Kit, KitBuilder, LatLon, Permission, UiAction};
use routing_plugin::job::Summary;
use std::path::{Path, PathBuf};

#[path = "common/grib.rs"]
mod grib_build;
use grib_build::{HOUR_MS, Msg, REF_MS, file};

/// Forecast hours far from today, so the file never counts as ended.
const FROM_H: u32 = 20_000;

fn wasm(name: &str) -> Vec<u8> {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    Kit::read_wasm(&target.join(format!("plugins/{name}.wasm")))
        .unwrap_or_else(|e| panic!("{e} (run scripts/build-plugin.sh first)"))
}

fn builder(dir: &Path) -> KitBuilder {
    Kit::builder(wasm("routing-probe"))
        .plugin_id("org.dhruva.routing")
        .permissions(&[
            Permission::FieldsRead,
            Permission::ChartQuery,
            Permission::Position,
            Permission::Files,
        ])
        .data_dir(dir)
        .storage_bytes(256 << 20)
        // as the manifest asks
        .memory_bytes(256 << 20)
        .call_timeout(std::time::Duration::from_secs(600))
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    // Not in /tmp (RAM).
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    let d = home
        .join(".cache/dhruva-scratch/routing-plugin-data")
        .join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("cruiser-35ft.pol"),
        read("testdata/polars/cruiser-35ft.pol"),
    )
    .unwrap();
    Dir(d)
}

/// West wind of 10 m/s over 48-52 N, 8-2 W, for two days.
fn wind_file() -> Vec<u8> {
    let m: Vec<Msg> = (0..=48)
        .step_by(3)
        .flat_map(|h| {
            [(Msg::u as fn(u32, Vec<f32>) -> Msg, 10.0), (Msg::v, 0.0)].map(|(make, x)| {
                make(FROM_H + h, vec![x; 7 * 5]).grid(7, 5, 48.0, -8.0, 52.0, -2.0)
            })
        })
        .collect();
    file(&m)
}

fn text(v: Value) -> String {
    match v {
        Value::Text(t) => t,
        other => panic!("not a text: {other:?}"),
    }
}

fn dataset(kit: &Kit) -> String {
    let all = kit.published_fields();
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].dataset.starts_with("file-"), "{all:?}");
    all[0].dataset.clone()
}

#[test]
fn a_picked_file_is_routed_with_and_is_there_after_a_restart() {
    let d = dir("ko-open");
    let first;
    {
        let mut kit = builder(&d.0)
            .picked_file("west.grb2", wind_file())
            .start()
            .unwrap();
        assert_eq!(text(kit.job(1, "open-file", &[]).unwrap()), "");
        first = dataset(&kit);
        // the plan's wind is the file
        let plan = std::fs::read_to_string(d.0.join("plan.json")).unwrap();
        assert!(plan.contains(&first), "{plan}");
        let id = kit.published_fields()[0].id.clone();
        let departure = REF_MS + i64::from(FROM_H) * HOUR_MS;
        let wind = format!(r#","wind":{{"field":"{id}"}}"#);
        let spec = format!(r#"{{"runs":[{}]}}"#, spec_at(departure, &wind));
        kit.job(2, "compute", &[("spec", Value::Text(spec))])
            .unwrap();
        let s: Summary =
            serde_json::from_str(&text(kit.command("test-summary", &[]).unwrap())).unwrap();
        assert_eq!(s.status, "reached", "{}", s.message);
        assert_eq!(s.wind.dataset, first);
        assert!(kit.problems().is_empty(), "{:?}", kit.problems());
        assert!(kit.faults().is_empty(), "{:?}", kit.faults());
    }
    // the store starts empty: published again at init
    let kit = builder(&d.0).start().unwrap();
    assert_eq!(dataset(&kit), first);
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
}

#[test]
fn a_file_that_is_not_grib_fails_the_job_in_words() {
    let d = dir("ko-junk");
    let mut kit = builder(&d.0)
        .picked_file("notes.grb", b"hello".to_vec())
        .start()
        .unwrap();
    let e = kit.job(1, "open-file", &[]).unwrap_err().to_string();
    assert!(e.contains("notes.grb is damaged"), "{e}");
    assert!(kit.published_fields().is_empty());
    // the window closed with nothing picked
    assert_eq!(text(kit.job(2, "open-file", &[]).unwrap()), "");
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
}

/// 48 MB, 24 million values: the most that opens. Two fields of 48 MB each.
/// `cargo test -p routing-plugin --test kit_open -- --ignored`
#[test]
#[ignore = "slow in a debug build: the most memory a file may need"]
fn the_biggest_file_fits_the_manifests_memory() {
    let n = 1000 * 1000;
    let grid = |m: Msg| {
        let mut m = m.grid(1000, 1000, 40.0, -10.0, 49.99, -0.01);
        m.step = 0.01;
        m
    };
    let mut m = Vec::new();
    for h in 0..6 {
        let v: Vec<f32> = (0..n).map(|i| (i % 500) as f32 / 100.0).collect();
        m.push(grid(Msg::u(FROM_H + h, v.clone())));
        m.push(grid(Msg::v(FROM_H + h, v.clone())));
        m.push(grid(
            Msg::new(10, 1, 2, FROM_H + h, v.clone()).at_level(1, 0),
        ));
        m.push(grid(Msg::new(10, 1, 3, FROM_H + h, v).at_level(1, 0)));
    }
    let bytes = file(&m);
    drop(m);
    assert!(
        (48_000_000..48 << 20).contains(&bytes.len()),
        "{}",
        bytes.len()
    );
    let d = dir("ko-big");
    {
        let mut kit = builder(&d.0)
            .picked_file("big.grb2", bytes)
            .start()
            .unwrap();
        let said = kit.job(1, "open-file", &[]);
        assert!(said.is_ok(), "{said:?} {:?}", kit.faults());
        assert_eq!(kit.published_fields().len(), 2, "{:?}", kit.logs());
        assert!(kit.faults().is_empty(), "{:?}", kit.faults());
    }
    // and again at a start, within its deadlines over a few calls
    let kit = builder(&d.0).start().unwrap();
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
    println!("published at start: {}", kit.published_fields().len());
}

// ---- from the panel, as a person does it

fn panel(kit: &Kit) -> UiNode {
    kit.panel("routing").expect("the panel is set")
}

fn find<'a>(n: &'a UiNode, id: &str) -> Option<&'a UiNode> {
    if n.id.split('#').next() == Some(id) {
        return Some(n);
    }
    n.children.iter().find_map(|c| find(c, id))
}

fn press(kit: &mut Kit, id: &str) {
    kit.ui("routing", id, UiAction::Press).unwrap();
}

fn pick(kit: &mut Kit, id: &str, row: &str) {
    kit.ui("routing", id, UiAction::PickRow(row.into()))
        .unwrap();
}

/// A row's title and detail, as words; times and ages are left out.
fn row(kit: &Kit, list: &str, row: &str) -> Option<String> {
    let t = panel(kit);
    let UiKind::Rows { rows, .. } = &find(&t, list)?.kind else {
        panic!("not rows");
    };
    let r = rows.iter().find(|r| r.id == row)?;
    let words = r.detail.iter().filter_map(|c| match c {
        Cell::Text(t) => Some(t.as_str()),
        _ => None,
    });
    let all: Vec<&str> = std::iter::once(r.title.as_str()).chain(words).collect();
    Some(all.join(" | "))
}

fn departure_ms() -> i64 {
    REF_MS + i64::from(FROM_H) * HOUR_MS
}

/// A boat at 50 N 5 W when the files start, with no weather plugin.
fn sailing(d: &Path) -> KitBuilder {
    builder(d)
        .permissions(&[
            Permission::FieldsRead,
            Permission::ChartQuery,
            Permission::Position,
            Permission::Propose,
            Permission::Files,
        ])
        .fix_data(FixData {
            at: LatLon {
                lat_deg: 50.0,
                lon_deg: -5.0,
            },
            cog_deg: None,
            sog_kn: None,
            accuracy_m: Some(5.0),
            utc_ms: departure_ms(),
            simulated: true,
        })
}

/// Picks the polar, sets where to go and hears that nobody supplies.
fn planned(kit: &mut Kit) {
    pick(kit, "settings", "boat");
    press(kit, "open");
    press(kit, "back");
    let to = PickedPlace {
        at: LatLon {
            lat_deg: 49.99,
            lon_deg: -3.4,
        },
        name: None,
    };
    kit.ui("routing", "to", UiAction::SetPosition(to)).unwrap();
    assert!(!kit.supply_asks().is_empty(), "asked for a forecast");
    kit.supply_offers(false, &[]).unwrap();
}

fn store(kit: &Kit) -> Vec<String> {
    // the kit's list is a log: what was removed is marked
    let mut d: Vec<String> = kit
        .published_fields()
        .iter()
        .filter(|f| !f.removed)
        .map(|f| f.dataset.clone())
        .collect();
    d.sort();
    d
}

fn polar() -> Vec<u8> {
    read("testdata/polars/cruiser-35ft.pol")
}

#[test]
fn open_from_the_plan_find_a_route_restart_and_remove() {
    let d = dir("ko-panel");
    let id;
    {
        let mut kit = sailing(&d.0)
            .picked_file("cruiser-35ft.pol", polar())
            .picked_file("west.grb2", wind_file())
            .start()
            .unwrap();
        planned(&mut kit);
        let t = panel(&kit);
        let UiKind::Button { label, .. } = &find(&t, "openfile").unwrap().kind else {
            panic!("not a button");
        };
        assert_eq!(label, "Open file");
        press(&mut kit, "openfile");
        let job = kit.started_jobs().pop().unwrap();
        assert_eq!(job.name, "open-file");
        assert!(job.result.is_ok(), "{job:?}");
        id = store(&kit).pop().unwrap();
        let wind = row(&kit, "settings", "wind").unwrap();
        assert!(wind.contains("west.grb2"), "{wind}");
        // the block and its buttons are gone
        assert!(find(&panel(&kit), "openfile").is_none());
        press(&mut kit, "find");
        let s: Summary =
            serde_json::from_str(&text(kit.command("test-summary", &[]).unwrap())).unwrap();
        assert_eq!(s.status, "reached", "{}", s.message);
        assert_eq!(s.wind.dataset, id);
        let used = row(&kit, "wind", "used").unwrap();
        assert!(used.starts_with("Wind used"), "{used}");
        let t = panel(&kit);
        let UiKind::Rows { rows, .. } = &find(&t, "wind").unwrap().kind else {
            panic!("not rows");
        };
        let value = &rows.iter().find(|r| r.id == "used").unwrap().value;
        let named = format!("{value:?} {used}");
        assert!(named.contains("west.grb2"), "{named}");
        assert!(kit.problems().is_empty(), "{:?}", kit.problems());
        assert!(kit.faults().is_empty(), "{:?}", kit.faults());
    }
    // there again after a restart, and still the plan's wind
    let mut kit = sailing(&d.0).start().unwrap();
    assert_eq!(store(&kit), std::slice::from_ref(&id));
    press(&mut kit, "edit");
    let wind = row(&kit, "settings", "wind").unwrap();
    assert!(wind.contains("west.grb2"), "{wind}");
    pick(&mut kit, "settings", "wind");
    assert_eq!(
        row(&kit, "files", "files").as_deref(),
        Some("Your files | 1 file opened here")
    );
    pick(&mut kit, "files", "files");
    let listed = row(&kit, &format!("file:{id}"), &id).unwrap();
    assert!(listed.starts_with("west.grb2 | Wind | ends"), "{listed}");
    press(&mut kit, &format!("del:{id}"));
    // gone from the list, the store and the plan
    assert!(store(&kit).is_empty());
    assert!(find(&panel(&kit), "nofiles").is_some());
    press(&mut kit, "back");
    let t = panel(&kit);
    assert!(find(&t, "files").is_none());
    let UiKind::Rows { rows, .. } = &find(&t, "winds").unwrap().kind else {
        panic!("not rows");
    };
    let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Set by hand"]);
    press(&mut kit, "back");
    let t = panel(&kit);
    assert!(find(&t, "fclack").is_some(), "no wind for this trip");
    assert!(row(&kit, "settings", "wind").is_none());
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
    drop(kit);
    let kit = sailing(&d.0).start().unwrap();
    assert!(store(&kit).is_empty());
}

#[test]
fn a_second_file_is_kept_beside_the_first() {
    let d = dir("ko-two");
    let mut other = wind_file();
    // another file: the same wind, said twice
    other.extend(wind_file());
    let mut kit = sailing(&d.0)
        .picked_file("cruiser-35ft.pol", polar())
        .picked_file("one.grb2", wind_file())
        .picked_file("two.grb2", other)
        .start()
        .unwrap();
    planned(&mut kit);
    press(&mut kit, "openfile");
    pick(&mut kit, "settings", "wind");
    press(&mut kit, "openfile");
    assert_eq!(store(&kit).len(), 2);
    // a good file with wind goes to the plan
    pick(&mut kit, "settings", "wind");
    assert_eq!(
        row(&kit, "files", "files").as_deref(),
        Some("Your files | 2 files opened here")
    );
    press(&mut kit, "back");
    let wind = row(&kit, "settings", "wind").unwrap();
    assert!(wind.contains("two.grb2"), "{wind}");
    assert!(kit.problems().is_empty(), "{:?}", kit.problems());
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
}

/// No fix and no From yet: nothing covers a start, and the file just opened
/// is not "gone" for that. (It starts after now, so it is for another time.)
#[test]
fn a_file_opened_before_there_is_a_start_is_the_plans_wind() {
    let d = dir("ko-nostart");
    let mut kit = builder(&d.0)
        .picked_file("west.grb2", wind_file())
        .start()
        .unwrap();
    pick(&mut kit, "settings", "wind");
    press(&mut kit, "openfile");
    // on the plan now; the winds list has it
    pick(&mut kit, "settings", "wind");
    let id = format!("field:{}", kit.published_fields()[0].id);
    let listed = row(&kit, "winds", &id).expect("listed");
    assert!(listed.contains("west.grb2"), "{listed}");
    press(&mut kit, "back");
    let wind = row(&kit, "settings", "wind").unwrap();
    assert_eq!(wind, "Wind | No wind at that time");
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
}

#[test]
fn a_cancelled_open_keeps_nothing() {
    let d = dir("ko-cancel");
    let mut kit = sailing(&d.0)
        .picked_file("west.grb2", wind_file())
        .start()
        .unwrap();
    kit.cancel_job(1);
    let said = kit.job(1, "open-file", &[]).unwrap();
    assert_eq!(text(said), "");
    assert!(store(&kit).is_empty());
    assert!(find(&panel(&kit), "opened0").is_none());
    assert!(find(&panel(&kit), "opening").is_none());
    pick(&mut kit, "settings", "wind");
    assert!(find(&panel(&kit), "files").is_none());
    assert!(kit.faults().is_empty(), "{:?}", kit.faults());
}
