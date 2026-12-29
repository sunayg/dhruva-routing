// SPDX-License-Identifier: GPL-3.0-or-later
//! B4: what the plugin keeps in its own folder: the boats (polar files,
//! several, one chosen), the last result, and a mark that a run was going.

mod common;

use common::*;
use routing_plugin::job::BoatSpec;
use routing_plugin::job::run_compute;
use routing_plugin::keep::{
    Boats, Files, Last, MemFiles, clear_running, mark_running, was_running,
};

fn polar(name: &str) -> Vec<u8> {
    read(&format!("testdata/polars/{name}"))
}

#[test]
fn a_picked_polar_is_copied_into_storage_and_chosen() {
    let files = MemFiles::new();
    let mut b = Boats::load(&files);
    assert!(b.is_empty() && b.chosen_file().is_none());
    let i = b
        .add(&files, "cruiser-35ft.pol", &polar("cruiser-35ft.pol"))
        .unwrap();
    assert_eq!(i, 0);
    let f = b.chosen_file().unwrap().to_string();
    assert_eq!(files.read(&f).unwrap(), polar("cruiser-35ft.pol"));
    assert_eq!(b.chosen_name(), Some("cruiser-35ft.pol"));
}

#[test]
fn several_boats_are_kept_with_one_chosen_and_survive_a_restart() {
    let files = MemFiles::new();
    let mut b = Boats::load(&files);
    b.add(&files, "cruiser-35ft.pol", &polar("cruiser-35ft.pol"))
        .unwrap();
    b.add(&files, "racer-light.pol", &polar("racer-light.pol"))
        .unwrap();
    assert_eq!(b.len(), 2);
    assert_eq!(
        b.chosen_name(),
        Some("racer-light.pol"),
        "the newest is chosen"
    );
    b.choose(&files, 0);
    let again = Boats::load(&files);
    assert_eq!(again.names(), ["cruiser-35ft.pol", "racer-light.pol"]);
    assert_eq!(again.chosen_name(), Some("cruiser-35ft.pol"));
    assert_eq!(again.chosen_index(), Some(0));
}

#[test]
fn a_file_that_is_not_a_polar_is_refused_and_not_kept() {
    let files = MemFiles::new();
    let mut b = Boats::load(&files);
    let e = b.add(&files, "notes.txt", b"hello").unwrap_err();
    assert_eq!(e, "Not a polar file");
    assert!(b.is_empty());
    assert!(files.names().is_empty(), "nothing was written");
}

#[test]
fn the_same_name_again_replaces_the_boat_and_odd_names_are_safe() {
    let files = MemFiles::new();
    let mut b = Boats::load(&files);
    b.add(&files, "../x/boat one.pol", &polar("flat-6kn.pol"))
        .unwrap();
    b.add(&files, "../x/boat one.pol", &polar("flat-7kn.pol"))
        .unwrap();
    assert_eq!(b.len(), 1);
    let f = b.chosen_file().unwrap().to_string();
    assert!(!f.contains("..") && !f.contains(' '), "{f}");
    assert_eq!(files.read(&f).unwrap(), polar("flat-7kn.pol"));
}

#[test]
fn a_damaged_boat_list_is_an_empty_one() {
    let files = MemFiles::new();
    files.write("boats.json", b"{nope").unwrap();
    let b = Boats::load(&files);
    assert!(b.is_empty());
}

#[test]
fn a_boat_whose_file_has_gone_is_dropped_from_the_list() {
    let files = MemFiles::new();
    let mut b = Boats::load(&files);
    b.add(&files, "a.pol", &polar("flat-6kn.pol")).unwrap();
    let f = b.chosen_file().unwrap().to_string();
    files.remove(&f).unwrap();
    assert!(Boats::load(&files).is_empty());
}

#[test]
fn the_last_result_is_kept_and_read_back() {
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    let files = MemFiles::new();
    assert!(Last::load(&files).is_none());
    Last {
        saved_ms: T0 + 1000,
        drafted: false,
        summary: s.clone(),
    }
    .save(&files)
    .unwrap();
    let back = Last::load(&files).unwrap();
    assert_eq!(back.saved_ms, T0 + 1000);
    assert_eq!(back.summary, s);
    assert!(!back.drafted);
}

#[test]
fn a_damaged_last_result_is_none_not_a_panic() {
    let files = MemFiles::new();
    files.write("last.json", b"\x00\x01garbage").unwrap();
    assert!(Last::load(&files).is_none());
}

#[test]
fn a_run_mark_tells_that_a_run_was_cut_short() {
    let files = MemFiles::new();
    assert!(!was_running(&files));
    mark_running(&files);
    assert!(was_running(&files));
    clear_running(&files);
    assert!(!was_running(&files));
}

#[test]
fn no_boat_is_chosen_the_first_time() {
    assert_eq!(Boats::load(&MemFiles::new()).chosen(), None);
}

#[test]
fn the_choice_and_motor_speed_survive_a_restart() {
    let files = MemFiles::new();
    for pick in [
        BoatSpec::Typical("cat-40".into()),
        BoatSpec::Motor { cruise_kn: 7.5 },
    ] {
        Boats::load(&files)
            .choose_spec(&files, pick.clone())
            .unwrap();
        assert_eq!(Boats::load(&files).chosen(), Some(pick));
    }
}

#[test]
fn a_typical_boat_picked_over_a_file_is_the_boat() {
    let files = MemFiles::new();
    let mut b = Boats::load(&files);
    b.add(&files, "a.pol", &polar("flat-6kn.pol")).unwrap();
    b.choose_spec(&files, BoatSpec::Typical("sail-30".into()))
        .unwrap();
    assert_eq!(b.chosen_file(), None);
    assert_eq!(b.chosen_index(), None);
    b.choose(&files, 0);
    assert!(matches!(b.chosen(), Some(BoatSpec::File(_))));
}

#[test]
fn a_chosen_file_that_is_gone_means_no_boat_not_another() {
    let files = MemFiles::new();
    let mut b = Boats::load(&files);
    b.add(&files, "a.pol", &polar("flat-6kn.pol")).unwrap();
    b.add(&files, "b.pol", &polar("flat-7kn.pol")).unwrap();
    let f = b.chosen_file().unwrap().to_string();
    files.remove(&f).unwrap();
    let again = Boats::load(&files);
    assert_eq!(again.names(), ["a.pol"]);
    assert_eq!(again.chosen(), None);
    assert_eq!(again.chosen_name(), None);
}

#[test]
fn a_list_from_before_keeps_its_chosen_file() {
    let files = MemFiles::new();
    files.write("polars/a.pol", &polar("flat-6kn.pol")).unwrap();
    files
        .write(
            "boats.json",
            br#"{"boats":[{"name":"a.pol","file":"polars/a.pol"}],"chosen":0}"#,
        )
        .unwrap();
    assert_eq!(
        Boats::load(&files).chosen(),
        Some(BoatSpec::File("polars/a.pol".into()))
    );
}
