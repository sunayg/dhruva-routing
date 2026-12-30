// SPDX-License-Identifier: GPL-3.0-or-later
//! The second run's chart budget cuts off at the same point of the search
//! however many points are asked about at once (dhruva-nav #293). The
//! expected values were made by the code that asked once a point.
//!
//! `DHRUVA_PRINT_SAME=1` prints them instead of checking (`--nocapture`).

mod support;

use isochrone::config::Step;
use isochrone::hazards::{CheckOptions, Hazards, Segment, SegmentCheck};
use isochrone::result::NoControl;
use std::cell::{Cell, RefCell};
use support::*;
use trip::{Trip, plan};

/// Every leg the charts were asked about, and the calls.
struct Recorder {
    land: BoxLand,
    legs: RefCell<String>,
    calls: Cell<u32>,
}

impl Hazards for Recorder {
    fn check_segments(&self, s: &[Segment], o: &CheckOptions) -> Vec<SegmentCheck> {
        self.calls.set(self.calls.get() + 1);
        let mut legs = self.legs.borrow_mut();
        for x in s {
            legs.push_str(&format!("{x:?}"));
        }
        self.land.check_segments(s, o)
    }
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// A basin round the start with a narrow mouth facing away from the
/// destination: an hour's step cannot leave
/// it, so the leg is run again with shorter steps.
fn run(cap: u32) -> (String, u32) {
    let (lat, lon) = (50.0, -5.0);
    let (dy, dx) = (1.0 / 60.0, 1.0 / (60.0 * 50f64.to_radians().cos()));
    let wall = |x0: f64, y0: f64, x1: f64, y1: f64| {
        [lat + y0 * dy, lon + x0 * dx, lat + y1 * dy, lon + x1 * dx]
    };
    let h = Recorder {
        land: BoxLand(vec![
            wall(-0.8, 0.6, 0.8, 0.8),
            wall(-0.8, -0.8, -0.6, 0.8),
            wall(0.6, -0.8, 0.8, 0.8),
            wall(-0.8, -0.8, -0.1, -0.6),
            wall(0.1, -0.8, 0.8, -0.6),
        ]),
        legs: RefCell::new(String::new()),
        calls: Cell::new(0),
    };
    let mut s = settings();
    s.config.step = Step::Fixed(3600.0);
    s.retry_step = Some(Step::Fixed(600.0));
    s.retry_max_chart_calls = cap;
    let trip = Trip::new(ll(lat, lon), T0, Vec::new(), ll(lat + 6.0 * dy, lon));
    let out = plan(&trip, &s, &uniform_wind(8.0, 270.0, 48), &h, &mut NoControl);
    let got = format!(
        "candidates {} out {:016x} legs {:016x}",
        out.legs.iter().map(|l| l.work.candidates).sum::<u64>(),
        fnv(&format!("{out:?}")),
        fnv(&h.legs.borrow()),
    );
    (got, h.calls.get())
}

const CAPS: &[u32] = &[
    0,
    1,
    2,
    3,
    4,
    5,
    6,
    7,
    17,
    31,
    32,
    33,
    63,
    64,
    65,
    66,
    100,
    150,
    200,
    500,
    1000,
    u32::MAX,
];

const EXPECTED: &[&str] = &[
    "candidates 520 out 6eef9866a2a447e6 legs db5f799fcc4391c2",
    "candidates 546 out 0a351e3b4b2f55b3 legs db5f799fcc4391c2",
    "candidates 1222 out a095a63d7eea8b97 legs 66d021e320edc613",
    "candidates 1222 out 33818c6ca50c1b71 legs 3cc728727d820d4e",
    "candidates 1222 out d316adf3e7dd99e4 legs 883d34b2cca98507",
    "candidates 1222 out 0d966203471ed23c legs 3621f4b247f5b93a",
    "candidates 1222 out 11a3ea9f6fa029da legs a26f2168b49d294d",
    "candidates 1222 out e46a006c7139c0b0 legs b53739c1c5d8875e",
    "candidates 1222 out e389250fa7362cd1 legs 9dde324b8d34f7f7",
    "candidates 2574 out 533fc03119c0514a legs e2a03a8cd772efbf",
    "candidates 2574 out 8aa8a5eced128e62 legs facee8ce04468bfa",
    "candidates 2574 out 62b4b9b15758d0da legs f8bbce97a274d18c",
    "candidates 2574 out dbb1e26531f66cc2 legs 09f89c139fc27084",
    "candidates 2574 out 23a0ce7591d642bb legs fcd6925d714709b2",
    "candidates 2574 out e8e9f4f5d144ac18 legs 08a962096d787b29",
    "candidates 2574 out 039539478070689d legs ea70348701d5cb29",
    "candidates 4550 out c4e02a014004525f legs cad0c1c65614fffb",
    "candidates 4550 out ba3aef91304a9e96 legs e203ef419d5e4919",
    "candidates 6578 out 94421c36d6836fb3 legs 949064cdc9d4a078",
    "candidates 14326 out 259f69abb2295f85 legs 8ff193eda9b6c408",
    "candidates 27482 out 5057ff68018287f5 legs 118bcfb4aab6ecd5",
    "candidates 2171130 out d1ef163abf856046 legs b311a8e8d7702eeb",
];

#[test]
fn a_capped_second_run_gives_up_at_the_same_point() {
    let print = std::env::var_os("DHRUVA_PRINT_SAME").is_some();
    for (i, &cap) in CAPS.iter().enumerate() {
        let (got, calls) = run(cap);
        println!("cap {cap}: calls {calls}\n    {got}");
        if !print {
            assert_eq!(got, EXPECTED[i], "cap {cap}");
        }
    }
}
