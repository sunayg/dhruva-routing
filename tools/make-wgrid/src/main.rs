// SPDX-License-Identifier: GPL-3.0-or-later
//! Writes the synthetic weather of the golden scenarios as `.wgrid` files.
//!
//! ```text
//! make-wgrid testdata/wgrid
//! ```
//!
//! The grids are a pure function of this file (maths from `libm`, `f32`
//! values), so running it again gives the same bytes. Both the C++ reference
//! runner and the Rust engine read these files (`docs/wgrid.md`).

use isochrone::wgrid::{Grid, Quantity};
use std::path::Path;

/// 2027-01-01T00:00:00Z, the departure of every golden scenario.
pub const T0_MS: i64 = 1_798_761_600_000;
const HOUR_MS: i64 = 3_600_000;

const SOUTH: f64 = 48.0;
const NORTH: f64 = 52.0;
const WEST: f64 = -8.0;
const EAST: f64 = -2.0;
const COLS: u32 = 25;
const ROWS: u32 = 17;

/// The values of a field at a place and hour: one number per component.
type Field = Box<dyn Fn(usize, f64, f64, f64) -> f64>;

/// u and v (m/s) of wind blowing from `from_deg` at `speed` m/s.
fn uv_from(speed: f64, from_deg: f64) -> (f64, f64) {
    let a = from_deg.to_radians();
    (-speed * libm::sin(a), -speed * libm::cos(a))
}

fn grid(quantity: Quantity, hours: &[i64], f: &dyn Fn(usize, f64, f64, f64) -> f64) -> Grid {
    let comps = quantity.components() as usize;
    let mut values = Vec::new();
    for &h in hours {
        for c in 0..comps {
            for r in 0..ROWS {
                let lat = SOUTH + (NORTH - SOUTH) * f64::from(r) / f64::from(ROWS - 1);
                for k in 0..COLS {
                    let lon = WEST + (EAST - WEST) * f64::from(k) / f64::from(COLS - 1);
                    values.push(f(c, lat, lon, h as f64) as f32);
                }
            }
        }
    }
    let times = hours.iter().map(|h| T0_MS + h * HOUR_MS).collect();
    Grid::new(
        quantity,
        [SOUTH, WEST, NORTH, EAST],
        COLS,
        ROWS,
        times,
        values,
    )
    .expect("grid")
}

fn wind(hours: &[i64], f: impl Fn(f64, f64, f64) -> (f64, f64) + 'static) -> Grid {
    grid(Quantity::Wind, hours, &move |c, la, lo, h| {
        let (u, v) = f(la, lo, h);
        [u, v][c]
    })
}

/// Every grid, by file name.
pub fn all() -> Vec<(String, Grid)> {
    let every3: Vec<i64> = (0..=8).map(|i| i * 3).collect();
    // wind that does not change in time: two steps are enough
    let steady: Vec<i64> = vec![0, 48];
    let mut out: Vec<(String, Grid)> = Vec::new();

    // 1. uniform wind, 6 m/s, from each of the 8 compass points
    for (name, from) in [
        ("n", 0.0),
        ("ne", 45.0),
        ("e", 90.0),
        ("se", 135.0),
        ("s", 180.0),
        ("sw", 225.0),
        ("w", 270.0),
        ("nw", 315.0),
    ] {
        out.push((
            format!("uniform-{name}.wgrid"),
            wind(&steady, move |_, _, _| uv_from(6.0, from)),
        ));
    }

    // 2. a wind that veers with place and time: 7 m/s from 240° plus 20° per
    //    degree of longitude and of latitude, and 2° an hour
    out.push((
        "veering.wgrid".into(),
        wind(&every3, |la, lo, h| {
            uv_from(
                7.0,
                240.0 + 20.0 * (lo + 5.0) + 20.0 * (la - 50.0) + 2.0 * h,
            )
        }),
    ));

    // 3. a speed gradient: from 3 m/s in the west to 12 m/s in the east,
    //    from 250° (so the wind is steady in direction, strong at the end)
    out.push((
        "gradient.wgrid".into(),
        wind(&steady, |_, lo, _| {
            uv_from(3.0 + 9.0 * (lo - WEST) / (EAST - WEST), 250.0)
        }),
    ));

    // 4. a light-wind hole: 7 m/s from 250° with a calm patch (0.5 m/s at the
    //    middle) of about 0.7° radius at 50°N, 4.5°W
    out.push((
        "hole.wgrid".into(),
        wind(&steady, |la, lo, _| {
            let d2 = (la - 50.0) * (la - 50.0) + (lo + 4.5) * (lo + 4.5) * 0.41;
            let calm = libm::exp(-d2 / (2.0 * 0.35 * 0.35));
            uv_from(7.0 - 6.5 * calm, 250.0)
        }),
    ));

    // 5. a steady wind from 300° at 5.8 m/s, and a current with a cross
    //    component that changes with the place
    out.push((
        "wind-300.wgrid".into(),
        wind(&every3, |_, _, _| uv_from(5.8, 300.0)),
    ));
    let cur_f: Field = Box::new(|c, la, lo, _| {
        let a = 20.0_f64.to_radians();
        [
            0.5 * libm::sin(a) + 0.05 * (lo + 5.0),
            0.5 * libm::cos(a) + 0.04 * (la - 50.0),
        ][c]
    });
    out.push((
        "current-cross.wgrid".into(),
        grid(Quantity::Current, &every3, &*cur_f),
    ));

    // 6. a wind that turns by up to 100° over a degree or so and over the
    //    day: fronts fold over and leave inverted regions
    out.push((
        "chaos.wgrid".into(),
        wind(&every3, |la, lo, h| {
            uv_from(
                7.0,
                270.0
                    + 100.0 * libm::sin(5.0 * (lo + 5.0) + 0.3 * h) * libm::cos(5.0 * (la - 50.0)),
            )
        }),
    ));

    // 7. wind that gets stronger to the north: 5 m/s at 48°N to 11 m/s at
    //    52°N, from 270°; a maximum-wind limit binds in the north only
    out.push((
        "northly-gale.wgrid".into(),
        wind(&steady, |la, _, _| {
            uv_from(5.0 + 6.0 * (la - SOUTH) / (NORTH - SOUTH), 270.0)
        }),
    ));
    out
}

fn main() {
    let dir = match std::env::args().nth(1) {
        Some(d) if std::env::args().count() == 2 => d,
        _ => {
            eprintln!("usage: make-wgrid OUT_DIR");
            std::process::exit(2);
        }
    };
    std::fs::create_dir_all(&dir).expect("out dir");
    for (name, g) in all() {
        let bytes = g.to_bytes().expect("bytes");
        let path = Path::new(&dir).join(&name);
        std::fs::write(&path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        println!("{}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_grid_reads_back() {
        for (name, g) in all() {
            let bytes = g.to_bytes().expect("bytes");
            let back = Grid::parse(&bytes).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(back, g, "{name}");
        }
    }

    #[test]
    fn uniform_west_wind_blows_to_the_east() {
        let (_, g) = all()
            .into_iter()
            .find(|(n, _)| n == "uniform-w.wgrid")
            .unwrap();
        assert!((g.value(0, 0, 3, 3) - 6.0).abs() < 1e-6);
        assert!(g.value(0, 1, 3, 3).abs() < 1e-5);
    }

    #[test]
    fn the_writing_is_repeatable() {
        let a: Vec<_> = all()
            .into_iter()
            .map(|(_, g)| g.to_bytes().unwrap())
            .collect();
        let b: Vec<_> = all()
            .into_iter()
            .map(|(_, g)| g.to_bytes().unwrap())
            .collect();
        assert_eq!(a, b);
    }
}
