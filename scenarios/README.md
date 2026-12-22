<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Golden scenarios

Each `NAME.json` is one whole run. The C++ reference runner
(`reference/runner.cpp`, the classic weather_routing_pi v1.15.45.7 router)
and the Rust engine both read the same file. The runner's answer is
`golden/NAME.json[.gz]`; `crates/golden/tests/golden.rs` compares them (design
§9.3). `reference/make-a8-scenarios.py` writes the files here;
`tools/make-wgrid` writes the weather (`testdata/wgrid/`). Both are
deterministic.

## Format

Paths are relative to the scenario file. Unknown keys are an error in the Rust
reader, so a scenario cannot carry a setting that only one side obeys.

```json
{
 "name": "what it is for",
 "start": {"lat": 50.0, "lon": -5.0},
 "end":   {"lat": 49.99, "lon": -4.1},
 "departure_ms": 1798761600000,
 "polar": "../testdata/polars/cruiser-35ft.pol",
 "boat": "../testdata/polars/two-sail.xml",
 "wind": "../testdata/wgrid/uniform-w.wgrid",
 "current": "../testdata/wgrid/current-cross.wgrid",
 "settings": {"delta_time_s": 3600, "integrator": "newton"},
 "max_steps": 300
}
```

- `polar` **or** `boat` (a boat file; both contour attributes on every polar,
  see `reference/README.md`). `current` is optional.
- Every scenario is `Step::Fixed` (`delta_time_s`, 3600) and starts from the
  classic's defaults (`Config::new`: 0–180° by 5, diverted course 90°, search
  angle 120°, `exact_arrival` off). `settings` lists only what differs:
  `integrator` (`newton`, `runge_kutta`), `from_deg`, `to_deg`, `by_deg`,
  `max_diverted_course_deg`, `max_course_angle_deg`, `max_search_angle_deg`,
  `max_true_wind_kn`, `max_apparent_wind_kn`, `max_swell_m`, `max_latitude_deg`,
  `tacking_time_s`, `jibing_time_s`, `sail_plan_change_time_s`,
  `wind_vs_current`, `upwind_efficiency`, `downwind_efficiency`,
  `night_efficiency`, `currents`, `optimize_tacking`, `inverted_regions`,
  `use_motor`, `motor_speed_threshold_kn`, `motor_speed_kn`.
- Land, boundaries, climatology and waves are off in both programs.
- `max_isochrones` (optional): where the Rust engine stops, when the runner's
  `max_steps` (turns of its loop, some of which only fetch weather) is not the
  same number.

## The scenarios (25)

All start at 50°N 5°W on 2027-01-01 00:00 UTC.

| Scenario | What it covers |
|---|---|
| `uniform-n`, `-ne`, `-e`, `-se`, `-s`, `-sw`, `-w`, `-nw` | 6 m/s from each compass point, 60 nm east, cruiser, Newton: every point of sailing from dead upwind to dead downwind |
| `uniform-w-rk4` | the same from the west with Runge-Kutta |
| `veering`, `veering-rk4` | a wind that veers with place and time, 80 nm north-east |
| `gradient`, `gradient-rk4` | wind from 250° growing from 3 to 12 m/s eastwards, 70 nm east |
| `hole`, `hole-rk4` | a calm patch (0.5 m/s) across the way, 60 nm east |
| `current`, `current-rk4` | a cross current that changes with place, wind from 300° |
| `penalties-tack` | chaotic wind, 60 nm west into it: a minute per tack, efficiencies below 1 (including night) |
| `penalties-jibe` | the same wind, 70 nm east: 45 s per jibe |
| `motor` | the calm patch with the engine on below 4 kn of boat speed, at 5 kn |
| `inverted` | chaotic wind with inverted regions on (a hole in the front) |
| `max-wind` | wind grows to the north; a 17 kn limit rejects points in the north, the route stays south |
| `two-polars` | a racer and a cruiser polar (both contour attributes), 2 minutes per sail change |
| `power-7kn` | a flat 7 kn polar, headings 0–180° by 10 |
| `arrival-quirk` | 60 nm due north in a west wind, flat 6 kn polar: the classic cannot solve the last leg and gives the end of the step as the arrival (kept as upstream; see `tests/upstream_bugs.rs`) |

Each of `veering`, `gradient`, `hole` and `current` has a Newton and a
Runge-Kutta run. `crates/golden/tests/features.rs` checks that each scenario
does what its name says (tacks on the route, the limit binds, the engine
saves time, and so on): turning the feature off changes the answer.

## To add

| Scenario | Why it is not here |
|---|---|
| `irish-sea` (upstream `ci/testdata/irish-sea-uniform-wind.grb`) | Needs a one-time GRIB to `.wgrid` conversion. `grib_dump`/eccodes, `cfgrib` and `pygrib` are not installed here and this repo has no GRIB reader on purpose. The file holds constant U 6 m/s, V 0 (so the same wind as `uniform-w`) on a 41×31 grid of 0.2° over 51–57°N, 9–1°W for 9 steps 3 h apart (`dhruva-weather/testdata/README.md`); the scenario adds that grid's geometry and a route across the Irish Sea. |
| NOAA coastal case | to add (needs the user's OK to download). The NOAA files already in `dhruva-weather/testdata` are single forecast hours (f024), which cannot give a multi-step run. |
| NOAA ocean case | to add (needs the user's OK to download), as above. |

## Bounds

Design §9.3 (`crates/golden/src/compare.rs`): arrival within max(1% of the
passage, 10 min); track within max(0.5 nm, 1% of its length) by Hausdorff
distance; each isochrone within max(1 nm, 1% of its distance from the start)
by Hausdorff distance, with its area within 2%; the same number of
isochrones.

Second, tight bounds (what the port achieves, so a regression shows early):
isochrone points within 1e-9°, step lengths within 1e-5 s, the same ring and
point counts, route points within 1e-9° with the same times and depths, the
arrival to the millisecond. Five scenarios do not meet the point-for-point
bound; they are held to what was recorded (`KNOWN` in
`crates/golden/tests/golden.rs`, causes in `crates/isochrone/PORTING.md`,
"Golden deviations"). A bound is never widened to make a scenario pass.

A failure names the scenario and the first isochrone that diverged and
writes both rings (and both routes) to `target/golden-diff/NAME/`.
