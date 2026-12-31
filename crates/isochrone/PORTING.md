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

## Task A6: isochrone merging (`ring.rs`, `merge.rs`, `reduce.rs`)

Upstream: `src/IsoRoute.cpp`, `include/IsoRoute.h`, the skip-list parts of
`src/Position.cpp` (`BuildSkipList`, `ComputeQuadrantFast`,
`SkipPosition::{Copy,Remove}`, `DeletePoints`) and `RouteMap::ReduceList`
(`src/RouteMap.cpp:247`).

| Upstream | Rust | Notes |
|---|---|---|
| `IsoRoute` | `ring::RouteId` into a `ring::Pool<P>` | skip list head, direction, parent, children (`VecDeque`) |
| `Position` (ring links) | pool node with `prev`/`next` indices | `P: IsoPoint` rides along; lat/lon read once at entry |
| `SkipPosition` | pool skip node | `point`, `quadrant`, `prev`, `next` |
| `IsoRouteList` (`std::list`) | `ring::RouteList` = `VecDeque<RouteId>` | |
| `IsoRoute::IsoRoute(SkipPosition*, dir)` | `Pool::add_ring`, `new_route` | `add_ring` also builds the skip list; ends with `minimize_lat` |
| copy constructor, `SkipPosition::Copy` | `Pool::copy_route` | children are not copied (upstream either); the new points get `mark_copied` |
| `Normalize` | `Pool::normalize` (`normalize_ring`, `normalize_pair`) | see below |
| `Merge` | `Pool::merge`, `merge_level`, `merge_into` | |
| `FixSkipList`, `UpdateEnd`, `SwapSegments`, `InsertSkipPosition` | private in `merge.rs` | |
| `TestIntersectionXY` | `merge::test_intersection_xy` | exact order of operations; `da = ax² + bx²` is upstream's (looks like a typo), kept |
| `COMPUTE_MIN_MAX`, `COMPUTE_STATE`, `UPDATE_STATE` | `compute_min_max`, `compute_state`, `update_state` | the macro is a `switch` with fall-through and `goto`s into other cases; every case is written out and tested against the macro for every state and place (`updtable`) |
| `IntersectionCount`, `Contains`, `CompletelyContained`, `ContainsRoute`, `ClosestPosition`, `FindIsoRouteBounds`, `MinimizeLat`, `RemovePosition`, `SkipCount`, `Count`, `UpdateStatistics`, `ResetDrawnFlag` | same names in snake case on `Pool` | |
| `IsoChron::Contains`, `IsoChron::ClosestPosition` | `chron_contains`, `chron_closest_position` | over any list of ring ids |
| `RouteMap::ReduceList` | `Pool::reduce_list` | same list order (see below) |
| `IsoRoute::ReduceClosePoints` | `Pool::reduce_close_points` | |
| (new) per-isochrone cap | `Pool::thin_to_max_points` | not classic; see below |

Not ported, left to Tasks A5/A7: `IsoRoute::Propagate`, `PropagateToEnd`,
`IsoChron::PropagateIntoList` (they call `Position::Propagate`), the
`IsoChron` constructor (grib bookkeeping), `Print`, `PrintSkip` (stdout).
The upstream tests that call those are not ported either.

### What A7 must do at the call sites

- **Snap before asking.** The classic `Position` constructor rounds
  latitude and longitude to 2e-11°. `chron_contains`, `contains`,
  `closest_position` and `intersection_count` take plain numbers and do
  not round: the caller snaps the query point the same way
  (`EPSILON * round(x / EPSILON)`) before it calls, as the C++ does by
  building a `Position`. The golden test does.
- **Continuous longitude.** Rings use unwrapped longitude, like the classic
  code: a ring that crosses the antimeridian carries longitudes beyond
  ±180, and every compare is plain. There is no antimeridian handling in
  the ring code, as in the classic. A7 must give a whole isochrone one
  continuous longitude range (and the query point the same).
- A cut-off (`Reduced::truncated`) is a warning, not an error.

### What the payload is

`IsoPoint` has `lat_deg`, `lon_deg` and two hooks that default to nothing:
`mark_copied` (the copy constructor `Position(const Position*)` sets
`copied`) and `set_drawn` (`ResetDrawnFlag` clears `drawn`). The merge code
never reads or writes `propagated`, `parent` or anything else; it moves
points between rings without touching them, so A7's `Position` keeps its
parent index. `geo::LatLon` implements it for tests.

The classic `Position` constructor rounds latitude and longitude to a grid
of 2e-11° (`EPSILON * round(x / EPSILON)`). That belongs to A5's `Position`;
nothing here rounds. The golden tests round their inputs the same way.

### Where the C++ relies on pointer identity or on list order

1. **`route1 == route2`** in `Normalize` means "normalising one ring". After
   a merge the code sets `route2 = route1` and carries on in the same call.
   Ids are compared the same way, in one index space (one pool).
2. **`s == s->next`, `spend->prev == spend->next`** (fewer than 3 skip
   entries), `sr->next->next == sr`, `ss == sp`, `sq == sr`: all index
   compares on the skip ring.
3. **`UpdateEnd(spend, sr)`** walks the skip ring from `sr` looking for the
   same entry: index compare.
4. **`p == points` in `RemovePosition`**: the removed point is the head.
5. **`delete route2` while `route1->children` holds it** (the upstream test
   fixture does this: it passes a ring and its own child to `Normalize`).
   In C++ that is a dangling pointer. Our test passes a copy that is
   nobody's child. A ring that is freed stays a `live == false` slot.
6. **Deleted nodes are never reused**: indices stay unique for the life of
   the pool. The C++ frees and may reuse an address, so a stale pointer
   can even compare equal to a new one; here a stale id still points at
   the (empty) slot. Use `Pool::extract` to move the rings you keep into a
   fresh pool. `extract` returns `Extracted { pool, routes, pos_map,
   dead_skipped, rings_dropped }`. **A7 keeps `Position::parent` links
   either by remapping them through `pos_map` (old point id to new point
   id) or by holding a stable id of its own in the payload** (the pool
   never renumbers points while it is alive; only `extract` does). A point
   whose payload is gone is skipped and counted in `dead_skipped`; a ring
   with nothing left is counted in `rings_dropped`. `ring_points` and
   `ring_coords` also leave out dead points, so a caller never meets a
   `None` payload on a walk.
7. **`MinimizeLat` picks the first minimum** (strict `<`), walking the skip
   list from the current head. **`FindIsoRouteBounds` picks the last skip
   point at the maximum latitude** and moves the head there. It does that
   to both rings on every `Merge`, even when `Merge` then returns false.
8. **List order of `ReduceList`**: first ring tried against each of the
   others in order; the result of a merge goes to the back of the list;
   rings that did not merge go back behind it in their old order. Kept with
   a `VecDeque` (`pop_front`, `push_back`, `append` for `splice`).
9. **Order of children and siblings** from `Normalize`: sub-loops are
   pushed to the end of `rl` in the order the recursion returns them;
   children are pushed to the end of `route1->children`. Merging appends
   `route2`'s children after `route1`'s. Same.
10. **The hole-masking loop in `Merge`** (`childrenmask`, `mergedchildren`)
    pops from the front and appends to the back; kept as it is, including
    the `goto remerge_children` that skips `delete r1` when a mask merged.
11. **Skip list start**: `ReduceClosePoints` rebuilds the skip list from the
    last point it kept and does not minimise latitude, so the head of a
    reduced ring is not its lowest point. Contains and the rest do not care.

### The `goto`s in `Normalize`

`reset`, `startnormalizing`, `skip`, `done`, `skipmerge`, `skippr` (and
`skipp`, `skipr`, `startingp`, `startingr`) are labelled loops and blocks
with the same names in comments. The working variables (`s`, `sx`, `sy`,
`state`, `rend`, ...) live at the top of the loop body like the C++
variables: at `done:` the C++ computes `state` from `sx`/`sy` that may not
belong to the current `s`. That is kept, because the results depend on it.

### Changes from upstream, and why

- **Work budget on every loop.** The classic code trusts its lists. Here
  every walk round a ring stops at the number of nodes in the pool, and
  `Normalize` spends from a budget (`3,000,000 + 20·n²` steps for `n`
  points) at every pass of its loops. When it runs out, one ring that was
  being normalised goes on as it stands (the result list gets it, also when
  the budget was already gone on entry to a nested loop: a cut-off loop
  never vanishes); two rings not yet joined stay as they were (`merge`
  says `Unmerged`). Every such cut-off sets a flag that `reduce_list` hands
  on as `Reduced::truncated`, as the merge-attempt budget does.
- **`ReduceList` has two budgets** (attempts `64·n² + 10,000`, total
  `Normalize` work `2·10⁸ + 40·points²`). On some inputs the classic
  `ReduceList` never ends: merge gives two rings, the two merge back, and
  so on (`tests/golden_isoroute/endless_reduce*.loop`: the C++ is killed
  after 10 s). The port stops, puts everything left in the result and sets
  `Reduced::truncated`. A7 should treat that as a warning.
- **`exit(1)` on two inverted rings** is a refusal: `Unmerged`.
- **`RemovePosition` freed the rest of the ring** when it empties the skip
  list; the C++ leaks it.
- **Refused at entry:** NaN or infinite coordinates, fewer than 3 points, a
  direction other than ±1 (`RingError`). The classic code never builds such
  a ring (`Position::Propagate` drops fewer than 3 points).
- **Debug `printf`s** ("grandchild detected", "both have children", "cannot
  merge two inverted routes", "sp == ss.. this is bad", "degenerate case
  not handled properly") are dropped. The harness prints them, and the
  golden comparison skips those lines.
- **`TestAbort`** is a closure given to `reduce_list`. On abort every ring
  the reduction held is freed and the result is `Err(Aborted)`.
- **`ResetDrawnFlag`** is there but only calls the payload hook.

### What the merge really does (so nobody expects more)

The classic union joins existing vertices: where two segments cross it
swaps their tails (`p→s` and `r→q`); it does not insert the crossing point.
Two squares `[0,2]²` and `[1,3]²` give a 6-point ring of area 8, not 7.
It is an over-approximation at each crossing, and with jagged outlines it
can lose a spike's tip (the C++ does: see `stars_*` and the property test,
which therefore uses smooth blobs for the "every input point is kept" half).
One `merge` of two big overlapping rings returns two rings (the outline and
the overlap); `ReduceList` merges those again and the overlap is absorbed.
Holes (inverted regions) only come out of the second round, when a sub-loop
is normalised at level 1 (six circles round an island do it; two crescents
do not: the hole there comes out as a normal ring and is absorbed).
Direction 1 is **clockwise** with longitude to the right and latitude up;
the other winding makes `Normalize` swap the wrong crossings and gives odd
rings (`squares_wrong_winding`).

### The per-isochrone cap (not classic)

`Pool::thin_to_max_points(routes, max_points)` (`DEFAULT_MAX_POINTS` =
5,000), for A7 to call after `reduce_close_points`. If the rings of the
list and their holes hold more points than that together, each ring keeps
`n·max/total` of its points (at least 8, or all if it has fewer), at indices
`⌊i·n/k⌋` from the ring's head: gaps of `⌊n/k⌋` or `⌈n/k⌉` points. The skip
list is rebuilt, the ring starts at its lowest point again.

### Checks

- `tests/golden_isoroute/*.in` + `.out`: 87 scripts (47 hand-made and
  random pairs, 40 `holes_*` with hole children: both rings with holes,
  one with, a ring inside another over its hole, reductions of three,
  normalise) run through the classic
  code (`reference/isoroute_harness.cpp`, built by
  `reference/build-isoroute-harness.sh`, regenerated by
  `reference/run-isoroute-golden.sh`). The Rust port must print the same
  rings: same points in the same order, same skip lists, same bits. Every
  point line ends with a serial the harness gave the point when the script
  made it (kept in `Position::jibes`, which `IsoRoute.cpp` never touches;
  the copy constructor copies it as the Rust payload is cloned), so the
  test also checks WHICH of two coinciding points `reduce_close_points`
  or `remove_position` keeps, and the payload order after swaps. Numbers
  compare bitwise (`-0.0` is not `0.0`).
- `updtable.out`: the `UPDATE_STATE` macro for 9 states × 4 quadrants × 25
  positions. `inttable.out`: one result per line for the 65,536
  integer segment pairs (the test enumerates the inputs in the same loop
  order), then the near-miss and near-touching cases as full `intf`
  lines, for `TestIntersectionXY`.
- A wider run, not in the normal test run: `DHRUVA_A6_FUZZ=<dir> cargo test
  -p isochrone --test a6_golden -- --ignored fuzz`. At the time of the
  port: 21,000 random scripts (pairs, reductions of 3 to 8 rings, 4 to 300
  points, some on a coarse grid so points touch, wrong windings,
  self-crossing rings, inverted regions on and off), all equal to the C++
  bit for bit. `reference/make-isoroute-cases.py DIR --fuzz N SEED` writes
  N random scripts with hole children (300 with seed 777 were all equal);
  run the harness over them (with a timeout) to make the `.out` files.

## A7: the run (`run.rs`, `result.rs`, `budget.rs`, `hazards.rs`)

Ported from `RouteMap::Propagate`, `IsoChron::PropagateIntoList`,
`RouteMap::DetermineDeltaTime`, `RouteMapOverlay::UpdateDestination` and
`RoutePoint::GetPlotData` (weather_routing_pi v1.15.45.7). Copyright lines
are in the files; licence GPL-3.0-or-later.

- Iso 0 is the start as a one-point ring (the merge code handles it: a
  one-point ring is deleted by a ring that contains it and kept as a ghost
  when the bounds miss, as the classic). Iso k+1 has time `T_k +
  trunc(delta_k)`; propagating iso k uses `delta_k` and the weather at
  `T_k`.
- Each step: propagate every point not stepped from before (a copy of an
  older point is skipped), push the child rings, push the old ring (and
  the holes that moved) in front, `reduce_list`, `reduce_close_points`,
  then the 5,000-point cap (not classic), then `extract`. Holes that did
  not move are dropped.
- Reached when the new front contains the end (snapped, 2e-11°). The run
  stops with `ForecastEnded` when the newest front's time is after the last
  step of the wind grid (and of the current grid when the run uses
  currents; classic "Isochrone exceeds GRIB range", the iso at that time is
  kept), with `Blocked { reason: DepartureBeforeForecast }` when the
  departure is before the first step (no weather to start from), with
  `Blocked { reason: NoPointCouldMove }` when nothing propagates, and with
  `StepLimit` after `max_steps` isochrones. `Weather::covers` has no
  default: a source says whether it covers a time (`Coverage`).
- Arrival: `propagate_to_end` over the second-last front's points (rings
  in order, holes after their ring, points from the skip head), strict `<`
  on the time, tack and jibe penalties as classic. Truncated to ms. If no
  point can sail to the end the arrival is the step's end and
  `Warning::ArrivalEstimated` is raised. The landfall test of those legs
  is **one batch** to `check_segments` (the classic asks per point; same
  answers), and `Control::cancelled` is asked before the search, every
  2,000 points and before the batch. A batch answered with a different
  number of results than asked is refused whole (`hazard_no_answer`,
  `Warning::HazardAnswerWrongLength`), as in a step.
- **`PropagateToPoint` quirk** (`RoutePoint.cpp:512`): the local `cog` is the
  wind-from direction and never changes in the loop, so it converges only
  when the bearing to the end is within 180° counterclockwise of it (and
  within 10 tries); for other bearings (about half) it gives NaN and the
  arrival falls back to the end of the step, up to a step too late. It also
  ignores the current in the heading. Kept when `Config::exact_arrival` is
  `false` (`Config::new`, the golden runs). With `exact_arrival: true`
  (`Config::new_route_defaults`) the course over the ground is updated on
  every pass (current included), up to 20 passes, until it is within 0.001°
  of the bearing; `ArrivalEstimated` is raised only if that fails.
  Hand-worked tests: a northbound end in a west wind (flat 6 kn polar) is
  `3600·d/6` s, and with a 1 kn current setting east, `3600·d/√35` s.
- **Nearest point** (`RouteMap::ClosestPosition`, no time asked for): the
  run keeps, for every isochrone, the answer of `IsoChron::ClosestPosition`
  (skip-list order, so ties match; computed while the isochrone's ring pool
  is alive) and whether it contains the end. The search goes from the newest
  isochrone back, and on to an older one only while the one just looked at
  contains the end, taking an older point on a tie (`dist <= mindist`).
  **Holes are searched too:** `IsoRoute::ClosestPosition` goes through its
  children (`IsoRoute.cpp:105-118`). A review note said it was restricted
  to outer rings; the source says otherwise, and the `inverted_stop`
  golden run stops on an isochrone that has a hole.
- Memory (`budget.rs`): the run counts **capacities**, not lengths (a `Vec`
  doubles), the new allocation next to the old one while a `Vec` grows, the
  second pool and the id tables while `extract` runs, the skip entries the
  merges and the cap's rebuilds take (the pool never reuses a slot), and the
  last leg's candidates. It checks before each point's fan, before
  `reduce_list`, before `extract` and after it, and before the last leg;
  `Work::peak_bytes` is the highest figure counted. `extract` reserves its
  arrays exactly. The figures are fixed constants (not `size_of`) so host
  and wasm stop at the same step; a test checks each is at least the host
  size. `tests/a7_memory.rs` has a counting allocator: over many budgets
  the heap stayed at 0.45–0.70 of the limit when `TooBig` came and at 0.70
  of the count when the run finished; the test allows 1.25. That test cannot tell the growth and second-pool
  terms from nothing (the constants leave 1.4 to 2x of room), so
  `budget::tests` and `run::tests::a_pool_that_must_grow…` pin those terms.
  `TooBig` keeps
  the isochrones made (`Error::TooBig { partial, .. }`), as `Cancelled`.
- Hazards in a step: `land`, `shallow` … count **headings**; a point left
  with fewer than three children adds one to `fewer_than_three` (a count of
  points). The classic has no count for land: `CheckLandConstraint` has no
  error code, the heading is skipped, and the point ends with
  `PROPAGATION_ANGLE_ERROR` ("no valid angles"), which is what
  `fewer_than_three` is. So a leg refused for land is counted once as land
  and the point once as dropped, as the classic's point error.
- Minimum step is 10 s in the classic code, not 60 s as the plan says.

Not classic: hazards (`NoHazards` for parity runs), the memory budget
(`TooBig`), cancel and progress, the point cap, `max_steps`, longitude
unwrapping of candidates, dropping of non-finite candidates,
`exact_arrival`.

Whole-run checks (`tests/a7_golden.rs`, data in `testdata/a7/`): nine
scenarios against `reference/runner.cpp`: `spike`, `veering`, `current`
(Runge-Kutta), `upwind45` (tacking, 90 s per tack and 60 s per jibe),
`maneuvers` (jibes with penalties), `inverted` (inverted regions on, a
hole in isochrone 9), `inverted_stop` (stopped on that isochrone: the
nearest point of a front with a hole), `forecast_ended` and `blocked`.
Achieved: same isochrone count, times, ring and point counts and the
classic's own statistics; points within 1.0e-10° (a few steps of the
2e-11° snap, from libm vs glibc in the last bit); step lengths within
1.1e-7 s; arrival identical to the millisecond; route points within
4e-11°; leg figures within 8.6e-7 (a time in seconds; angles and speeds
1e-7 or better); route depths and tack and jibe flags identical.

## Task A8: golden scenarios (`crates/golden`)

25 scenarios (`scenarios/`, `scenarios/README.md`) against `golden/`, the
classic runner's answers (g++ 15.2 `-O2 -ffp-contract=off`, glibc, wxBase
3.2.9; named in each file). Design §9.3 holds for all 25 with a wide margin
(the worst isochrone is 0.2 nm off against a 1 nm bound; the arrival is equal
to the millisecond in all 25; the track is within 1e-12 nm).

Achieved, 20 scenarios: isochrone points within 5e-11° of the classic (the
2e-11° snap, a few steps), step lengths within 1e-5 s, equal ring and point
counts, route points within 1e-14°, equal route times and depths.

### Golden deviations (not bugs that were found)

Three scenarios have a few points that are not equal to the classic. The
tests hold them to what was recorded (`KNOWN` in `tests/golden.rs`). The
entry fails if the scenario now agrees exactly (delete it), and also if it
is now more than twice as close as recorded ("tighten this KNOWN entry").

| Scenario | First point off | Largest | Count differs from |
|---|---|---|---|
| `hole` | isochrone 31 | 1.4e-6° (9e-5 nm Hausdorff) | never |
| `hole-rk4` | isochrone 30 | 5e-9° (3e-7 nm Hausdorff) | never |
| `motor` | isochrone 7 | 1.2e-6°, later 0.38° (0.2 nm Hausdorff) | 15 (−1 point) |

- **`hole`, `hole-rk4`, `motor` (cause shown for `motor`, isochrone 7).** One
  child differs by 1.2e-6° in latitude. The Rust and the classic course
  through the water differ by one unit in the last place (360.0000010295589
  against 360.00000102955897; the wind direction is 1 ulp apart, from `libm`
  against glibc `atan2`). The classic then does `heading_resolve(cog)`, which
  makes the bearing 1.03e-6° (a course 1.8e-8 rad from due north), and
  `ll_gc_ll` is numerically unstable there: `phi2 = atan(-(…)·sin(al21)/(onef·M))`
  divides by `M ≈ 1e-8`. Running the Rust `gc_destination` with the classic's
  bearing gives the classic's latitude (50.0674855674); with Rust's bearing
  it gives Rust's (50.0674843374). So the ported function agrees; its input
  differs in the last bit. Such courses are common in the scenarios because
  the grid winds are `f32` (a wind from 250° is 250.000001°) and headings are
  multiples of 5°. A later point is then a different point, and the merge
  differs by a point or two. The `atan2` difference is **kept on purpose**:
  Rust uses `libm` so a wasm build gives the same bits as native; matching
  glibc would break that.
- **Fixed: the "first avoid" point (was `uniform-sw`, `power-7kn`).** When a
  heading falls outside the search angle the classic adds one extra point
  behind the lines (`Position.cpp:261-266`, 95% of the way back to the
  parent) so the new front joins the old one. It is made with the copy
  constructor and is **not** snapped to the 2e-11° grid; every real child
  is. The port snapped every candidate in `run.rs`, so that one point moved
  by up to the grid step and the last isochrones differed by a point or two
  (up to 2.5e-2° after the merge). Only real children are snapped now. Both
  scenarios agree with the classic to 1e-9° and their `KNOWN` entries are
  gone.

### Upstream bugs kept, with a fix behind a setting

- **Arrival** (`RoutePoint.cpp:512`): see Task A7 above. `arrival-quirk` is
  60 nm due north in a west wind with a flat 6 kn polar. The classic's
  arrival is 36040 s (the end of the step); with `exact_arrival` the port
  gives 36002 s. `fixed_upstream_bug_exact_arrival` (`tests/upstream_bugs.rs`)
  checks that `exact_arrival = false` reproduces the classic to the
  millisecond, and that `exact_arrival = true` equals the last route point's
  time plus the remaining distance over 6 kn, to a second.
- **Whole seconds of time (classic, kept):** an isochrone's time advances by
  `(int64)delta` seconds while its points move by the full `delta`. Over the
  31 isochrones of `arrival-quirk` the boat is about 12 s ahead of the
  clock: the arrival is 36002 s where distance over speed is 36014 s.

### Not covered

Waves (`.wgrid` Hs and direction) are not used by any golden scenario: the
runner sets no wave data, and the classic reads waves only for the swell
limit. Irish-sea and the NOAA cases are "to add" (`scenarios/README.md`).

## A9: the safety mask, the distance grid, the step that follows the water

Nothing here is from the classic plugin; no reference exists (design §9.4).
Files: `mask.rs`, `follow_water.rs`, `fake_hazards.rs` (feature
`test-hazards`), and the parts of `run.rs`, `propagate.rs`, `config.rs`
named below. With `NoHazards` and `Step::Fixed` nothing a run does has
changed: the A5, A6 and A7 goldens pass unchanged.

- **`Mask`** (`mask.rs`): 2 bits a cell (0 open, 1 land, 2 check; the
  unused code 3 reads as check), at most 4,000,000 cells. Built only by
  `Mask::new` (every cell starts as check) or `Mask::from_packed`, which
  refuse a size over the cap (a `u64` product, so no overflow), no cells, a
  corner or cell that is not a number, and bytes of the wrong length. A
  mask that exists is therefore valid.
- **`Mask::segment_is_open`**: true only if every cell the leg touches is
  open. The leg is cut along the great circle into pieces of at most 8
  cells (at most 4,096 pieces); each piece is walked as a straight line in
  cell units, **every cell it touches counts, a grazed corner or an edge
  too** (a 1e-9 cell margin). Any part outside the mask, a number that is
  not one, or a mask over the antimeridian that the leg leaves: not open.
  Longitudes are read round to the first lap east of the mask's west
  edge, so a mask may run past 180° east. **The chord too**: the host may
  follow the great circle or the straight line on the map (G17 does not
  say; the fake follows the straight line), so the whole straight chord
  must also be open. `Hazards::check_segments` now says a leg is a great
  circle, and G17 must say so too.
- **The mask only filters** (`follow_water::Masked`, a wrapper round the
  `Hazards`): a leg whose cells are all open is answered clear without a
  call, **but only when the check's options are the ones the mask was
  requested with** (draft, clearance and depth; anything else, a NaN too,
  checks everything); the rest go on, in batches of at most 10,000. An answer of the
  wrong length from the engine is passed on as a wrong length (an empty
  list), never filled with clear: the caller refuses the whole call. The
  run counts both (`Work::segments_asked`, `Work::segments_masked_open`).
- **The final check of the route does not use the mask** (it goes to the
  chart engine itself), so a bad mask can cost a detour never, but a
  crossing only if the engine's own check agrees it is clear.
- **`DistanceGrid::from_mask`**: an exact Euclidean distance transform
  (Felzenszwalb and Huttenlocher, one pass along the rows, one along the
  columns), 4 bytes a cell (16 MB at the cap, not 8). A cell is
  `cell_deg · 60` nm high and as wide as at the highest latitude of the
  grid, so a distance is never overstated. The stored number is centre to
  centre; `distance_nm(at)` takes a cell's diagonal off it, **made at the
  widest cell (the lowest |latitude|) and 0.5% long**, so it is a lower
  bound on a grid across the equator or from 0 to 60°N too (the width in
  the centre distance is the narrowest, taken a cell's latitude beyond the
  grid's highest); it gives 0 outside the grid. `FollowWater::distance_nm`
  is also **never more than the distance to the mask's edge**
  (`edge_distance_nm`): the grid knows nothing outside it.
- **The mask request** (`run.rs::mask_request`): the box of start and end
  with a margin of its own size (at least 0.5°), in cells of 0.01°,
  0.0125°, 0.02°, 0.025° or 0.05° (the one near 1/100 of the box), coarser
  (0.1°, 0.25°, 0.5°) if that would pass the cap. Each edge is then taken
  to the nearest cell line counted from 0°, so it moves by half a cell at
  most. The grid is fixed so that passages in the same waters ask for the
  same chart blocks.
- **`Step::FollowWater { min_s, max_s }`**: once an isochrone is made, its
  own points give *d* (the smallest `distance_nm` over them) and *v* (an
  upper bound on the boat's speed: the polar's fastest cell in the wind of
  up to every point sampled, **at the isochrone's time and at the longest
  step later**, every point of a front of 200 or fewer, else 64 to 128
  evenly spaced, plus the next column; the motor, `cruise_kn`
  for a power boat, any efficiency above 1, cross-over bonus; plus the
  strongest sampled current; the fastest cell of the whole table if the
  wind is missing anywhere). The step to the next isochrone is
  `0.5 · d / v`, held to `[min_s, max_s]`, **then no longer than the classic
  start and end rule allows with `max_s` as its set step** (the classic
  `DetermineDeltaTime` factor, 10% to 100% within 40 nm), never under 10 s,
  whole seconds. The classic computes the step from the isochrone before
  the newest; this one uses the newest, which is where the boat is.
  `d = ∞` (no hazard in the mask, or `NoHazards`) gives `max_s`; hazards
  that are active with **no mask** give `d = 0`, so the shortest step and
  the finest fan.
- **The finer fan**: a point with `d` under `Request::fine_reach_steps`
  (default 4, `FINE_REACH_STEPS`) of the step being sailed, at `v`
  (`fine_reach_steps · step · v`), and never over two longest steps'
  sailing (`2 · max_s · v`, which `f64::INFINITY` gives), tries headings by
  at most 5° (`Config::fine_step_deg`), for power boats too. `fan` in the
  memory count is the finer one. (Dhruva's own; first version used the
  two-longest-steps limit alone: on a 40 nm coastal run that made every
  point "near", 2.2× the work for an arrival 0.01% earlier.)
- **A longer shortest step for a long passage** (`passage_floor_s`): once the
  first isochrone is made, the run estimates the passage's time
  (`total_nm / (0.6 · v)`, `v` the fastest speed bound) and, if hazards are
  active, holds the shortest step to at least that over
  `Request::step_floor_isochrones` (default 200, `STEP_FLOOR_ISOCHRONES`),
  never over the longest step. `Warning::ShortestStepRaised` says so. A step
  that short makes more isochrones, each one denser, so the work grows
  about with the cube of their number (300 nm along a coast: 5 min steps
  ran out of the 256 MiB budget at isochrone 462 after 89 s). The 40 nm
  coastal case (about 9 h) stays at 5 min.
- **G17 (d), the safety depth**: `Hazards::safety_depth_m()` (default
  `None`). The depth a run asks for is the larger of that and
  `HazardSettings::min_depth_m` (an infinite, NaN or huge setting is held
  to 10,000 m: never dropped to 0); it is stored in the run's own copy of the
  config, so every `check_segments` call, the mask request and the final
  check use it, and `RouteCheck::min_depth_m` says it.
- **The final check** (`RouteCheck`, `Warning::RouteHitsHazard`): one batch
  (or more at 10,000) for all legs of the route, whatever the mask said.
  The first failing leg is named with the first point of it that fails
  (`first_failure` of the answer, or the leg's start if the engine gave
  none). Land and shallow fail it; unknown fails only with "avoid unknown",
  otherwise the leg is marked `depth_unchecked` (this now includes the last
  leg to the end). A wrong-length answer leaves `complete = false` and the
  warning `HazardAnswerWrongLength`. The run does not change its `finish`
  for a failure: the caller must not call the route checked.
- **`FakeHazards`** (feature `test-hazards`, no dependency): exact
  geometry in a flat frame round each leg. `first_failure` is the first
  point from the leg's start where the **class reported** begins (a leg
  over a shoal and then land names the land). Clearance applies to land and
  point dangers, not depth areas. Base-map land is kept 2 nm off whatever
  the clearance. Water outside every `coverage` polygon is unknown; a file
  with none is charted everywhere. Its mask marks a cell open only if
  nothing can touch it (clearance included) and it lies wholly inside one
  coverage polygon; a cell past 180° is read in two pieces (a cell is land
  only if both are).
- **A7 tests changed for A9**: `step_follow_water_is_not_there_yet` is
  gone (the step exists now).

## A11: power boats end to end (`run.rs`, `result.rs`; no classic twin)

Nothing here is ported from weather_routing_pi: it has no power boat. The
design is §5.2; the tests are `tests/a11_power.rs` (and `trip/tests/power.rs`).

- **Fuel.** `Leg::fuel_l` is `burn_l_h × dt_s / 3600`: hours under way times
  the profile's burn. The profile has one burn (at cruise speed), so it is
  used as fixed whatever speed waves leave; if a profile ever gives burn by
  speed, `leg_data` is the one place to read it. `RoutePoint::fuel_used_l` is
  the fuel used **before** the point (the start is 0, the end point is the
  total). It used to include the leg leaving the point (an off-by-one found
  here; no test covered it).
- **Reserve warning.** `Warning::FuelBelowReserve` (from `run::fuel_warning`)
  when the fuel used passes `tank_l − reserve_l` (≥ 0). It names the leg
  (the route point it leaves), the place and the time the reserve is
  reached on it (linear in fuel along the leg), the fuel the route needs and
  the fuel above the reserve; `Warning::text()` gives the design's words.
  No tank (`tank_l` 0 or not a number) means no warning. A run that did not
  reach the end counts the part it has.
- **Waves in the result.** `Leg::hs_m` is the height at the point;
  `Leg::wave_class` is `Head` (≤ 45° off the bow), `Beam` (≤ 135°) or
  `Following`, by the course through the water. A height with no direction
  is `Head`, as for the limits. `None` with no waves.
- **No wave forecast.** `Warning::WavesMissing` from
  `DataMask::WAVES_MISSING` (A5), with `result::WAVES_MISSING_TEXT`. A
  profile with no wave table and no wave limit is not told.
- **Limits along the whole leg** (replaces "the speed on a leg is the speed
  at its start" for power boats; sail boats are unchanged, golden work counts
  too). `boat_speed::power_leg_speed`: with the start speed the leg is
  sampled at `clamp(ceil(dist / 2 nm), 2, 64)` points, the last at the end
  of the leg, at times linear between the start and end; the sea (and wind)
  there and then go through the profile. A sample that breaks max Hs, the
  head or beam limit or max wind refuses the heading (`power_limit`). The
  leg's speed is the lowest of the samples (and the start); if that is lower
  than the start speed the leg is made again and sampled once more (the
  lower speed is kept). Profiles with no wave/wind table or limit skip all
  of it. A sample with no wave data is not a refusal (no data, as at the
  start); a sample with no wind where the profile needs it is the same.
  `propagate_to_end` does the same with the heading solved again at the
  capped speed. With the Runge-Kutta integrator a slowed leg falls back to
  the Newton step (the RK samples would read the start speed again) and the
  samples follow the Newton leg. After the best route is written,
  `Warning::PowerLimitOnLeg { leg }` names any leg that still breaks a limit
  when sampled again on its own heading and times (rounding, RK, the end
  leg). Cost: about 4× the time of a power run with limits (100 nm test,
  1 h steps: 37 ms → 165 ms).
- **Fuel settings.** `burn_l_h` not a number or below 0: no `fuel_l`, no
  `fuel_used_l`, `Warning::FuelInputInvalid { Burn }`. Tank or reserve not a
  number or below 0: the reserve is not judged and the warning says which
  (`Tank`, `Reserve`); a tank of 0 is "not given". A leg that cannot be read
  again when the route is written out still counts `dt_s × burn` and says
  `Warning::FuelEstimated { leg }`.
- **Wave class** uses the heading the boat was told to steer (carried in the
  route node), not the course through the water worked back from the leg's
  ends (wrong near 45° from rounding, wrong when the leg went nowhere).

## End lines (`end_line.rs`, `run.rs`; no classic twin)

`Request.end` is an `End`: `Point` (every classic run; behaviour, golden
results and work counts unchanged) or `Line { a, b, forward_deg }`.

- **Reached.** The classic asks whether the front *contains* the end
  point. For a line, a run is reached when a leg of the step (parent →
  child, among the children that were kept: a point with fewer than 3 does
  not count, as in the classic) crosses the segment `a`–`b` from behind to
  on or ahead of it (`LineGeom::crossing`, the same flat plane and the same
  slack as `trip::gate::Gate::first_crossing`). The "behind the lines" copy
  of the search-angle rule is not a leg. A leg the wrong way is not a
  crossing. The step that finds one is still merged and stored (the last
  isochrone is there to be shown), then the run ends.
- **Arrival.** The earliest crossing of those legs. Without
  `exact_arrival`: the time interpolated along the leg (`frac × step`), the
  heading and sail data of the leg's own child. With `exact_arrival` (or a
  power boat): `propagate_to_end` from the parent to the crossing point, as
  for a point (tack and jibe penalties too); a crossing that cannot be
  solved keeps the interpolated time. The route ends at the crossing
  (snapped), not at a point of any isochrone. Every last leg is checked with
  the hazards (not only under 60 nm).
- **Not reached.** The route is to the node of the newest front nearest to
  the line (`closest_node`); `short_by_nm`, progress and `nm_to_go` are
  distances to the segment.
- **Step rule.** `DetermineDeltaTime`'s "near the end" uses the distance to
  the line (`Goal`). Far from the line (over 150 nm) that distance is the
  great circle one to the middle less half the length.
- **The settings' `end`** (`start_end_bearing_deg`, `positive_longitudes`)
  is the point of the line nearest to the start. The mask area also holds
  both ends of the line.
- **A crossing that fails the hazard check.** Every crossing is checked
  with `check_segments` before it can be the arrival. If all of them fail,
  the run is still `Reached` (a leg crossed) but ends `ArrivalEstimated` at
  the closest node, **not on the line**. A direct caller of `route` with
  `End::Line` must check where the route ends; `trip` does, with its
  after-check.
- **A point is not dropped for its crossing.** The classic drops a point
  with fewer than 3 children. For a line run, a point whose 1–2 surviving
  children include one that crosses the line goes on (the crossing is the
  arrival); `PropagateOutcome::held_back` carries the children of a dropped
  point for this. Its ring is made of 3 as for `keep_start_with_any_child`
  (the point itself, the last child repeated). That copy of the point is
  flagged as stepped from, so it is never stepped from again and its later
  children cannot get a wrong depth; merging copes with the repeated
  vertices (tests: 1–2 children at the start). Point runs unchanged.
- **Course limits toward the line.** `max_course_angle` and
  `max_diverted_course` measure toward the point of the line nearest to the
  place being tested (`Config::end_line`), not toward the one nearest the
  start, so a heading toward a far part of a long gate is not filtered.
  Point runs unchanged.
- **A wrong-way crossing is only not an arrival.** A route that crosses the
  line the wrong way and turns back can still cross it the right way
  later; the caller's check (`Gate::first_crossing`) fails it as `WrongWay`.

## Open-uncharted mask cells (`mask.rs`, `hazards.rs`, `fake_hazards.rs`)

`Cell::OpenUncharted` is the 4th value of the 2-bit mask (code 3; it used
to be read as `Check`). Water with no chart depths, farther than
max(2 nm, clearance) from base-map land (G17).

- **Step and fan:** no hazard. `DistanceGrid::from_mask` treats it like
  `Open`, so offshore steps with no vector charts are long, and the fine
  fan is not used there.
- **Legs:** never skipped. `Mask::segment_is_open` (and so the `Masked`
  filter) clears a leg only if every cell it touches is plain `Open`; a leg
  that touches an open-uncharted cell goes to `check-segments`, which
  answers `unknown` for it. The final route check never uses the mask.
- **`FakeHazards`:** a cell outside the coverage polygons is
  `OpenUncharted` if no land (any kind) is within max(2 nm, clearance) of
  it, else `Check`. Charted cells are as before.
