// SPDX-License-Identifier: GPL-3.0-or-later
mod common;
use common::*;
use polar::{Boat, SpeedStatus};

const XML: &str = r#"<?xml version="1.0" encoding="utf-8" ?>
<OpenCPNWeatherRoutingBoat>
  <Polar FileName="cruiser-35ft.pol" CrossOverPercentage="0" CrossOverContours="low.contours" StandaloneContours="low.contours"/>
  <Polar FileName="racer-light.pol" CrossOverPercentage="5" CrossOverContours="high.contours" StandaloneContours="high.contours"/>
</OpenCPNWeatherRoutingBoat>
"#;

// x = TWA, y = TWS, as the classic contour files
const LOW: &str = "      0.000000,    0.000000,   180.000000,    0.000000,   180.000000,   12.000000,     0.000000,   12.000000,;";
const HIGH: &str = "0,12,180,12,180,40,0,40,;";

fn loader(name: &str) -> Option<Vec<u8>> {
    match name {
        "low.contours" => Some(LOW.as_bytes().to_vec()),
        "high.contours" => Some(HIGH.as_bytes().to_vec()),
        n => std::fs::read(data_dir().join(n)).ok(),
    }
}

#[test]
fn boat_xml_two_polars_cross_over() {
    let b = Boat::parse("two.xml", XML, &mut loader).unwrap();
    assert_eq!(b.polars.len(), 2);
    assert_eq!(b.polars[1].cross_over_percentage, 0.05);
    assert_eq!(b.polars[0].file_name, "cruiser-35ft.pol");
    // light wind: cruiser's region
    assert_eq!(b.best_polar(90.0, 8.0), 0);
    // fresh wind: racer's region
    assert_eq!(b.best_polar(90.0, 20.0), 1);
    // a polar that is still inside its region is kept
    assert_eq!(b.find_best_polar(Some(0), 90.0, 8.0, false), Some(0));
    assert_eq!(b.find_best_polar(Some(1), 90.0, 8.0, false), Some(0));
    assert_eq!(b.find_best_polar(Some(1), 90.0, 20.0, false), Some(1));
    // port side uses the same regions
    assert_eq!(b.best_polar(270.0, 20.0), 1);
    // too close to the wind for both: the second pass keeps the current one
    assert_eq!(b.find_best_polar(Some(0), 20.0, 8.0, false), Some(0));
    assert_eq!(b.find_best_polar(Some(1), 20.0, 8.0, false), Some(1));

    assert_eq!(
        b.polars[0].inside_cross_over(90.0, 2.0, false),
        Err(SpeedStatus::WindTooLight)
    );
    // light wind: no contour holds, the compromise is a polar that covers the angle
    let (best, st) = b.find_best_polar_status(None, 90.0, 2.0, false);
    assert_eq!((best, st), (Some(0), SpeedStatus::WindTooLight));
}

#[test]
fn boat_without_contours_picks_the_fastest_polar() {
    let xml = r#"<OpenCPNWeatherRoutingBoat>
      <Polar FileName="cruiser-35ft.pol" CrossOverPercentage="50"/>
      <Polar FileName="racer-light.pol"/>
    </OpenCPNWeatherRoutingBoat>"#;
    let b = Boat::parse("auto.xml", xml, &mut loader).unwrap();
    // classic FastestPolar: a polar's own speed gets its percentage, the
    // others count at full speed. 6.6 * 1.5 beats the racer's 8.2
    assert_eq!(b.best_polar(60.0, 10.0), 0);
    let b = Boat::parse("auto.xml", &xml.replace("\"50\"", "\"0\""), &mut loader).unwrap();
    assert_eq!(b.best_polar(60.0, 10.0), 1);
    let b = Boat::parse("auto.xml", &xml.replace("\"50\"", "\"20\""), &mut loader).unwrap();
    assert_eq!(b.best_polar(60.0, 10.0), 1);
}

#[test]
fn boat_xml_errors_name_the_file() {
    let e = Boat::parse("b.xml", "<nope/>", &mut loader).unwrap_err();
    assert_eq!(
        e.to_string(),
        "b.xml: not a boat file (no OpenCPNWeatherRoutingBoat node)"
    );
    let e = Boat::parse("b.xml", "<OpenCPNWeatherRoutingBoat><Polar", &mut loader).unwrap_err();
    assert!(e.to_string().starts_with("b.xml"), "{e}");
    let e = Boat::parse(
        "b.xml",
        "<OpenCPNWeatherRoutingBoat><Polar FileName=\"gone.pol\"/></OpenCPNWeatherRoutingBoat>",
        &mut loader,
    )
    .unwrap_err();
    assert_eq!(e.to_string(), "b.xml: cannot read polar file gone.pol");
    let e = Boat::parse(
        "b.xml",
        "<OpenCPNWeatherRoutingBoat><Polar/></OpenCPNWeatherRoutingBoat>",
        &mut loader,
    )
    .unwrap_err();
    assert_eq!(e.to_string(), "b.xml: Polar has no FileName");
    // a bad polar keeps its own file name and line
    let mut l = |n: &str| {
        if n == "bad.pol" {
            Some(b"x\ny\n".to_vec())
        } else {
            None
        }
    };
    let e = Boat::parse(
        "b.xml",
        "<OpenCPNWeatherRoutingBoat><Polar FileName=\"bad.pol\"/></OpenCPNWeatherRoutingBoat>",
        &mut l,
    )
    .unwrap_err();
    assert_eq!(e.to_string(), "bad.pol line 2: unrecognized format");
    // no polar at all
    let e = Boat::parse("b.xml", "<OpenCPNWeatherRoutingBoat/>", &mut loader).unwrap_err();
    assert_eq!(e.to_string(), "b.xml: boat has no polars");
}

#[test]
fn every_prefix_of_a_boat_is_err_or_ok_never_panic() {
    for n in 0..=XML.len() {
        if XML.is_char_boundary(n) {
            let _ = Boat::parse("b.xml", &XML[..n], &mut loader);
        }
    }
    for c in [
        "",
        ";",
        ",,,;",
        "1,2,3;",
        "nan,nan,nan,nan,nan,nan;",
        "1,1,1,1,1,1,",
    ] {
        let mut l = |n: &str| {
            if n == "c" {
                Some(c.as_bytes().to_vec())
            } else {
                loader(n)
            }
        };
        let xml = "<OpenCPNWeatherRoutingBoat><Polar FileName=\"cruiser-35ft.pol\" CrossOverContours=\"c\"/></OpenCPNWeatherRoutingBoat>";
        let b = Boat::parse("b.xml", xml, &mut l).unwrap();
        let _ = b.best_polar(90.0, 10.0);
    }
}

#[test]
fn a_missing_standalone_attribute_regenerates_all_contours() {
    // classic Boat.cpp: generateContours is set if EITHER attribute is
    // absent on ANY polar, and the contours of all polars are rebuilt.
    let xml = XML
        .replace(" StandaloneContours=\"low.contours\"", "")
        .replace(" StandaloneContours=\"high.contours\"", "");
    assert!(!xml.contains("Standalone"));
    let b = Boat::parse("gen.xml", &xml, &mut loader).unwrap();
    assert!(b.polars.iter().all(|p| p.cross_over.is_none()));
    // the contours read (LOW says 12 kn is the limit) are not used: the
    // fastest polar decides, as with no contours at all
    let none = XML
        .replace(" CrossOverContours=\"low.contours\"", "")
        .replace(" CrossOverContours=\"high.contours\"", "")
        .replace(" StandaloneContours=\"low.contours\"", "")
        .replace(" StandaloneContours=\"high.contours\"", "");
    let g = Boat::parse("none.xml", &none, &mut loader).unwrap();
    for (twa, tws) in [(90.0, 8.0), (90.0, 20.0), (60.0, 10.0), (45.0, 5.0)] {
        assert_eq!(b.best_polar(twa, tws), g.best_polar(twa, tws));
    }
    // only one polar lacks the attribute: still all are regenerated
    let one = XML.replacen(" StandaloneContours=\"low.contours\"", "", 1);
    let b = Boat::parse("one.xml", &one, &mut loader).unwrap();
    assert!(
        b.polars
            .iter()
            .all(|p| p.cross_over.is_none() && p.standalone.is_none())
    );
    // both attributes everywhere: contours kept
    let b = Boat::parse("two.xml", XML, &mut loader).unwrap();
    assert!(b.polars.iter().all(|p| p.cross_over.is_some()));
}
