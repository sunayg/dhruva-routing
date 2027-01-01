// SPDX-License-Identifier: GPL-3.0-or-later
//! Make `crates/passage/data/land.bin`, the world land map of the routing
//! sketch, from a shapefile of land polygons (see `data/README.md`).
//!
//! `make-landmap <land.shp> <open.txt> <land.bin>`
//!
//! A cell is land only if all of it is land: no ring's edge touches it and
//! its centre is inside a polygon. The boxes of `open.txt` are water.

use std::process::ExitCode;

/// 0.02° cells.
const PER_DEG: f64 = 50.0;
const COLS: usize = 18_000;
const ROWS: usize = 9_000;
/// Degrees: an edge this close to a cell touches it.
const EPS: f64 = 1e-9;

type Ring = Vec<(f64, f64)>; // (lon, lat)

/// A bit for each cell, row 0 at 90° S, column 0 at 180° W.
struct Bits {
    cols: usize,
    rows: usize,
    v: Vec<bool>,
}

impl Bits {
    fn new(cols: usize, rows: usize) -> Bits {
        Bits {
            cols,
            rows,
            v: vec![false; cols * rows],
        }
    }
}

/// The index of cell `x` (in cells from the edge), held to `0..n`.
fn held(x: f64, n: usize) -> usize {
    (x.floor().max(0.0) as usize).min(n - 1)
}

/// Mark every cell the edge `a`–`b` touches. `west`, `south` are the map's
/// corner, `per` its cells per degree.
fn touch(map: &mut Bits, a: (f64, f64), b: (f64, f64), west: f64, south: f64, per: f64) {
    let (lo, hi) = (a.1.min(b.1), a.1.max(b.1));
    let north = south + map.rows as f64 / per;
    let east = west + map.cols as f64 / per;
    if hi + EPS < south || lo - EPS > north {
        return;
    }
    let first = held((lo - EPS - south) * per, map.rows);
    let last = held((hi + EPS - south) * per, map.rows);
    for r in first..=last {
        let (y0, y1) = (south + r as f64 / per, south + (r + 1) as f64 / per);
        // the part of the edge inside this row
        let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
        if a.1 != b.1 {
            let ta = (y0 - EPS - a.1) / (b.1 - a.1);
            let tb = (y1 + EPS - a.1) / (b.1 - a.1);
            t0 = t0.max(ta.min(tb));
            t1 = t1.min(ta.max(tb));
        }
        if t0 > t1 {
            continue;
        }
        let (x0, x1) = (a.0 + (b.0 - a.0) * t0, a.0 + (b.0 - a.0) * t1);
        if x0.max(x1) + EPS < west || x0.min(x1) - EPS > east {
            continue;
        }
        let c0 = held((x0.min(x1) - EPS - west) * per, map.cols);
        let c1 = held((x0.max(x1) + EPS - west) * per, map.cols);
        map.v[r * map.cols + c0..=r * map.cols + c1].fill(true);
    }
}

/// Mark every cell whose centre is inside the polygon (even-odd over its
/// rings, so holes stay out).
fn fill(map: &mut Bits, rings: &[Ring], west: f64, south: f64, per: f64) {
    let mut crossings: Vec<Vec<f64>> = vec![Vec::new(); map.rows];
    for ring in rings {
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let (lo, hi) = (a.1.min(b.1), a.1.max(b.1));
            let mut r = ((lo - south) * per - 0.5).ceil().max(0.0) as usize;
            while r < map.rows {
                let y = south + (r as f64 + 0.5) / per;
                if y >= hi {
                    break;
                }
                if y >= lo {
                    crossings[r].push(a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1));
                }
                r += 1;
            }
        }
    }
    for (r, xs) in crossings.iter_mut().enumerate() {
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            let c0 = ((pair[0] - west) * per - 0.5).ceil().max(0.0) as usize;
            let c1 = ((pair[1] - west) * per - 0.5).floor();
            if c1 >= c0 as f64 && c0 < map.cols {
                let c1 = (c1 as usize).min(map.cols - 1);
                map.v[r * map.cols + c0..=r * map.cols + c1].fill(true);
            }
        }
    }
}

/// The cells that are land all over.
fn rasterise(
    polygons: &[Vec<Ring>],
    (cols, rows): (usize, usize),
    (west, south): (f64, f64),
    per: f64,
) -> Bits {
    let mut inside = Bits::new(cols, rows);
    let mut coast = Bits::new(cols, rows);
    for rings in polygons {
        fill(&mut inside, rings, west, south, per);
        for ring in rings {
            for (i, &a) in ring.iter().enumerate() {
                touch(&mut coast, a, ring[(i + 1) % ring.len()], west, south, per);
            }
        }
    }
    for (l, c) in inside.v.iter_mut().zip(&coast.v) {
        *l &= !c;
    }
    inside
}

/// Make every cell that meets the box water.
fn open_box(map: &mut Bits, [s, w, n, e]: [f64; 4], (west, south): (f64, f64), per: f64) {
    let (r0, r1) = (
        held((s - south) * per, map.rows),
        held((n - south) * per, map.rows),
    );
    let (c0, c1) = (
        held((w - west) * per, map.cols),
        held((e - west) * per, map.cols),
    );
    for r in r0..=r1 {
        map.v[r * map.cols + c0..=r * map.cols + c1].fill(false);
    }
}

/// `south west north east  # name`, one box on a line.
fn boxes(text: &str) -> Result<Vec<[f64; 4]>, String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let v: Vec<f64> = line
            .split_whitespace()
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| format!("bad line: {line}"))?;
        out.push(
            v.try_into()
                .map_err(|_| format!("not four numbers: {line}"))?,
        );
    }
    Ok(out)
}

/// The polygons of an ESRI `.shp` file: each record's rings.
fn polygons(shp: &[u8]) -> Option<Vec<Vec<Ring>>> {
    let int = |at: usize| Some(i32::from_le_bytes(shp.get(at..at + 4)?.try_into().ok()?));
    let num = |at: usize| Some(f64::from_le_bytes(shp.get(at..at + 8)?.try_into().ok()?));
    let mut out = Vec::new();
    let mut at = 100;
    while at < shp.len() {
        let words = i32::from_be_bytes(shp.get(at + 4..at + 8)?.try_into().ok()?);
        let body = at + 8;
        at = body + usize::try_from(words).ok()? * 2;
        match int(body)? {
            0 => continue,
            5 => {}
            _ => return None,
        }
        let parts = usize::try_from(int(body + 36)?).ok()?;
        let points = usize::try_from(int(body + 40)?).ok()?;
        let starts = body + 44;
        let first = starts + 4 * parts;
        let mut rings = Vec::new();
        for p in 0..parts {
            let from = usize::try_from(int(starts + 4 * p)?).ok()?;
            let to = if p + 1 < parts {
                usize::try_from(int(starts + 4 * (p + 1))?).ok()?
            } else {
                points
            };
            let ring: Option<Ring> = (from..to)
                .map(|i| Some((num(first + 16 * i)?, num(first + 16 * i + 8)?)))
                .collect();
            rings.push(ring?);
        }
        out.push(rings);
    }
    Some(out)
}

fn varint(out: &mut Vec<u8>, mut v: usize) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// `DHLM`, 1, then for each row its number of land runs and for each run the
/// gap since the last one and its length, all as little-endian base-128.
fn encode(map: &Bits) -> Vec<u8> {
    let mut out = b"DHLM\x01".to_vec();
    for row in map.v.chunks_exact(map.cols) {
        let mut runs = Vec::new();
        let mut c = 0;
        while c < row.len() {
            if row[c] {
                let from = c;
                while c < row.len() && row[c] {
                    c += 1;
                }
                runs.push((from, c));
            }
            c += 1;
        }
        varint(&mut out, runs.len());
        let mut end = 0;
        for (from, to) in runs {
            varint(&mut out, from - end);
            varint(&mut out, to - from);
            end = to;
        }
    }
    out
}

fn run(shp: &str, open: &str, out: &str) -> Result<(), String> {
    let read = |p: &str| std::fs::read(p).map_err(|e| format!("{p}: {e}"));
    let polygons =
        polygons(&read(shp)?).ok_or_else(|| format!("{shp}: not a polygon shapefile"))?;
    let open = boxes(&String::from_utf8_lossy(&read(open)?))?;
    let corner = (-180.0, -90.0);
    let mut map = rasterise(&polygons, (COLS, ROWS), corner, PER_DEG);
    for b in open {
        open_box(&mut map, b, corner, PER_DEG);
    }
    let bytes = encode(&map);
    std::fs::write(out, &bytes).map_err(|e| format!("{out}: {e}"))?;
    println!(
        "{} polygons, {} land cells, {} bytes",
        polygons.len(),
        map.v.iter().filter(|&&l| l).count(),
        bytes.len()
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [shp, open, out] = args.as_slice() else {
        eprintln!("usage: make-landmap <land.shp> <open.txt> <land.bin>");
        return ExitCode::FAILURE;
    };
    match run(shp, open, out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(w: f64, s: f64, e: f64, n: f64) -> Ring {
        vec![(w, s), (w, n), (e, n), (e, s), (w, s)]
    }

    fn land(map: &Bits) -> Vec<(usize, usize)> {
        (0..map.v.len())
            .filter(|&i| map.v[i])
            .map(|i| (i / map.cols, i % map.cols))
            .collect()
    }

    #[test]
    fn a_cell_the_coast_touches_is_water() {
        let map = rasterise(&[vec![square(0.5, 0.5, 4.5, 4.5)]], (6, 6), (0.0, 0.0), 1.0);
        let want: Vec<(usize, usize)> = (1..4).flat_map(|r| (1..4).map(move |c| (r, c))).collect();
        assert_eq!(land(&map), want);
    }

    #[test]
    fn a_slanting_coast_and_a_hole() {
        let triangle = vec![(-9.0, -9.0), (13.0, 13.0), (13.0, -9.0), (-9.0, -9.0)];
        let map = rasterise(&[vec![triangle]], (4, 4), (0.0, 0.0), 1.0);
        // corners count as touching, so the cells beside the slope are water
        assert_eq!(land(&map), vec![(0, 2), (0, 3), (1, 3)]);
        let holed = vec![square(-1.0, -1.0, 8.0, 8.0), square(2.5, 2.5, 3.5, 3.5)];
        let map = rasterise(&[holed], (6, 6), (0.0, 0.0), 1.0);
        assert!(!map.v[2 * 6 + 2] && !map.v[3 * 6 + 3]);
        assert!(map.v[0] && map.v[5 * 6 + 5]);
    }

    #[test]
    fn open_boxes_are_water() {
        let mut map = rasterise(
            &[vec![square(-1.0, -1.0, 8.0, 8.0)]],
            (6, 6),
            (0.0, 0.0),
            1.0,
        );
        let b = boxes("# a strait\n2.1 0 2.2 9 # across\n").unwrap();
        open_box(&mut map, b[0], (0.0, 0.0), 1.0);
        assert!((0..6).all(|c| !map.v[2 * 6 + c]) && map.v[6] && map.v[3 * 6]);
        assert!(boxes("1 2 3").is_err());
    }

    #[test]
    fn runs_are_written_as_gaps_and_lengths() {
        let mut map = Bits::new(200, 2);
        map.v[3..5].fill(true);
        map.v[199] = true;
        assert_eq!(encode(&map), b"DHLM\x01\x02\x03\x02\xc2\x01\x01\x00");
    }
}
