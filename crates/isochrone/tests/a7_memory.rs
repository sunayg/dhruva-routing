// SPDX-License-Identifier: GPL-3.0-or-later
//
// Task A7: the run's own count of the memory it holds (`budget.rs`) against
// what the allocator really handed out. This file has a counting global
// allocator, so it holds ONE test: another test running at the same time
// would be counted too.

use isochrone::config::{BoatModel, Config};
use isochrone::geo::{LatLon, gc_destination};
use isochrone::hazards::NoHazards;
use isochrone::result::{Error, NoControl};
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::{Grid, Quantity};
use polar::{Boat, Polar};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

struct Counting;
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn add(n: usize) {
    let now = CURRENT.fetch_add(n, SeqCst) + n;
    PEAK.fetch_max(now, SeqCst);
}

// SAFETY: forwards every call to the system allocator and only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            add(l.size());
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            add(l.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CURRENT.fetch_sub(l.size(), SeqCst);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            if new >= l.size() {
                add(new - l.size());
            } else {
                CURRENT.fetch_sub(l.size() - new, SeqCst);
            }
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

const T0: i64 = 1_798_761_600_000;
const HOUR_MS: i64 = 3_600_000;

fn ll(lat_deg: f64, lon_deg: f64) -> LatLon {
    LatLon { lat_deg, lon_deg }
}

fn weather(hours: usize) -> GridWeather {
    let (cols, rows) = (41u32, 41u32);
    let steps = hours + 1;
    let (u, v) = (-6.0f32, 0.0f32);
    let mut values = Vec::new();
    for _ in 0..steps {
        values.extend(std::iter::repeat_n(u, (cols * rows) as usize));
        values.extend(std::iter::repeat_n(v, (cols * rows) as usize));
    }
    let times = (0..steps as i64).map(|h| T0 + h * HOUR_MS).collect();
    let grid = Grid::new(
        Quantity::Wind,
        [44.0, -12.0, 56.0, 4.0],
        cols,
        rows,
        times,
        values,
    )
    .expect("grid");
    GridWeather::new(grid).expect("weather")
}

/// A run of 90 nm north in a wind from the east, flat 6 kn polar.
fn request(budget_bytes: u64, by_deg: f64, max_points: usize) -> Request {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/polars/flat-6kn.pol");
    let bytes = std::fs::read(path).expect("polar file");
    let polar = Polar::open_bytes("flat-6kn.pol", &bytes).expect("polar");
    let start = ll(50.0, -5.0);
    let end = gc_destination(start, 0.0, 90.0);
    let mut cfg = Config::new(BoatModel::Sail(Boat {
        polars: vec![polar],
    }));
    cfg.by_deg = by_deg;
    let mut req = Request::new(start, end, T0, cfg);
    req.budget_bytes = budget_bytes;
    req.max_points = max_points;
    req
}

/// Runs `f` and says how far the heap rose above where it began.
fn peak_of<R>(f: impl FnOnce() -> R) -> (R, u64) {
    let base = CURRENT.load(SeqCst);
    PEAK.store(base, SeqCst);
    let r = f();
    let peak = PEAK.load(SeqCst);
    (r, peak.saturating_sub(base) as u64)
}

/// The tolerance on the run's own count: the heap may reach this much more
/// than the count says.
const SLACK: f64 = 1.25;

#[test]
fn the_heap_stays_within_the_count() {
    let w = weather(150);
    // a wide fan, and a narrower one with the per-isochrone cap biting (the
    // cap rebuilds skip lists); budgets from far too small to plenty
    for (by_deg, max_points) in [(6.0, 5000), (4.0, 1500)] {
        let mut budget = 400_000u64;
        let mut trips = 0;
        let mut finished = 0;
        while finished < 2 {
            let (r, peak) = peak_of(|| {
                route(
                    &request(budget, by_deg, max_points),
                    &w,
                    &NoHazards,
                    &mut NoControl,
                )
            });
            match r {
                Ok(out) => {
                    finished += 1;
                    let est = out.work.peak_bytes;
                    let limit = budget / 10 * 8;
                    if std::env::var("A7_REPORT").is_ok() {
                        eprintln!(
                            "ok  by {by_deg} budget {budget}: peak/est {:.3}",
                            peak as f64 / est as f64
                        );
                    }
                    assert!(
                        est <= limit,
                        "by {by_deg}: estimate {est} over limit {limit}"
                    );
                    assert!(
                        peak as f64 <= SLACK * est as f64,
                        "by {by_deg}, budget {budget}: the heap reached {peak}, the count said {est}"
                    );
                    // and the count is not wildly above what happened
                    assert!(
                        est as f64 <= 4.0 * peak as f64,
                        "by {by_deg}: estimate {est} is over 4 times the heap {peak}"
                    );
                }
                Err(Error::TooBig {
                    needed_bytes,
                    limit_bytes,
                    partial,
                    ..
                }) => {
                    trips += 1;
                    if std::env::var("A7_REPORT").is_ok() {
                        eprintln!(
                            "big by {by_deg} budget {budget}: peak/limit {:.3}",
                            peak as f64 / limit_bytes as f64
                        );
                    }
                    assert!(needed_bytes > limit_bytes);
                    assert!(
                        peak as f64 <= SLACK * limit_bytes as f64,
                        "by {by_deg}, budget {budget}: the heap reached {peak}, the limit is {limit_bytes}"
                    );
                    // what the partial holds is within the heap that was seen
                    assert!(partial.work.peak_bytes <= needed_bytes);
                }
                Err(e) => panic!("{e}"),
            }
            budget = budget * 7 / 5;
            assert!(budget < 2 << 30, "never finished");
        }
        assert!(
            trips >= 5,
            "by {by_deg}: only {trips} budgets were too small"
        );
    }
}
