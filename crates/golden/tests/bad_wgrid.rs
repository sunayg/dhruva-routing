// SPDX-License-Identifier: GPL-3.0-or-later
//! A bad `.wgrid` is refused by BOTH readers: the Rust one (always) and the
//! C++ reference runner (when `DHRUVA_RUNNER` names the built `runner`; the
//! regenerate-golden workflow sets it). The two readers must agree, or a
//! scenario could run on one side and not the other, or run on different
//! numbers.
//!
//! Refused means: an error and no output file, and for the runner exit
//! status 1 (not a crash, not 0).

use golden::scenario::Scenario;
use isochrone::wgrid::{Grid, Quantity};
use std::path::{Path, PathBuf};
use std::process::Command;

fn good_grid() -> Vec<u8> {
    let (cols, rows) = (4u32, 3u32);
    let times = vec![1_798_761_600_000, 1_798_761_600_000 + 3_600_000];
    let n = (cols * rows * 2) as usize * times.len();
    let values = (0..n).map(|i| i as f32 * 0.1).collect();
    Grid::new(
        Quantity::Wind,
        [49.0, -6.0, 51.0, -4.0],
        cols,
        rows,
        times,
        values,
    )
    .unwrap()
    .to_bytes()
    .unwrap()
}

fn put<T: Copy>(b: &mut [u8], at: usize, bytes: &[u8], _t: T) {
    b[at..at + bytes.len()].copy_from_slice(bytes);
}

/// (name, a bad file made from the good one). Header: magic 0, version 4,
/// quantity 8, components 12, south 16, west 24, north 32, east 40,
/// columns 48, rows 52, steps 56, then the step times and the values.
fn bad_files() -> Vec<(&'static str, Vec<u8>)> {
    let good = good_grid();
    let with = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = good.clone();
        f(&mut b);
        b
    };
    vec![
        ("empty", vec![]),
        ("header-only-half", good[..30].to_vec()),
        ("bad-magic", with(&|b| put(b, 0, b"WGRX", 0))),
        ("version-2", with(&|b| put(b, 4, &2u32.to_le_bytes(), 0))),
        ("quantity-0", with(&|b| put(b, 8, &0u32.to_le_bytes(), 0))),
        ("quantity-9", with(&|b| put(b, 8, &9u32.to_le_bytes(), 0))),
        (
            "components-do-not-fit",
            with(&|b| put(b, 12, &1u32.to_le_bytes(), 0)),
        ),
        (
            "south-above-north",
            with(&|b| put(b, 16, &52.0f64.to_le_bytes(), 0)),
        ),
        (
            "south-nan",
            with(&|b| put(b, 16, &f64::NAN.to_le_bytes(), 0)),
        ),
        (
            "north-over-90",
            with(&|b| put(b, 32, &91.0f64.to_le_bytes(), 0)),
        ),
        (
            "west-over-east",
            with(&|b| put(b, 24, &(-3.0f64).to_le_bytes(), 0)),
        ),
        ("one-column", with(&|b| put(b, 48, &1u32.to_le_bytes(), 0))),
        (
            "too-many-columns",
            with(&|b| put(b, 48, &10_001u32.to_le_bytes(), 0)),
        ),
        ("one-row", with(&|b| put(b, 52, &1u32.to_le_bytes(), 0))),
        (
            "too-many-rows",
            with(&|b| put(b, 52, &10_001u32.to_le_bytes(), 0)),
        ),
        (
            // 5001 x 5000 x 1 step x 2 components = 50_010_000 > 50_000_000,
            // each factor inside its own cap
            "over-the-50m-value-cap",
            with(&|b| {
                put(b, 48, &5_001u32.to_le_bytes(), 0);
                put(b, 52, &5_000u32.to_le_bytes(), 0);
                put(b, 56, &1u32.to_le_bytes(), 0)
            }),
        ),
        (
            "west-under-minus-180",
            with(&|b| put(b, 24, &(-181.0f64).to_le_bytes(), 0)),
        ),
        (
            "east-over-180",
            with(&|b| put(b, 40, &181.0f64.to_le_bytes(), 0)),
        ),
        (
            "south-under-minus-90",
            with(&|b| put(b, 16, &(-91.0f64).to_le_bytes(), 0)),
        ),
        (
            "south-equals-north",
            with(&|b| put(b, 16, &51.0f64.to_le_bytes(), 0)),
        ),
        (
            "west-equals-east",
            with(&|b| put(b, 24, &(-4.0f64).to_le_bytes(), 0)),
        ),
        (
            "times-decreasing",
            with(&|b| {
                let t = 1_798_761_600_000i64 + 7_200_000;
                put(b, 60, &t.to_le_bytes(), 0)
            }),
        ),
        (
            "value-minus-infinite",
            with(&|b| {
                let n = b.len();
                put(b, n - 4, &f32::NEG_INFINITY.to_le_bytes(), 0)
            }),
        ),
        ("no-steps", with(&|b| put(b, 56, &0u32.to_le_bytes(), 0))),
        (
            "too-many-steps",
            with(&|b| put(b, 56, &2_001u32.to_le_bytes(), 0)),
        ),
        ("truncated-values", with(&|b| b.truncate(b.len() - 4))),
        ("trailing-byte", with(&|b| b.push(0))),
        // the step times are the two i64 after the 60-byte header
        (
            "times-equal",
            with(&|b| {
                let t = b[60..68].to_vec();
                put(b, 68, &t, 0)
            }),
        ),
        (
            "value-infinite",
            with(&|b| {
                let n = b.len();
                put(b, n - 4, &f32::INFINITY.to_le_bytes(), 0)
            }),
        ),
    ]
}

fn scratch() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bad-wgrid");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn scenario_json(wind: &str, current: Option<&str>) -> String {
    let polar = golden::repo_root().join("testdata/polars/flat-6kn.pol");
    format!(
        r#"{{"start":{{"lat":50.0,"lon":-5.0}},"end":{{"lat":50.0,"lon":-4.5}},
"departure_ms":1798761600000,"polar":"{}","wind":"{wind}"{},
"settings":{{"delta_time_s":3600}},"max_steps":5}}"#,
        polar.display(),
        current.map_or(String::new(), |c| format!(r#","current":"{c}""#)),
    )
}

fn runner() -> Option<PathBuf> {
    std::env::var_os("DHRUVA_RUNNER").map(PathBuf::from)
}

/// Runs the C++ runner; returns its exit code (`None` if it died by a
/// signal) and whether it wrote the output.
fn run_runner(runner: &Path, scenario: &Path, out: &Path) -> (Option<i32>, bool) {
    let _ = std::fs::remove_file(out);
    let st = Command::new(runner)
        .arg(scenario)
        .arg(out)
        .output()
        .expect("run the runner");
    (st.status.code(), out.exists())
}

#[test]
fn the_rust_reader_refuses_every_bad_file() {
    for (name, bytes) in bad_files() {
        assert!(Grid::parse(&bytes).is_err(), "{name}: Rust accepted it");
    }
    // and the good one is fine, so the refusals are about the damage
    assert!(Grid::parse(&good_grid()).is_ok());
}

#[test]
fn a_scenario_with_a_bad_wind_file_does_not_run_in_rust() {
    let d = scratch();
    for (name, bytes) in bad_files() {
        let wgrid = d.join(format!("{name}.wgrid"));
        std::fs::write(&wgrid, bytes).unwrap();
        let sc = d.join(format!("{name}.json"));
        std::fs::write(&sc, scenario_json(wgrid.to_str().unwrap(), None)).unwrap();
        let s = Scenario::load(&sc).unwrap();
        assert!(s.run().is_err(), "{name}: the Rust run went ahead");
    }
}

#[test]
fn the_cpp_runner_refuses_every_bad_file_too() {
    let Some(runner) = runner() else {
        eprintln!("DHRUVA_RUNNER is not set: the C++ half is skipped");
        return;
    };
    let d = scratch();
    let out = d.join("out.json");
    // control: the good file is accepted, so a refusal below is the file's
    let good = d.join("good.wgrid");
    std::fs::write(&good, good_grid()).unwrap();
    let sc = d.join("good.json");
    std::fs::write(&sc, scenario_json(good.to_str().unwrap(), None)).unwrap();
    let (code, wrote) = run_runner(&runner, &sc, &out);
    assert_eq!(
        (code, wrote),
        (Some(0), true),
        "the runner refused a good file"
    );

    for (name, bytes) in bad_files() {
        let wgrid = d.join(format!("{name}.wgrid"));
        std::fs::write(&wgrid, bytes).unwrap();
        // once as the wind, once as the current beside a good wind
        for as_current in [false, true] {
            let sc = d.join(format!("{name}-{as_current}.json"));
            let text = if as_current {
                scenario_json(good.to_str().unwrap(), Some(wgrid.to_str().unwrap()))
            } else {
                scenario_json(wgrid.to_str().unwrap(), None)
            };
            std::fs::write(&sc, text).unwrap();
            let (code, wrote) = run_runner(&runner, &sc, &out);
            assert_eq!(
                (code, wrote),
                (Some(1), false),
                "{name} (as current: {as_current}): the runner did not refuse it cleanly"
            );
        }
    }
}
