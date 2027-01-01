// SPDX-License-Identifier: GPL-3.0-or-later
//! Chart blocks read when a leg touches them, and whether water connects.

mod common;

use common::charts::{Answer, Box4, Channel, Rng, TestCharts, arc, ll};
use isochrone::geo::LatLon;
use isochrone::hazards::{CheckOptions, Hazards, Segment, SegmentClass};
use passage::{BlockCache, Chart, HintGrid, KeptBlocks, LegSays, Stop, follow};
use std::collections::BTreeSet;
use trip::via::{Circle, WithCircles};

const OPTIONS: CheckOptions = CheckOptions {
    min_depth_m: 3.0,
    clearance_m: 0.0,
};

fn chart(h: &dyn Hazards) -> Chart<'_> {
    Chart::new(h, OPTIONS, false)
}

fn shut(s: LegSays) -> bool {
    matches!(s, LegSays::Shut { .. })
}

/// The blocks (of `side` degrees) a leg passes through, by sampling.
fn blocks(a: LatLon, b: LatLon, side: f64) -> BTreeSet<(i64, i64)> {
    arc(a, b, 5.0)
        .into_iter()
        .map(|p| {
            (
                (p.lat_deg / side).floor() as i64,
                (p.lon_deg / side).floor() as i64,
            )
        })
        .collect()
}

#[test]
fn only_touched_blocks_are_read() {
    let sea = TestCharts::open();
    let (a, b) = (ll(10.1, 60.1), ll(10.6, 61.05));
    let mut c = chart(&sea);
    assert_eq!(c.leg(a, b, false), LegSays::NotAsked);
    assert_eq!(sea.calls(), 0, "no call without leave to ask");
    assert_eq!(c.leg(a, b, true), LegSays::Open);
    let asked: BTreeSet<(i64, i64)> = sea
        .masks
        .borrow()
        .iter()
        .map(|q| {
            // on the fixed lines, so that each is one call to the charts
            assert_eq!(q.cell_deg, 0.01);
            assert_eq!(q.north_deg - q.south_deg, 0.25);
            assert_eq!(q.east_deg - q.west_deg, 0.25);
            assert_eq!((q.south_deg * 4.0).fract(), 0.0);
            assert_eq!((q.west_deg * 4.0).fract(), 0.0);
            ((q.south_deg * 4.0) as i64, (q.west_deg * 4.0) as i64)
        })
        .collect();
    assert_eq!(asked, blocks(a, b, 0.25));
    assert_eq!(sea.masks.borrow().len(), asked.len(), "each asked once");
    assert!(sea.checks.borrow().is_empty());
    // held now
    assert_eq!(c.leg(a, b, false), LegSays::Open);
    assert_eq!(c.leg(b, a, true), LegSays::Open);
    assert_eq!(sea.masks.borrow().len(), asked.len());
    assert!(c.bytes() > 0);
}

#[test]
fn a_leg_never_passes_a_rock() {
    let area = Box4(10.0, 60.0, 10.3, 60.3);
    let mut charts = TestCharts::strewn(7, area, 250, 10);
    charts.rocks.push((ll(10.15, 60.15), 0.05));
    let mut c = chart(&charts);
    let mut r = Rng(11);
    let (mut open, mut touching) = (0, 0);
    for _ in 0..1500 {
        let a = ll(r.between(10.0, 10.3), r.between(60.0, 60.3));
        let b = ll(
            a.lat_deg + r.between(-0.03, 0.03),
            a.lon_deg + r.between(-0.03, 0.03),
        );
        let says = c.leg(a, b, true);
        if charts.touches(&[a, b]).is_some() {
            touching += 1;
            assert!(shut(says), "{a:?} {b:?} {says:?}");
        }
        open += u32::from(says == LegSays::Open);
    }
    assert!(open > 300 && touching > 100, "{open} {touching}");
}

#[test]
fn a_long_leg_follows_the_great_circle() {
    // at 60° N the great circle of 8° of longitude runs well north of the
    // straight line on the map
    let (a, b) = (ll(60.0, 0.0), ll(60.0, 8.0));
    let mid = arc(a, b, 100.0)[arc(a, b, 100.0).len() / 2];
    assert!(mid.lat_deg > 60.05);
    let mut on = TestCharts::open();
    on.rocks.push((mid, 0.05));
    assert!(shut(chart(&on).leg(a, b, true)));
    let mut off = TestCharts::open();
    off.rocks.push((ll(60.0, 4.0), 0.05));
    assert_eq!(chart(&off).leg(a, b, true), LegSays::Open);
}

#[test]
fn a_rock_across_180_is_found_and_no_more_is_read() {
    let mut sea = TestCharts::open();
    sea.rocks.push((ll(-17.0, -179.999), 0.1));
    let mut c = chart(&sea);
    let says = c.leg(ll(-17.0, 179.8), ll(-17.0, -179.8), true);
    let LegSays::Shut { at, .. } = says else {
        panic!("{says:?}")
    };
    assert!(at.lon_deg.abs() > 179.99, "{at:?}");
    assert!(sea.masks.borrow().len() <= 6);
    for q in sea.masks.borrow().iter() {
        assert!(q.west_deg >= -180.0 && q.east_deg <= 180.0, "{q:?}");
    }
}

#[test]
fn second_departure_asks_nothing_new() {
    let mut sea = TestCharts::open();
    sea.rocks.push((ll(10.2, 60.2), 0.2));
    let kept = BlockCache::new();
    let through = KeptBlocks {
        inner: &sea,
        kept: &kept,
    };
    let legs = [
        (ll(10.1, 60.1), ll(10.3, 60.3)),
        (ll(10.1, 60.1), ll(10.1, 60.6)),
    ];
    let first: Vec<LegSays> = {
        let mut c = chart(&through);
        legs.map(|(a, b)| c.leg(a, b, true)).to_vec()
    };
    let asked = sea.masks.borrow().len();
    assert!(asked > 2 && kept.bytes() > 0);
    let mut c = chart(&through);
    assert_eq!(legs.map(|(a, b)| c.leg(a, b, true)).to_vec(), first);
    assert_eq!(sea.masks.borrow().len(), asked);
    // other options are another question
    let deeper = CheckOptions {
        min_depth_m: 4.0,
        ..OPTIONS
    };
    Chart::new(&through, deeper, false).leg(legs[0].0, legs[0].1, true);
    assert!(sea.masks.borrow().len() > asked);
}

#[test]
fn what_was_not_answered_is_not_kept() {
    let sea = TestCharts::open();
    sea.answer.set(Answer::Never);
    let kept = BlockCache::new();
    let through = KeptBlocks {
        inner: &sea,
        kept: &kept,
    };
    let (a, b) = (ll(10.1, 60.1), ll(10.1, 60.15));
    assert_eq!(chart(&through).leg(a, b, true), LegSays::NotAsked);
    assert_eq!(kept.bytes(), 0);
    sea.answer.set(Answer::Full);
    assert_eq!(chart(&through).leg(a, b, true), LegSays::Open);
}

#[test]
fn the_kept_blocks_are_bounded() {
    let sea = TestCharts::open();
    let kept = BlockCache::with_limit(2000);
    let through = KeptBlocks {
        inner: &sea,
        kept: &kept,
    };
    let mut c = chart(&through);
    c.leg(ll(10.1, 60.1), ll(10.1, 66.0), true);
    assert!(kept.bytes() > 0 && kept.bytes() <= 2000, "{}", kept.bytes());
    // the oldest went out first
    let asked = sea.masks.borrow().len();
    chart(&through).leg(ll(10.1, 65.9), ll(10.1, 66.0), true);
    assert_eq!(sea.masks.borrow().len(), asked);
    chart(&through).leg(ll(10.1, 60.1), ll(10.1, 60.2), true);
    assert_eq!(sea.masks.borrow().len(), asked + 1);
}

#[test]
fn circles_of_a_mark_are_not_remembered_for_the_next_leg() {
    let sea = TestCharts::open();
    let kept = BlockCache::new();
    let under = KeptBlocks {
        inner: &sea,
        kept: &kept,
    };
    let round = WithCircles {
        inner: &under,
        circles: vec![Circle {
            center: ll(10.1, 60.2),
            radius_nm: 0.5,
        }],
    };
    let (a, b) = (ll(10.1, 60.1), ll(10.1, 60.3));
    assert!(shut(chart(&round).leg(a, b, true)));
    assert_eq!(chart(&under).leg(a, b, true), LegSays::Open);
    assert!(shut(chart(&round).leg(a, b, true)));
}

#[test]
fn a_short_answer_is_no_answer() {
    let mut sea = TestCharts::open();
    sea.answer.set(Answer::Short);
    let legs = [
        Segment {
            from: ll(10.0, 60.0),
            to: ll(10.0, 60.1),
        },
        Segment {
            from: ll(10.0, 60.1),
            to: ll(10.1, 60.1),
        },
    ];
    assert_eq!(chart(&sea).exact(&legs), Err(Stop::NoAnswer));
    assert_eq!(sea.checks.borrow()[0], legs, "the legs as given");
    sea.answer.set(Answer::Never);
    assert_eq!(chart(&sea).exact(&legs), Err(Stop::NoAnswer));
    sea.answer.set(Answer::Full);
    sea.uncharted.push(Box4(10.05, 60.05, 10.2, 60.2));
    let got = chart(&sea).exact(&legs).unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].class, SegmentClass::Clear);
    assert_eq!(got[1].class, SegmentClass::Unknown);
}

#[test]
fn near_the_ends_the_exact_check_decides() {
    // a rock whose mask cells also hold clear water
    let mut sea = TestCharts::open();
    sea.rocks.push((ll(10.1005, 60.1005), 0.01));
    // passes 25 m off the rock, through its cell
    let (a, b) = (ll(10.10085, 60.097), ll(10.10085, 60.104));
    assert_eq!(sea.touches(&[a, b]), None);
    assert!(shut(chart(&sea).leg(a, b, true)), "shut away from the ends");
    assert!(sea.checks.borrow().is_empty());
    let mut c = chart(&sea);
    c.ends(a, ll(11.0, 61.0));
    assert_eq!(c.leg(a, b, true), LegSays::Open);
    assert_eq!(sea.checks.borrow().len(), 1);
    // without leave to ask, the exact check is not called either
    assert_eq!(c.leg(a, b, false), LegSays::NotAsked);
    assert_eq!(sea.checks.borrow().len(), 1);
    // it does not open what the exact check refuses, or does not answer
    let (d, e) = (ll(10.1005, 60.097), ll(10.1005, 60.104));
    assert!(shut(c.leg(d, e, true)));
    let mut c = chart(&sea);
    c.ends(a, b);
    assert_eq!(c.leg(a, b, false), LegSays::NotAsked);
    assert_eq!(c.leg(a, b, true), LegSays::Open);
    sea.answer.set(Answer::Short);
    // an answer had is kept, and the leg not asked about again
    let asked = sea.checks.borrow().len();
    assert_eq!(c.leg(a, b, true), LegSays::Open);
    assert_eq!(sea.checks.borrow().len(), asked);
    // another leg is asked about, and a short answer does not open it
    let (f, g) = (ll(10.10086, 60.097), ll(10.10086, 60.104));
    assert!(shut(c.leg(f, g, true)));
    assert_eq!(sea.checks.borrow().len(), asked + 1);
}

#[test]
fn unknown_follows_the_switch() {
    let mut sea = TestCharts::open();
    sea.uncharted.push(Box4(10.0, 60.0, 10.5, 60.5));
    let (a, b) = (ll(10.1, 60.1), ll(10.2, 60.2));
    assert_eq!(
        Chart::new(&sea, OPTIONS, false).leg(a, b, true),
        LegSays::Open
    );
    let says = Chart::new(&sea, OPTIONS, true).leg(a, b, true);
    assert!(
        matches!(says, LegSays::Shut { land: false, .. }),
        "{says:?}"
    );
}

#[test]
fn forget_near_asks_again() {
    let sea = TestCharts::open();
    let kept = BlockCache::new();
    let through = KeptBlocks {
        inner: &sea,
        kept: &kept,
    };
    let (a, b) = (ll(10.1, 60.1), ll(10.1, 60.2));
    let mut c = chart(&through);
    assert_eq!(c.leg(a, b, true), LegSays::Open);
    let asked = sea.masks.borrow().len();
    // the chart's own blocks and the kept ones are both dropped
    c.forget_near(a);
    assert_eq!(c.leg(a, b, true), LegSays::Open);
    assert_eq!(sea.masks.borrow().len(), asked, "still kept");
    kept.forget_near(a);
    c.forget_near(a);
    assert_eq!(kept.bytes(), 0);
    assert_eq!(c.leg(a, b, true), LegSays::Open);
    assert_eq!(sea.masks.borrow().len(), 2 * asked);
}

#[test]
fn far_from_the_hint_land_the_strip_does_not_ask() {
    let (a, b) = (ll(15.0, 65.0), ll(15.0, 66.0));
    let mut hint = HintGrid::over(a, b, 1.0);
    hint.measure(a, b);
    let sea = TestCharts::open();
    let mut c = chart(&sea);
    assert!(!c.wants(&hint, a, b));
    // until a failure there: then it is read, however far from land
    c.forget_near(ll(15.0, 65.5));
    assert!(c.wants(&hint, a, b));
    // by the coast it always is (off Mumbai)
    let (m, n) = (ll(18.9, 72.6), ll(18.9, 72.7));
    let mut coast = HintGrid::over(m, n, 1.0);
    coast.measure(m, n);
    assert!(chart(&sea).wants(&coast, m, n));
}

#[test]
fn closed_strait_closes_the_hint() {
    // the hint map has the Strait of Gibraltar open; the charts do not
    let (a, b) = (ll(35.95, -6.2), ll(36.0, -5.0));
    let mut charts = TestCharts::open();
    charts.coast = true;
    charts.walls.push(Box4(35.6, -5.62, 36.3, -5.56));
    let mut hint = HintGrid::over(a, b, 1.0);
    hint.measure(a, b);
    let before = hint.to_end_nm(a);
    assert!(before < 80.0, "{before}");
    let mut c = chart(&charts);
    let sketch = [a, ll(35.95, -5.6), b];
    let cells = follow(&hint, &mut c, &sketch, 0).unwrap();
    assert!(!cells.is_empty());
    assert_eq!(
        follow(&hint, &mut chart(&charts), &sketch, 0).unwrap(),
        cells
    );
    for &cell in &cells {
        hint.close(cell);
    }
    hint.measure(a, b);
    let after = hint.to_end_nm(a);
    assert!(after > 3.0 * before, "{before} {after}");
    // open water needs nothing closed
    charts.walls.clear();
    let mut hint = HintGrid::over(a, b, 1.0);
    hint.measure(a, b);
    assert_eq!(follow(&hint, &mut chart(&charts), &sketch, 0).unwrap(), []);
}

#[test]
fn charts_that_never_answer_close_nothing() {
    let sea = TestCharts::open();
    sea.answer.set(Answer::Never);
    let (a, b) = (ll(18.9, 72.6), ll(18.9, 72.7));
    let mut hint = HintGrid::over(a, b, 1.0);
    hint.measure(a, b);
    let got = follow(&hint, &mut chart(&sea), &[a, b], 0);
    assert_eq!(got, Ok(Vec::new()));
}

#[test]
fn a_winding_channel_stays_open() {
    // 0.1 nm wide, three right-angle bends, its middle on the middles of
    // the finest cells
    let line = vec![
        ll(10.1005, 60.0805),
        ll(10.1005, 60.1205),
        ll(10.1305, 60.1205),
        ll(10.1305, 60.1605),
        ll(10.1005, 60.1605),
        ll(10.1005, 60.2005),
    ];
    let mut charts = TestCharts::open();
    charts.channel = Some(Channel {
        area: Box4(10.0, 60.1, 10.25, 60.18),
        line: line.clone(),
        width_nm: 0.1,
    });
    let mut c = chart(&charts);
    for w in line.windows(2) {
        assert_eq!(charts.touches(w), None);
        assert_eq!(c.leg(w[0], w[1], true), LegSays::Open, "{w:?}");
    }
    assert!(shut(c.leg(line[0], line[2], true)), "no cutting the corner");
    let (a, b) = (line[0], line[5]);
    let mut hint = HintGrid::over(a, b, 1.0);
    hint.measure(a, b);
    assert_eq!(follow(&hint, &mut chart(&charts), &line, 0).unwrap(), []);
    // a straight sketch crosses the land, but water connects
    assert_eq!(follow(&hint, &mut chart(&charts), &[a, b], 0).unwrap(), []);
}

#[test]
fn odd_input_is_shut_not_a_panic() {
    let sea = TestCharts::open();
    let mut c = chart(&sea);
    let bad = [f64::NAN, f64::INFINITY, 1e300, -91.0];
    for v in bad {
        assert!(shut(c.leg(ll(v, 0.0), ll(1.0, 1.0), true)));
        assert!(shut(c.leg(ll(0.0, 0.0), ll(v, 1.0), true)));
    }
    assert!(shut(c.leg(ll(0.0, f64::NAN), ll(1.0, 1.0), true)));
    assert!(shut(c.leg(ll(89.0, 0.0), ll(89.0, 90.0), true)));
    assert_eq!(c.leg(ll(1.0, 1.0), ll(1.0, 1.0), true), LegSays::Open);
    let hint = HintGrid::over(ll(0.0, 0.0), ll(1.0, 1.0), 1.0);
    assert_eq!(follow(&hint, &mut c, &[], 0).unwrap(), []);
    assert_eq!(
        follow(&hint, &mut c, &[ll(f64::NAN, 0.0), ll(1.0, 1.0)], 7).unwrap(),
        []
    );
}

#[test]
#[ignore = "a timing, run by hand"]
fn time_of_a_held_leg() {
    let area = Box4(10.0, 60.0, 10.5, 60.5);
    let charts = TestCharts::strewn(3, area, 20, 5);
    let mut c = chart(&charts);
    let mut r = Rng(5);
    let legs: Vec<(LatLon, LatLon)> = (0..2000)
        .map(|_| {
            let a = ll(r.between(10.0, 10.5), r.between(60.0, 60.5));
            // about 0.5 nm, 300 s at 6 kn
            let b = ll(
                a.lat_deg + r.between(-0.008, 0.008),
                a.lon_deg + r.between(-0.008, 0.008),
            );
            (a, b)
        })
        .collect();
    for &(a, b) in &legs {
        c.leg(a, b, true);
    }
    for (name, scale) in [("0.5 nm", 1.0), ("5 nm", 10.0)] {
        let long: Vec<(LatLon, LatLon)> = legs
            .iter()
            .map(|&(a, b)| {
                let b = ll(
                    a.lat_deg + (b.lat_deg - a.lat_deg) * scale,
                    a.lon_deg + (b.lon_deg - a.lon_deg) * scale,
                );
                (a, b)
            })
            .collect();
        for &(a, b) in &long {
            c.leg(a, b, true);
        }
        let t = std::time::Instant::now();
        let mut n = 0;
        for _ in 0..200 {
            for &(a, b) in &long {
                std::hint::black_box(c.leg(a, b, false));
                n += 1;
            }
        }
        println!("{name}: {} ns a leg", t.elapsed().as_nanos() / n);
    }
}

/// Cells that lie across the edge of a chart are in doubt: they are no wall.
#[test]
fn the_edge_of_a_chart_can_be_crossed() {
    let mut charts = TestCharts::open();
    // (not on the lines of the cells)
    charts.uncharted.push(Box4(10.0, 64.3004, 20.0, 66.0));
    let (a, b) = (ll(15.02, 64.1), ll(15.03, 64.5));
    for (avoid, open) in [(false, true), (true, false)] {
        let mut chart = Chart::new(&charts, OPTIONS, avoid);
        assert_eq!(chart.leg(a, b, true) == LegSays::Open, open, "{avoid}");
    }
    // a wall as thin as an edge stays one
    charts.walls.push(Box4(10.0, 64.2, 20.0, 64.2001));
    let mut chart = Chart::new(&charts, OPTIONS, false);
    assert!(matches!(chart.leg(a, b, true), LegSays::Shut { .. }));
}
