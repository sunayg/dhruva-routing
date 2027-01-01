// SPDX-License-Identifier: GPL-3.0-or-later
//! Getting a missing forecast: the states, and what is asked for. No host.

use routing_plugin::forecast::{
    Forecast, GetError, Key, Offer, Phase, Refused, area_of, arrival_ms, asked_to_ms, cautious_kn,
    size_text,
};
use routing_plugin::job::{BoatSpec, Pos};

const H: i64 = 3_600_000;
const T: i64 = 1_800_000_000_000;

fn pos(lat_deg: f64, lon_deg: f64) -> Pos {
    Pos { lat_deg, lon_deg }
}

fn key(to_lon: f64) -> Key {
    Key {
        from: None,
        to: pos(50.0, to_lon),
        rows: Vec::new(),
        boat_at: Some((200, -20)),
        leave_ms: None,
        kn: 4.0,
        waves: false,
        currents: false,
    }
}

fn offer(id: &str, title: &str, ends_ms: i64) -> Offer {
    Offer {
        id: id.into(),
        title: title.into(),
        about: "detail".into(),
        ends_ms,
        size_bytes: 100_000,
        supplier: "Weather".into(),
    }
}

/// A machine that has asked (number 1) at `T`.
fn asked() -> Forecast {
    let mut f = Forecast::default();
    f.need(Some(key(-4.0)), T);
    assert!(f.pending());
    f.asked(Ok(1), T);
    f
}

fn offered() -> Forecast {
    let mut f = asked();
    f.offers(
        1,
        false,
        0,
        vec![offer("o1", "A", T + 48 * H), offer("o2", "B", T + 96 * H)],
    );
    f
}

#[test]
fn nothing_is_asked_until_it_is_needed() {
    let mut f = Forecast::default();
    assert_eq!(f.phase(), &Phase::None);
    f.need(None, T);
    assert!(!f.pending());
    f.need(Some(key(-4.0)), T);
    assert_eq!(f.phase(), &Phase::Asking);
    assert!(f.pending());
}

#[test]
fn the_same_need_is_not_asked_twice_and_a_change_is() {
    let mut f = offered();
    f.need(Some(key(-4.0)), T + 60_000);
    assert!(!f.pending());
    assert!(matches!(f.phase(), Phase::Offers(_)));
    f.need(Some(key(-3.0)), T + 60_000);
    assert_eq!(f.phase(), &Phase::Asking);
    assert!(f.pending());
}

#[test]
fn offers_an_hour_old_are_asked_for_again() {
    let mut f = offered();
    f.need(Some(key(-4.0)), T + H + 1);
    assert!(f.pending());
}

#[test]
fn a_change_is_due_however_soon_and_the_last_one_wins() {
    // the engine holds it: nothing here waits
    let mut f = asked();
    f.need(Some(key(-3.0)), T + 100);
    f.need(Some(key(-2.0)), T + 300);
    assert!(f.pending());
    assert_eq!(f.key(), Some(&key(-2.0)));
}

#[test]
fn a_change_back_before_it_was_sent_still_asks() {
    // the ask that is out is for another need than the last one
    let mut f = asked();
    f.need(Some(key(-3.0)), T + 100);
    f.need(Some(key(-4.0)), T + 200);
    assert!(f.pending());
}

#[test]
fn an_old_answer_is_ignored_once_a_place_has_changed() {
    let mut f = asked();
    f.need(Some(key(-3.0)), T + 100);
    f.offers(1, false, 0, vec![offer("o1", "A", T + H)]);
    assert_eq!(f.phase(), &Phase::Asking);
    f.asked(Ok(2), T + 1_100);
    f.offers(1, false, 0, vec![offer("o1", "A", T + H)]);
    assert_eq!(f.phase(), &Phase::Asking);
    f.offers(2, true, 0, Vec::new());
    assert!(matches!(f.phase(), Phase::Offers(o) if o.list.is_empty() && o.metered));
}

#[test]
fn rate_limited_is_tried_again_later() {
    let mut f = Forecast::default();
    f.need(Some(key(-4.0)), T);
    f.asked(Err(Refused::Later), T);
    assert!(f.pending());
    assert_eq!(f.phase(), &Phase::Asking);
}

#[test]
fn a_refused_ask_is_no_supplier() {
    let mut f = Forecast::default();
    f.need(Some(key(-4.0)), T);
    f.asked(Err(Refused::Never), T);
    assert!(matches!(f.phase(), Phase::Offers(o) if o.list.is_empty() && o.unanswered == 0));
    assert!(!f.pending());
}

#[test]
fn get_takes_the_offer_shown() {
    let mut f = offered();
    // the first that reaches the arrival, else the first
    assert_eq!(f.press_get(T + 60 * H), Some((1, "o2".to_string())));
    assert_eq!(f.press_get(T + 200 * H), Some((1, "o1".to_string())));
    f.choose("o1");
    assert_eq!(f.press_get(T + 60 * H), Some((1, "o1".to_string())));
}

#[test]
fn the_chosen_offer_stays_chosen_over_a_new_ask() {
    let mut f = offered();
    f.choose("o2");
    f.need(Some(key(-3.0)), T + 5_000);
    f.asked(Ok(2), T + 5_000);
    f.offers(
        2,
        false,
        0,
        vec![offer("o7", "A", T + 99 * H), offer("o8", "B", T + 99 * H)],
    );
    assert_eq!(f.press_get(T), Some((2, "o8".to_string())));
}

#[test]
fn downloading_then_done_is_forgotten() {
    let mut f = offered();
    f.got(Ok(()));
    assert!(matches!(f.phase(), Phase::Downloading { .. }));
    f.progress(Some(0.5), "step 2 of 4");
    assert!(
        matches!(f.phase(), Phase::Downloading { fraction: Some(x), text, .. } if *x == 0.5 && text == "step 2 of 4")
    );
    // nothing is asked while it runs: a new ask would end the news of it
    f.need(Some(key(-3.0)), T + 5_000);
    assert!(!f.pending());
    f.fields_changed();
    assert!(matches!(f.phase(), Phase::Downloading { .. }));
    assert!(f.done());
    assert_eq!(f.phase(), &Phase::None);
    f.need(Some(key(-3.0)), T + 6_000);
    assert!(f.pending());
}

#[test]
fn news_of_a_job_not_started_here_is_ignored() {
    let mut f = offered();
    assert!(!f.done());
    f.stopped();
    f.failed("x");
    f.progress(None, "x");
    assert!(matches!(f.phase(), Phase::Offers(_)));
}

#[test]
fn stopped_goes_back_to_the_offer_and_failed_keeps_it() {
    let mut f = offered();
    f.got(Ok(()));
    f.stopped();
    assert!(matches!(f.phase(), Phase::Offers(o) if o.list.len() == 2));
    f.got(Ok(()));
    f.failed("No internet");
    assert!(matches!(f.phase(), Phase::Failed { why, .. } if why == "No internet"));
    assert_eq!(f.press_get(T), Some((1, "o1".to_string())));
    f.got(Ok(()));
    assert!(matches!(f.phase(), Phase::Downloading { .. }));
}

#[test]
fn busy_keeps_the_offer_and_gone_asks_again() {
    let mut f = offered();
    f.got(Err(GetError::Busy));
    assert!(matches!(f.phase(), Phase::Offers(o) if o.busy && o.list.len() == 2));
    f.got(Err(GetError::Gone));
    assert_eq!(f.phase(), &Phase::None);
    f.need(Some(key(-4.0)), T + 5_000);
    assert!(f.pending());
}

#[test]
fn changed_fields_ask_again() {
    let mut f = offered();
    f.fields_changed();
    f.need(Some(key(-4.0)), T + 5_000);
    assert!(f.pending());
}

#[test]
fn odd_text_from_a_supplier_is_one_short_line() {
    let mut f = asked();
    let mut o = offer("o1", &format!("A\nB\u{7}{}", "x".repeat(500)), T);
    o.about = "y\r\n".repeat(200);
    o.supplier = "z".repeat(300);
    f.offers(1, false, 0, vec![o; 100]);
    let Phase::Offers(offers) = f.phase() else {
        panic!("{:?}", f.phase());
    };
    assert_eq!(offers.list.len(), 32);
    let o = &offers.list[0];
    assert!(o.title.starts_with("A B x"));
    assert_eq!(o.title.chars().count(), 60);
    assert!(o.about.chars().count() <= 120 && !o.about.contains('\n'));
    assert_eq!(o.supplier.chars().count(), 60);
    f.got(Ok(()));
    f.progress(Some(f32::NAN), &"p".repeat(500));
    assert!(
        matches!(f.phase(), Phase::Downloading { fraction: None, text, .. } if text.chars().count() == 80)
    );
    f.failed(&"w".repeat(500));
    assert!(matches!(f.phase(), Phase::Failed { why, .. } if why.chars().count() == 80));
}

#[test]
fn the_area_is_the_box_of_the_places_grown() {
    // a short trip grows by 1°, longitude by more for the latitude
    let a = area_of(&[pos(60.0, -5.0), pos(60.0, -4.0)]);
    assert!((a.south - 59.0).abs() < 1e-9 && (a.north - 61.0).abs() < 1e-9);
    assert!((a.west - -7.0).abs() < 0.05, "{a:?}");
    assert!((a.east - -2.0).abs() < 0.05, "{a:?}");
    // a long one by at most 10°
    let a = area_of(&[pos(0.0, -60.0), pos(0.0, 10.0)]);
    assert_eq!(
        (a.west, a.east, a.south, a.north),
        (-70.0, 20.0, -10.0, 10.0)
    );
    // a quarter of the length: 20° of trip, 5° a side
    let a = area_of(&[pos(0.0, 0.0), pos(0.0, 20.0)]);
    assert!(
        (a.west - -5.0).abs() < 0.01 && (a.east - 25.0).abs() < 0.01,
        "{a:?}"
    );
}

#[test]
fn the_area_goes_across_180_and_stops_at_the_poles() {
    let a = area_of(&[pos(-17.0, 178.0), pos(-14.0, -172.0)]);
    assert!(a.west > a.east, "{a:?}");
    assert!(
        a.west > 170.0 && a.west < 178.0 && a.east > -172.0 && a.east < -160.0,
        "{a:?}"
    );
    // growth alone crosses it
    let a = area_of(&[pos(0.0, 179.5), pos(0.0, 179.6)]);
    assert!(
        (a.west - 178.5).abs() < 0.01 && (a.east - -179.4).abs() < 0.01,
        "{a:?}"
    );
    let a = area_of(&[pos(89.5, 0.0), pos(89.6, 10.0)]);
    assert_eq!(a.north, 90.0);
    let a = area_of(&[pos(-89.9, 0.0), pos(-89.8, 1.0)]);
    assert_eq!(a.south, -90.0);
    // nearly all the way round is all of it
    let all = [
        pos(0.0, -170.0),
        pos(0.0, -50.0),
        pos(0.0, 70.0),
        pos(0.0, 175.0),
    ];
    let a = area_of(&all);
    assert!(
        a.west >= -180.0 && a.east <= 180.0 && a.west != a.east,
        "{a:?}"
    );
}

#[test]
fn arrival_is_the_straight_line_at_a_cautious_speed_and_the_stays() {
    assert_eq!(cautious_kn(&BoatSpec::Motor { cruise_kn: 7.0 }), 7.0);
    assert_eq!(cautious_kn(&BoatSpec::File("p".into())), 4.0);
    assert_eq!(cautious_kn(&BoatSpec::Typical("sail-40".into())), 5.0);
    // 60 nm at 5 kn and a 3 h stay
    let places = [pos(0.0, 0.0), pos(0.5, 0.0), pos(1.0, 0.0)];
    let at = arrival_ms(&places, 5.0, 3.0, T);
    assert!((at - (T + 15 * H)).abs() < H / 10, "{}", (at - T) / H);
    // half as much again, at least a day
    assert_eq!(asked_to_ms(T, T + 2 * H), T + 24 * H);
    assert_eq!(asked_to_ms(T, T + 40 * H), T + 60 * H);
}

#[test]
fn sizes_are_in_megabytes() {
    assert_eq!(size_text(0), "0.1 MB");
    assert_eq!(size_text(2_900_000), "2.9 MB");
    assert_eq!(size_text(42_400_000), "42 MB");
}

// The same ask's offers come again when the network changes.

/// The offers of ask 1 again, with this `metered`.
fn again(f: &mut Forecast, metered: bool) {
    f.offers(
        1,
        metered,
        0,
        vec![offer("o1", "A", T + 48 * H), offer("o2", "B", T + 96 * H)],
    );
}

fn the_metered(f: &Forecast) -> bool {
    match f.phase() {
        Phase::Offers(o) => o.metered,
        Phase::Downloading { offers, .. } | Phase::Failed { offers, .. } => offers.metered,
        other => panic!("no offers: {other:?}"),
    }
}

#[test]
fn offers_again_change_the_flag_and_nothing_else() {
    let mut f = offered();
    let mut was = f.phase().clone();
    again(&mut f, true);
    assert!(the_metered(&f));
    again(&mut f, false);
    assert_eq!(f.phase(), &was);
    // a refused get stays said
    f.got(Err(GetError::Busy));
    was = f.phase().clone();
    again(&mut f, false);
    assert_eq!(f.phase(), &was);
    again(&mut f, true);
    assert!(matches!(f.phase(), Phase::Offers(o) if o.busy && o.metered));
    // and the hour still counts from the ask
    f.need(Some(key(-4.0)), T + H + 1);
    assert!(f.pending());
}

#[test]
fn offers_again_during_a_download_keep_it_and_cancel_shows_the_new_flag() {
    let mut f = offered();
    f.got(Ok(()));
    f.progress(Some(0.5), "half");
    again(&mut f, true);
    assert!(matches!(
        f.phase(),
        Phase::Downloading { offers, fraction: Some(_), text } if offers.metered && text == "half"
    ));
    assert_eq!(f.running(), Some(1));
    f.stopped();
    assert!(matches!(f.phase(), Phase::Offers(o) if o.metered && o.list.len() == 2));
}

#[test]
fn offers_again_after_a_failure_keep_why() {
    let mut f = offered();
    f.got(Ok(()));
    f.failed("No data");
    again(&mut f, true);
    assert!(matches!(
        f.phase(),
        Phase::Failed { offers, why } if offers.metered && why == "No data"
    ));
}
