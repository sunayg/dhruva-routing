// SPDX-License-Identifier: GPL-3.0-or-later
//! The world land map: read, ask. A cell is land only if all of it is land,
//! so any doubt is water. Made by `tools/make-landmap`; see `data/README.md`.

use std::sync::OnceLock;

/// Cell size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Res {
    /// 0.02°.
    Fine,
    /// 0.1°.
    Coarse,
}

impl Res {
    pub(crate) fn per_deg(self) -> u32 {
        match self {
            Res::Fine => 50,
            Res::Coarse => 10,
        }
    }
}

const FINE_ROWS: usize = 9_000;
const FINE_COLS: u32 = 18_000;
/// Fine cells along one side of a coarse cell.
const PER_COARSE: usize = 5;

/// The land of each row as `from, to, from, to, …` (`to` not included).
#[derive(Default)]
struct Rows {
    start: Vec<u32>,
    edges: Vec<u16>,
}

impl Rows {
    fn row(&self, row: usize) -> &[u16] {
        match (self.start.get(row), self.start.get(row + 1)) {
            (Some(&a), Some(&b)) => self.edges.get(a as usize..b as usize).unwrap_or(&[]),
            _ => &[],
        }
    }

    fn end_row(&mut self) {
        self.start.push(self.edges.len() as u32);
    }
}

/// The world land map. Rows run north from 90° S, columns east from 180° W.
pub struct Land {
    fine: Rows,
    coarse: Rows,
}

impl Land {
    /// The map shipped in the crate.
    pub fn world() -> &'static Land {
        static WORLD: OnceLock<Land> = OnceLock::new();
        WORLD.get_or_init(|| {
            let fine = read(include_bytes!("../data/land.bin"));
            let coarse = coarsen(&fine);
            Land { fine, coarse }
        })
    }

    /// Is the whole cell land? `false` outside the world.
    pub fn is_land(&self, res: Res, row: u32, col: u32) -> bool {
        let Ok(col) = u16::try_from(col) else {
            return false;
        };
        // inside a run when an odd number of edges lie at or before it
        self.runs(res, row as usize).partition_point(|&e| e <= col) % 2 == 1
    }

    pub(crate) fn runs(&self, res: Res, row: usize) -> &[u16] {
        match res {
            Res::Fine => self.fine.row(row),
            Res::Coarse => self.coarse.row(row),
        }
    }
}

/// Read `land.bin`. A damaged file gives water, never a panic.
fn read(bytes: &[u8]) -> Rows {
    let mut rows = Rows {
        start: vec![0],
        edges: Vec::new(),
    };
    let mut rest = bytes.strip_prefix(b"DHLM\x01").unwrap_or(&[]).iter();
    let mut next = || {
        let mut v = 0u32;
        for shift in [0, 7, 14] {
            let b = *rest.next()?;
            v |= u32::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Some(v);
            }
        }
        None
    };
    for _ in 0..FINE_ROWS {
        let mut end = 0;
        for _ in 0..next().unwrap_or(0) {
            let (Some(gap), Some(len)) = (next(), next()) else {
                break;
            };
            let from = end + gap;
            end = from + len;
            if end > FINE_COLS {
                break;
            }
            rows.edges.extend([from as u16, end as u16]);
        }
        rows.end_row();
    }
    rows
}

/// A coarse cell is land when all of its fine cells are.
fn coarsen(fine: &Rows) -> Rows {
    let mut rows = Rows {
        start: vec![0],
        edges: Vec::new(),
    };
    for r in 0..FINE_ROWS / PER_COARSE {
        let mut all: Vec<u16> = fine.row(r * PER_COARSE).to_vec();
        for k in 1..PER_COARSE {
            all = both(&all, fine.row(r * PER_COARSE + k));
        }
        for run in all.as_chunks::<2>().0 {
            let from = run[0].div_ceil(PER_COARSE as u16);
            let to = run[1] / PER_COARSE as u16;
            if from < to {
                rows.edges.extend([from, to]);
            }
        }
        rows.end_row();
    }
    rows
}

/// The runs in both.
fn both(a: &[u16], b: &[u16]) -> Vec<u16> {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i + 1 < a.len() && j + 1 < b.len() {
        let (from, to) = (a[i].max(b[j]), a[i + 1].min(b[j + 1]));
        if from < to {
            out.extend([from, to]);
        }
        if a[i + 1] < b[j + 1] {
            i += 2;
        } else {
            j += 2;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_in_both() {
        assert_eq!(
            both(&[0, 5, 8, 20], &[3, 10, 12, 30]),
            [3, 5, 8, 10, 12, 20]
        );
    }

    #[test]
    fn a_damaged_file_is_water() {
        for bytes in [&b""[..], b"DHLM\x01\x05\x01", b"DHLM\x01\x01\xff\xff\xff"] {
            let rows = read(bytes);
            assert_eq!(rows.start.len(), FINE_ROWS + 1);
            assert!(rows.edges.is_empty());
        }
    }
}
