// SPDX-License-Identifier: GPL-3.0-or-later
//! B3: weather from the field store (design §4.1). Which forecast is
//! picked, the area and time read, the grids copied once per run, and the
//! numbers the engine samples being the same as from the file they came
//! from.

use dhruva_plugin_sdk::dhruva::plugin::fields::{
    Bbox, FieldInfo, FieldLevel, FieldMeta, FieldQuantity, Grid as WitGrid, GridSet,
};
use dhruva_plugin_sdk::dhruva::plugin::types::HostError;
use isochrone::geo::LatLon;
use isochrone::weather::{Coverage, GridWeather, Weather};
use isochrone::wgrid::{Grid, Quantity};
use routing_plugin::fields::{
    FieldSource, FieldWeather, Limits, Want, WeatherProblem, grid_set_from_wgrid, pick_wind,
    read_area, uniform_wind, wgrid_from_grid_set, wind_choices,
};
use std::cell::RefCell;

const H: i64 = 3_600_000;
const MIB: u64 = 1024 * 1024;
const T0: i64 = 1_798_761_600_000; // 2027-01-01 00:00 UTC

fn ll(lat: f64, lon: f64) -> LatLon {
    LatLon {
        lat_deg: lat,
        lon_deg: lon,
    }
}

fn bbox(s: f64, w: f64, n: f64, e: f64) -> Bbox {
    Bbox {
        south_deg: s,
        west_deg: w,
        north_deg: n,
        east_deg: e,
    }
}

#[allow(clippy::too_many_arguments)]
fn info(
    id: &str,
    publisher: &str,
    dataset: &str,
    quantity: FieldQuantity,
    level: FieldLevel,
    run_time_ms: i64,
    valid: &[i64],
    area: Bbox,
) -> FieldInfo {
    FieldInfo {
        id: id.into(),
        publisher: publisher.into(),
        meta: FieldMeta {
            dataset: dataset.into(),
            quantity,
            level,
            part: 0,
            run_time_ms,
            valid_times_ms: valid.to_vec(),
            source: format!("model of {dataset}"),
        },
        area,
        columns: 3,
        rows: 2,
        shown: false,
    }
}

fn wind10(id: &str, dataset: &str, run: i64, area: Bbox) -> FieldInfo {
    info(
        id,
        "org.dhruva.weather",
        dataset,
        FieldQuantity::WindMps,
        FieldLevel::HeightM(10.0),
        run,
        &[T0, T0 + 3 * H, T0 + 6 * H],
        area,
    )
}

fn brittany() -> Bbox {
    bbox(45.0, -10.0, 55.0, 0.0)
}

// ---------------------------------------------------------------- grids

/// A 3-column, 2-row wind grid with a different number in every place:
/// u = 10·step + 1.., v = u + 100.
fn small_wind() -> Grid {
    let mut values = Vec::new();
    for step in 0..2 {
        for comp in 0..2 {
            // row 0 is the SOUTH row in a .wgrid
            for row in 0..2 {
                for col in 0..3 {
                    values.push((step * 1000 + comp * 100 + row * 10 + col) as f32);
                }
            }
        }
    }
    Grid::new(
        Quantity::Wind,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        vec![T0, T0 + 3 * H],
        values,
    )
    .unwrap()
}

#[test]
fn a_field_grid_has_the_north_row_first_and_u_before_v() {
    let set = grid_set_from_wgrid(&small_wind(), T0 - H);
    assert_eq!(set.valid_times_ms, [T0, T0 + 3 * H]);
    let g = &set.grids[0];
    assert_eq!((g.columns, g.rows), (3, 2));
    assert_eq!(
        (
            g.area.south_deg,
            g.area.west_deg,
            g.area.north_deg,
            g.area.east_deg
        ),
        (50.0, -5.0, 51.0, -3.0)
    );
    // u: north row (row 1 of the file) first, then the south row; then v
    assert_eq!(
        g.values,
        [
            10.0, 11.0, 12.0, 0.0, 1.0, 2.0, 110.0, 111.0, 112.0, 100.0, 101.0, 102.0
        ]
    );
}

#[test]
fn a_wgrid_goes_to_a_field_and_back_unchanged() {
    let g = small_wind();
    let set = grid_set_from_wgrid(&g, T0 - H);
    assert_eq!(wgrid_from_grid_set(&set, Quantity::Wind).unwrap(), g);
}

#[test]
fn a_scalar_quantity_has_one_block_and_nan_survives() {
    let g = Grid::new(
        Quantity::WaveHeight,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        vec![T0],
        vec![1.0, 2.0, f32::NAN, 4.0, 5.0, 6.0],
    )
    .unwrap();
    let set = grid_set_from_wgrid(&g, T0);
    assert_eq!(set.grids[0].values[..3], [4.0, 5.0, 6.0]);
    let back = wgrid_from_grid_set(&set, Quantity::WaveHeight).unwrap();
    assert!(back.values[2].is_nan());
    assert_eq!(back.values[..2], [1.0, 2.0]);
}

#[test]
fn a_grid_set_with_the_wrong_number_of_values_is_an_error_not_a_panic() {
    let mut set = grid_set_from_wgrid(&small_wind(), T0);
    set.grids[0].values.pop();
    assert!(wgrid_from_grid_set(&set, Quantity::Wind).is_err());
}

// ---------------------------------------------------------------- which forecast

#[test]
fn with_nothing_on_the_chart_the_newest_run_is_used_whatever_the_order() {
    let f = [
        wind10("a", "gfs-06", T0, brittany()),
        wind10("b", "gfs-12", T0 + 6 * H, brittany()),
        wind10("c", "gfs-00", T0 - 6 * H, brittany()),
    ];
    let c = wind_choices(&f, ll(50.0, -5.0));
    let ids: Vec<_> = c.iter().map(|c| c.field_id.as_str()).collect();
    assert_eq!(ids, ["b", "a", "c"], "newest first, all listed");
    assert_eq!(pick_wind(&c, None).unwrap().field_id, "b");
}

fn on_chart(mut f: FieldInfo) -> FieldInfo {
    f.shown = true;
    f
}

/// The same model (source) as `wind10` gives for this dataset.
fn gusts(id: &str, dataset: &str, run: i64) -> FieldInfo {
    info(
        id,
        "org.dhruva.weather",
        dataset,
        FieldQuantity::GustMps,
        FieldLevel::HeightM(10.0),
        run,
        &[run, run + 6 * H],
        brittany(),
    )
}

fn marked(f: &[FieldInfo]) -> Vec<(String, bool)> {
    wind_choices(f, ll(50.0, -5.0))
        .into_iter()
        .map(|c| (c.field_id, c.on_chart))
        .collect()
}

#[test]
fn a_wind_on_the_chart_is_marked_and_nothing_is_while_weather_is_hidden() {
    let a = wind10("a", "gfs", T0, brittany());
    let b = wind10("b", "icon", T0 + 6 * H, brittany());
    assert_eq!(
        marked(&[on_chart(a.clone()), b.clone()]),
        [("a".to_string(), true), ("b".to_string(), false)]
    );
    // weather hidden: the host says nothing is shown
    assert_eq!(
        marked(&[b, a]),
        [("b".to_string(), false), ("a".to_string(), false)]
    );
}

#[test]
fn gusts_on_the_chart_still_picks_that_models_wind() {
    let f = [
        wind10("newer", "icon", T0 + 6 * H, brittany()),
        wind10("w", "gfs", T0, brittany()),
        on_chart(gusts("g", "gfs", T0)),
    ];
    assert_eq!(
        marked(&f),
        [("w".to_string(), true), ("newer".to_string(), false)]
    );
}

#[test]
fn the_shown_wind_is_used_whatever_the_order() {
    let f = [
        wind10("newer", "icon", T0 + 6 * H, brittany()),
        on_chart(wind10("shown", "gfs", T0, brittany())),
    ];
    assert_eq!(
        marked(&f),
        [("shown".to_string(), true), ("newer".to_string(), false)]
    );
}

#[test]
fn a_shown_older_run_beats_a_newer_hidden_one_of_the_same_model() {
    let f = [
        wind10("new", "gfs", T0 + 6 * H, brittany()),
        on_chart(wind10("old", "gfs", T0, brittany())),
    ];
    assert_eq!(
        marked(&f),
        [("old".to_string(), true), ("new".to_string(), false)]
    );
}

#[test]
fn another_publishers_model_of_the_same_name_is_not_on_the_chart() {
    let mut other = wind10("o", "gfs", T0, brittany());
    other.publisher = "org.example.other".into();
    let f = [on_chart(gusts("g", "gfs", T0)), other];
    assert_eq!(marked(&f), [("o".to_string(), false)]);
}

#[test]
fn an_older_run_under_a_newer_one_of_the_same_model_is_not_the_charts() {
    // the chart draws the newest run of a model where the two overlap
    let f = [
        on_chart(wind10("new", "gfs", T0 + 6 * H, brittany())),
        on_chart(wind10("old", "gfs", T0, brittany())),
    ];
    assert_eq!(
        marked(&f),
        [("new".to_string(), true), ("old".to_string(), false)]
    );
}

#[test]
fn a_field_that_does_not_cover_the_start_is_not_a_choice() {
    let f = [
        wind10("far", "gfs-12", T0 + 6 * H, bbox(10.0, -10.0, 20.0, 0.0)),
        wind10("near", "gfs-06", T0, brittany()),
    ];
    let c = wind_choices(&f, ll(50.0, -5.0));
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].field_id, "near");
}

#[test]
fn only_wind_at_ten_metres_counts() {
    let mut high = wind10("hi", "x", T0, brittany());
    high.meta.level = FieldLevel::HeightM(100.0);
    let mut surf = wind10("surf", "y", T0, brittany());
    surf.meta.level = FieldLevel::Surface;
    let gust = info(
        "g",
        "p",
        "z",
        FieldQuantity::GustMps,
        FieldLevel::HeightM(10.0),
        T0,
        &[T0],
        brittany(),
    );
    assert!(wind_choices(&[high, surf, gust], ll(50.0, -5.0)).is_empty());
}

#[test]
fn the_eastern_part_of_a_split_field_is_not_read_for_now() {
    let mut east = wind10("east", "gfs", T0, bbox(45.0, -180.0, 55.0, -170.0));
    east.meta.part = 1;
    assert!(wind_choices(&[east], ll(50.0, -175.0)).is_empty());
}

#[test]
fn two_publishers_are_both_listed_with_model_and_run() {
    let mut other = wind10("o", "ecmwf-00", T0 - 6 * H, brittany());
    other.publisher = "org.example.other".into();
    other.meta.source = "ECMWF IFS 0.25°".into();
    let f = [wind10("w", "gfs-06", T0, brittany()), other];
    let c = wind_choices(&f, ll(50.0, -5.0));
    assert_eq!(c.len(), 2, "no silent winner: the panel shows both");
    assert_eq!(c[1].publisher, "org.example.other");
    assert_eq!(c[1].source, "ECMWF IFS 0.25°");
    assert_eq!(c[1].run_time_ms, T0 - 6 * H);
    assert_eq!(c[0].last_valid_ms, T0 + 6 * H);
}

#[test]
fn a_pinned_choice_still_wins() {
    let f = [
        wind10("first", "gfs-12", T0 + 6 * H, brittany()),
        wind10("second", "gfs-00", T0 - 6 * H, brittany()),
    ];
    let c = wind_choices(&f, ll(50.0, -5.0));
    assert_eq!(pick_wind(&c, Some("second")).unwrap().field_id, "second");
}

#[test]
fn a_choice_that_is_gone_is_a_problem_and_not_a_silent_fallback() {
    let f = [wind10("new", "gfs-12", T0, brittany())];
    let c = wind_choices(&f, ll(50.0, -5.0));
    let e = pick_wind(&c, Some("old")).unwrap_err();
    assert!(matches!(e, WeatherProblem::ChoiceGone(_)), "{e:?}");
}

#[test]
fn no_wind_over_the_start_says_what_the_design_says() {
    let c = wind_choices(&[], ll(50.0, -5.0));
    let e = pick_wind(&c, None).unwrap_err();
    assert_eq!(e.to_string(), "No wind forecast here: download or open one");
}

// ---------------------------------------------------------------- area

#[test]
fn the_area_is_the_box_grown_by_the_distance_on_each_side() {
    // 60 nm due east at 50°N: 1° of latitude is 60 nm
    let (a, clipped) = read_area(ll(50.0, -5.0), ll(50.0, -3.4)).unwrap();
    assert!(!clipped);
    assert!((a.south_deg - (50.0 - 1.0)).abs() < 0.05, "{a:?}");
    assert!((a.north_deg - (50.0 + 1.0)).abs() < 0.05, "{a:?}");
    // east–west the same distance is wider in degrees
    assert!(a.west_deg < -5.0 - 1.4, "{a:?}");
    assert!(a.east_deg > -3.4 + 1.4, "{a:?}");
}

#[test]
fn the_growth_is_never_more_than_20_degrees() {
    let (a, _) = read_area(ll(10.0, -60.0), ll(10.0, -20.0)).unwrap();
    assert!((a.south_deg - -10.0).abs() < 1e-9, "{a:?}");
    assert!((a.north_deg - 30.0).abs() < 1e-9, "{a:?}");
    assert!((a.west_deg - -80.0).abs() < 1e-9, "{a:?}");
    assert!((a.east_deg - 0.0).abs() < 1e-9, "{a:?}");
}

#[test]
fn the_area_is_cut_at_the_poles_and_at_180_and_says_so() {
    let (a, clipped) = read_area(ll(85.0, 170.0), ll(86.0, 175.0)).unwrap();
    assert!(clipped);
    assert!(a.north_deg <= 90.0 && a.east_deg <= 180.0);
}

#[test]
fn a_passage_across_180_is_refused_for_now() {
    let e = read_area(ll(10.0, 179.0), ll(10.0, -179.0)).unwrap_err();
    assert!(matches!(e, WeatherProblem::Crosses180), "{e:?}");
}

// ---------------------------------------------------------------- reading

struct FakeSource {
    fields: Vec<FieldInfo>,
    sets: Vec<(String, GridSet)>,
    reads: RefCell<Vec<(String, Bbox, i64, i64)>>,
    fail: Option<HostError>,
}

impl FakeSource {
    fn new(fields: Vec<FieldInfo>, sets: Vec<(&str, GridSet)>) -> FakeSource {
        FakeSource {
            fields,
            sets: sets.into_iter().map(|(i, s)| (i.to_string(), s)).collect(),
            reads: RefCell::new(Vec::new()),
            fail: None,
        }
    }
}

impl FieldSource for FakeSource {
    fn list_fields(&self) -> Result<Vec<FieldInfo>, HostError> {
        Ok(self.fields.clone())
    }
    fn read_grid(
        &self,
        id: &str,
        area: Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<GridSet, HostError> {
        self.reads
            .borrow_mut()
            .push((id.to_string(), area, from_ms, to_ms));
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        self.sets
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, s)| s.clone())
            .ok_or(HostError::InvalidInput("no such field".into()))
    }
}

fn wind_source() -> FakeSource {
    let g = small_wind();
    let set = grid_set_from_wgrid(&g, T0 - 6 * H);
    let f = info(
        "w1",
        "org.dhruva.weather",
        "gfs-00",
        FieldQuantity::WindMps,
        FieldLevel::HeightM(10.0),
        T0 - 6 * H,
        &[T0, T0 + 3 * H],
        bbox(50.0, -5.0, 51.0, -3.0),
    );
    FakeSource::new(vec![f], vec![("w1", set)])
}

const NO_EXTRAS: Want = Want {
    currents: false,
    waves: false,
};

#[test]
fn the_wind_is_read_once_from_departure_to_the_end_of_the_forecast() {
    let src = wind_source();
    let w = FieldWeather::load(
        &src,
        ll(50.2, -4.5),
        ll(50.6, -3.5),
        T0 + H,
        NO_EXTRAS,
        None,
    )
    .unwrap();
    let reads = src.reads.borrow();
    assert_eq!(reads.len(), 1, "one copy per run");
    assert_eq!(reads[0].0, "w1");
    assert_eq!((reads[0].2, reads[0].3), (T0 + H, T0 + 3 * H));
    assert_eq!(w.used, ["w1"]);
    assert_eq!(w.wind.dataset, "gfs-00");
}

#[test]
fn the_engine_samples_the_same_numbers_as_from_the_file() {
    let src = wind_source();
    let w = FieldWeather::load(&src, ll(50.2, -4.5), ll(50.6, -3.5), T0, NO_EXTRAS, None).unwrap();
    let direct = GridWeather::new(small_wind()).unwrap();
    for (lat, lon, t) in [
        (50.0, -5.0, T0),
        (50.5, -4.0, T0 + H),
        (50.9, -3.1, T0 + 2 * H),
        (50.3, -4.7, T0 + 3 * H),
    ] {
        let at = ll(lat, lon);
        let (a, b) = (
            w.wind_polar(at, t).unwrap(),
            direct.wind_polar(at, t).unwrap(),
        );
        assert_eq!(
            (a.0.to_bits(), a.1.to_bits()),
            (b.0.to_bits(), b.1.to_bits()),
            "{lat} {lon} {t}"
        );
    }
    assert_eq!(w.covers(T0, false), Coverage::Covered);
    assert_eq!(w.covers(T0 + 4 * H, false), Coverage::After);
}

#[test]
fn currents_are_read_only_when_asked_for_and_from_the_same_dataset_first() {
    let mut src = wind_source();
    let cur = Grid::new(
        Quantity::Current,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        vec![T0, T0 + 3 * H],
        vec![0.1; 24],
    )
    .unwrap();
    let area = bbox(50.0, -5.0, 51.0, -3.0);
    let mk = |id: &str, dataset: &str, run: i64| {
        info(
            id,
            "org.dhruva.weather",
            dataset,
            FieldQuantity::CurrentMps,
            FieldLevel::Surface,
            run,
            &[T0, T0 + 3 * H],
            area,
        )
    };
    // a newer current from another dataset, and one from the wind's own
    src.fields.push(mk("c-new", "rtofs", T0 + 12 * H));
    src.fields.push(mk("c-same", "gfs-00", T0 - 6 * H));
    for id in ["c-new", "c-same"] {
        src.sets.push((id.into(), grid_set_from_wgrid(&cur, T0)));
    }
    // not asked for: not read
    FieldWeather::load(&src, ll(50.2, -4.5), ll(50.6, -3.5), T0, NO_EXTRAS, None).unwrap();
    assert_eq!(src.reads.borrow().len(), 1);
    src.reads.borrow_mut().clear();
    let w = FieldWeather::load(
        &src,
        ll(50.2, -4.5),
        ll(50.6, -3.5),
        T0,
        Want {
            currents: true,
            waves: false,
        },
        None,
    )
    .unwrap();
    assert_eq!(w.used, ["w1", "c-same"]);
    assert!(w.current(ll(50.5, -4.0), T0).is_some());
}

#[test]
fn a_current_that_does_not_cover_the_departure_is_no_current() {
    let mut src = wind_source();
    let cur = Grid::new(
        Quantity::Current,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        vec![T0 + 24 * H, T0 + 27 * H],
        vec![0.1; 24],
    )
    .unwrap();
    let area = bbox(50.0, -5.0, 51.0, -3.0);
    // newer, but it starts a day after the departure
    src.fields.push(info(
        "c-late",
        "org.dhruva.weather",
        "gfs-00",
        FieldQuantity::CurrentMps,
        FieldLevel::Surface,
        T0,
        &[T0 + 24 * H, T0 + 27 * H],
        area,
    ));
    src.sets
        .push(("c-late".into(), grid_set_from_wgrid(&cur, T0)));
    let want = Want {
        currents: true,
        waves: false,
    };
    let load = |src: &FakeSource| {
        FieldWeather::load(src, ll(50.2, -4.5), ll(50.6, -3.5), T0, want, None).unwrap()
    };
    let w = load(&src);
    assert!(w.current(ll(50.5, -4.0), T0).is_none());
    assert_eq!(w.used, ["w1"], "a current that was not used is not listed");
    assert!(w.no_currents, "the job turns this into a warning");
    // an older run that does cover the departure is used instead
    let cover = Grid::new(
        Quantity::Current,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        vec![T0, T0 + 3 * H],
        vec![0.1; 24],
    )
    .unwrap();
    src.fields.push(info(
        "c-now",
        "org.dhruva.weather",
        "rtofs",
        FieldQuantity::CurrentMps,
        FieldLevel::Surface,
        T0 - 24 * H,
        &[T0, T0 + 3 * H],
        area,
    ));
    src.sets
        .push(("c-now".into(), grid_set_from_wgrid(&cover, T0)));
    let w = load(&src);
    assert_eq!(w.used, ["w1", "c-now"]);
    assert!(!w.no_currents);
}

#[test]
fn a_current_that_ended_before_the_departure_is_no_current() {
    let mut src = wind_source();
    let old = Grid::new(
        Quantity::Current,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        vec![T0 - 12 * H, T0 - 9 * H],
        vec![0.1; 24],
    )
    .unwrap();
    // the newest run of its dataset, but it ended 9 h before the departure
    src.fields.push(info(
        "c-over",
        "org.dhruva.weather",
        "gfs-00",
        FieldQuantity::CurrentMps,
        FieldLevel::Surface,
        T0 - 12 * H,
        &[T0 - 12 * H, T0 - 9 * H],
        bbox(50.0, -5.0, 51.0, -3.0),
    ));
    src.sets
        .push(("c-over".into(), grid_set_from_wgrid(&old, T0)));
    let w = FieldWeather::load(
        &src,
        ll(50.2, -4.5),
        ll(50.6, -3.5),
        T0,
        Want {
            currents: true,
            waves: false,
        },
        None,
    )
    .unwrap();
    assert!(w.current(ll(50.5, -4.0), T0).is_none());
    assert_eq!(w.used, ["w1"], "a run that ended is not used");
    assert!(w.no_currents, "and the result says No currents");
}

#[test]
fn no_waves_in_the_forecast_is_a_note_not_an_error() {
    let src = wind_source();
    let w = FieldWeather::load(
        &src,
        ll(50.2, -4.5),
        ll(50.6, -3.5),
        T0,
        Want {
            currents: false,
            waves: true,
        },
        None,
    )
    .unwrap();
    assert!(w.waves(ll(50.5, -4.0), T0).is_none());
    assert!(
        w.notes.iter().any(|n| n.contains("No wave data")),
        "{:?}",
        w.notes
    );
}

#[test]
fn waves_need_both_height_and_direction() {
    let mut src = wind_source();
    let area = bbox(50.0, -5.0, 51.0, -3.0);
    let hs = Grid::new(
        Quantity::WaveHeight,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        vec![T0, T0 + 3 * H],
        vec![1.5; 12],
    )
    .unwrap();
    let dir = Grid::new(
        Quantity::WaveDirection,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        vec![T0, T0 + 3 * H],
        vec![270.0; 12],
    )
    .unwrap();
    let mk = |id: &str, q: FieldQuantity| {
        info(
            id,
            "org.dhruva.weather",
            "gfs-00",
            q,
            FieldLevel::Surface,
            T0 - 6 * H,
            &[T0, T0 + 3 * H],
            area,
        )
    };
    src.fields.push(mk("hs", FieldQuantity::WaveHeightM));
    src.sets.push(("hs".into(), grid_set_from_wgrid(&hs, T0)));
    let want = Want {
        currents: false,
        waves: true,
    };
    // height only: no waves
    let w = FieldWeather::load(&src, ll(50.2, -4.5), ll(50.6, -3.5), T0, want, None).unwrap();
    assert!(w.waves(ll(50.5, -4.0), T0).is_none());
    // add the direction: waves
    src.fields
        .push(mk("dir", FieldQuantity::WaveDirMeanFromDeg));
    src.sets.push(("dir".into(), grid_set_from_wgrid(&dir, T0)));
    let w = FieldWeather::load(&src, ll(50.2, -4.5), ll(50.6, -3.5), T0, want, None).unwrap();
    let v = w.waves(ll(50.5, -4.0), T0).unwrap();
    assert!(
        (v.hs_m - 1.5).abs() < 1e-6 && (v.dir_from_deg - 270.0).abs() < 1e-6,
        "{v:?}"
    );
    assert_eq!(w.used, ["w1", "hs", "dir"]);
}

#[test]
fn a_failed_read_is_a_plain_problem() {
    let mut src = wind_source();
    src.fail = Some(HostError::Busy);
    let e = FieldWeather::load(&src, ll(50.2, -4.5), ll(50.6, -3.5), T0, NO_EXTRAS, None)
        .err()
        .unwrap();
    assert!(matches!(e, WeatherProblem::Read(_)), "{e:?}");
    assert!(e.to_string().contains("busy"), "{e}");
}

#[test]
fn a_forecast_that_starts_after_the_departure_is_still_read() {
    // `covers` then says Before and the run says why
    let src = wind_source();
    let w = FieldWeather::load(
        &src,
        ll(50.2, -4.5),
        ll(50.6, -3.5),
        T0 - 5 * H,
        NO_EXTRAS,
        None,
    )
    .unwrap();
    assert_eq!(w.covers(T0 - 5 * H, false), Coverage::Before);
}

#[allow(dead_code)]
fn _types(_: WitGrid) {}

// ------------------------------------------------------- review fixes

/// A source with wind over the departure and wave fields (height, and
/// direction unless `with_dir` is false) that are valid from `wave_from`.
fn wave_source(wave_from: i64, with_dir: bool) -> FakeSource {
    let mut src = wind_source();
    let area = bbox(50.0, -5.0, 51.0, -3.0);
    let times = vec![wave_from, wave_from + 3 * H];
    let hs = Grid::new(
        Quantity::WaveHeight,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        times.clone(),
        vec![1.5; 12],
    )
    .unwrap();
    let dir = Grid::new(
        Quantity::WaveDirection,
        [50.0, -5.0, 51.0, -3.0],
        3,
        2,
        times.clone(),
        vec![270.0; 12],
    )
    .unwrap();
    let mk = |id: &str, q: FieldQuantity| {
        info(
            id,
            "org.dhruva.weather",
            "gfs-00",
            q,
            FieldLevel::Surface,
            T0 - 6 * H,
            &times,
            area,
        )
    };
    src.fields.push(mk("hs", FieldQuantity::WaveHeightM));
    src.sets.push(("hs".into(), grid_set_from_wgrid(&hs, T0)));
    if with_dir {
        src.fields
            .push(mk("dir", FieldQuantity::WaveDirMeanFromDeg));
        src.sets.push(("dir".into(), grid_set_from_wgrid(&dir, T0)));
    }
    src
}

const WAVES: Want = Want {
    currents: false,
    waves: true,
};

fn load_waves(src: &FakeSource, departure_ms: i64) -> FieldWeather {
    FieldWeather::load(
        src,
        ll(50.2, -4.5),
        ll(50.6, -3.5),
        departure_ms,
        WAVES,
        None,
    )
    .unwrap()
}

#[test]
fn a_wave_forecast_that_does_not_cover_the_departure_is_no_waves() {
    // waves for the day after; the run leaves now
    let src = wave_source(T0 + 24 * H, true);
    let w = load_waves(&src, T0);
    assert!(w.waves(ll(50.5, -4.0), T0).is_none());
    assert_eq!(w.used, ["w1"], "a field that was not used is not listed");
    assert!(
        w.notes
            .iter()
            .any(|n| n.contains("No wave data at departure")),
        "{:?}",
        w.notes
    );
    // the same fields, covering the departure, are used
    let src = wave_source(T0, true);
    let w = load_waves(&src, T0);
    assert!(w.waves(ll(50.5, -4.0), T0).is_some());
    assert_eq!(w.used, ["w1", "hs", "dir"]);
}

#[test]
fn a_wave_forecast_that_covers_the_departure_wins_over_a_newer_one_that_does_not() {
    let mut src = wave_source(T0, true);
    // a newer run of the same dataset that starts a day later
    let mut late = src.fields.iter().find(|f| f.id == "hs").unwrap().clone();
    late.id = "hs-late".into();
    late.meta.run_time_ms = T0;
    late.meta.valid_times_ms = vec![T0 + 24 * H, T0 + 27 * H];
    src.fields.push(late);
    let w = load_waves(&src, T0);
    assert_eq!(w.used, ["w1", "hs", "dir"]);
}

#[test]
fn waves_with_height_but_no_direction_say_the_direction_is_missing() {
    let src = wave_source(T0, false);
    let w = load_waves(&src, T0);
    assert!(w.waves(ll(50.5, -4.0), T0).is_none());
    assert_eq!(w.used, ["w1"]);
    assert!(
        w.notes.iter().any(|n| n.contains("direction missing")),
        "{:?}",
        w.notes
    );
    assert!(
        w.notes.iter().all(|n| n.split_whitespace().count() <= 6),
        "{:?}",
        w.notes
    );
}

#[test]
fn the_weather_bytes_are_counted() {
    let src = wind_source();
    let w = FieldWeather::load(&src, ll(50.2, -4.5), ll(50.6, -3.5), T0, NO_EXTRAS, None).unwrap();
    // 2 steps × u,v × 3 × 2 points × 4 bytes
    assert_eq!(w.bytes, 2 * 2 * 3 * 2 * 4);
}

#[test]
fn the_read_stops_at_the_longest_passage_the_settings_allow() {
    let src = wind_source();
    FieldWeather::load_within(
        &src,
        ll(50.2, -4.5),
        ll(50.6, -3.5),
        T0,
        NO_EXTRAS,
        None,
        Limits {
            until_ms: T0 + H,
            budget_bytes: 100 * MIB,
        },
    )
    .unwrap();
    assert_eq!(src.reads.borrow()[0].3, T0 + H);
    // a passage longer than the forecast reads the whole forecast
    let src = wind_source();
    FieldWeather::load_within(
        &src,
        ll(50.2, -4.5),
        ll(50.6, -3.5),
        T0,
        NO_EXTRAS,
        None,
        Limits {
            until_ms: T0 + 100 * H,
            budget_bytes: 100 * MIB,
        },
    )
    .unwrap();
    assert_eq!(src.reads.borrow()[0].3, T0 + 3 * H);
}

/// The 40° × 70° box at 0.25° with 241 hourly steps, wind only; nothing
/// can be read from it.
fn giant_wind_source() -> FakeSource {
    let times: Vec<i64> = (0..241).map(|i| T0 - 6 * H + i * H).collect();
    let mut f = info(
        "big",
        "org.dhruva.weather",
        "gfs-00",
        FieldQuantity::WindMps,
        FieldLevel::HeightM(10.0),
        T0,
        &times,
        bbox(10.0, -50.0, 50.0, 20.0),
    );
    f.columns = 281;
    f.rows = 161;
    FakeSource::new(vec![f], vec![])
}

#[test]
fn a_read_that_would_pass_the_budget_is_too_big_before_it_is_made() {
    let src = giant_wind_source();
    let e = FieldWeather::load_within(
        &src,
        ll(30.0, -30.0),
        ll(35.0, -10.0),
        T0,
        NO_EXTRAS,
        None,
        Limits {
            until_ms: i64::MAX,
            budget_bytes: 100 * MIB,
        },
    )
    .err()
    .expect("too big");
    match &e {
        WeatherProblem::TooBig {
            needed_bytes,
            limit_bytes,
            wind,
            ..
        } => {
            assert_eq!(*limit_bytes, 100 * MIB);
            assert!(*needed_bytes > 100 * MIB, "{needed_bytes}");
            assert_eq!(
                wind.field_id, "big",
                "the panel can still name the forecast"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(src.reads.borrow().is_empty(), "nothing was copied");
    assert!(e.to_string().contains("Too big"), "{e}");
}

#[test]
fn a_shorter_time_window_makes_the_same_read_fit() {
    let src = giant_wind_source();
    // 81 steps of the 241: about 29 MB, 58 MB while it is converted
    let e = FieldWeather::load_within(
        &src,
        ll(30.0, -30.0),
        ll(35.0, -10.0),
        T0,
        NO_EXTRAS,
        None,
        Limits {
            until_ms: T0 + 80 * H,
            budget_bytes: 100 * MIB,
        },
    )
    .err()
    .expect("the fake has no grid to give");
    // it got as far as reading
    assert!(matches!(e, WeatherProblem::Read(_)), "{e:?}");
    assert_eq!(src.reads.borrow().len(), 1);
    assert_eq!(src.reads.borrow()[0].3, T0 + 80 * H);
}

#[test]
fn currents_and_waves_count_too() {
    // wind alone fits in 60 MiB; wind with a current of the same size does not
    let mut src = giant_wind_source();
    let mut cur = src.fields[0].clone();
    cur.id = "cur".into();
    cur.meta.quantity = FieldQuantity::CurrentMps;
    cur.meta.level = FieldLevel::Surface;
    src.fields.push(cur);
    let limits = Limits {
        until_ms: T0 + 80 * H,
        budget_bytes: 60 * MIB,
    };
    let want = Want {
        currents: true,
        waves: false,
    };
    // wind 22 MiB + current 44 MiB (two copies while it is converted)
    let e = FieldWeather::load_within(
        &src,
        ll(30.0, -30.0),
        ll(35.0, -10.0),
        T0,
        want,
        None,
        limits,
    )
    .err()
    .unwrap();
    assert!(matches!(e, WeatherProblem::TooBig { .. }), "{e:?}");
    assert!(src.reads.borrow().is_empty());
}

#[test]
fn a_grid_set_is_turned_into_the_engine_grid_by_value_with_the_same_numbers() {
    use routing_plugin::fields::grid_from_set;
    let set = grid_set_from_wgrid(&small_wind(), T0 - H);
    let a = wgrid_from_grid_set(&set, Quantity::Wind).unwrap();
    let b = grid_from_set(set, Quantity::Wind).unwrap();
    assert_eq!(a, b);
}

#[test]
fn the_new_host_errors_are_said_in_plain_words() {
    for (e, want) in [
        (HostError::Offline, "no internet"),
        (HostError::TimedOut, "took too long"),
        (HostError::NoRoom, "no room"),
        (HostError::NotFound, "no such file"),
    ] {
        let f = wind10("w", "gfs", T0, brittany());
        let mut src = FakeSource::new(vec![f], Vec::new());
        src.fail = Some(e);
        let got = FieldWeather::load(
            &src,
            ll(50.0, -5.0),
            ll(50.0, -4.0),
            T0,
            Want {
                currents: false,
                waves: false,
            },
            None,
        );
        let text = got.err().expect("a problem").to_string();
        assert!(text.contains(want), "{text}");
    }
}

// ---------------------------------------------------------------- wind by hand

fn hand(tws_kn: f64, from_deg: f64) -> GridWeather {
    let area = bbox(45.0, -10.0, 55.0, 0.0);
    GridWeather::new(uniform_wind(area, T0, T0 + 144 * H, tws_kn, from_deg)).unwrap()
}

#[test]
fn hand_wind_is_the_same_everywhere_and_always() {
    let w = hand(15.0, 225.0);
    // from the south-west: it blows to the north-east
    let want = 15.0 * 1852.0 / 3600.0 * std::f64::consts::FRAC_1_SQRT_2;
    for (at, t) in [
        (ll(45.0, -10.0), T0),
        (ll(50.0, -5.0), T0 + 71 * H + 17),
        (ll(55.0, 0.0), T0 + 144 * H),
    ] {
        let (u, v) = w.wind(at, t).expect("inside");
        assert!(
            (u - want).abs() < 0.01 && (v - want).abs() < 0.01,
            "{u} {v}"
        );
    }
}

#[test]
fn hand_wind_from_350_and_10_does_not_turn_the_wrong_way() {
    // both blow southwards, one a little east, one a little west
    let (u350, v350) = hand(10.0, 350.0).wind(ll(50.0, -5.0), T0).unwrap();
    let (u10, v10) = hand(10.0, 10.0).wind(ll(50.0, -5.0), T0).unwrap();
    assert!(u350 > 0.0 && u10 < 0.0 && v350 < 0.0 && v10 < 0.0);
}
