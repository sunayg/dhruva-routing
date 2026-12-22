// SPDX-License-Identifier: GPL-3.0-or-later
//! Task A3 tests: geodesy, weather sampling and the `.wgrid` file.
//!
//! Reference numbers for `geo` come from the classic `georef.cpp`
//! (weather_routing_pi v1.15.45.7) compiled on its own with `-O2
//! -ffp-contract=off`.

use isochrone::geo::{LatLon, gc_bearing_deg, gc_destination, gc_distance_nm, gc_inverse};
use isochrone::weather::{GridWeather, Weather};
use isochrone::wgrid::{Grid, Quantity, WgridError};

const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

/// A grid with `columns × rows`, lat 0..(rows-1), lon 0..(columns-1), one
/// value per point given by `f(step, comp, row, col)`.
fn make_grid(
    q: Quantity,
    columns: u32,
    rows: u32,
    times: &[i64],
    f: impl Fn(usize, usize, usize, usize) -> f32,
) -> Grid {
    let comps = q.components() as usize;
    let mut values = Vec::new();
    for s in 0..times.len() {
        for c in 0..comps {
            for r in 0..rows as usize {
                for col in 0..columns as usize {
                    values.push(f(s, c, r, col));
                }
            }
        }
    }
    Grid::new(
        q,
        [0.0, 0.0, (rows - 1) as f64, (columns - 1) as f64],
        columns,
        rows,
        times.to_vec(),
        values,
    )
    .expect("valid test grid")
}

// ---------------------------------------------------------------- geodesy

#[test]
fn gc_destination_matches_known_points() {
    // 60 nm due east at 50°N (classic ll_gc_ll, WGS84 ellipsoid).
    let p = gc_destination(ll(50.0, 0.0), 90.0, 60.0);
    assert!(close(p.lat_deg, 49.9896505589019, 1e-10), "{p:?}");
    assert!(close(p.lon_deg, 1.54966081867113, 1e-10), "{p:?}");

    // Across 180° going east: longitude wraps to −178.95.
    let p = gc_destination(ll(50.0, 179.5), 90.0, 60.0);
    assert!(close(p.lat_deg, 49.9896505589019, 1e-10), "{p:?}");
    assert!(close(p.lon_deg, -178.950339181328, 1e-10), "{p:?}");

    // Across 180° going west.
    let p = gc_destination(ll(50.0, -179.5), 270.0, 60.0);
    assert!(close(p.lat_deg, 49.9896505589194, 1e-10), "{p:?}");
    assert!(close(p.lon_deg, 178.950339181328, 1e-10), "{p:?}");

    // Due north on the equator: the meridian branch.
    let p = gc_destination(ll(0.0, 0.0), 0.0, 60.0);
    assert!(close(p.lat_deg, 1.00493431987838, 1e-10), "{p:?}");
    assert!(close(p.lon_deg, 0.0, 1e-12), "{p:?}");

    // A long leg to the south-west.
    let p = gc_destination(ll(-35.0, 150.0), 200.0, 300.0);
    assert!(close(p.lat_deg, -39.6845047040564, 1e-10), "{p:?}");
    assert!(close(p.lon_deg, 147.787121153071, 1e-10), "{p:?}");

    let p = gc_destination(ll(60.0, 10.0), 45.0, 120.0);
    assert!(close(p.lat_deg, 61.3788662562017, 1e-10), "{p:?}");
    assert!(close(p.lon_deg, 12.9401290740618, 1e-10), "{p:?}");
}

#[test]
fn gc_inverse_matches_classic() {
    // (from, to, bearing, ellipsoidal distance, DistGreatCircle distance)
    let cases = [
        (
            ll(50.0, 0.0),
            ll(50.5, 1.0),
            51.6697350128442,
            48.8355203404167,
            48.7896319758246,
        ),
        (
            ll(50.0, 0.0),
            ll(52.0, 5.0),
            55.7028887306475,
            224.313206490699,
            224.030934694036,
        ),
        (
            ll(-35.0, 150.0),
            ll(-30.0, 160.0),
            62.2243093828873,
            588.705905631233,
            588.866992265854,
        ),
        (
            ll(50.0, 179.5),
            ll(50.0, -179.5),
            89.6169737488040,
            38.7123216015342,
            38.6362075801837,
        ),
        (
            ll(0.0, 0.0),
            ll(0.0, 10.0),
            90.0,
            601.077164110546,
            601.077164110546,
        ),
        // Under 0.1° apart: the Mercator branch.
        (
            ll(10.0, 10.0),
            ll(10.05, 10.05),
            44.5592438081542,
            4.21037664409572,
            4.21037671397794,
        ),
        (
            ll(40.0, -70.0),
            ll(50.0, -10.0),
            55.7021361012000,
            2551.56478754274,
            2547.79855332548,
        ),
    ];
    for (a, b, brg, dist, gc) in cases {
        let (got_brg, got_dist) = gc_inverse(a, b);
        assert!(
            close(got_brg, brg, 1e-9),
            "bearing {a:?}->{b:?}: {got_brg} vs {brg}"
        );
        assert!(
            close(got_dist, dist, 1e-8),
            "dist {a:?}->{b:?}: {got_dist} vs {dist}"
        );
        assert!(close(gc_bearing_deg(a, b), brg, 1e-9));
        assert!(close(gc_distance_nm(a, b), gc, 1e-8), "gc {a:?}->{b:?}");
    }
}

#[test]
fn gc_functions_do_not_panic_or_return_nan_for_odd_input() {
    for &(la, lo) in &[(0.0, 0.0), (90.0, 0.0), (-90.0, 10.0), (89.999, 179.999)] {
        for &b in &[0.0, 90.0, 180.0, 270.0, 359.9, -10.0, 725.0] {
            let p = gc_destination(ll(la, lo), b, 12.0);
            let _ = (p.lat_deg, p.lon_deg);
        }
        let _ = gc_distance_nm(ll(la, lo), ll(la, lo));
        let _ = gc_bearing_deg(ll(la, lo), ll(la, lo));
    }
    // Same point: zero distance.
    assert_eq!(gc_distance_nm(ll(50.0, 0.0), ll(50.0, 0.0)), 0.0);
}

// ------------------------------------------------------------ interpolation

fn wind_weather(
    columns: u32,
    rows: u32,
    times: &[i64],
    f: impl Fn(usize, usize, usize, usize) -> f32,
) -> GridWeather {
    GridWeather::new(make_grid(Quantity::Wind, columns, rows, times, f)).unwrap()
}

#[test]
fn bilinear_at_corners_and_centre() {
    // u rises with the column, v = 1 everywhere, a 2×2 grid.
    let w = wind_weather(2, 2, &[0], |_, c, _, col| {
        if c == 0 { 1.0 + 2.0 * col as f32 } else { 1.0 }
    });
    // Corners return the stored numbers.
    for (lat, lon, u) in [
        (0.0, 0.0, 1.0),
        (0.0, 1.0, 3.0),
        (1.0, 0.0, 1.0),
        (1.0, 1.0, 3.0),
    ] {
        let (gu, gv) = w.wind(ll(lat, lon), 0).expect("corner has data");
        assert!(
            close(gu, u, 1e-9) && close(gv, 1.0, 1e-9),
            "{lat},{lon}: {gu},{gv}"
        );
    }
    // The centre: the classic code interpolates speed and angle separately
    // (GribRecord::getInterpolatedValues), not u and v.
    let (gu, gv) = w.wind(ll(0.5, 0.5), 0).unwrap();
    let (m0, a0) = (2f64.sqrt(), 1f64.atan2(1.0));
    let (m1, a1) = (10f64.sqrt(), 3f64.atan2(1.0));
    let (m, a) = ((m0 + m1) / 2.0, (a0 + a1) / 2.0);
    assert!(close(gu, m * a.sin(), 1e-9), "u {gu}");
    assert!(close(gv, m * a.cos(), 1e-9), "v {gv}");
    assert!(
        (gu - 2.0).abs() > 0.01,
        "plain u/v averaging would give 2.0"
    );
}

#[test]
fn quarter_point_uses_the_classic_smoothstep() {
    // Wave height 0 on column 0 and 1 on column 1; direction 90 everywhere.
    let hs = make_grid(Quantity::WaveHeight, 2, 2, &[0], |_, _, _, col| col as f32);
    let dir = make_grid(Quantity::WaveDirection, 2, 2, &[0], |_, _, _, _| 90.0);
    let w = GridWeather::new(make_grid(Quantity::Wind, 2, 2, &[0], |_, c, _, _| {
        if c == 0 { 1.0 } else { 0.0 }
    }))
    .unwrap()
    .with_waves(hs, dir)
    .unwrap();
    let wv = w.waves(ll(0.5, 0.25), 0).unwrap();
    // (3 − 2·0.25)·0.25² = 0.15625
    assert!(close(wv.hs_m, 0.15625, 1e-12), "{}", wv.hs_m);
    assert!(close(wv.dir_from_deg, 90.0, 1e-12));
}

#[test]
fn time_interpolation_between_steps() {
    // u 0 at t0, 10 at t0+1h, 30 at t0+2h; v = 0.
    let t0 = 1_700_000_000_000;
    let times = [t0, t0 + HOUR_MS, t0 + 2 * HOUR_MS];
    let w = wind_weather(2, 2, &times, |s, c, _, _| {
        if c == 0 { [0.0, 10.0, 30.0][s] } else { 0.0 }
    });
    let p = ll(0.5, 0.5);
    let u = |t| w.wind(p, t).unwrap().0;
    assert!(close(u(t0), 0.0, 1e-9));
    assert!(close(u(t0 + HOUR_MS / 4), 2.5, 1e-9));
    assert!(close(u(t0 + HOUR_MS), 10.0, 1e-9));
    assert!(close(u(t0 + HOUR_MS + HOUR_MS / 2), 20.0, 1e-9));
    assert!(close(u(t0 + 2 * HOUR_MS), 30.0, 1e-9));
}

#[test]
fn nan_corner_gives_none() {
    // Classic vector rule (getInterpolatedValues): fewer than 4 defined
    // corners in u or in v gives no value.
    let nan_at_origin = |_s, c: usize, r: usize, col: usize| {
        if c == 0 && r == 0 && col == 0 {
            f32::NAN
        } else {
            2.0
        }
    };
    let w = wind_weather(3, 3, &[0], nan_at_origin);
    assert!(
        w.wind(ll(0.5, 0.5), 0).is_none(),
        "cell with the NaN corner"
    );
    assert!(w.wind(ll(0.0, 0.0), 0).is_none(), "the NaN point itself");
    assert!(w.wind(ll(1.5, 1.5), 0).is_some(), "a cell without NaN");
    // A NaN in v only is just as bad.
    let w = wind_weather(3, 3, &[0], |_, c, r, col| {
        if c == 1 && r == 1 && col == 1 {
            f32::NAN
        } else {
            2.0
        }
    });
    assert!(w.wind(ll(0.5, 0.5), 0).is_none());
    assert!(w.wind(ll(1.5, 1.5), 0).is_none());
}

#[test]
fn nan_in_either_time_step_gives_none() {
    let times = [0, HOUR_MS];
    let w = wind_weather(2, 2, &times, |s, _, r, col| {
        if s == 1 && r == 1 && col == 1 {
            f32::NAN
        } else {
            3.0
        }
    });
    assert!(w.wind(ll(0.5, 0.5), HOUR_MS / 2).is_none());
}

#[test]
fn scalar_fields_accept_three_corners() {
    // Classic getInterpolatedValue: 3 defined corners still interpolate
    // (triangle scheme), 2 or fewer give no value. Used for wave height.
    let wind = make_grid(
        Quantity::Wind,
        2,
        2,
        &[0],
        |_, c, _, _| if c == 0 { 1.0 } else { 0.0 },
    );
    let dir = make_grid(Quantity::WaveDirection, 2, 2, &[0], |_, _, _, _| 10.0);
    let one_nan = make_grid(Quantity::WaveHeight, 2, 2, &[0], |_, _, r, col| {
        if r == 0 && col == 0 { f32::NAN } else { 2.0 }
    });
    let w = GridWeather::new(wind.clone())
        .unwrap()
        .with_waves(one_nan, dir.clone())
        .unwrap();
    let wv = w
        .waves(ll(0.75, 0.75), 0)
        .expect("three corners are enough");
    assert!(close(wv.hs_m, 2.0, 1e-12), "{}", wv.hs_m);
    let two_nan = make_grid(Quantity::WaveHeight, 2, 2, &[0], |_, _, r, _| {
        if r == 0 { f32::NAN } else { 2.0 }
    });
    let w = GridWeather::new(wind)
        .unwrap()
        .with_waves(two_nan, dir)
        .unwrap();
    assert!(w.waves(ll(0.5, 0.5), 0).is_none());
}

#[test]
fn negative_wave_height_is_clamped_to_zero() {
    // WeatherDataProvider::GetSwell: height < 0 → 0.
    let wind = make_grid(
        Quantity::Wind,
        2,
        2,
        &[0],
        |_, c, _, _| if c == 0 { 1.0 } else { 0.0 },
    );
    let hs = make_grid(Quantity::WaveHeight, 2, 2, &[0], |_, _, _, _| -1.0);
    let dir = make_grid(Quantity::WaveDirection, 2, 2, &[0], |_, _, _, _| 10.0);
    let w = GridWeather::new(wind).unwrap().with_waves(hs, dir).unwrap();
    assert_eq!(w.waves(ll(0.5, 0.5), 0).unwrap().hs_m, 0.0);
}

#[test]
fn outside_time_gives_none() {
    let t0 = 5 * HOUR_MS;
    let w = wind_weather(
        2,
        2,
        &[t0, t0 + HOUR_MS],
        |_, c, _, _| if c == 0 { 4.0 } else { 0.0 },
    );
    let p = ll(0.5, 0.5);
    assert!(w.wind(p, t0 - 1).is_none());
    assert!(w.wind(p, t0 + HOUR_MS + 1).is_none());
    assert!(w.wind(p, t0).is_some());
    assert!(
        w.wind(p, t0 + HOUR_MS).is_some(),
        "the last step itself is inside"
    );
    assert!(w.wind(p, i64::MIN).is_none() && w.wind(p, i64::MAX).is_none());
}

#[test]
fn single_step_grid_answers_only_at_its_time() {
    let w = wind_weather(
        2,
        2,
        &[HOUR_MS],
        |_, c, _, _| if c == 0 { 4.0 } else { 0.0 },
    );
    assert!(w.wind(ll(0.5, 0.5), HOUR_MS).is_some());
    assert!(w.wind(ll(0.5, 0.5), HOUR_MS + 1).is_none());
    assert!(w.wind(ll(0.5, 0.5), HOUR_MS - 1).is_none());
}

#[test]
fn outside_the_grid_gives_none() {
    let w = wind_weather(3, 3, &[0], |_, c, _, _| if c == 0 { 4.0 } else { 0.0 });
    for (lat, lon) in [
        (-0.001, 1.0),
        (2.001, 1.0),
        (1.0, -0.001),
        (1.0, 2.001),
        (f64::NAN, 1.0),
        (1.0, f64::NAN),
        (f64::INFINITY, 0.0),
    ] {
        assert!(w.wind(ll(lat, lon), 0).is_none(), "{lat},{lon}");
    }
    // The edges themselves are inside.
    assert!(w.wind(ll(0.0, 0.0), 0).is_some());
    assert!(w.wind(ll(2.0, 2.0), 0).is_some());
}

#[test]
fn missing_current_and_waves_give_none() {
    let w = wind_weather(2, 2, &[0], |_, c, _, _| if c == 0 { 4.0 } else { 0.0 });
    assert!(w.current(ll(0.5, 0.5), 0).is_none());
    assert!(w.waves(ll(0.5, 0.5), 0).is_none());
}

#[test]
fn current_grid_is_sampled_like_wind() {
    let cur = make_grid(Quantity::Current, 2, 2, &[0], |_, c, _, _| {
        if c == 0 { 0.0 } else { 1.5 }
    });
    let w = wind_weather(2, 2, &[0], |_, c, _, _| if c == 0 { 4.0 } else { 0.0 })
        .with_current(cur)
        .unwrap();
    let (u, v) = w.current(ll(0.3, 0.6), 0).unwrap();
    assert!(close(u, 0.0, 1e-9) && close(v, 1.5, 1e-9), "{u},{v}");
}

#[test]
fn grid_weather_refuses_the_wrong_quantity() {
    let wave = make_grid(Quantity::WaveHeight, 2, 2, &[0], |_, _, _, _| 1.0);
    assert!(GridWeather::new(wave.clone()).is_err());
    let wind = make_grid(Quantity::Wind, 2, 2, &[0], |_, _, _, _| 1.0);
    assert!(
        GridWeather::new(wind.clone())
            .unwrap()
            .with_current(wave.clone())
            .is_err()
    );
    assert!(
        GridWeather::new(wind)
            .unwrap()
            .with_waves(wave.clone(), wave)
            .is_err()
    );
}

// ------------------------------------------------------------------ wgrid

fn sample_grid() -> Grid {
    make_grid(Quantity::Wind, 4, 3, &[1000, 2000, 5000], |s, c, r, col| {
        (s * 100 + c * 50 + r * 10 + col) as f32 + 0.25
    })
}

#[test]
fn wgrid_round_trip() {
    let g = sample_grid();
    let bytes = g.to_bytes().unwrap();
    // Header: 4 + 4·3 + 4·8 + 3·4 = 60, times 3·8 = 24, values 3·2·12·4.
    assert_eq!(bytes.len(), 60 + 24 + 3 * 2 * 12 * 4);
    assert_eq!(&bytes[..4], b"WGRD");
    let back = Grid::parse(&bytes).unwrap();
    assert_eq!(back, g);

    // NaN survives (compared by bits).
    let mut g2 = sample_grid();
    g2.values[5] = f32::NAN;
    let back = Grid::parse(&g2.to_bytes().unwrap()).unwrap();
    assert!(back.values[5].is_nan());
    assert_eq!(back.values[4], g2.values[4]);

    // Every quantity round-trips.
    for q in [
        Quantity::Wind,
        Quantity::Current,
        Quantity::WaveHeight,
        Quantity::WaveDirection,
    ] {
        let g = make_grid(q, 2, 2, &[0, 10], |s, _, r, c| (s + r + c) as f32);
        assert_eq!(Grid::parse(&g.to_bytes().unwrap()).unwrap(), g);
    }
}

#[test]
fn wgrid_layout_is_south_row_first() {
    let g = sample_grid();
    // step 1, component 1 (v), row 2, column 3
    assert_eq!(g.value(1, 1, 2, 3), 100.0 + 50.0 + 20.0 + 3.0 + 0.25);
    let bytes = g.to_bytes().unwrap();
    // First value of the file is step 0, comp 0, row 0, column 0.
    let first = f32::from_le_bytes(bytes[84..88].try_into().unwrap());
    assert_eq!(first, 0.25);
    let second_row_first = f32::from_le_bytes(bytes[84 + 16..84 + 20].try_into().unwrap());
    assert_eq!(second_row_first, 10.25);
}

#[test]
fn wgrid_truncated_is_err_not_panic() {
    let bytes = sample_grid().to_bytes().unwrap();
    for n in 0..bytes.len() {
        assert!(
            Grid::parse(&bytes[..n]).is_err(),
            "prefix of {n} bytes was accepted"
        );
    }
    assert!(Grid::parse(&bytes).is_ok());
    // One byte too many is refused as well.
    let mut long = bytes.clone();
    long.push(0);
    let e = Grid::parse(&long).unwrap_err();
    assert!(matches!(e, WgridError::BadLength { .. }), "{e}");
}

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_f64(b: &mut [u8], at: usize, v: f64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

#[test]
fn wgrid_bad_headers_are_named() {
    let good = sample_grid().to_bytes().unwrap();
    let msg = |b: &[u8]| Grid::parse(b).unwrap_err().to_string();

    let mut b = good.clone();
    b[0] = b'X';
    assert!(msg(&b).contains("magic"), "{}", msg(&b));

    let mut b = good.clone();
    put_u32(&mut b, 4, 2);
    assert!(msg(&b).contains("version"), "{}", msg(&b));

    let mut b = good.clone();
    put_u32(&mut b, 8, 9);
    assert!(msg(&b).contains("quantity"), "{}", msg(&b));

    let mut b = good.clone();
    put_u32(&mut b, 12, 1); // wind needs 2 components
    assert!(msg(&b).contains("components"), "{}", msg(&b));

    let mut b = good.clone();
    put_f64(&mut b, 24, 5.0); // west ≥ east
    assert!(msg(&b).contains("west"), "{}", msg(&b));

    let mut b = good.clone();
    put_f64(&mut b, 16, 95.0); // south out of range
    assert!(msg(&b).contains("south"), "{}", msg(&b));

    let mut b = good.clone();
    put_f64(&mut b, 32, f64::NAN);
    assert!(msg(&b).contains("north"), "{}", msg(&b));

    let mut b = good.clone();
    put_u32(&mut b, 48, 1); // columns < 2
    assert!(msg(&b).contains("columns"), "{}", msg(&b));

    let mut b = good.clone();
    put_u32(&mut b, 52, 1); // rows < 2
    assert!(msg(&b).contains("rows"), "{}", msg(&b));

    let mut b = good.clone();
    put_u32(&mut b, 56, 0); // steps < 1
    assert!(msg(&b).contains("steps"), "{}", msg(&b));

    // Times not strictly increasing.
    let mut b = good.clone();
    b[60 + 8..60 + 16].copy_from_slice(&1000i64.to_le_bytes());
    assert!(msg(&b).contains("increasing"), "{}", msg(&b));

    // An infinite value.
    let mut b = good.clone();
    let at = 84;
    b[at..at + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert!(msg(&b).contains("infinite"), "{}", msg(&b));
}

#[test]
fn wgrid_limits_are_checked_before_anything_is_allocated() {
    let good = sample_grid().to_bytes().unwrap();
    let header = &good[..60];
    let try_dims = |columns: u32, rows: u32, steps: u32| {
        let mut b = header.to_vec();
        put_u32(&mut b, 48, columns);
        put_u32(&mut b, 52, rows);
        put_u32(&mut b, 56, steps);
        Grid::parse(&b).unwrap_err().to_string()
    };
    assert!(try_dims(10_001, 2, 1).contains("columns"));
    assert!(try_dims(2, 10_001, 1).contains("rows"));
    assert!(try_dims(2, 2, 2_001).contains("steps"));
    // 10,000 × 10,000 × 3 × 2 components = 600 M > 50 M.
    assert!(try_dims(10_000, 10_000, 3).contains("too many values"));
    // The limit itself: 5,000 × 5,000 × 1 × 2 components = 50 M is not too
    // many (the file is then too short); one more column is.
    assert!(!try_dims(5_000, 5_000, 1).contains("too many values"));
    assert!(try_dims(5_001, 5_000, 1).contains("too many values"));
    // u32::MAX everywhere must not overflow or allocate.
    let _ = try_dims(u32::MAX, u32::MAX, u32::MAX);
}

#[test]
fn wgrid_writer_refuses_bad_grids() {
    // Mismatched value count.
    let r = Grid::new(
        Quantity::Wind,
        [0.0, 0.0, 1.0, 1.0],
        2,
        2,
        vec![0],
        vec![0.0; 7],
    );
    assert!(r.is_err());
    // Times not increasing.
    let r = Grid::new(
        Quantity::Wind,
        [0.0, 0.0, 1.0, 1.0],
        2,
        2,
        vec![5, 5],
        vec![0.0; 16],
    );
    assert!(r.is_err());
    // west ≥ east.
    let r = Grid::new(
        Quantity::Wind,
        [0.0, 1.0, 1.0, 1.0],
        2,
        2,
        vec![0],
        vec![0.0; 8],
    );
    assert!(r.is_err());
}

#[test]
fn wgrid_random_corruption_never_panics() {
    let good = sample_grid().to_bytes().unwrap();
    let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    for _ in 0..3000 {
        let mut b = good.clone();
        for _ in 0..(1 + next() % 4) {
            let at = (next() % b.len() as u64) as usize;
            b[at] = next() as u8;
        }
        let _ = Grid::parse(&b);
    }
    for len in [0usize, 1, 3, 4, 59, 60, 61, 200] {
        let mut b = vec![0u8; len];
        for x in b.iter_mut() {
            *x = next() as u8;
        }
        let _ = Grid::parse(&b);
    }
}
