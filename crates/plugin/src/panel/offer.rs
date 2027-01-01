// SPDX-License-Identifier: GPL-3.0-or-later
//! A missing forecast: the block at the top of the plan, the page of
//! offers, and what is asked for (design marks-and-forecast §3). No plugin
//! is named: the supplier's name comes with its offers.

use super::*;
use crate::forecast::{
    Area, Key, Offer, Offers, Phase, area_of, arrival_ms, asked_to_ms, cautious_kn, size_text,
};

/// What to ask the app for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Want {
    pub area: Area,
    pub from_ms: i64,
    pub to_ms: i64,
    pub waves: bool,
    pub currents: bool,
}

/// Why the wind does not do for the trip, the least bad first.
#[derive(Clone, Copy)]
pub(super) enum Lack<'a> {
    /// The forecast ends before the boat is there.
    BeforeArrival(&'a ForecastInfo),
    /// A place is outside its area.
    PartOnly(&'a ForecastInfo),
    BeforeLeave(&'a ForecastInfo),
    NoWind,
    /// The opened file the person chose has no wind at the start.
    Away(&'a Kept),
}

impl Lack<'_> {
    fn rank(lack: Option<Lack>) -> u8 {
        match lack {
            None => 0,
            Some(Lack::BeforeArrival(_)) => 1,
            Some(Lack::PartOnly(_)) => 2,
            Some(Lack::BeforeLeave(_)) => 3,
            Some(Lack::NoWind | Lack::Away(_)) => 4,
        }
    }
}

fn boat_kn(env: &Env) -> f64 {
    let boat = env.boats.chosen();
    cautious_kn(&boat.unwrap_or(BoatSpec::File(String::new())))
}

fn leave_ms(plan: &Plan, env: &Env) -> i64 {
    plan.leave_ms.map_or(env.now_ms, |t| t.max(env.now_ms))
}

/// Start, each stop and the finish, in order. None without both ends.
fn way(plan: &Plan, env: &Env) -> Option<Vec<Pos>> {
    let (start, to) = (start_of(plan, env)?, plan.to?);
    let mut way = vec![start];
    for r in &plan.rows {
        way.push(r.at);
        way.extend(r.b.filter(|_| r.kind == StopKind::Gate));
    }
    way.push(to);
    Some(way)
}

/// When the boat may be there, by a cautious guess.
fn arrive_ms(plan: &Plan, env: &Env) -> Option<i64> {
    let stays = plan.rows.iter().filter(|r| r.kind == StopKind::Stop);
    let stay_h = stays.map(|r| r.stay_h).sum();
    let way = way(plan, env)?;
    Some(arrival_ms(&way, boat_kn(env), stay_h, leave_ms(plan, env)))
}

/// What one forecast lacks for the trip.
fn judge<'a>(f: &'a ForecastInfo, plan: &Plan, env: &Env) -> Option<Lack<'a>> {
    let has = |p: &Pos| {
        let area = env.areas.get(&f.field_id);
        area.is_none_or(|a| covers(a, geo(*p)))
    };
    if !start_of(plan, env).is_some_and(|p| has(&p)) {
        return Some(Lack::NoWind);
    }
    let leave = leave_ms(plan, env);
    if f.last_valid_ms < leave {
        return Some(Lack::BeforeLeave(f));
    }
    // listed for another time, and not over: it starts after leaving
    if !env.forecasts.iter().any(|x| x.field_id == f.field_id) {
        return Some(Lack::NoWind);
    }
    if arrive_ms(plan, env).is_some_and(|t| f.last_valid_ms < t) {
        return Some(Lack::BeforeArrival(f));
    }
    let places = places_of(plan, env);
    (!places.iter().all(has)).then_some(Lack::PartOnly(f))
}

/// The offer's row: what it is, until when, and its size.
fn offer_row(id: &str, o: &Offer, metered: bool, leave: i64, arrive: i64) -> UiRow {
    let mut detail = Vec::new();
    if !o.about.is_empty() {
        detail.push(words(&o.about));
    }
    let tail = if o.ends_ms < leave {
        Some(text::BEFORE_LEAVE)
    } else {
        (o.ends_ms < arrive).then_some(text::BEFORE_ARRIVE)
    };
    detail.push(words(if detail.is_empty() {
        text::ENDS_FIRST
    } else {
        text::ENDS
    }));
    detail.push(Cell::Time(o.ends_ms));
    detail.extend(tail.map(words));
    let size = size_text(o.size_bytes);
    let value = if metered {
        text::mobile_data(&size)
    } else {
        size
    };
    UiRow {
        value: Some(words(&value)),
        ..pick_row(id, &o.title, detail, tail.is_some())
    }
}

/// The sentence of what is lacking. One with a time is a line of cells, so
/// the app writes the day in the person's zone.
fn lack_line(lack: Lack, env: &Env) -> Node {
    // an opened file is named as the file it is
    let model = |f: &ForecastInfo| match env.file_of(f) {
        Some(k) => k.name.clone(),
        None => text::short_model(&f.model).to_string(),
    };
    let ends = |f: &ForecastInfo, when: &str| {
        let detail = vec![Cell::Time(f.last_valid_ms), words(when)];
        let row = pick_row("fcends", &text::forecast_ends(&model(f)), detail, true);
        facts("fclack", "", vec![row])
    };
    match lack {
        Lack::NoWind => status("fclack", Level::Warning, text::NO_FORECAST),
        Lack::BeforeLeave(f) => ends(f, text::BEFORE_LEAVE),
        Lack::BeforeArrival(f) => ends(f, text::BEFORE_ARRIVE),
        Lack::PartOnly(f) => status("fclack", Level::Warning, &text::covers_part(&model(f))),
        Lack::Away(k) => {
            let line = text::file_not_at_start(&k.name);
            status("fclack", Level::Warning, &line)
        }
    }
}

fn by_hand() -> Node {
    btn("byhand", text::WIND_BY_HAND, ButtonStyle::Normal)
}

impl Model {
    /// The missing forecast being got, for the glue to tell what came back.
    pub fn forecast(&mut self) -> &mut Forecast {
        &mut self.forecast
    }

    /// The download is done.
    pub fn forecast_done(&mut self) {
        self.landed |= self.forecast.done();
    }

    /// What the wind the plan would use lacks. None: nothing, or the plan
    /// needs no forecast, or has no start and finish yet.
    pub(super) fn lack<'a>(&self, env: &'a Env) -> Option<Lack<'a>> {
        start_of(&self.plan, env)?;
        self.plan.to?;
        let mut plan = Cow::Borrowed(&self.plan);
        // asked for from the Wind page: as if the plan wanted a forecast
        if self.wanted && matches!(plan.wind, WindPick::Hand | WindPick::None) {
            plan.to_mut().wind = WindPick::Auto;
        }
        let wind = wind_of(&plan, env);
        let chosen = matches!(plan.wind, WindPick::Field(_));
        // a motor boat can go without
        if !self.wanted && env.motor() && !chosen && !matches!(wind, Wind::NotThen) {
            return None;
        }
        match wind {
            Wind::Hand => None,
            Wind::Calm if !self.wanted => None,
            // another here does the trip: the plan asks to choose again
            Wind::Gone if !self.wanted && !self.no_forecast_does(env) => None,
            Wind::Calm | Wind::Needs | Wind::Gone => Some(Lack::NoWind),
            Wind::Away(k) => Some(Lack::Away(k)),
            Wind::Forecast(f) => judge(f, &plan, env),
            Wind::NotThen => {
                let picked = match &plan.wind {
                    WindPick::Field(id) => env.all_winds().find(|f| &f.field_id == id),
                    _ => env.other_times.iter().max_by_key(|f| f.last_valid_ms),
                };
                picked.map_or(Some(Lack::NoWind), |f| judge(f, &plan, env))
            }
        }
    }

    /// What to say in a word of a forecast that does not do the whole trip.
    pub(super) fn short_of_trip(&self, f: &ForecastInfo, env: &Env) -> Option<&'static str> {
        start_of(&self.plan, env)?;
        self.plan.to?;
        match judge(f, &self.plan, env)? {
            Lack::BeforeArrival(_) => Some(text::ENDS_BEFORE_YOU_ARRIVE),
            Lack::PartOnly(_) => Some(text::ONLY_PART),
            _ => None,
        }
    }

    /// Is there no listed forecast for the whole trip?
    pub(super) fn no_forecast_does(&self, env: &Env) -> bool {
        start_of(&self.plan, env).is_some()
            && self.plan.to.is_some()
            && env.all_winds().all(|f| judge(f, &self.plan, env).is_some())
    }

    /// Does Get forecast lead anywhere? Not when nobody has one, nor
    /// before the answer.
    pub(super) fn can_get_forecast(&self, env: &Env) -> bool {
        let none = match self.forecast.phase() {
            Phase::Asking => true,
            Phase::Offers(o) => o.list.is_empty() && o.unanswered == 0 && !o.busy,
            _ => false,
        };
        !none && self.no_forecast_does(env)
    }

    /// Nothing to pick from last time: ask anew, for a plugin added since.
    pub(super) fn ask_anew_if_none(&mut self) {
        if matches!(self.forecast.phase(), Phase::Offers(o) if o.list.is_empty()) {
            self.forecast.forget();
        }
    }

    /// Get forecast on the Wind page.
    pub(super) fn look_for_forecast(&mut self) {
        self.wanted = true;
        self.view = View::Forecast;
        self.ask_anew_if_none();
    }

    /// After a download: a wind that does the trip is used, where the pick
    /// would take one that does less.
    fn settle(&mut self, env: &Env) {
        // a run's panel knows no forecasts
        if !self.landed || self.is_running() {
            return;
        }
        let now = Lack::rank(self.lack(env));
        let best = env
            .all_winds()
            .map(|f| (Lack::rank(judge(f, &self.plan, env)), f))
            // of those that do, the newest run; of the others, the longest
            .min_by_key(|(rank, f)| {
                let by = if *rank == 0 {
                    f.run_time_ms
                } else {
                    f.last_valid_ms
                };
                (*rank, std::cmp::Reverse(by))
            });
        let mut after = now;
        if let Some((rank, f)) = best
            && rank < now
        {
            after = rank;
            self.sought = Some(WindId::of(f));
            self.plan.wind = WindPick::Field(f.field_id.clone());
        }
        if after == 0 {
            (self.landed, self.wanted) = (false, false);
        }
    }

    /// Does the page shown offer a forecast?
    fn offers_shown(&self, env: &Env) -> bool {
        match self.view {
            View::Plan | View::Forecast => true,
            View::Results => env.routes.picked().is_none(),
            // for the Get forecast button: only where somebody has one
            View::Wind => self.no_forecast_does(env),
            _ => false,
        }
    }

    /// What to ask for now. None: the wind does, or it cannot be told yet.
    pub fn forecast_want(&self, env: &Env) -> Option<Want> {
        if self.view != View::Wind || !self.no_forecast_does(env) {
            self.lack(env)?;
        }
        let from_ms = leave_ms(&self.plan, env);
        let arrive = arrive_ms(&self.plan, env)?;
        Some(Want {
            area: area_of(&way(&self.plan, env)?),
            from_ms,
            to_ms: asked_to_ms(from_ms, arrive),
            waves: env.limits.waves && !env.has_waves,
            currents: env.limits.currents && !env.has_currents,
        })
    }

    /// What makes another ask of it.
    fn forecast_key(&self, env: &Env) -> Option<Key> {
        let want = self.forecast_want(env)?;
        let quarter = |v: f64| (v * 4.0).round() as i32;
        let from_boat = env.boat_fix.filter(|_| self.plan.from.is_none());
        Some(Key {
            from: self.plan.from,
            to: self.plan.to?,
            rows: self
                .plan
                .rows
                .iter()
                .map(|r| (r.at, r.b, r.stay_h))
                .collect(),
            boat_at: from_boat.map(|p| (quarter(p.lat_deg), quarter(p.lon_deg))),
            leave_ms: self.plan.leave_ms,
            kn: boat_kn(env),
            waves: want.waves,
            currents: want.currents,
        })
    }

    /// Before a draw: uses what was downloaded, and marks the ask that is
    /// due. `clock_ms`: the plugin's own clock, not the boat's.
    pub fn forecast_sync(&mut self, env: &Env, clock_ms: i64) {
        self.settle(env);
        let shown = self.offers_shown(env);
        let key = shown.then(|| self.forecast_key(env)).flatten();
        self.forecast.need(key, clock_ms);
    }

    /// The block at the top of the plan; empty when there is nothing to say.
    pub(super) fn forecast_block(&self, env: &Env) -> Vec<Node> {
        let lack = self.lack(env);
        let downloading = matches!(self.forecast.phase(), Phase::Downloading { .. });
        if lack.is_none() && !downloading {
            // what came of a file opened here stays when the block goes
            let mut c = self.open_part(env);
            if !c.is_empty() {
                c.push(line("fcend"));
            }
            return c;
        }
        let leave = leave_ms(&self.plan, env);
        let arrive = arrive_ms(&self.plan, env).unwrap_or(leave);
        let mut c = Vec::new();
        c.extend(lack.map(|l| lack_line(l, env)));
        c.extend(self.open_part(env));
        let best = |offers: &Offers| {
            let o = self.forecast.best(arrive)?;
            let row = offer_row("fcoffer", o, offers.metered, leave, arrive);
            Some(rows("fcbest", "", vec![row], None).hint("opens", "more"))
        };
        let get = |label| btn("fcget", label, ButtonStyle::Primary);
        // Open file beside Set by hand: the main button when there is no
        // other
        let buttons = |style| {
            let mut list: Vec<Node> = self.open_button(style).into_iter().collect();
            list.push(by_hand());
            row("fcbtns", list)
        };
        match self.forecast.phase() {
            Phase::None | Phase::Asking => c.push(buttons(ButtonStyle::Normal)),
            Phase::Offers(offers) => {
                let row = best(offers);
                let has = row.is_some();
                c.extend(row);
                if offers.busy || (!has && offers.unanswered > 0) {
                    c.push(status("fcline", Level::Warning, text::WEATHER_BUSY));
                } else if !has {
                    c.push(txt("fcline", text::ADD_WEATHER, TextStyle::Body));
                }
                let first = match (has, offers.busy, offers.unanswered) {
                    (true, false, _) => Some(get(text::DOWNLOAD)),
                    (true, true, _) => Some(get(text::TRY_AGAIN)),
                    (false, _, 0) => None,
                    (false, ..) => Some(btn("fcagain", text::TRY_AGAIN, ButtonStyle::Primary)),
                };
                let style = match first {
                    Some(_) => ButtonStyle::Normal,
                    None => ButtonStyle::Primary,
                };
                c.extend(first);
                c.push(buttons(style));
            }
            Phase::Failed { offers, why } => {
                c.extend(best(offers));
                c.push(status("fcline", Level::Warning, why));
                c.push(get(text::TRY_AGAIN));
                c.push(buttons(ButtonStyle::Normal));
            }
            Phase::Downloading {
                fraction,
                text: said,
                ..
            } => {
                let what = self.forecast.best(arrive).map_or("", |o| &o.title);
                let said = if said.is_empty() {
                    text::downloading(what)
                } else {
                    said.clone()
                };
                c.push(node(
                    "fcbar",
                    UiKind::Progress(UiProgress {
                        job: None,
                        fraction: *fraction,
                        text: said,
                    }),
                ));
                c.push(btn("fccancel", text::CANCEL, ButtonStyle::Normal));
            }
        }
        c.push(line("fcend"));
        c
    }

    /// The offers, each supplier's under its name; without any, what the
    /// plan's block says.
    pub(super) fn forecast_tree(&self, env: &Env) -> Node {
        let mut c = vec![back(text::FORECAST_PAGE)];
        let offers = match self.forecast.phase() {
            Phase::Offers(o) | Phase::Failed { offers: o, .. } => Some(o),
            _ => None,
        };
        let Some(offers) = offers.filter(|o| !o.list.is_empty()) else {
            c.extend(self.forecast_block(env));
            return column("root", c);
        };
        let leave = leave_ms(&self.plan, env);
        let arrive = arrive_ms(&self.plan, env).unwrap_or(leave);
        let picked = self.forecast.best(arrive).map(|o| o.id.clone());
        // they come by supplier, each one's own order kept
        let groups = offers.list.chunk_by(|a, b| a.supplier == b.supplier);
        for (i, group) in groups.enumerate() {
            let list = group
                .iter()
                .map(|o| offer_row(&o.id, o, offers.metered, leave, arrive))
                .collect();
            c.push(caption(
                &format!("from{i}"),
                &text::from_plugin(&group[0].supplier),
            ));
            c.push(rows(&format!("offers{i}"), "", list, picked.clone()));
        }
        column("root", c)
    }

    /// A press on the block or on the page of offers.
    pub(super) fn act_offer(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        let arrive = arrive_ms(&self.plan, env).unwrap_or(env.now_ms);
        match (id, a) {
            ("fcbest", UiAction::PickRow(_)) => self.view = View::Forecast,
            ("fcget", UiAction::Press) => {
                let get = self.forecast.press_get(arrive);
                return get
                    .map(|(ask, offer)| Effect::GetForecast(ask, offer))
                    .into_iter()
                    .collect();
            }
            ("fccancel", UiAction::Press) => {
                let ask = self.forecast.running();
                return ask.map(Effect::CancelForecast).into_iter().collect();
            }
            ("fcagain", UiAction::Press) => self.forecast.forget(),
            ("byhand", UiAction::Press) => {
                self.plan.wind = WindPick::Hand;
                (self.landed, self.wanted) = (false, false);
                self.view = View::Plan;
            }
            (list, UiAction::PickRow(offer)) if list.starts_with("offers") => {
                self.forecast.choose(&offer);
                // a forecast is what was picked
                if matches!(self.plan.wind, WindPick::Hand | WindPick::None) {
                    self.plan.wind = WindPick::Auto;
                }
                self.view = View::Plan;
            }
            _ => {}
        }
        Vec::new()
    }
}
