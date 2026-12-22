<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Porting notes: `isochrone`

Upstream: `rgleason/weather_routing_pi` at `v1.15.45.7`, commit
`ed07e567c22e5c65d1711f7a4ded654101912043`. Line numbers are in that
commit. All trigonometry is from the `libm` crate; there is no `mul_add`.

## Task A3: geodesy, weather sampling, wgrid

| Upstream | Rust | Notes |
|---|---|---|
| `georef.cpp:998` `adjlon` | `geo::adjlon` (private) | same constants (`SPI`, `TWOPI`, `ONEPI`) |
| `georef.cpp:1015` `ll_gc_ll` | `geo::gc_destination` | WGS84 **ellipsoid** (the upstream comment says sphere; the code takes the ellipse branch). The `brg == 90 or 180` nudge of 1e-9 is kept |
| `georef.cpp:1152` `ll_gc_ll_reverse` | `geo::gc_inverse` → `(bearing_deg, dist_nm)`; `geo::gc_bearing_deg` | ellipsoid; under 0.1° apart in lat and lon it uses `DistanceBearingMercator` |
| `georef.cpp:1391` `DistanceBearingMercator` | `geo::distance_bearing_mercator` (private) | argument order kept: the end point comes first |
| `georef.cpp:1262` `DistLoxodrome` | `geo::loxodrome_distance_nm` (private) | |
| `georef.cpp:1290` `DistGreatCircle` | `geo::gc_distance_nm` | flat-earth under 10 nm, else a **sphere** of radius 6378137 m (3444.05 nm), not 3440.065 |
| `GribRecord.cpp:43` `interp_angle` | `weather::interp_angle` | |
| `GribRecord.cpp:1079` `getInterpolatedValues` | `weather::vector_sample` | wind and current; see below |
| `GribRecord.cpp:948` `getInterpolatedValue` | `weather::scalar_sample` | wave height and direction |
| `GribRecord.cpp:588` `InterpolatedRecord` | `weather::corner` | time interpolation, per grid point |
| `GribRecord.h:816` `isXInMap`, `isYInMap` | `weather::locate` | |
| `WeatherDataProvider.cpp:82` `GetGribWind` | `GridWeather::wind_polar`, `wind` | classic returns knots; we stay in m/s |
| `WeatherDataProvider.cpp:115` `GribCurrent` | `GridWeather::current_polar`, `current` | classic adds 180° afterwards; we do not (see below) |
| `WeatherDataProvider.cpp:458,469` `GetSwell`, `GetWaveDirection` | `GridWeather::waves` | negative values become 0 |
| (new) | `wgrid::Grid::{parse,to_bytes}` | no upstream twin |

### What the classic interpolation is

1. **Space is not bilinear.** The weights are `(3 − 2d)·d²` ("pseudo
   Hermite", `GribRecord.cpp:1007`), the same in x and y.
2. **Wind and current interpolate speed and angle, not u and v**
   (`GribRecord.cpp:1160-1195`). Each of the four corners gives
   `m = sqrt(u² + v²)` and `a = atan2(u, v)`. Speed is blended linearly, the
   angle with `interp_angle` (wrap-around at ±π), x first, then y. The
   result is `A = a·180/π + 180`: the direction the vector comes **from**,
   0…360. `Weather::wind` turns `(m, A)` back into `(u, v)`;
   `Weather::wind_polar` returns the classic numbers untouched. The
   engine should use `wind_polar` where it needs bit parity with the C++.
3. **Wind and current need all four corners** of both u and v
   (`nbval <= 3` returns false, lines 1145 and 1153).
4. **Scalars** (wave height, wave direction) are blended linearly with the
   same smoothstep weights, and **three corners are enough**: a triangle
   scheme (`GribRecord.cpp:1033-1076`) fills in the missing one. Two or
   fewer corners: no value.
5. **Time:** the classic code interpolates whole records first
   (`InterpolatedRecord`): at every grid point `(1 − d)·v1 + d·v2`, and NaN
   if either record is NaN there. We do the same at the four corners
   only, which gives identical numbers. `d` is the fraction of the time
   between the two steps.
6. **Edges:** a point is in the grid when `west ≤ lon ≤ east` and
   `south ≤ lat ≤ north`; longitude is also tried one lap east and one
   lap west (`GribRecord.cpp:953-961`). The index past the last column or
   row folds back to the last one.

### Changes from upstream, and why

- **Units:** m/s and degrees true; upstream converts to knots in
  `GetGribWind` and `GribCurrent`. The engine does its own conversion.
- **Current direction:** upstream's `currentDir = A + 180` is not applied;
  `current_polar` returns the *from* direction like `wind_polar`. The
  engine adds 180° where the classic code does.
- **Whole-world grids:** upstream widens `isXInMap` by one `Di` when the
  grid covers 360° (`Lo2 + Di >= 360`, `GribRecord.h:822`), relying on a
  duplicated column. A `.wgrid` never crosses 180° (docs/wgrid.md), so the
  case is not ported. Reading past the last column would be out of range.
- **Wave height and direction come as a pair** in `GridWeather::with_waves`;
  upstream asks for them one by one and treats a missing one as NaN.
- **Exactly on a step time** (`d == 0`) we use that step alone. Upstream
  `InterpolatedRecord` would produce NaN where the *next* step is NaN even
  at `d == 0`; the host (grib_pi) code that picks the records is not in
  this repository, so what it does at an exact step time is unverified.
  The two differ only where a step has holes.
- **Wave direction in time** is blended as an angle (`interp_angle`, 180),
  which is what `InterpolatedRecord(..., dir = true)` does. Whether grib_pi
  passes `dir = true` for wave direction is also unverified. In *space*
  upstream blends wave direction as a plain number (`dir = false` in
  `GetWeatherParameter`), which is wrong across 0°/360°; kept for parity.
- **Waves are not golden-tested yet.** The C++ runner feeds no waves, so wave
  sampling (and the time rule for wave direction) has no golden counterpart.
  It gets one in Task A8 if the classic consumes waves; otherwise it stays
  tested only by hand-worked tests.
- **Infinite values** in a `.wgrid` are refused; upstream has no such file.
- **Earth radius:** `geo::EARTH_RADIUS_NM` (3440.065) exists for code with
  no classic twin. Nothing ported uses it: upstream uses the WGS84 figures.

### Checks

`gc_*` expected values come from `georef.cpp` compiled on its own
(`g++ -O2 -ffp-contract=off`, glibc libm); they agree with the Rust port to
better than 1e-10°. Last-bit differences between glibc and `libm` are
expected and are why the tests have a tolerance.

## Task A5: one step from one point (`Position::Propagate`)

Files: `config.rs`, `position.rs`, `boat_speed.rs`, `propagate.rs`,
`sun.rs`. Angles keep the classic's conventions inside `boat_speed.rs`
(a vector's direction `d` has components `(cos d, sin d)`; speeds in knots).

| Upstream | Rust | Notes |
|---|---|---|
| `Position.cpp:216` `Position::Propagate` | `propagate::propagate` | see "Changes" |
| `Position.cpp:180` `Position::rk_step` | `propagate::rk_step` (private) | swell and latitude are checked at the point stepped from, as upstream (it builds `WeatherData(this)`); wind and current at the sample; the weather time does not advance (the `rk_time` arguments are unused upstream) |
| `Position.cpp:65` `Position::Position(...)` | `Position::new`, `Position::start` | coordinates snapped to 2e-11° (`EPSILON`) |
| `Position.cpp:84` copy constructor (the "behind the lines" point) | `point.clone()` in `propagate` | copies the point's own parent, polar, counts and mask |
| `Position.h` fields | `position::Position` | parent is an index (`parent`) plus the parent's place (`parent_at`, which the search-angle rule reads); no ring links: the ring is the `Vec` order |
| `RoutePoint.h` `DataMask` | `position::DataMask` | bits as upstream; climatology bits never set |
| `ConstraintChecker.h` `PropagationError` | `position::PropagationError` | same numbers (`NoValidAngles` = `PROPAGATION_ANGLE_ERROR` = 15); `PowerLimit = 16` is new |
| `RoutePoint.cpp:262` `WeatherData::ReadWeatherDataAndCheckConstraints` | `boat_speed::read_weather` | order kept: swell, latitude, current, wind, true wind, wind against current |
| `WeatherDataProvider.cpp:296` `ReadWindAndCurrents` | same function | GRIB path only |
| `WeatherDataProvider.cpp:82,115` `GetGribWind`, `GribCurrent` | same function | `x · (3.6/1.852)` m/s → kn; current direction + 180 (`> 360` → −360), as upstream |
| `WeatherDataProvider.cpp:193` `GroundToWaterFrame` | `boat_speed::ground_to_water_frame` | |
| `WeatherDataProvider.cpp:240` `TransformToGroundFrame` | `boat_speed::transform_to_ground_frame` | |
| `RoutePoint.cpp:147` `BoatData::GetBoatSpeedForPolar` | `boat_speed::boat_speed_for_polar` | motor, up/down efficiency, night efficiency, current |
| `RoutePoint.cpp:306` `BoatData::GetBestPolarAndBoatSpeed` | `boat_speed::best_polar_and_boat_speed` | sail-plan, tack and jibe time |
| `SunCalculator.cpp` `CalculateSun`, `GetDayLightStatus` | `sun::is_night` | see "Changes" |
| `ConstraintChecker.cpp` swell, latitude, true wind, wind vs current | inside `read_weather` | |
| `ConstraintChecker.cpp` `CheckMaxApparentWindConstraint` | `boat_speed::apparent_wind_ok` | `true` = allowed |
| `ConstraintChecker.cpp` `CheckMaxCourseAngleConstraint`, `CheckMaxDivertedCourse` | `boat_speed::course_angle_ok`, `diverted_course_ok` | `pow` and `sqrt` from `libm` |
| `RouteMap.h:214` `RouteMapConfiguration` | `config::Config` | defaults from `WeatherRouting::DefaultConfiguration` and the XML loader (diverted 90°, search 120°, 0…180 by 5, currents off) |
| `RouteMap.cpp:114` `RouteMapConfiguration::Update` (the part without OpenCPN) | `Config::set_route`, `Config::degree_steps` | `positive_longitudes`, `StartEndBearing`, `DegreeSteps` |
| `Utilities.cpp` `heading_resolve`, `average_longitude`, `deg2rad`, `rad2deg` | `boat_speed::heading_resolve`, `config::average_longitude`, ... | same expression order |
| `test/Position_tests.cpp` `ConstructorBasic` | `tests/a5_propagate.rs::position_constructor_basic` | the JSON tests are not ported (no JSON here) |

### Changes from upstream, and why

- **Result, not a ring.** `propagate` returns the children in heading order
  (the ring) plus a count for every refusal; upstream builds the circular
  `Position` list and an `IsoRoute` (`BuildSkipList`), which is Task A6.
  Fewer than three children: nothing is returned, and the outcome says
  `NoValidAngles` and counts `fewer_than_three`, as upstream.
- **More inputs.** `propagate(point, index, dt_s, t_ms, cfg, weather)`:
  `index` becomes the children's `parent`; `dt_s` is `UsedDeltaTime` and
  `t_ms` is `configuration.time`; the weather comes in through `Weather`
  instead of `configuration.grib`. Upstream's `Propagate` also marks the
  point `propagated`; here the caller does.
- **Refusals counted per heading.** Upstream keeps one `propagation_error`
  (the last). Here every heading that does not become a child adds one to
  one counter, and a refused point adds one to one counter.
- **NaN or infinite wind is no wind** (`WindDataFailed`); it is never read
  as a calm. A NaN current is no current (upstream: missing current = 0).
  A NaN wave height passes the swell limit (upstream: `NaN > max` is false);
  that is the classic's, kept.
- **No climatology, no data-deficient fallback** (`AllowDataDeficient` takes
  the weather of the parent): not ported. Wind that is missing refuses the
  point. `DataMask` keeps the bit `DATA_DEFICIENT_WIND` for later.
- **No land, boundary or cyclone-track checks** here. Land comes in with the
  hazards trait (the reference runs have land off); there is no
  climatology to build cyclone tracks from.
- **`FindBestPolarForCondition` gets the signed angle,** as upstream passes
  it, not one folded to 0–180. Upstream's contour test folds it itself; its
  compromise search (`headingInRange` and the angle scores) uses it as it
  is, so a port-tack angle scores differently from the same starboard
  angle. Kept for parity (see PORTING.md of the polar crate: its
  `find_best_polar_status` also takes the raw value).
- **`parent_heading != NAN` is always true upstream** (comparison with NaN),
  so the tack test runs for the start point as well; there
  `parent_heading` is NaN, the products are NaN and no penalty applies. The
  same here, without the dead test.
- **A penalty longer than the step** gives a negative time and a boat that
  moves backwards. Upstream does the same; kept. The step is never shorter
  than 10 s and penalties are minutes at most, so it only shows if the
  settings are odd.
- **`data_mask` accumulates over the headings of one point**, as upstream:
  once a heading used the engine, every later child carries the
  `MOTOR_USED` bit. It is metadata only.
- **Night:** `sun::is_night` is `GetDayLightStatus` without its cache. The
  upstream cache is keyed by day and a 1° cell and keeps whichever place
  asked first, so its answer depends on the order of the questions. We
  compute at the place asked. Hours come from `convHrmn` + `GetHour(UTC)`,
  which equals the hour of the decimal time only when the machine's zone is
  UTC (the reference harness sets `TZ=UTC`). Midnight sun counts as night,
  as upstream (its "never rises" flag is set when the sun never sets as
  well, and is tested first). `sunElevation` is not ported (not used).
- **Rounding of `ctw`:** `parent_bearing` is the unwrapped `twdOverWater +
  twa` (up to 540°), as upstream.
- **Power boats (new, no classic twin).** Headings are true headings all
  round, `0, s, 2s…` with `s = power_heading_step_deg` (default 10°). The
  speed is `PowerProfile::speed_kn` with the water-relative wind and the
  waves at the point; a `None` answer counts as `power_limit`. No polars,
  no tack, jibe or sail-change time, no up/down/night efficiency, no motor,
  no apparent-wind limit (the profile has its own wind limit). The search
  angle, course angle and diverted-course limits, the swell, latitude and
  true wind limits, currents, Newton and RK4 apply. `parent_heading_deg`
  and `parent_bearing_deg` both hold the true heading. In RK4 the
  heading is held (not rotated by the wind direction at the sample) and
  corrected by the course difference as the sail version corrects its angle.
  With a wind from a multiple of `s`, 0…180 by `s` on both tacks gives the same
  headings, so the classic with a flat polar is the check
  (`power_headings_all_round`).
- **Defaults:** `Config::new` uses the classic's. Design §3.2 lists others
  (max diverted course 120°, true wind angles 40…160 by 10); the plugin sets
  those on top.
- **`use_optimal_angles`** of the plan is the classic's `OptimizeTacking`:
  `Config::optimize_tacking`. The classic has no other "best VMG angles"
  mode in `Propagate`.

### Checks

`reference/propagate-harness.cpp` runs the classic `Position::Propagate` on
39 fixed cases (build as in `reference/README.md`, target
`propagate-harness`; weather grids from `reference/make-a5-wgrids.py`);
`reference/make-a5-golden.py` turns its output into
`tests/a5_golden_data.rs`. The cases include wind against current with a
positive threshold either side of the dot product, a current from under
180°, night at 170°E, 200°E (positive longitudes), in the midnight sun and
with the motor, the diverted-course and course-angle rules near the end, a
two-polar boat with both contour attributes (sail-plan change), a crossing
of 180°, a point dropped for fewer than three children, and RK4 with a tack
penalty and with optimized tacking. The harness aborts if `TZ=UTC` did not
take effect.

Results agree **exactly** (tolerance 0, every position bit for bit): the
polar keeps its speeds as `f32` like the classic `float`.

### Power boats, missing data (design §4.1)

- **Waves, height without direction:** the limits still apply; the
  direction is taken as head seas (head limit and wave table). A height
  that is NaN is no data; one that is infinite is refused.
- **No wave height** where the profile has a wave table or a wave limit:
  the speed is not reduced and no wave limit is checked; every child has
  `DataMask::WAVES_MISSING` and `PropagateOutcome::waves_missing` is true,
  for the result to say "No wave forecast: speed not reduced for waves,
  wave limits not checked".
- **No wind** does not refuse a point when the profile has neither a wind
  table nor a wind limit. The wind constraints (true wind, wind against
  current) are skipped then. Sail still needs the wind.
- `Config::new_route_defaults` has 40…160 by 10 and a diverted course of
  120° (design §3.2). These are **not** the classic's: the tag's
  `WeatherRouting::DefaultConfiguration` (line 3552) has 0…180 by 5 and
  90°, which is what `Config::new` has.
