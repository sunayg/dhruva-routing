// SPDX-License-Identifier: GPL-3.0-or-later
//! R6: was the way checked? A route never reads as clear where it was not
//! looked at.

mod common;

use common::*;
use dhruva_plugin_testkit::ChartSet;
use routing_plugin::job::{RoutePt, run_compute};
use routing_plugin::text;
use routing_plugin::way::{Way, way_of};
use serde_json::json;

const CLEAR: &str = "Clear of land and shallow water on your charts. \
                     Not for primary navigation.";
const NOT_CHECKED: &str = "Not checked for land or depth. No detailed chart covers this route. \
                           Check every leg yourself. Not for primary navigation.";

fn pt(lon_deg: f64, depth_unchecked: bool) -> RoutePt {
    RoutePt {
        lat_deg: 0.0,
        lon_deg,
        time_ms: 0,
        depth_unchecked,
        over: false,
        motor: false,
        motor_needed: false,
        anchored: false,
        tws_kn: None,
        twd_deg: None,
        twa_deg: None,
        sog_kn: None,
    }
}

/// Points along the equator, 6 nm apart, the leg into point `i` unchecked
/// if `unchecked[i]`.
fn line(unchecked: &[bool]) -> Vec<RoutePt> {
    unchecked
        .iter()
        .enumerate()
        .map(|(i, u)| pt(i as f64 * 0.105, *u))
        .collect()
}

#[test]
fn all_checked_is_clear() {
    let way = way_of(&line(&[false, false, false]), false);
    assert_eq!(way, Way::Clear);
    assert_eq!(text::way_line(&way), CLEAR);
}

#[test]
fn one_unchecked_leg_is_not_clear_and_names_its_length_rounded_up() {
    let way = way_of(&line(&[false, false, true]), false);
    assert!(matches!(way, Way::DepthUnknown { nm } if nm > 6.1 && nm < 6.5));
    assert_eq!(
        text::way_line(&way),
        "Depth not known for 7 nm. The dashed part. No detailed chart there, so check it \
         yourself. Not for primary navigation."
    );
    let short = Way::DepthUnknown { nm: 0.2 };
    assert!(text::way_line(&short).starts_with("Depth not known for 1 nm."));
    // a whole number is not rounded up past itself
    let whole = Way::DepthUnknown { nm: 3.0 };
    assert!(text::way_line(&whole).starts_with("Depth not known for 3 nm."));
}

#[test]
fn no_leg_checked_is_not_checked() {
    let way = way_of(&line(&[false, true, true]), false);
    assert_eq!(way, Way::NotChecked);
    assert_eq!(text::way_line(&way), NOT_CHECKED);
}

#[test]
fn an_empty_route_or_old_data_is_not_checked() {
    assert_eq!(way_of(&[], false), Way::NotChecked);
    assert_eq!(way_of(&line(&[false]), false), Way::NotChecked);
    let h = FakeHost::uniform_w();
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    let mut v = serde_json::to_value(&s).unwrap();
    v.as_object_mut().unwrap().remove("way");
    let old: routing_plugin::job::Summary = serde_json::from_value(v).unwrap();
    assert_eq!(old.way, Way::NotChecked);
}

#[test]
fn world_map_only_is_not_checked() {
    assert_eq!(way_of(&line(&[false, false]), true), Way::NotChecked);
    let mut h = FakeHost::uniform_w();
    h.base_map_only = true;
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    assert_eq!(s.status, "reached", "{}", s.message);
    assert_eq!(s.way, Way::NotChecked);
}

/// A detailed chart of deep water from 8°W to `east_deg`.
fn charted_to(east_deg: f64) -> ChartSet {
    let cov = json!({"type":"Feature",
        "properties":{"kind":"coverage","chart":"enc","finest":5},
        "geometry":{"type":"Polygon","coordinates":[[
            [-8.0,48.0],[east_deg,48.0],[east_deg,52.0],[-8.0,52.0],[-8.0,48.0]]]}});
    ChartSet::from_geojson(&json!({"type":"FeatureCollection","features":[cov]}).to_string())
        .unwrap()
}

#[test]
fn a_route_leaving_the_detailed_chart_half_way_is_not_clear() {
    let mut h = FakeHost::uniform_w();
    h.charts = Some(charted_to(-2.0));
    let all = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    assert_eq!(all.way, Way::Clear);
    let mid = (all.route[0].lon_deg + all.route.last().unwrap().lon_deg) / 2.0;
    h.charts = Some(charted_to(mid));
    let s = run_compute(&h, &uniform_w_spec("")).unwrap().summary;
    let Way::DepthUnknown { nm } = s.way else {
        panic!("{:?}", s.way);
    };
    assert!(nm > 1.0 && nm < s.distance_nm, "{nm}");
    assert!(s.route.last().unwrap().depth_unchecked);
}
