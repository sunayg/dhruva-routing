// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(dead_code)]
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/polars")
}

pub fn read(name: &str) -> Vec<u8> {
    std::fs::read(data_dir().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

pub fn read_text(name: &str) -> String {
    String::from_utf8(read(name)).unwrap()
}
