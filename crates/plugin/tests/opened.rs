// SPDX-License-Identifier: GPL-3.0-or-later
//! The GRIB files a sailor opened, kept in the plugin's folder
//! (GRIB files design §2, §5).

#[path = "common/grib.rs"]
mod grib_build;

use grib::grids::Quantity;
use grib_build::{HOUR_MS, Msg, REF_MS, file};
use routing_plugin::keep::{Files, MemFiles};
use routing_plugin::opened::{MAX_FILE_BYTES, OpenedFiles, Refused};
use std::cell::Cell;
use std::io::Write;

const NOW: i64 = REF_MS;

/// A 3 x 2 grid of small values.
fn values(k: f32) -> Vec<f32> {
    (0..6).map(|i| k + i as f32).collect()
}

fn wind(hour: u32) -> [Msg; 2] {
    [Msg::u(hour, values(1.0)), Msg::v(hour, values(2.0))]
}

fn wave(number: u8, hour: u32) -> Msg {
    Msg::new(10, 0, number, hour, values(1.0)).at_level(1, 0)
}

fn height(hour: u32) -> Msg {
    wave(3, hour)
}

fn direction(hour: u32) -> Msg {
    wave(10, hour)
}

fn current(hour: u32) -> [Msg; 2] {
    [
        Msg::new(10, 1, 2, hour, values(0.5)).at_level(1, 0),
        Msg::new(10, 1, 3, hour, values(0.6)).at_level(1, 0),
    ]
}

fn pressure(hour: u32) -> Msg {
    Msg::new(0, 3, 1, hour, values(1000.0)).at_level(101, 0)
}

fn wind_file(hours: &[u32]) -> Vec<u8> {
    file(&hours.iter().flat_map(|&h| wind(h)).collect::<Vec<_>>())
}

fn everything() -> Vec<u8> {
    let mut m = wind(0).to_vec();
    m.extend(wind(3));
    m.extend([height(0), direction(0), pressure(0)]);
    m.extend(current(0));
    file(&m)
}

fn quantities(o: &OpenedFiles, id: &str) -> Vec<(Quantity, u8)> {
    let mut q: Vec<_> = o
        .get(id)
        .unwrap()
        .parts
        .iter()
        .map(|p| (p.quantity, p.part))
        .collect();
    q.sort();
    q
}

/// What a person would see after a restart.
fn reload(files: &dyn Files) -> Vec<(String, String, usize)> {
    let o = OpenedFiles::load(files);
    o.list()
        .iter()
        .map(|f| {
            for i in 0..f.parts.len() {
                assert!(o.read(&f.id, i).is_some(), "{} part {i}", f.name);
            }
            (f.id.clone(), f.name.clone(), f.parts.len())
        })
        .collect()
}

#[test]
fn keeps_wind_waves_and_currents_and_nothing_else() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let (id, unread) = o.open("all.grb2", everything(), NOW).unwrap();
    assert_eq!(unread, None);
    assert_eq!(
        quantities(&o, &id),
        [
            (Quantity::Wind, 0),
            (Quantity::WaveHeight, 0),
            (Quantity::WaveDir, 0),
            (Quantity::Current, 0)
        ]
    );
    let f = o.get(&id).unwrap();
    assert!(f.has_wind() && f.has_waves() && f.has_currents());
    assert_eq!(f.name, "all.grb2");
    // what the reader makes of centre 7, process 0
    assert_eq!(f.source, "NCEP");
    assert_eq!(f.run_ms, REF_MS);
    assert_eq!(f.opened_ms, NOW);
    assert_eq!(f.ends_ms(), REF_MS + 3 * HOUR_MS);
    let w = f
        .parts
        .iter()
        .position(|p| p.quantity == Quantity::Wind)
        .unwrap();
    let p = &f.parts[w];
    assert_eq!((p.steps, p.columns, p.rows), (2, 3, 2));
    assert_eq!((p.first_ms, p.ends_ms), (REF_MS, REF_MS + 3 * HOUR_MS));
    assert_eq!(p.area, [49.0, -10.0, 50.0, -8.0]);
    let read = o.read(&id, w).unwrap();
    assert_eq!(read.height_m, Some(10.0));
    assert_eq!(read.values.len(), 2 * 2 * 6);
    // north row first
    assert_eq!(read.values[0], 4.0);
    assert!(o.read(&id, f.parts.len()).is_none());
    assert!(o.read("file-0", 0).is_none());
    assert_eq!(reload(&files), [(id, "all.grb2".to_string(), 4)]);
}

#[test]
fn a_file_naming_no_model_goes_by_its_name_cut_at_100() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let bytes = file(&wind(0).map(|m| m.centre(250)));
    let name = "é".repeat(150);
    let (id, _) = o.open(&name, bytes, NOW).unwrap();
    assert_eq!(o.get(&id).unwrap().source, "é".repeat(100));
    assert_eq!(reload(&files).len(), 1);
}

#[test]
fn a_real_noaa_file_keeps_its_wind_only() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let bytes = include_bytes!("testdata/nomads_gfs_f024_10x10.grb2").to_vec();
    let (id, unread) = o.open("gfs.grb2", bytes, NOW).unwrap();
    assert_eq!(unread, None);
    assert_eq!(quantities(&o, &id), [(Quantity::Wind, 0)]);
    assert_eq!(o.get(&id).unwrap().source, "NCEP GFS");
}

#[test]
fn packed_files_are_unpacked() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let (id, _) = o.open("w.grb2.gz", gzip(&wind_file(&[0])), NOW).unwrap();
    assert_eq!(quantities(&o, &id), [(Quantity::Wind, 0)]);
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

#[test]
fn both_parts_at_180_are_kept() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let bytes = file(&wind(0).map(|m| m.grid(3, 2, 49.0, 179.0, 50.0, 181.0)));
    let (id, _) = o.open("pacific.grb2", bytes, NOW).unwrap();
    assert_eq!(
        quantities(&o, &id),
        [(Quantity::Wind, 0), (Quantity::Wind, 1)]
    );
    let f = o.get(&id).unwrap();
    assert_eq!(f.parts[0].area, [49.0, 179.0, 50.0, 180.0]);
    assert_eq!(f.parts[1].area, [49.0, -180.0, 50.0, -179.0]);
    assert_eq!(reload(&files)[0].2, 2);
}

#[test]
fn waves_only_and_currents_only() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let (id, _) = o
        .open("waves.grb2", file(&[height(0), direction(0)]), NOW)
        .unwrap();
    let f = o.get(&id).unwrap();
    assert!(f.has_waves() && !f.has_wind() && !f.has_currents());
    let (id, _) = o.open("c.grb2", file(&current(0)), NOW).unwrap();
    let f = o.get(&id).unwrap();
    assert!(f.has_currents() && !f.has_wind() && !f.has_waves());
}

#[track_caller]
fn refused(bytes: Vec<u8>, now: i64) -> Refused {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let r = o.open("x.grb2", bytes, now).unwrap_err();
    assert!(o.list().is_empty());
    assert!(files.names().is_empty(), "{:?}", files.names());
    r
}

#[test]
fn too_big() {
    assert_eq!(refused(vec![0; MAX_FILE_BYTES + 1], NOW), Refused::TooBig);
    // the size is looked at first, not what is in it
    assert_eq!(refused(vec![0; MAX_FILE_BYTES], NOW), Refused::Damaged);
    // small packed, too long unpacked
    assert_eq!(refused(gzip(&vec![0; 65 << 20]), NOW), Refused::TooBig);
    // more time steps than a field may have
    let m: Vec<Msg> = (0..242).flat_map(wind).collect();
    assert_eq!(refused(file(&m), NOW), Refused::TooBig);
    // more values than the reader keeps at once, though each field alone
    // would fit: never opened with the last steps missing
    let mut m: Vec<Msg> = (0..2).flat_map(wind).collect();
    m.extend((0..2).flat_map(current));
    m.extend((0..5).map(height));
    let m: Vec<Msg> = m
        .into_iter()
        .map(|m| m.grid(2000, 1000, 40.0, -10.0, 49.99, 9.99).constant(1.0))
        .collect();
    assert_eq!(refused(file(&m), NOW), Refused::TooBig);
}

#[test]
fn damaged() {
    assert_eq!(refused(Vec::new(), NOW), Refused::Damaged);
    assert_eq!(refused(b"not a GRIB file".to_vec(), NOW), Refused::Damaged);
    assert_eq!(refused(b"GRIB".to_vec(), NOW), Refused::Damaged);
    let mut cut = wind_file(&[0]);
    cut.truncate(60);
    assert_eq!(refused(cut, NOW), Refused::Damaged);
    let mut packed = gzip(&wind_file(&[0]));
    packed.truncate(packed.len() / 2);
    assert_eq!(refused(packed, NOW), Refused::Damaged);
    // every wind message in a packing nobody reads
    let mut m = wind(0);
    m[0].packing = 41;
    m[1].packing = 41;
    assert_eq!(refused(file(&m), NOW), Refused::Damaged);
}

#[test]
fn nothing_useful() {
    assert_eq!(refused(file(&[pressure(0)]), NOW), Refused::NothingUseful);
    // wind at another height is not wind here
    let m = wind(0).map(|m| m.at_level(103, 80));
    assert_eq!(refused(file(&m), NOW), Refused::NothingUseful);
    let m = wind(0).map(|m| m.at_level(100, 85_000));
    assert_eq!(refused(file(&m), NOW), Refused::NothingUseful);
    // a direction with no height says nothing of the waves
    assert_eq!(refused(file(&[direction(0)]), NOW), Refused::NothingUseful);
}

#[test]
fn ended() {
    let end = REF_MS + 3 * HOUR_MS;
    assert_eq!(refused(wind_file(&[0, 3]), end + 1), Refused::Ended(end));
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    // at its last time it has not ended; one part still on keeps the file
    assert!(o.open("a.grb2", wind_file(&[0, 3]), end).is_ok());
    let mut m = wind(0).to_vec();
    m.extend([height(0), height(6)]);
    let (id, _) = o.open("b.grb2", file(&m), end).unwrap();
    assert_eq!(o.get(&id).unwrap().parts.len(), 2);
}

#[test]
fn some_messages_unread() {
    let mut m = wind(0).to_vec();
    let mut bad = wind(3);
    bad[0].packing = 41;
    bad[1].packing = 41;
    m.extend(bad);
    let mut bytes = file(&m);
    // and one cut short at the end
    bytes.extend_from_slice(&wind_file(&[6])[..40]);
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let (id, unread) = o.open("part.grb2", bytes.clone(), NOW).unwrap();
    assert_eq!(unread, Some((3, 5)));
    assert_eq!(o.get(&id).unwrap().parts[0].steps, 1);
    // said again when the same file is picked again, after a restart too
    let mut o = OpenedFiles::load(&files);
    assert_eq!(o.open("part.grb2", bytes, NOW).unwrap(), (id, Some((3, 5))));
}

#[test]
fn the_same_file_twice_is_kept_once() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let (id, _) = o.open("a.grb2", wind_file(&[1]), NOW).unwrap();
    let (other, _) = o.open("b.grb2", wind_file(&[3]), NOW + 1).unwrap();
    let names = files.names();
    let (again, _) = o.open("a-copy.grb2", wind_file(&[1]), NOW + 2).unwrap();
    assert_eq!(again, id);
    let held: Vec<_> = o
        .list()
        .iter()
        .map(|f| (&f.id, &f.name, f.opened_ms))
        .collect();
    assert_eq!(
        held,
        [
            (&id, &"a-copy.grb2".to_string(), NOW + 2),
            (&other, &"b.grb2".to_string(), NOW + 1)
        ]
    );
    // no new copy of a field
    let fields = |n: Vec<String>| n.into_iter().filter(|n| n.starts_with("opened/")).count();
    assert_eq!(fields(files.names()), fields(names));
    assert_eq!(reload(&files)[0].1, "a-copy.grb2");
    // but it has ended by now
    assert_eq!(
        o.open("a.grb2", wind_file(&[1]), NOW + 2 * HOUR_MS),
        Err(Refused::Ended(NOW + HOUR_MS))
    );
}

#[test]
fn newest_opened_first_and_removed() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    let (a, _) = o.open("a.grb2", wind_file(&[0]), NOW).unwrap();
    let (b, _) = o.open("b.grb2", wind_file(&[3]), NOW + 1).unwrap();
    assert_eq!(o.list()[0].id, b);
    assert!(o.remove(&a));
    assert!(!o.remove(&a));
    assert_eq!(reload(&files), [(b.clone(), "b.grb2".to_string(), 1)]);
    assert!(o.remove(&b));
    assert!(reload(&files).is_empty());
    assert!(
        !files.names().iter().any(|n| n.starts_with("opened/")),
        "{:?}",
        files.names()
    );
}

#[test]
fn prune_lets_go_of_what_has_wholly_ended() {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    o.open("a.grb2", wind_file(&[0]), NOW).unwrap();
    let mut m = wind(0).to_vec();
    m.extend([height(0), height(6)]);
    let (b, _) = o.open("b.grb2", file(&m), NOW).unwrap();
    o.prune(NOW);
    assert_eq!(o.list().len(), 2);
    o.prune(NOW + 6 * HOUR_MS);
    assert_eq!(o.list().len(), 1);
    assert_eq!(reload(&files), [(b, "b.grb2".to_string(), 2)]);
    o.prune(NOW + 6 * HOUR_MS + 1);
    assert!(o.list().is_empty());
    assert!(!files.names().iter().any(|n| n.starts_with("opened/")));
}

// ---- damage on disk

/// Two files kept; `b` is the newest.
fn two_kept() -> MemFiles {
    let files = MemFiles::new();
    let mut o = OpenedFiles::load(&files);
    o.open("a.grb2", everything(), NOW).unwrap();
    o.open("b.grb2", wind_file(&[3]), NOW + 1).unwrap();
    files
}

fn spoil(data: &[u8], how: usize) -> Vec<u8> {
    let mut d = data.to_vec();
    match how {
        0 => d.truncate(d.len() / 2),
        1 => {
            let m = d.len() / 2;
            d[m] ^= 1;
        }
        2 => d.clear(),
        3 => d.push(0),
        _ => d = vec![0xff; 64],
    }
    d
}

#[test]
fn a_damaged_field_file_drops_its_file_whole() {
    let all = two_kept().names();
    let fields: Vec<_> = all.iter().filter(|n| n.starts_with("opened/")).collect();
    assert_eq!(fields.len(), 5);
    for name in fields {
        for how in 0..6 {
            let files = two_kept();
            if how == 5 {
                files.remove(name).unwrap();
            } else {
                let d = spoil(&files.read(name).unwrap(), how);
                files.write(name, &d).unwrap();
            }
            // read one at a time, it is refused at once
            let left = reload(&files);
            assert_eq!(left.len(), 1, "{name} {how}");
            let n = if left[0].1 == "a.grb2" { 4 } else { 1 };
            let kept: Vec<_> = files
                .names()
                .into_iter()
                .filter(|n| n.starts_with("opened/"))
                .collect();
            assert_eq!(kept.len(), n, "{name} {how}: {kept:?}");
            assert_eq!(reload(&files), left);
        }
    }
}

#[test]
fn a_field_damaged_after_the_load_is_not_read() {
    let files = two_kept();
    let o = OpenedFiles::load(&files);
    let id = o.list()[0].id.clone();
    for name in files.names().iter().filter(|n| n.starts_with("opened/")) {
        let d = spoil(&files.read(name).unwrap(), 1);
        files.write(name, &d).unwrap();
    }
    assert!(o.read(&id, 0).is_none());
}

#[test]
fn a_damaged_copy_is_made_again_when_picked_again() {
    let files = two_kept();
    let mut o = OpenedFiles::load(&files);
    let id = o.list()[0].id.clone();
    for name in files.names().iter().filter(|n| n.starts_with("opened/")) {
        files.write(name, b"x").unwrap();
    }
    let (again, _) = o.open("b.grb2", wind_file(&[3]), NOW + 2).unwrap();
    assert_eq!(again, id);
    assert!(o.read(&id, 0).is_some());
}

#[test]
fn a_damaged_index_falls_back_to_the_one_before() {
    for name in ["opened.json", "opened.2.json"] {
        for how in 0..5 {
            let files = two_kept();
            let d = spoil(&files.read(name).unwrap(), how);
            files.write(name, &d).unwrap();
            let left = reload(&files);
            assert!((1..=2).contains(&left.len()), "{name} {how}: {left:?}");
            assert!(left.iter().any(|f| f.1 == "a.grb2"), "{name} {how}");
        }
    }
    let files = two_kept();
    files.write("opened.json", b"x").unwrap();
    files.write("opened.2.json", &vec![b' '; 5 << 20]).unwrap();
    assert!(reload(&files).is_empty());
}

// ---- writes that fail

/// Fails the nth write (from 0), leaving half of it behind.
struct Failing<'a> {
    inner: &'a MemFiles,
    at: Cell<usize>,
    why: &'static str,
    /// Every write from then on fails too.
    stays: bool,
    failed: Cell<bool>,
}

impl<'a> Failing<'a> {
    fn new(inner: &'a MemFiles, at: usize) -> Failing<'a> {
        Failing {
            inner,
            at: Cell::new(at),
            why: "disk error",
            stays: false,
            failed: Cell::new(false),
        }
    }
}

impl Files for Failing<'_> {
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.inner.read(name)
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<(), String> {
        let n = self.at.get();
        if n == 0 {
            if !self.stays {
                self.at.set(usize::MAX);
            }
            self.failed.set(true);
            let _ = self.inner.write(name, &data[..data.len() / 2]);
            return Err(self.why.to_string());
        }
        self.at.set(n - 1);
        self.inner.write(name, data)
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.inner.remove(name)
    }
}

fn field_files(files: &MemFiles) -> Vec<String> {
    let mut n = files.names();
    n.retain(|n| n.starts_with("opened/"));
    n
}

#[test]
fn a_failed_write_leaves_what_was_there() {
    let mut points = 0;
    loop {
        let mem = two_kept();
        let before = (reload(&mem), field_files(&mem));
        let failing = Failing::new(&mem, points);
        let mut o = OpenedFiles::load(&failing);
        let r = o.open("c.grb2", everything_later(), NOW + 2);
        if !failing.failed.get() {
            assert!(r.is_ok());
            break;
        }
        assert_eq!(r, Err(Refused::NotSaved), "write {points}");
        assert_eq!(o.list().len(), 2);
        assert_eq!((reload(&mem), field_files(&mem)), before, "write {points}");
        // and it can be opened after all
        assert!(o.open("c.grb2", everything_later(), NOW + 3).is_ok());
        assert_eq!(reload(&mem).len(), 3);
        points += 1;
    }
    // four fields and the index
    assert_eq!(points, 5);
}

fn everything_later() -> Vec<u8> {
    let mut m = wind(9).to_vec();
    m.extend([height(9), direction(9)]);
    m.extend(current(9));
    file(&m)
}

#[test]
fn a_failed_refresh_leaves_what_was_there() {
    let mem = two_kept();
    let before = reload(&mem);
    let failing = Failing::new(&mem, 0);
    let mut o = OpenedFiles::load(&failing);
    assert_eq!(
        o.open("new-name.grb2", everything(), NOW + 2),
        Err(Refused::NotSaved)
    );
    assert_eq!(o.list()[0].name, "b.grb2");
    assert_eq!(reload(&mem), before);
}

#[test]
fn no_room() {
    for at in 0..5 {
        let mem = two_kept();
        let before = reload(&mem);
        let mut failing = Failing::new(&mem, at);
        failing.why = "no room";
        failing.stays = true;
        let mut o = OpenedFiles::load(&failing);
        assert_eq!(
            o.open("c.grb2", everything_later(), NOW + 2),
            Err(Refused::NoRoom)
        );
        assert_eq!(reload(&mem), before);
    }
}

#[test]
fn a_file_is_removed_even_when_the_folder_is_full() {
    let mem = two_kept();
    let mut failing = Failing::new(&mem, 0);
    failing.why = "no room";
    failing.stays = true;
    let mut o = OpenedFiles::load(&failing);
    let id = o.list()[0].id.clone();
    assert!(o.remove(&id));
    assert_eq!(o.list().len(), 1);
    assert_eq!(field_files(&mem).len(), 4);
    assert_eq!(reload(&mem).len(), 1);
}

#[test]
fn fields_left_by_a_stop_half_way_are_removed() {
    let mem = two_kept();
    let before = field_files(&mem);
    // the fields are written, the index never is
    struct Stops<'a>(&'a MemFiles);
    impl Files for Stops<'_> {
        fn read(&self, name: &str) -> Result<Vec<u8>, String> {
            self.0.read(name)
        }
        fn write(&self, name: &str, data: &[u8]) -> Result<(), String> {
            if name.starts_with("opened/") {
                self.0.write(name, data)
            } else {
                Err("stopped".into())
            }
        }
        fn remove(&self, _: &str) -> Result<(), String> {
            Err("stopped".into())
        }
    }
    let stops = Stops(&mem);
    let _ = OpenedFiles::load(&stops).open("c.grb2", everything_later(), NOW + 2);
    assert!(field_files(&mem).len() > before.len());
    assert_eq!(reload(&mem).len(), 2);
    assert_eq!(field_files(&mem), before);
}
