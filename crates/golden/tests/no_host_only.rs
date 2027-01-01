// SPDX-License-Identifier: GPL-3.0-or-later
//! Task A12 (design §7.4): the engine crates must give the same bits on the
//! host and in wasm, and must not read a clock or start a thread (the host
//! sets the clock and the cancel flag). This scans `crates/{polar,isochrone,
//! trip,passage}/src` for what breaks that:
//!
//! - `std::time`, `std::thread`, `Instant`, `SystemTime`;
//! - `mul_add` (fused multiply-add differs between targets);
//! - std float trig, exp, log and pow calls (`.sin()`, `.atan2(`, `.powf(`
//!   …): they go to the platform's libm and can differ in the last bit. Use
//!   the `libm` crate. `sqrt` is correctly rounded everywhere and allowed.
//!
//! Test modules (`#[cfg(test)]` followed by `mod`) and `//` comments are
//! not scanned. A legitimate use carries `scan-allow: reason` on its line.
//! CI runs this test as its own step.

use golden::repo_root;
use std::path::Path;

const WORDS: &[&str] = &[
    "std::time",
    "std::thread",
    "Instant",
    "SystemTime",
    "mul_add",
];
/// Method names that are a call when written `.name(`.
const METHODS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "asinh", "acosh",
    "atanh", "exp", "exp2", "exp_m1", "ln", "ln_1p", "log", "log2", "log10", "powf", "powi",
    "hypot", "cbrt", "sin_cos",
];

/// The problems in one source file's text, as `line: text`.
fn scan(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    for (i, raw) in lines.iter().enumerate() {
        if raw.trim() == "#[cfg(test)]" && lines.get(i + 1).is_some_and(|l| l.starts_with("mod ")) {
            break;
        }
        if raw.contains("scan-allow:") {
            continue;
        }
        let code = raw.split("//").next().unwrap_or("");
        let mut bad = WORDS.iter().any(|w| code.contains(w));
        for m in METHODS {
            if code.contains(&format!(".{m}(")) || code.contains(&format!("f64::{m}(")) {
                bad = true;
            }
        }
        if bad {
            found.push(format!("{}: {}", i + 1, raw.trim()));
        }
    }
    found
}

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn engine_sources_have_nothing_host_only() {
    let mut files = Vec::new();
    for c in ["polar", "isochrone", "trip", "passage"] {
        walk(&repo_root().join("crates").join(c).join("src"), &mut files);
    }
    assert!(files.len() > 10, "the scan found too few files");
    let mut problems = Vec::new();
    for f in files {
        for p in scan(&std::fs::read_to_string(&f).unwrap()) {
            problems.push(format!("{}:{p}", f.display()));
        }
    }
    assert!(
        problems.is_empty(),
        "host-only calls:\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_scan_sees_what_it_should() {
    for bad in [
        "let t = std::time::Instant::now();",
        "let x = a.sin();",
        "let x = a.atan2(b);",
        "let x = a.mul_add(b, c);",
        "let x = f64::powf(a, b);",
        "std::thread::spawn(f);",
    ] {
        assert_eq!(scan(bad).len(), 1, "{bad}");
    }
    for ok in [
        "let x = libm::sin(a);",
        "let x = a.sqrt();",
        "// a.sin() in a comment",
        "let x = a.sin(); // scan-allow: test only",
        "let x = asin_table.len();",
    ] {
        assert!(scan(ok).is_empty(), "{ok}");
    }
    assert!(scan("fn a() {}\n#[cfg(test)]\nmod tests {\n let x = a.sin();\n}").is_empty());
}
