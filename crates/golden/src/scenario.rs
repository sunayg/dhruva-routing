// SPDX-License-Identifier: GPL-3.0-or-later
//! A scenario file and its run by the Rust engine. The same file is read by
//! the C++ runner (`reference/runner.cpp`); `scenarios/README.md` lists the
//! keys. Keys this reader does not know are an error, so a scenario cannot
//! carry a setting that only one side obeys.

use crate::json::{J, parse};
use isochrone::config::{BoatModel, Config, Integrator, Step};
use isochrone::geo::LatLon;
use isochrone::hazards::NoHazards;
use isochrone::result::{NoControl, Outcome};
use isochrone::run::{Request, route};
use isochrone::weather::GridWeather;
use isochrone::wgrid::Grid;
use polar::{Boat, Polar};
use std::path::{Path, PathBuf};

const TOP_KEYS: &[&str] = &[
    "name",
    "start",
    "end",
    "departure_ms",
    "polar",
    "boat",
    "wind",
    "current",
    "settings",
    "max_steps",
    "max_isochrones",
];
const SETTING_KEYS: &[&str] = &[
    "delta_time_s",
    "integrator",
    "max_diverted_course_deg",
    "max_course_angle_deg",
    "max_search_angle_deg",
    "max_true_wind_kn",
    "max_apparent_wind_kn",
    "max_swell_m",
    "max_latitude_deg",
    "tacking_time_s",
    "jibing_time_s",
    "sail_plan_change_time_s",
    "wind_vs_current",
    "upwind_efficiency",
    "downwind_efficiency",
    "night_efficiency",
    "currents",
    "optimize_tacking",
    "inverted_regions",
    "use_motor",
    "motor_speed_threshold_kn",
    "motor_speed_kn",
    "from_deg",
    "to_deg",
    "by_deg",
];

/// A scenario, read.
#[derive(Debug)]
pub struct Scenario {
    pub name: String,
    /// The file's stem: `uniform-w` for `scenarios/uniform-w.json`.
    pub id: String,
    pub path: PathBuf,
    pub json: J,
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

impl Scenario {
    pub fn load(path: &Path) -> Result<Scenario, String> {
        let text =
            String::from_utf8(read(path)?).map_err(|e| format!("{}: {e}", path.display()))?;
        let json = parse(&text);
        let J::Obj(top) = &json else {
            return Err(format!("{}: not an object", path.display()));
        };
        for (k, _) in top {
            if !TOP_KEYS.contains(&k.as_str()) {
                return Err(format!("{}: unknown key {k:?}", path.display()));
            }
        }
        if let J::Obj(st) = json.get("settings") {
            for (k, _) in st {
                if !SETTING_KEYS.contains(&k.as_str()) {
                    return Err(format!("{}: unknown setting {k:?}", path.display()));
                }
            }
        }
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("?")
            .to_string();
        Ok(Scenario {
            name: json.get("name").str().to_string(),
            id,
            path: path.to_path_buf(),
            json,
        })
    }

    fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// How many isochrones the run may make, the start included. The
    /// runner counts turns of its loop, some of which only fetch weather, so
    /// a scenario that stops early names `max_isochrones`.
    pub fn max_isochrones(&self) -> u32 {
        if self.json.has("max_isochrones") {
            self.json.f("max_isochrones") as u32
        } else {
            self.json.f("max_steps") as u32
        }
    }

    pub fn run(&self) -> Result<Outcome, String> {
        self.run_with(|_| {})
    }

    /// Runs the scenario, after `tweak` has changed the settings (the
    /// reference comparison runs untouched; a test of a fix changes one
    /// setting).
    pub fn run_with(&self, tweak: impl FnOnce(&mut Config)) -> Result<Outcome, String> {
        let sc = &self.json;
        let dir = self.dir();
        let model = if sc.has("boat") {
            let path = dir.join(sc.get("boat").str());
            let bdir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
            let text = String::from_utf8(read(&path)?).map_err(|e| e.to_string())?;
            let mut load = |n: &str| std::fs::read(bdir.join(n)).ok();
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("boat");
            BoatModel::Sail(Boat::parse(name, &text, &mut load).map_err(|e| format!("{e:?}"))?)
        } else {
            let path = dir.join(sc.get("polar").str());
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("polar");
            let polar = Polar::open_bytes(name, &read(&path)?).map_err(|e| format!("{e:?}"))?;
            BoatModel::Sail(Boat {
                polars: vec![polar],
            })
        };
        let mut cfg = Config::new(model);
        let st = sc.get("settings");
        let d = |k: &str, def: f64| if st.has(k) { st.f(k) } else { def };
        let b = |k: &str, def: bool| st.get(k).bool_or(def);
        cfg.step = Step::Fixed(d("delta_time_s", 3600.0));
        cfg.integrator = match st.get("integrator").str() {
            "runge_kutta" => Integrator::RungeKutta,
            "newton" | "" => Integrator::Newton,
            other => return Err(format!("unknown integrator {other:?}")),
        };
        cfg.max_diverted_course_deg = d("max_diverted_course_deg", cfg.max_diverted_course_deg);
        cfg.max_course_angle_deg = d("max_course_angle_deg", cfg.max_course_angle_deg);
        cfg.max_search_angle_deg = d("max_search_angle_deg", cfg.max_search_angle_deg);
        cfg.max_true_wind_kn = d("max_true_wind_kn", cfg.max_true_wind_kn);
        cfg.max_apparent_wind_kn = d("max_apparent_wind_kn", cfg.max_apparent_wind_kn);
        cfg.max_swell_m = d("max_swell_m", cfg.max_swell_m);
        cfg.max_latitude_deg = d("max_latitude_deg", cfg.max_latitude_deg);
        cfg.tacking_time_s = d("tacking_time_s", 0.0);
        cfg.jibing_time_s = d("jibing_time_s", 0.0);
        cfg.sail_plan_change_time_s = d("sail_plan_change_time_s", 0.0);
        cfg.wind_vs_current = d("wind_vs_current", 0.0);
        cfg.upwind_efficiency = d("upwind_efficiency", 1.0);
        cfg.downwind_efficiency = d("downwind_efficiency", 1.0);
        cfg.night_efficiency = d("night_efficiency", 1.0);
        cfg.optimize_tacking = b("optimize_tacking", false);
        cfg.inverted_regions = b("inverted_regions", false);
        cfg.use_motor = b("use_motor", false);
        cfg.motor_speed_threshold_kn = d("motor_speed_threshold_kn", cfg.motor_speed_threshold_kn);
        cfg.motor_speed_kn = d("motor_speed_kn", cfg.motor_speed_kn);
        cfg.from_deg = d("from_deg", 0.0);
        cfg.to_deg = d("to_deg", 180.0);
        cfg.by_deg = d("by_deg", 5.0);

        let wind = Grid::parse(&read(&dir.join(sc.get("wind").str()))?)
            .map_err(|e| format!("wind: {e:?}"))?;
        let mut w = GridWeather::new(wind).map_err(|e| format!("wind: {e:?}"))?;
        if sc.has("current") {
            let c = Grid::parse(&read(&dir.join(sc.get("current").str()))?)
                .map_err(|e| format!("current: {e:?}"))?;
            w = w.with_current(c).map_err(|e| format!("current: {e:?}"))?;
            // the runner: `Currents = have_cur && currents (default true)`
            cfg.currents = b("currents", true);
        }
        tweak(&mut cfg);
        let ll = |p: &J| LatLon {
            lat_deg: p.f("lat"),
            lon_deg: p.f("lon"),
        };
        let mut req = Request::new(
            ll(sc.get("start")),
            ll(sc.get("end")),
            sc.f("departure_ms") as i64,
            cfg,
        );
        req.max_points = 1_000_000;
        req.max_steps = self.max_isochrones();
        route(&req, &w, &NoHazards, &mut NoControl).map_err(|e| format!("{e:?}"))
    }
}
