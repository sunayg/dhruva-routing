// SPDX-License-Identifier: GPL-3.0-or-later
mod common;
use common::*;
use polar::{Polar, Table, TableKind};
use std::io::Write;

#[test]
fn bad_polar_names_the_line() {
    let t = "My boat\nTWA/TWS;5;10;8\n40;3;4;5\n";
    let e = Table::parse("polar.pol", t).unwrap_err();
    assert_eq!(e.to_string(), "polar.pol line 2: wind speeds must increase");
    assert_eq!(e.file, "polar.pol");
    assert_eq!(e.line, 2);

    // the file name is shown without its folder
    let e = Table::parse("/home/x/polars/boat.pol", "My boat\nnothing here\n").unwrap_err();
    assert_eq!(e.to_string(), "boat.pol line 2: unrecognized format");

    let e = Table::parse("a.pol", "\n").unwrap_err();
    assert_eq!(e.to_string(), "a.pol line 1: failed to read");

    let e = Table::parse("a.pol", "TWA/TWS;5;10\n").unwrap_err();
    assert!(e.to_string().starts_with("a.pol: "), "{e}");
    let e = Table::parse("a.pol", "TWA/TWS\n40\n").unwrap_err();
    assert!(e.to_string().contains("no wind speeds"), "{e}");
    let e = Table::parse("a.pol", "").unwrap_err();
    assert_eq!(e.to_string(), "a.pol: failed to read");

    let big: String = (1..=201).map(|i| format!(";{i}")).collect();
    let e = Table::parse("a.pol", &format!("TWA/TWS{big}\n40\n")).unwrap_err();
    assert_eq!(e.to_string(), "a.pol line 1: too many wind speeds");
}

#[test]
fn header_and_separators() {
    for (hdr, sep) in [
        ("TWA/TWS", ";"),
        ("twa\\tws", ","),
        ("TWA", "\t"),
        ("\u{feff}twa/tws", " "),
    ] {
        let t = format!("{hdr}{sep}5{sep}10\n40{sep}3{sep}4\n90{sep}5{sep}6\r\n");
        let tab = Table::parse("x.pol", &t).unwrap_or_else(|e| panic!("{hdr:?} {sep:?}: {e}"));
        assert_eq!(tab.cols, vec![5.0, 10.0]);
        assert_eq!(tab.rows, vec![40.0, 90.0]);
        assert_eq!(tab.cell(1, 1), 6.0);
    }
}

#[test]
fn gz_and_bz2_read() {
    let want = Table::parse("flat-6kn.pol", &read_text("flat-6kn.pol")).unwrap();
    for name in ["flat-6kn.pol.gz", "flat-6kn.pol.bz2"] {
        let tab = Table::open_bytes(name, &read(name)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(tab.cols, want.cols, "{name}");
        assert_eq!(tab.rows, want.rows, "{name}");
        let p = Polar::open_bytes(name, &read(name)).unwrap();
        assert_eq!(p.speed_kn(100.0, 7.0), Some(6.0));
    }
    // made by the crates themselves too
    let text = read("cruiser-35ft.pol");
    let mut g = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    g.write_all(&text).unwrap();
    let gz = g.finish().unwrap();
    assert!(Table::open_bytes("c.pol.gz", &gz).is_ok());
    let mut b = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
    b.write_all(&text).unwrap();
    let bz = b.finish().unwrap();
    assert!(Table::open_bytes("c.pol.bz2", &bz).is_ok());
    // a damaged archive is an error that names the file
    let e = Table::open_bytes("c.pol.gz", &gz[..gz.len() / 2]).unwrap_err();
    assert!(e.to_string().starts_with("c.pol.gz"), "{e}");
    let e = Table::open_bytes("c.pol.bz2", &bz[..bz.len() / 2]).unwrap_err();
    assert!(e.to_string().starts_with("c.pol.bz2"), "{e}");
}

#[test]
fn compressed_input_is_size_capped() {
    // 16 MiB of zeros squeezed small must not be unpacked without limit
    let mut g = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    g.write_all(&vec![b'a'; 16 << 20]).unwrap();
    let gz = g.finish().unwrap();
    let e = Table::open_bytes("big.pol.gz", &gz).unwrap_err();
    assert!(e.to_string().contains("too big"), "{e}");
}

#[test]
fn wave_table_reads() {
    let t = Table::parse("power-12m.txt", &read_text("power-12m.txt")).unwrap();
    assert_eq!(t.kind, TableKind::Wave);
    assert_eq!(t.cols, vec![0.0, 45.0, 90.0, 135.0, 180.0]);
    assert_eq!(t.rows.len(), 7);
    assert_eq!(t.rows[6], 3.0);
    assert_eq!(t.cell(6, 0), 0.42);
}

#[test]
fn wave_table_errors_name_the_line() {
    let e = Table::parse("w.txt", "Hs\\ANGLE;0;90;45\n0;1;1;1\n").unwrap_err();
    assert_eq!(e.to_string(), "w.txt line 1: angles must increase");
    let e = Table::parse("w.txt", "Hs\\ANGLE;0;90;181\n0;1;1;1\n").unwrap_err();
    assert_eq!(
        e.to_string(),
        "w.txt line 1: angles must be between 0 and 180"
    );
    let e = Table::parse("w.txt", "Hs\\ANGLE;0;90\n1;1;1\n0.5;1;1\n").unwrap_err();
    assert_eq!(e.to_string(), "w.txt line 3: wave heights must increase");
    let e = Table::parse("w.txt", "Hs\\ANGLE;0;90\n1;1\n").unwrap_err();
    assert_eq!(e.to_string(), "w.txt line 2: too few values");
    let e = Table::parse("w.txt", "Hs\\ANGLE;0;90\n1;1;1;1\n").unwrap_err();
    assert_eq!(e.to_string(), "w.txt line 2: too many values");
    let e = Table::parse("w.txt", "Hs\\ANGLE;0;90\n1;1;x\n").unwrap_err();
    assert_eq!(e.to_string(), "w.txt line 2: not a number");
    let e = Table::parse("w.txt", "Hs\\ANGLE;0;90\n1;1;-2\n").unwrap_err();
    assert_eq!(e.to_string(), "w.txt line 2: factors must be 0 or more");
    // a wind table has its own header
    let t = Table::parse("w.txt", "Tws\\ANGLE;0;180\n0;1;1\n30;0.8;0.9\n").unwrap();
    assert_eq!(t.kind, TableKind::Wind);
}

fn lcg(seed: &mut u64) -> u64 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *seed >> 33
}

#[test]
fn every_prefix_of_a_polar_is_err_or_ok_never_panic() {
    for name in [
        "cruiser-35ft.pol",
        "racer-light.pol",
        "flat-6kn.pol",
        "power-12m.txt",
    ] {
        let bytes = read(name);
        for n in 0..=bytes.len() {
            let _ = Table::parse(name, &String::from_utf8_lossy(&bytes[..n]));
            let _ = Table::open_bytes(name, &bytes[..n]);
            let _ = Polar::open_bytes(name, &bytes[..n]);
        }
        // and with one byte flipped or removed at every position
        let mut seed = 7;
        for i in 0..bytes.len() {
            let mut b = bytes.clone();
            b[i] = (lcg(&mut seed) & 0xff) as u8;
            let _ = Polar::open_bytes(name, &b);
            b.remove(i);
            let _ = Polar::open_bytes(name, &b);
        }
    }
    for name in ["flat-6kn.pol.gz", "flat-6kn.pol.bz2"] {
        let bytes = read(name);
        for n in 0..=bytes.len() {
            let _ = Table::open_bytes(name, &bytes[..n]);
        }
    }
    // noise
    let mut seed = 99;
    for _ in 0..300 {
        let n = (lcg(&mut seed) % 400) as usize;
        let b: Vec<u8> = (0..n).map(|_| (lcg(&mut seed) & 0xff) as u8).collect();
        let _ = Polar::open_bytes("noise.pol", &b);
        let mut c = b"TWA/TWS;1;2\n".to_vec();
        c.extend(&b);
        let _ = Polar::open_bytes("noise.pol", &c);
    }
}

#[test]
fn awkward_numbers_never_panic_or_hang() {
    for t in [
        "TWA/TWS;1e308;1e309\n0;1;2\n",
        "TWA/TWS;nan;inf\n0;1;2\n",
        "TWA/TWS;5;10\n0;1e999;-1e999\n90;nan;inf\n",
        "TWA/TWS;5\n180;1\n",
        "TWA/TWS;0;5\n0;0.0;0.0\n180;0.0;0.0\n",
        "TWA/TWS;5;10\n0;;\n90;;\n",
        "TWA/TWS;5;10\n0;1;\n90;;2\n180;3;\n",
    ] {
        if let Ok(p) = Polar::parse("a.pol", t) {
            for twa in [
                -720.0,
                0.0,
                1e300,
                f64::NAN,
                f64::INFINITY,
                90.5,
                180.0,
                359.9,
            ] {
                for tws in [-1.0, 0.0, 5.0, 7.0, 1e300, f64::NAN, f64::INFINITY] {
                    let _ = p.speed_kn(twa, tws);
                    let _ = p.speed(twa, tws, false, true);
                    let _ = p.best_vmg_angles(tws);
                }
            }
        }
    }
}

#[test]
fn blank_line_right_after_header_is_a_zero_row() {
    // classic: strtod("") = 0 with lastentryW = -1, so a real row at 0°
    let t = Table::parse("a.pol", "TWA\\TWS;6;8\n\n45;4;5\n90;5;6\n").unwrap();
    assert_eq!(t.rows, vec![0.0, 45.0, 90.0]);
    assert!(t.cell(0, 0).is_nan() && t.cell(0, 1).is_nan());
    assert_eq!(t.cell(1, 0), 4.0);
    // later blank lines are only skipped
    let t = Table::parse("a.pol", "TWA\\TWS;6;8\n45;4;5\n\n90;5;6\n").unwrap();
    assert_eq!(t.rows, vec![45.0, 90.0]);
}

#[test]
fn over_long_lines_are_refused() {
    let ok = format!("TWA/TWS;6;8\n45;4;5{}\n90;5;6\n", " ".repeat(1023 - 8));
    assert!(Table::parse("a.pol", &ok).is_ok());
    let long = format!("TWA/TWS;6;8\n45;4;5{}\n90;5;6\n", " ".repeat(1100));
    let e = Table::parse("a.pol", &long).unwrap_err();
    assert_eq!(e.to_string(), "a.pol line 2: line too long");
}

#[test]
fn inf_and_nan_tokens_are_errors() {
    for bad in ["inf", "-Infinity", "NaN", "+nan"] {
        let e = Table::parse("a.pol", &format!("TWA/TWS;6;8\n45;{bad};5\n")).unwrap_err();
        assert_eq!(e.to_string(), "a.pol line 2: not a number", "{bad}");
        let e = Table::parse("a.pol", &format!("TWA/TWS;6;{bad}\n45;4;5\n")).unwrap_err();
        assert_eq!(e.to_string(), "a.pol line 1: not a number", "{bad}");
        let e = Table::parse("a.pol", &format!("TWA/TWS;6;8\n{bad};4;5\n")).unwrap_err();
        assert_eq!(e.to_string(), "a.pol line 2: not a number", "{bad}");
    }
}
